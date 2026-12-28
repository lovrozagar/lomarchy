//! Live swarm stats via BEP 15 UDP tracker scraping.
//!
//! Torrent indexers frequently report stale or inflated seeder/leecher counts
//! (e.g. thousands of seeders on a dead 2012 listing). This module queries a
//! small set of fast public UDP trackers directly and returns the live
//! `complete` (seeders) and `incomplete` (leechers) counts reported by the
//! swarm.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::future::join_all;
use tokio::net::{UdpSocket, lookup_host};
use tokio::time::timeout;

use crate::sources::SearchResult;

/// BEP 15 magic connection id for the initial connect request.
const PROTOCOL_ID: u64 = 0x0417_2710_1980;
const ACTION_CONNECT: u32 = 0;
const ACTION_SCRAPE: u32 = 2;

/// Maximum number of 20-byte info hashes per UDP scrape packet (keeps packet
/// under typical 1500-byte MTU: 16 + 74 * 20 = 1496 bytes).
const MAX_HASHES_PER_BATCH: usize = 74;

/// Per-tracker timeout for DNS lookup + connect + scrape.
const TRACKER_TIMEOUT: Duration = Duration::from_millis(2500);

/// Nyaa HTTP scrape endpoint (BEP 48).
const NYAA_SCRAPE_URL: &str = "http://nyaa.tracker.wf:7777/scrape";
/// Keep HTTP scrape query strings short and safe for tracker limits.
const MAX_NYAA_PER_BATCH: usize = 40;

/// Public UDP trackers verified to respond quickly to BEP 15 scrape requests.
pub const SCRAPE_TRACKERS: &[&str] = &[
    "tracker.opentrackr.org:1337",
    "tracker-udp.gbitt.info:80",
    "tracker.qu.ax:6969",
    "open.stealth.si:80",
    "tracker.torrent.eu.org:451",
    "open.demonii.com:1337",
    "tracker.bittor.pw:1337",
    "tracker.dler.org:6969",
];

static NEXT_TX_ID: AtomicU32 = AtomicU32::new(1);

/// Live peer counts returned by tracker scraping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SwarmStats {
    pub seeders: u32,
    pub completed: u32,
    pub leechers: u32,
}

impl SwarmStats {
    /// Merge another tracker's report for the same info hash.
    ///
    /// Uses `max` rather than `sum` because peers typically announce to all
    /// trackers simultaneously; summing would multiply counts.
    pub fn merge(&mut self, other: SwarmStats) {
        self.seeders = self.seeders.max(other.seeders);
        self.completed = self.completed.max(other.completed);
        self.leechers = self.leechers.max(other.leechers);
    }
}

/// Scrape live swarm stats for all valid info hashes in `results`.
///
/// Queries public UDP trackers for every result and additionally queries
/// Nyaa's HTTP scrape endpoint for Nyaa listings. Returns a map keyed by
/// lowercase 40-char hex info hash. Hashes are only present if at least one
/// tracker answered for them (including confirmed `0/0` counts for dead
/// torrents).
pub async fn scrape_results(results: &[SearchResult]) -> HashMap<String, SwarmStats> {
    let hashes: Vec<String> = results.iter().map(|r| r.info_hash.clone()).collect();
    let nyaa_hashes: Vec<String> = results
        .iter()
        .filter(|r| {
            r.source == "nyaa" || r.magnet.as_deref().is_some_and(|m| m.contains("nyaa.tracker.wf"))
        })
        .map(|r| r.info_hash.clone())
        .collect();

    if nyaa_hashes.is_empty() {
        return scrape_hashes(&hashes).await;
    }

    let (mut udp, nyaa) = tokio::join!(scrape_hashes(&hashes), scrape_nyaa_http(&nyaa_hashes));
    for (hash, st) in nyaa {
        udp.entry(hash).and_modify(|cur| cur.merge(st)).or_insert(st);
    }
    udp
}

/// Update `results` in place with live tracker counts and re-sort by live
/// seeders descending (verified entries first, then leechers descending).
///
/// Returns the set of lowercase info hashes whose counts were verified.
pub async fn refresh(results: &mut [SearchResult]) -> HashSet<String> {
    let stats = scrape_results(results).await;
    apply_stats(results, &stats)
}

/// Apply pre-fetched scrape stats to `results` and re-sort them.
///
/// Nyaa listings already come from `nyaa.si`'s own HTTP tracker; they are only
/// overwritten when public UDP trackers report non-zero activity so we never
/// falsely zero out a Nyaa-only swarm.
pub fn apply_stats(
    results: &mut [SearchResult],
    stats: &HashMap<String, SwarmStats>,
) -> HashSet<String> {
    let mut verified = HashSet::new();
    for r in results.iter_mut() {
        let key = r.info_hash.to_lowercase();
        let Some(&live) = stats.get(&key) else {
            continue;
        };
        if r.source == "nyaa" && live.seeders == 0 && live.leechers == 0 {
            continue;
        }
        r.seeders = live.seeders;
        r.leechers = live.leechers;
        verified.insert(key);
    }

    if !verified.is_empty() {
        results.sort_by(|a, b| {
            let a_ver = verified.contains(&a.info_hash.to_lowercase());
            let b_ver = verified.contains(&b.info_hash.to_lowercase());
            b_ver
                .cmp(&a_ver)
                .then_with(|| b.seeders.cmp(&a.seeders))
                .then_with(|| b.leechers.cmp(&a.leechers))
        });
    }

    verified
}

/// Scrape live stats for a list of hex-encoded SHA-1 info hashes across
/// [`SCRAPE_TRACKERS`] concurrently.
pub async fn scrape_hashes(hex_hashes: &[String]) -> HashMap<String, SwarmStats> {
    let mut seen = HashSet::new();
    let mut parsed: Vec<(String, [u8; 20])> = Vec::new();
    for h in hex_hashes {
        let key = h.to_lowercase();
        if !seen.insert(key.clone()) {
            continue;
        }
        if let Some(raw) = decode_info_hash(&key) {
            parsed.push((key, raw));
        }
    }
    if parsed.is_empty() {
        return HashMap::new();
    }

    let tracker_results =
        join_all(SCRAPE_TRACKERS.iter().map(|tracker| scrape_tracker(tracker, &parsed))).await;

    let mut merged: HashMap<String, SwarmStats> = HashMap::new();
    for tracker_map in tracker_results.into_iter().flatten() {
        for (hash, st) in tracker_map {
            merged.entry(hash).and_modify(|cur| cur.merge(st)).or_insert(st);
        }
    }
    merged
}

async fn scrape_tracker(
    tracker: &str,
    hashes: &[(String, [u8; 20])],
) -> Option<HashMap<String, SwarmStats>> {
    timeout(TRACKER_TIMEOUT, scrape_tracker_inner(tracker, hashes)).await.ok().flatten()
}

async fn scrape_tracker_inner(
    tracker: &str,
    hashes: &[(String, [u8; 20])],
) -> Option<HashMap<String, SwarmStats>> {
    // Prefer IPv4; fall back to IPv6 if the host has no A record.
    let addrs: Vec<SocketAddr> = lookup_host(tracker).await.ok()?.collect();
    let addr = addrs.iter().find(|a| a.is_ipv4()).or_else(|| addrs.first()).copied()?;

    let bind = if addr.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
    let sock = UdpSocket::bind(bind).await.ok()?;
    sock.connect(addr).await.ok()?;

    let mut buf = vec![0u8; 2048];

    // Step 1: BEP 15 connect handshake.
    let tx_id = next_tx_id();
    let connect_req = build_connect_request(tx_id);
    sock.send(&connect_req).await.ok()?;
    let n = sock.recv(&mut buf).await.ok()?;
    let conn_id = parse_connect_response(&buf[..n], tx_id)?;

    // Step 2: Scrape hashes in MTU-safe batches.
    let mut out = HashMap::with_capacity(hashes.len());
    for chunk in hashes.chunks(MAX_HASHES_PER_BATCH) {
        let tx_id = next_tx_id();
        let raw_chunk: Vec<[u8; 20]> = chunk.iter().map(|(_, raw)| *raw).collect();
        let scrape_req = build_scrape_request(conn_id, tx_id, &raw_chunk);
        if sock.send(&scrape_req).await.is_err() {
            break;
        }
        let Ok(n) = sock.recv(&mut buf).await else {
            break;
        };
        let Some(stats) = parse_scrape_response(&buf[..n], tx_id, chunk.len()) else {
            continue;
        };
        for ((key, _), st) in chunk.iter().zip(stats) {
            out.insert(key.clone(), st);
        }
    }

    (!out.is_empty()).then_some(out)
}

/// Scrape Nyaa's BEP 48 HTTP tracker endpoint for the given hex info hashes.
async fn scrape_nyaa_http(hex_hashes: &[String]) -> HashMap<String, SwarmStats> {
    let mut seen = HashSet::new();
    let mut parsed: Vec<[u8; 20]> = Vec::new();
    for h in hex_hashes {
        let key = h.to_lowercase();
        if seen.insert(key)
            && let Some(raw) = decode_info_hash(&h.to_lowercase())
        {
            parsed.push(raw);
        }
    }
    if parsed.is_empty() {
        return HashMap::new();
    }
    let Ok(client) =
        reqwest::Client::builder().user_agent("lm-torrent").timeout(TRACKER_TIMEOUT).build()
    else {
        return HashMap::new();
    };

    let mut out = HashMap::new();
    for chunk in parsed.chunks(MAX_NYAA_PER_BATCH) {
        let query = chunk
            .iter()
            .map(|raw| format!("info_hash={}", percent_encode_bytes(raw)))
            .collect::<Vec<_>>()
            .join("&");
        let url = format!("{NYAA_SCRAPE_URL}?{query}");
        let Ok(resp) = client.get(&url).send().await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(body) = resp.bytes().await else {
            continue;
        };
        if let Some(map) = parse_http_scrape(&body) {
            for (h, st) in map {
                out.entry(h).and_modify(|cur: &mut SwarmStats| cur.merge(st)).or_insert(st);
            }
        }
    }
    out
}

fn percent_encode_bytes(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(bytes.len() * 3);
    for &b in bytes {
        out.push('%');
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

fn hex_encode_20(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(40);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

/// Minimal BEP 48 bencode scrape response parser:
/// `d5:filesd20:<hash>d8:completei<n>e10:downloadedi<n>e10:incompletei<n>eeee`
fn parse_http_scrape(data: &[u8]) -> Option<HashMap<String, SwarmStats>> {
    let mut pos = 0usize;
    if data.get(pos) != Some(&b'd') {
        return None;
    }
    pos += 1;
    let mut out = HashMap::new();
    while data.get(pos) != Some(&b'e') {
        let key = bencode_bytes(data, &mut pos)?;
        if key == b"files" {
            if data.get(pos) != Some(&b'd') {
                return None;
            }
            pos += 1;
            while data.get(pos) != Some(&b'e') {
                let hash_bytes = bencode_bytes(data, &mut pos)?;
                let stats = bencode_stats_dict(data, &mut pos)?;
                if hash_bytes.len() == 20 {
                    out.insert(hex_encode_20(hash_bytes), stats);
                }
            }
            pos += 1;
        } else {
            bencode_skip(data, &mut pos)?;
        }
    }
    Some(out)
}

fn bencode_stats_dict(data: &[u8], pos: &mut usize) -> Option<SwarmStats> {
    if data.get(*pos) != Some(&b'd') {
        return None;
    }
    *pos += 1;
    let mut st = SwarmStats::default();
    while data.get(*pos) != Some(&b'e') {
        let k = bencode_bytes(data, pos)?;
        match k {
            b"complete" => st.seeders = bencode_uint(data, pos)? as u32,
            b"downloaded" => st.completed = bencode_uint(data, pos)? as u32,
            b"incomplete" => st.leechers = bencode_uint(data, pos)? as u32,
            _ => bencode_skip(data, pos)?,
        }
    }
    *pos += 1;
    Some(st)
}

fn bencode_bytes<'a>(data: &'a [u8], pos: &mut usize) -> Option<&'a [u8]> {
    let start = *pos;
    let colon = data[start..].iter().position(|&b| b == b':')? + start;
    let len: usize = std::str::from_utf8(&data[start..colon]).ok()?.parse().ok()?;
    let body_start = colon + 1;
    let body_end = body_start.checked_add(len)?;
    let slice = data.get(body_start..body_end)?;
    *pos = body_end;
    Some(slice)
}

fn bencode_uint(data: &[u8], pos: &mut usize) -> Option<u64> {
    if data.get(*pos) != Some(&b'i') {
        return None;
    }
    let start = *pos + 1;
    let end = data[start..].iter().position(|&b| b == b'e')? + start;
    let val: u64 = std::str::from_utf8(&data[start..end]).ok()?.parse().ok()?;
    *pos = end + 1;
    Some(val)
}

fn bencode_skip(data: &[u8], pos: &mut usize) -> Option<()> {
    match *data.get(*pos)? {
        b'i' => {
            let start = *pos + 1;
            let end = data[start..].iter().position(|&b| b == b'e')? + start;
            *pos = end + 1;
            Some(())
        }
        b'l' => {
            *pos += 1;
            while data.get(*pos) != Some(&b'e') {
                bencode_skip(data, pos)?;
            }
            *pos += 1;
            Some(())
        }
        b'd' => {
            *pos += 1;
            while data.get(*pos) != Some(&b'e') {
                let _ = bencode_bytes(data, pos)?;
                bencode_skip(data, pos)?;
            }
            *pos += 1;
            Some(())
        }
        b'0'..=b'9' => {
            let _ = bencode_bytes(data, pos)?;
            Some(())
        }
        _ => None,
    }
}

fn next_tx_id() -> u32 {
    let salt = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    let seq = NEXT_TX_ID.fetch_add(1, Ordering::Relaxed);
    seq.wrapping_mul(0x9E37_79B1) ^ salt
}

/// Decode a 40-character hexadecimal SHA-1 info hash into 20 raw bytes.
pub fn decode_info_hash(hex: &str) -> Option<[u8; 20]> {
    let bytes = hex.as_bytes();
    if bytes.len() != 40 {
        return None;
    }
    let mut out = [0u8; 20];
    for (i, pair) in bytes.as_chunks::<2>().0.iter().enumerate() {
        let hi = hex_val(pair[0])?;
        let lo = hex_val(pair[1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn build_connect_request(tx_id: u32) -> [u8; 16] {
    let mut pkt = [0u8; 16];
    pkt[0..8].copy_from_slice(&PROTOCOL_ID.to_be_bytes());
    pkt[8..12].copy_from_slice(&ACTION_CONNECT.to_be_bytes());
    pkt[12..16].copy_from_slice(&tx_id.to_be_bytes());
    pkt
}

fn parse_connect_response(buf: &[u8], expected_tx: u32) -> Option<u64> {
    if buf.len() < 16 {
        return None;
    }
    let action = u32::from_be_bytes(buf[0..4].try_into().ok()?);
    let tx_id = u32::from_be_bytes(buf[4..8].try_into().ok()?);
    if action != ACTION_CONNECT || tx_id != expected_tx {
        return None;
    }
    Some(u64::from_be_bytes(buf[8..16].try_into().ok()?))
}

fn build_scrape_request(conn_id: u64, tx_id: u32, hashes: &[[u8; 20]]) -> Vec<u8> {
    let mut pkt = Vec::with_capacity(16 + hashes.len() * 20);
    pkt.extend_from_slice(&conn_id.to_be_bytes());
    pkt.extend_from_slice(&ACTION_SCRAPE.to_be_bytes());
    pkt.extend_from_slice(&tx_id.to_be_bytes());
    for h in hashes {
        pkt.extend_from_slice(h);
    }
    pkt
}

fn parse_scrape_response(buf: &[u8], expected_tx: u32, count: usize) -> Option<Vec<SwarmStats>> {
    if buf.len() < 8 + count * 12 {
        return None;
    }
    let action = u32::from_be_bytes(buf[0..4].try_into().ok()?);
    let tx_id = u32::from_be_bytes(buf[4..8].try_into().ok()?);
    if action != ACTION_SCRAPE || tx_id != expected_tx {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = 8 + i * 12;
        out.push(SwarmStats {
            seeders: u32::from_be_bytes(buf[off..off + 4].try_into().ok()?),
            completed: u32::from_be_bytes(buf[off + 4..off + 8].try_into().ok()?),
            leechers: u32::from_be_bytes(buf[off + 8..off + 12].try_into().ok()?),
        });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::SourceCategory;

    fn sample_result(source: &str, hash: &str, seeders: u32, leechers: u32) -> SearchResult {
        SearchResult {
            source: source.into(),
            id: hash.into(),
            name: hash.into(),
            info_hash: hash.into(),
            size: 0,
            seeders,
            leechers,
            added: None,
            category: SourceCategory::Other,
            adult: false,
            uploader: None,
            num_files: None,
            download_count: None,
            status: None,
            descr: None,
            magnet: None,
        }
    }

    #[test]
    fn decodes_valid_and_rejects_invalid_info_hashes() {
        let raw = decode_info_hash("10A576a40cfa856772549d8d638ce9ee983dec85").unwrap();
        assert_eq!(raw[0], 0x10);
        assert_eq!(raw[1], 0xA5);
        assert_eq!(raw[19], 0x85);
        assert!(decode_info_hash("deadbeef").is_none());
        assert!(decode_info_hash("ZZZZ76a40cfa856772549d8d638ce9ee983dec85").is_none());
    }

    #[test]
    fn connect_handshake_round_trip() {
        let req = build_connect_request(0x1234_5678);
        assert_eq!(&req[0..8], &PROTOCOL_ID.to_be_bytes());
        assert_eq!(&req[8..12], &ACTION_CONNECT.to_be_bytes());
        assert_eq!(&req[12..16], &0x1234_5678u32.to_be_bytes());

        let mut resp = [0u8; 16];
        resp[0..4].copy_from_slice(&ACTION_CONNECT.to_be_bytes());
        resp[4..8].copy_from_slice(&0x1234_5678u32.to_be_bytes());
        resp[8..16].copy_from_slice(&0xCAFE_BABE_DEAD_BEEFu64.to_be_bytes());
        assert_eq!(parse_connect_response(&resp, 0x1234_5678), Some(0xCAFE_BABE_DEAD_BEEF));
        assert_eq!(parse_connect_response(&resp, 0x9999), None);
        assert_eq!(parse_connect_response(&resp[..10], 0x1234_5678), None);
    }

    #[test]
    fn scrape_packet_round_trip_and_errors() {
        let h1 = [0xAA; 20];
        let h2 = [0xBB; 20];
        let req = build_scrape_request(42, 7, &[h1, h2]);
        assert_eq!(req.len(), 16 + 40);
        assert_eq!(&req[0..8], &42u64.to_be_bytes());
        assert_eq!(&req[8..12], &ACTION_SCRAPE.to_be_bytes());
        assert_eq!(&req[12..16], &7u32.to_be_bytes());
        assert_eq!(&req[16..36], &h1);
        assert_eq!(&req[36..56], &h2);

        let mut resp = Vec::new();
        resp.extend_from_slice(&ACTION_SCRAPE.to_be_bytes());
        resp.extend_from_slice(&7u32.to_be_bytes());
        // Entry 1: seeders=1, completed=0, leechers=2
        for v in [1u32, 0, 2, 530, 12035, 51] {
            resp.extend_from_slice(&v.to_be_bytes());
        }
        let parsed = parse_scrape_response(&resp, 7, 2).unwrap();
        assert_eq!(
            parsed,
            vec![
                SwarmStats { seeders: 1, completed: 0, leechers: 2 },
                SwarmStats { seeders: 530, completed: 12035, leechers: 51 },
            ]
        );
        // Wrong tx id or truncated payload or error action (3) fail cleanly.
        assert!(parse_scrape_response(&resp, 8, 2).is_none());
        assert!(parse_scrape_response(&resp[..20], 7, 2).is_none());
        resp[0..4].copy_from_slice(&3u32.to_be_bytes());
        assert!(parse_scrape_response(&resp, 7, 2).is_none());
    }

    #[test]
    fn swarm_stats_merge_uses_max_not_sum() {
        let mut a = SwarmStats { seeders: 100, completed: 500, leechers: 12 };
        a.merge(SwarmStats { seeders: 80, completed: 600, leechers: 20 });
        assert_eq!(a, SwarmStats { seeders: 100, completed: 600, leechers: 20 });
    }

    #[test]
    fn apply_stats_replaces_fake_counts_resorts_and_protects_nyaa() {
        let mut results = vec![
            sample_result("torrentdownload", "1111111111111111111111111111111111111111", 10000, 9000),
            sample_result("tpb", "2222222222222222222222222222222222222222", 50, 5),
            sample_result("nyaa", "3333333333333333333333333333333333333333", 40, 3),
            sample_result("bitsearch", "4444444444444444444444444444444444444444", 999, 888),
        ];
        let mut stats = HashMap::new();
        stats.insert(
            "1111111111111111111111111111111111111111".to_string(),
            SwarmStats { seeders: 1, completed: 0, leechers: 2 },
        );
        stats.insert(
            "2222222222222222222222222222222222222222".to_string(),
            SwarmStats { seeders: 55, completed: 100, leechers: 7 },
        );
        stats.insert("3333333333333333333333333333333333333333".to_string(), SwarmStats::default());

        let verified = apply_stats(&mut results, &stats);
        assert!(verified.contains("1111111111111111111111111111111111111111"));
        assert!(verified.contains("2222222222222222222222222222222222222222"));
        // Nyaa with 0/0 from public UDP trackers keeps its own tracker count.
        assert!(!verified.contains("3333333333333333333333333333333333333333"));
        // Unanswered hash stays unverified and keeps original counts.
        assert!(!verified.contains("4444444444444444444444444444444444444444"));

        // Verified results come first sorted by live seeders descending.
        assert_eq!(results[0].source, "tpb");
        assert_eq!(results[0].seeders, 55);
        assert_eq!(results[1].source, "torrentdownload");
        assert_eq!(results[1].seeders, 1);
        assert_eq!(results[1].leechers, 2);
        // Unverified tail follows.
        assert_eq!(results[2].source, "bitsearch");
        assert_eq!(results[3].source, "nyaa");
        assert_eq!(results[3].seeders, 40);
    }

    #[test]
    fn parses_bencoded_http_scrape_response() {
        let hash = [0x12u8; 20];
        let mut raw = Vec::new();
        raw.extend_from_slice(b"d5:filesd20:");
        raw.extend_from_slice(&hash);
        raw.extend_from_slice(b"d8:completei248e10:downloadedi868e10:incompletei18eee");
        raw.extend_from_slice(b"5:flagsd20:min_request_intervali1800eee");

        let parsed = parse_http_scrape(&raw).unwrap();
        assert_eq!(
            parsed.get(&"12".repeat(20)),
            Some(&SwarmStats { seeders: 248, completed: 868, leechers: 18 })
        );
    }
}

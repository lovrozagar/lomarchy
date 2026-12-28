//! Building magnet links.

use urlencoding::encode;

const TRACKERS: &[&str] = &[
    "tracker.opentrackr.org:1337/announce",
    "tracker-udp.gbitt.info:80/announce",
    "tracker.qu.ax:6969/announce",
    "open.stealth.si:80/announce",
    "tracker.t-rb.org:6969/announce",
    "tracker.edkj.club:6969/announce",
    "tracker.ixuexi.click:6969/announce",
    "tracker.torrent.eu.org:451/announce",
    "retracker01-msk-virt.corbina.net:80/announce",
    "tracker.bittor.pw:1337/announce",
    "tracker.startwork.cv:1337/announce",
    "tracker.corpscorp.online:80/announce",
    "tracker.theoks.net:6969/announce",
    "explodie.org:6969/announce",
    "t.overflow.biz:6969/announce",
    "open.tracker.cl:1337/announce",
    "tracker.dler.org:6969/announce",
    "tracker2.dler.org:80/announce",
    "open.demonii.com:1337/announce",
];

/// Build a magnet link from an info hash and display name, embedding the full
/// tracker list.
pub fn magnet_for(info_hash: &str, name: &str) -> String {
    let trackers = TRACKERS
        .iter()
        .map(|t| encode(&format!("udp://{t}")).to_string())
        .collect::<Vec<_>>()
        .join("&tr=");
    let name = encode(name);
    format!("magnet:?xt=urn:btih:{info_hash}&dn={name}&tr={trackers}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magnet_for_builds_valid_uri() {
        let magnet = magnet_for("ABCDEF0123456789", "Ubuntu 24.04 LTS");
        assert!(magnet.starts_with("magnet:?xt=urn:btih:ABCDEF0123456789"));
        // Display name is URL-encoded.
        assert!(magnet.contains("dn=Ubuntu%2024.04%20LTS"));
        // Every configured tracker is appended as an encoded udp:// announce URL.
        assert_eq!(magnet.matches("&tr=").count(), TRACKERS.len());
        assert!(magnet.contains("udp%3A%2F%2F"));
    }
}

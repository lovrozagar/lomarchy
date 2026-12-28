use std::io::{self, Write};

use lm_core::Ctx;

/// Copy `text` to the system clipboard.
///
/// Prefers native Wayland/X11 tools (`wl-copy`, `xclip`, `xsel`) so copying
/// works reliably across desktop terminals, and falls back to OSC 52 (which
/// also works over SSH when the terminal allows it).
pub fn copy(ctx: &Ctx, text: &str) -> io::Result<()> {
    if copy_native(ctx, text) {
        return Ok(());
    }
    copy_osc52(text)
}

fn copy_native(ctx: &Ctx, text: &str) -> bool {
    let wayland = ("wl-copy", "wl-copy");
    let xclip = ("xclip", "xclip -selection clipboard");
    let xsel = ("xsel", "xsel --clipboard --input");
    let tools = if ctx.env("WAYLAND_DISPLAY").is_some() {
        [wayland, xclip, xsel]
    } else {
        [xclip, xsel, wayland]
    };
    // They stay in the background to serve the clipboard, so their output must
    // not be something we wait for.
    tools.iter().any(|(program, line)| {
        ctx.have(program) && ctx.shell(&format!("{line} >/dev/null 2>&1")).input(text).ok()
    })
}

/// Copy `text` via the terminal's OSC 52 sequence.
fn copy_osc52(text: &str) -> io::Result<()> {
    let seq = format!("\x1b]52;c;{}\x07", base64_encode(text.as_bytes()));
    let mut out = io::stdout();
    out.write_all(seq.as_bytes())?;
    out.flush()
}

/// Minimal standard-alphabet base64 encoder (with padding) so we don't pull in
/// a crate just for OSC 52.
fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 0x3F) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 0x3F) as usize] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::base64_encode;

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"M"), "TQ==");
        assert_eq!(base64_encode(b"Ma"), "TWE=");
        assert_eq!(base64_encode(b"Man"), "TWFu");
        assert_eq!(base64_encode(b"hello"), "aGVsbG8=");
        assert_eq!(base64_encode(b"magnet:?xt=urn:btih:ABC"), "bWFnbmV0Oj94dD11cm46YnRpaDpBQkM=",);
    }
}

//! The `torrent` part of `lomarchy.jsonc`.

use anyhow::Result;
use lm_core::{Ctx, Failure, config::Torrent};

/// Without a connected config repo the defaults are used, so `lm torrent`
/// works on any machine.
pub fn load(ctx: &Ctx) -> Result<Torrent> {
    if ctx.opts.repo.is_none() && ctx.machine()?.is_none() {
        return Ok(Torrent::default());
    }
    let torrent = ctx.config()?.torrent;
    if torrent.sources.is_empty() {
        return Err(Failure::usage("torrent.sources is empty; list at least one source"));
    }
    if torrent.player.trim().is_empty() {
        return Err(Failure::usage("torrent.player is empty; set a command such as mpv"));
    }
    Ok(torrent)
}

#[cfg(test)]
mod tests {
    use lm_core::{
        config::{TorrentCategory, TorrentSort, TorrentSource},
        failure,
        testkit::Sandbox,
    };

    use super::*;

    #[test]
    fn every_property_comes_from_the_config() {
        let sandbox = Sandbox::new();
        sandbox.config(
            r#"{ "version": 1, "torrent": { "downloadDir": "~/Files", "sources": ["nyaa"],
                "category": "games", "sort": "size", "hideDead": true, "liveCounts": false,
                "player": "vlc --fullscreen" } }"#,
        );
        let expected = Torrent {
            download_dir: "~/Files".into(),
            sources: vec![TorrentSource::Nyaa],
            category: TorrentCategory::Games,
            sort: TorrentSort::Size,
            hide_dead: true,
            live_counts: false,
            player: "vlc --fullscreen".into(),
        };
        assert_eq!(load(&sandbox.ctx()).unwrap(), expected);
    }

    #[test]
    fn a_machine_without_a_config_repo_uses_the_defaults() {
        let sandbox = Sandbox::new();
        sandbox.config("{ broken");
        std::fs::remove_file(sandbox.ctx().paths.machine()).unwrap();
        assert_eq!(load(&sandbox.ctx()).unwrap(), Torrent::default());
    }

    #[test]
    fn an_unusable_config_is_a_usage_error() {
        let sandbox = Sandbox::new();
        for torrent in [r#"{ "category": "adult" }"#, r#"{ "sources": [] }"#, r#"{ "player": " " }"#] {
            sandbox.config(&format!(r#"{{ "version": 1, "torrent": {torrent} }}"#));
            let error = load(&sandbox.ctx()).unwrap_err();
            assert_eq!(failure::code(&error), failure::USAGE, "{torrent}: {error}");
        }
    }
}

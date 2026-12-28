//! `lm torrent play`: the largest file goes to the player while it downloads.

use std::{
    fs,
    os::fd::{AsRawFd, OwnedFd},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, bail};
use lm_core::{Ctx, Exit};
use serde_json::json;
use tokio::{io::AsyncRead, net::unix::pipe, runtime::Runtime};

use crate::{
    download::{self, Input, Log, Prepared},
    state,
};

const STOPPED: u8 = 130;

pub fn run(ctx: &Ctx, input: Input, player: &str) -> Result<Exit> {
    check_player(ctx, player)?;
    if ctx.opts.dry_run {
        ctx.ui.info(format!("would play this torrent with {player}"));
        ctx.ui.json(&json!({ "player": player, "played": false }))?;
        return Ok(Exit::Ok);
    }
    let log = Log::new(ctx);
    let scratch = Scratch::new(ctx)?;
    let runtime = crate::runtime()?;
    log.line("->", "asking peers for the file; press Ctrl+C to stop");
    let ready = runtime.block_on(async {
        tokio::select! {
            ready = open(&scratch.0, input) => ready.map(Some),
            _ = tokio::signal::ctrl_c() => Ok(None),
        }
    })?;
    let Some((session, file, reader)) = ready else { return Ok(Exit::Code(STOPPED)) };
    log.line("stream:", &file);
    let result = play(ctx, &runtime, player, &file, reader);
    runtime.block_on(session.stop());
    let exit = result?;
    ctx.ui.json(&json!({ "player": player, "file": file, "played": exit == Exit::Ok }))?;
    Ok(exit)
}

async fn open(
    folder: &Path,
    input: Input,
) -> Result<(std::sync::Arc<librqbit::Session>, String, impl AsyncRead + Unpin + Send + 'static)> {
    let session = download::session(folder, None).await?;
    let prepared = download::prepare(&session, input).await?;
    let (id, file) = largest(&prepared).context("this torrent has no files")?;
    let handle = download::start(&session, prepared, Some(id), false).await?;
    handle.wait_until_initialized().await.map_err(|e| anyhow!("cannot start the stream: {e:#}"))?;
    let reader = handle.stream(id).map_err(|e| anyhow!("cannot start the stream: {e:#}"))?;
    Ok((session, file, reader))
}

fn largest(prepared: &Prepared) -> Option<(usize, String)> {
    let files = prepared.files.iter().enumerate();
    // `rev` picks the first of equal ones.
    let (id, (path, _)) = files.rev().max_by_key(|(_, (_, size))| *size)?;
    Some((id, path.display().to_string()))
}

/// The program of a player command, unless the shell has to work it out.
fn program(player: &str) -> Option<&str> {
    let word = player.split_whitespace().next()?;
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./+".contains(c);
    word.chars().all(plain).then_some(word)
}

/// A missing player is reported before anything is downloaded.
pub fn check_player(ctx: &Ctx, player: &str) -> Result<()> {
    if let Some(program) = program(player)
        && !ctx.shell("type -- \"$1\" >/dev/null 2>&1").args(["lm", program]).ok()
    {
        bail!("{program} is not installed; install it or change torrent.player");
    }
    Ok(())
}

/// Runs the player with `reader` as its standard input.
fn play(
    ctx: &Ctx,
    runtime: &Runtime,
    player: &str,
    title: &str,
    mut reader: impl AsyncRead + Unpin + Send + 'static,
) -> Result<Exit> {
    let (stdin, stream) = std::io::pipe()?;
    let stream = {
        let _guard = runtime.enter();
        pipe::Sender::from_owned_fd(OwnedFd::from(stream))?
    };
    let copy = runtime.spawn(async move {
        let mut stream = stream;
        tokio::io::copy(&mut reader, &mut stream).await
    });
    // With this running, Ctrl+C ends the player and not `lm`, which cleans up.
    let stopped = runtime.spawn(tokio::signal::ctrl_c());

    let is_mpv = program(player).is_some_and(|p| Path::new(p).file_name().is_some_and(|n| n == "mpv"));
    let title_option = if is_mpv { r#"--force-media-title="$1""# } else { "" };
    let path = format!("/proc/{}/fd/{}", std::process::id(), stdin.as_raw_fd());
    let code = ctx
        .shell(&format!(r#"{player} {title_option} - <"$2""#))
        .args(["lm", title, path.as_str()])
        .status()?;

    if stopped.is_finished() {
        return Ok(Exit::Code(STOPPED));
    }
    let copied = if copy.is_finished() { Some(runtime.block_on(copy)?) } else { None };
    if let Some(Err(error)) = copied {
        bail!("the stream stopped: {error}");
    }
    match code {
        0 => Ok(Exit::Ok),
        127 => bail!("the player {player} was not found"),
        code => bail!("the player {player} ended with exit code {code}"),
    }
}

/// A folder for the file being played, removed afterwards.
struct Scratch(PathBuf);

impl Scratch {
    fn new(ctx: &Ctx) -> Result<Self> {
        let parent = state(ctx).join("stream");
        // A crash leaves its folder behind; one of a running `lm` is in use.
        for entry in fs::read_dir(&parent).into_iter().flatten().flatten() {
            if !Path::new("/proc").join(entry.file_name()).exists() {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
        let folder = parent.join(std::process::id().to_string());
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder)
            .with_context(|| format!("cannot create {}", ctx.paths.tilde(&folder)))?;
        Ok(Self(folder))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use lm_core::testkit::Sandbox;

    use super::*;

    fn stream(sandbox: &Sandbox, player: &str, bytes: &[u8]) -> Result<Exit> {
        let runtime = crate::runtime().unwrap();
        play(&sandbox.ctx(), &runtime, player, "It's \"one\"", Cursor::new(bytes.to_vec()))
    }

    #[test]
    fn the_player_reads_the_whole_file_from_its_input() {
        let sandbox = Sandbox::new();
        sandbox.fake("mpv", r#"cat >"$HOME/out""#);
        // More than fits into a pipe.
        let bytes: Vec<u8> = (0..1_000_000u32).map(|n| (n % 251) as u8).collect();
        assert_eq!(stream(&sandbox, "mpv", &bytes).unwrap(), Exit::Ok);
        assert!(fs::read(sandbox.home().join("out")).unwrap() == bytes);
        assert_eq!(sandbox.calls("mpv"), ["--force-media-title=It's \"one\" -"]);
    }

    #[test]
    fn a_player_may_have_arguments_and_close_early() {
        let sandbox = Sandbox::new();
        sandbox.fake("my-player", "");
        let bytes = vec![0; 1_000_000];
        assert_eq!(stream(&sandbox, "my-player --title 'a b'", &bytes).unwrap(), Exit::Ok);
        assert_eq!(sandbox.calls("my-player"), ["--title a b -"]);
    }

    #[test]
    fn a_failing_or_missing_player_is_an_error() {
        let sandbox = Sandbox::new();
        sandbox.fake("mpv", "exit 4");
        let error = stream(&sandbox, "mpv", b"x").unwrap_err();
        assert_eq!(error.to_string(), "the player mpv ended with exit code 4");
        let error = check_player(&sandbox.ctx(), "no-such-player --fs").unwrap_err();
        assert!(error.to_string().starts_with("no-such-player is not installed"));
        check_player(&sandbox.ctx(), "mpv --fs").unwrap();
        check_player(&sandbox.ctx(), "FOO=1 whatever").unwrap();
    }

    #[test]
    fn the_largest_file_is_played() {
        let files = [("a.txt", 5), ("b/film.mkv", 90), ("c.mkv", 90)];
        let mut prepared = Prepared::default();
        prepared.files = files.iter().map(|(path, size)| (path.into(), *size)).collect();
        assert_eq!(largest(&prepared), Some((1, "b/film.mkv".into())));
        assert_eq!(largest(&Prepared::default()), None);
    }

    #[test]
    fn leftovers_of_a_crash_are_removed_but_not_a_running_stream() {
        let sandbox = Sandbox::new();
        let stream = state(&sandbox.ctx()).join("stream");
        let (dead, alive) = (stream.join("999999999"), stream.join("1"));
        fs::create_dir_all(&dead).unwrap();
        fs::create_dir_all(&alive).unwrap();
        let scratch = Scratch::new(&sandbox.ctx()).unwrap();
        let own = scratch.0.clone();
        assert!(!dead.exists() && alive.exists() && own.exists());
        drop(scratch);
        assert!(!own.exists());
    }
}

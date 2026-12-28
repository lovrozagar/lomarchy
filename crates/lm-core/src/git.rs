//! Git, always as the `git` program with the user's own settings and logins.

use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::{
    ctx::Ctx,
    exec::{Cmd, Output},
};

pub struct Git<'a> {
    ctx: &'a Ctx,
    pub dir: PathBuf,
}

impl<'a> Git<'a> {
    pub(crate) fn new(ctx: &'a Ctx, dir: PathBuf) -> Self {
        Self { ctx, dir }
    }

    /// Git in this folder. Messages are in English so they can be recognized.
    pub fn cmd(&self) -> Cmd<'a> {
        self.ctx.cmd("git").arg("-C").arg(&self.dir).env("LC_ALL", "C")
    }

    /// For commands that reach a server. It never stops to ask: a locked SSH key
    /// or a missing login fails at once instead of hanging a scheduled save.
    pub fn remote_cmd(&self) -> Cmd<'a> {
        let ssh = self.ctx.env("GIT_SSH_COMMAND").unwrap_or("ssh").to_owned();
        self.cmd()
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_SSH_COMMAND", &format!("{ssh} -o BatchMode=yes -o ConnectTimeout=15"))
    }

    pub fn text(&self, args: &[&str]) -> Result<String> {
        self.cmd().args(args).text()
    }

    pub fn capture(&self, args: &[&str]) -> Result<Output> {
        self.cmd().args(args).capture()
    }

    pub fn is_repo(&self) -> bool {
        self.dir.join(".git").exists()
    }

    /// `origin/main`, or None when the branch has no upstream.
    pub fn upstream(&self) -> Option<String> {
        self.text(&["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]).ok()
    }

    /// The checked-out commit, or None in an empty repo.
    pub fn head(&self) -> Option<String> {
        self.text(&["rev-parse", "--verify", "-q", "HEAD"]).ok()
    }

    /// Uncommitted changes, new files included.
    pub fn is_dirty(&self) -> Result<bool> {
        Ok(!self.text(&["status", "--porcelain"])?.is_empty())
    }

    /// Commits that are on no remote. Without any remote, every commit.
    pub fn unpushed(&self) -> Result<usize> {
        if self.head().is_none() {
            return Ok(0);
        }
        let count = self.text(&["rev-list", "--count", "--branches", "--not", "--remotes"])?;
        Ok(count.parse()?)
    }

    pub fn path(&self) -> &Path {
        &self.dir
    }
}

//! Whether deleting a git checkout would lose work.

use std::{
    fs,
    path::{Path, PathBuf},
};

use lm_core::{Ctx, Result, bail};

use crate::decide::{Check, count};

/// How the checkouts in an item are looked at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Checkouts {
    /// Any uncommitted or unpushed work counts.
    Yours,
    /// Made by an AUR helper: what `makepkg` leaves behind is not work.
    Packages,
    /// Kept by a program for itself.
    Ignore,
}

/// Checks every checkout found in an item made of `paths`.
pub fn check(ctx: &Ctx, how: Checkouts, repos: &[PathBuf], paths: &[PathBuf]) -> Check {
    let mut result = Check::No;
    for repo in repos {
        let packaged = how == Checkouts::Packages;
        // Sources that makepkg fetched are inside the package folder.
        if how == Checkouts::Ignore || (packaged && !paths.contains(repo)) {
            continue;
        }
        match work(ctx, repo, paths, packaged) {
            Ok(None) => {}
            Ok(Some(work)) => return Check::Yes(format!("{} has {work}", ctx.paths.tilde(repo))),
            Err(_) => {
                let place = ctx.paths.tilde(repo);
                result = Check::Unclear(format!("git cannot read the checkout {place}"));
            }
        }
    }
    result
}

/// Git in `dir` only: a damaged checkout must not fall back to the one around
/// it, and nothing in it may run or be written.
fn git(ctx: &Ctx, dir: &Path, args: &[&str]) -> Result<String> {
    let above = dir.parent().unwrap_or(dir).display().to_string();
    let safe = ["--no-optional-locks", "-c", "core.fsmonitor=false", "-c", "core.quotePath=false"];
    let output = ctx
        .git_at(dir)
        .cmd()
        .args(safe)
        .args(args)
        .env("GIT_CEILING_DIRECTORIES", &above)
        .env("GIT_TERMINAL_PROMPT", "0")
        .capture()?;
    if !output.ok() {
        bail!("{}", output.stderr.trim());
    }
    Ok(output.stdout.trim_end_matches('\n').to_owned())
}

fn work(ctx: &Ctx, dir: &Path, deleted: &[PathBuf], packaged: bool) -> Result<Option<String>> {
    let git = |args: &[&str]| git(ctx, dir, args);
    if git(&["rev-parse", "--is-bare-repository"])? == "false"
        && dir.join(".git").symlink_metadata().is_ok()
    {
        let args =
            ["status", "--porcelain", "-z", "--untracked-files=normal", "--ignore-submodules=none"];
        let status = git(&args)?;
        let clean = if packaged { only_built(ctx, dir, &status)? } else { status.is_empty() };
        if !clean {
            return Ok(Some("uncommitted changes".into()));
        }
    }
    let folders = git(&["rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir"])?;
    // A linked worktree shares its branches with the main checkout.
    let linked = folders.lines().next() != folders.lines().nth(1);
    let has_head = git(&["for-each-ref", "--count=1"]).is_ok_and(|refs| !refs.is_empty())
        && git(&["rev-parse", "--verify", "-q", "HEAD"]).is_ok();
    let mut commits = vec!["rev-list", "--count"];
    commits.extend(has_head.then_some("HEAD"));
    commits.extend((!linked).then_some("--branches"));
    commits.extend(["--not", "--remotes"]);
    let unpushed: u64 = git(&commits)?.parse()?;
    if unpushed > 0 {
        return Ok(Some(count(unpushed, "unpushed commit")));
    }
    if !linked {
        if !git(&["for-each-ref", "refs/stash"])?.is_empty() {
            return Ok(Some("stashed changes".into()));
        }
        if let Some(other) = worktree_elsewhere(Path::new(folders.lines().next().unwrap_or("")), deleted)
        {
            return Ok(Some(format!("a worktree at {}", ctx.paths.tilde(&other))));
        }
    }
    Ok(None)
}

/// A worktree outside what is deleted, which would break without this repo.
fn worktree_elsewhere(git_dir: &Path, deleted: &[PathBuf]) -> Option<PathBuf> {
    let entries = fs::read_dir(git_dir.join("worktrees")).ok()?;
    entries.flatten().find_map(|entry| {
        let text = fs::read_to_string(entry.path().join("gitdir")).ok()?;
        let place = Path::new(text.trim()).parent()?.to_owned();
        (place.exists() && !deleted.iter().any(|path| place.starts_with(path))).then_some(place)
    })
}

/// The repo a linked worktree belongs to, so it can forget the worktree later.
pub fn main_repo(ctx: &Ctx, worktree: &Path) -> Option<PathBuf> {
    if !worktree.join(".git").is_file() {
        return None;
    }
    let folders =
        git(ctx, worktree, &["rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir"])
            .ok()?;
    let (own, common) = folders.split_once('\n')?;
    (own != common).then(|| common.into())
}

/// Whether everything uncommitted in a package folder comes from building it.
fn only_built(ctx: &Ctx, dir: &Path, status: &str) -> Result<bool> {
    let sources = fs::read_to_string(dir.join(".SRCINFO")).unwrap_or_default();
    let sources: Vec<_> = sources
        .lines()
        .filter_map(|line| line.trim().strip_prefix("source")?.split_once(" = "))
        .map(|(_, source)| {
            let address = source.split_once("::").map_or(source, |(name, _)| name);
            let address = address.split(['#', '?']).next().unwrap_or(address).trim_end_matches('/');
            address.rsplit('/').next().unwrap_or(address).trim_end_matches(".git").to_owned()
        })
        .collect();
    for entry in status.split('\0').filter(|entry| !entry.is_empty()) {
        let Some((state, name)) = entry.split_at_checked(3) else { return Ok(false) };
        let name = name.trim_end_matches('/');
        let built = match state.trim() {
            "??" => {
                ["src", "pkg"].contains(&name)
                    || sources.iter().any(|source| source == name)
                    || [".tar", ".zip", ".deb", ".rpm", ".AppImage", ".sig", ".asc", ".log"]
                        .iter()
                        .any(|part| name.contains(part))
            }
            // makepkg writes the version it built into these.
            "M" if ["PKGBUILD", ".SRCINFO"].contains(&name) => {
                let diff = git(
                    ctx,
                    dir,
                    &["diff", "--no-ext-diff", "--no-textconv", "-U0", "HEAD", "--", name],
                )?;
                diff.lines().skip_while(|line| !line.starts_with("@@")).all(|line| {
                    let text = line.get(1..).unwrap_or("").trim_start();
                    line.starts_with("@@") || text.starts_with("pkgver") || text.starts_with("pkgrel")
                })
            }
            _ => false,
        };
        if !built {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::slice::from_ref;

    use lm_core::testkit::Sandbox;

    use super::*;

    struct Repo {
        sandbox: Sandbox,
        dir: PathBuf,
    }

    impl Repo {
        /// A checkout with one commit, pushed.
        fn new() -> Self {
            let sandbox = Sandbox::new();
            let dir = sandbox.home().join("work");
            sandbox.write("home/work/file", "x\n");
            let repo = Self { sandbox, dir };
            let bare = repo.sandbox.dir().join("bare.git").display().to_string();
            repo.git(&["init", "-q", "--bare", "-b", "main", &bare]);
            repo.git(&["init", "-q", "-b", "main"]);
            repo.git(&["remote", "add", "origin", &bare]);
            repo.git(&["add", "."]);
            repo.git(&["commit", "-qm", "one"]);
            repo.git(&["push", "-q", "-u", "origin", "main"]);
            repo
        }

        fn git(&self, args: &[&str]) {
            self.sandbox.ctx().git_at(&self.dir).text(args).unwrap();
        }

        fn state(&self) -> Check {
            self.state_as(Checkouts::Yours)
        }

        fn state_as(&self, how: Checkouts) -> Check {
            check(&self.sandbox.ctx(), how, from_ref(&self.dir), from_ref(&self.dir))
        }

        fn says(&self, words: &str) {
            let state = self.state();
            assert!(matches!(&state, Check::Yes(text) if text.contains(words)), "{words}: {state:?}");
        }
    }

    #[test]
    fn pushed_work_is_safe_and_the_rest_is_not() {
        let repo = Repo::new();
        assert_eq!(repo.state(), Check::No);
        repo.sandbox.write("home/work/new", "x");
        repo.git(&["config", "status.showUntrackedFiles", "no"]);
        repo.says("uncommitted changes");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-qm", "two"]);
        repo.says("1 unpushed commit");
        repo.git(&["push", "-q"]);
        assert_eq!(repo.state(), Check::No);
        repo.git(&["branch", "side"]);
        repo.git(&["checkout", "-q", "--detach"]);
        repo.git(&["commit", "-qm", "three", "--allow-empty"]);
        repo.says("1 unpushed commit");
        repo.git(&["checkout", "-q", "main"]);
        repo.sandbox.write("home/work/file", "changed\n");
        repo.git(&["stash", "-q"]);
        repo.says("stashed changes");
    }

    #[test]
    fn without_a_remote_every_commit_is_unpushed() {
        let repo = Repo::new();
        repo.git(&["remote", "remove", "origin"]);
        repo.says("1 unpushed commit");
    }

    #[test]
    fn an_empty_repo_is_safe_until_it_has_files() {
        let sandbox = Sandbox::new();
        let dir = sandbox.home().join("empty");
        fs::create_dir(&dir).unwrap();
        let ctx = sandbox.ctx();
        ctx.git_at(&dir).text(&["init", "-q"]).unwrap();
        let state = || check(&ctx, Checkouts::Yours, from_ref(&dir), from_ref(&dir));
        assert_eq!(state(), Check::No);
        sandbox.write("home/empty/x", "");
        assert!(matches!(state(), Check::Yes(_)));
    }

    #[test]
    fn a_damaged_checkout_is_unclear_even_inside_a_clean_one() {
        let repo = Repo::new();
        let inner = repo.dir.join("inner");
        fs::create_dir_all(inner.join(".git")).unwrap();
        repo.sandbox.write("home/work/.git/info/exclude", "inner\n");
        assert_eq!(repo.state(), Check::No);
        let state = check(&repo.sandbox.ctx(), Checkouts::Yours, from_ref(&inner), from_ref(&inner));
        assert!(matches!(state, Check::Unclear(_)), "{state:?}");
    }

    #[test]
    fn worktrees_and_their_main_checkout() {
        let repo = Repo::new();
        let tree = repo.sandbox.home().join("tree");
        repo.git(&["worktree", "add", "-q", "-b", "side", &tree.display().to_string()]);
        let ctx = repo.sandbox.ctx();
        let state = || check(&ctx, Checkouts::Yours, from_ref(&tree), from_ref(&tree));
        assert_eq!(state(), Check::No);
        repo.says("a worktree at ~/tree");
        repo.git(&["commit", "-qm", "main only", "--allow-empty"]);
        assert_eq!(state(), Check::No, "work on another branch is not in this worktree");
        ctx.git_at(&tree).text(&["commit", "-qm", "here", "--allow-empty"]).unwrap();
        assert!(matches!(state(), Check::Yes(_)));
        assert_eq!(main_repo(&ctx, &tree), Some(repo.dir.join(".git")));
        assert_eq!(main_repo(&ctx, &repo.dir), None);
    }

    #[test]
    fn building_a_package_is_not_work() {
        let repo = Repo::new();
        repo.sandbox.write("home/work/PKGBUILD", "pkgname=x\npkgver=1\n");
        repo.sandbox.write("home/work/.SRCINFO", "\tpkgver = 1\n\tsource = tool::git+file:///x.git\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-qm", "package"]);
        repo.git(&["push", "-q"]);
        for name in ["src/a", "pkg/b", "x-1.pkg.tar.zst", "tool/HEAD"] {
            repo.sandbox.write(&format!("home/work/{name}"), "");
        }
        repo.sandbox.write("home/work/PKGBUILD", "pkgname=x\npkgver=2\n");
        assert_eq!(repo.state_as(Checkouts::Packages), Check::No);
        assert!(matches!(repo.state(), Check::Yes(_)));
        repo.sandbox.write("home/work/PKGBUILD", "pkgname=x\npkgver=2\noptions=(debug)\n");
        assert!(matches!(repo.state_as(Checkouts::Packages), Check::Yes(_)));
        repo.sandbox.write("home/work/PKGBUILD", "pkgname=x\npkgver=1\n");
        repo.sandbox.write("home/work/my.patch", "");
        assert!(matches!(repo.state_as(Checkouts::Packages), Check::Yes(_)));
    }
}

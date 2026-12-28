//! Which files and folders running programs have open, from `/proc`.

use std::{
    collections::BTreeMap,
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use lm_core::Ctx;

use crate::{decide::Check, guard};

/// A look at every process. It is taken again before each deletion, so it only
/// has to be younger than this.
const FRESH: Duration = Duration::from_millis(250);

pub struct InUse {
    taken: Instant,
    /// Each open path with the program that has it open.
    open: BTreeMap<PathBuf, String>,
    /// Why the look is not complete.
    failed: Option<String>,
}

impl InUse {
    pub fn look(ctx: &Ctx) -> Self {
        let mut look = Self { taken: Instant::now(), open: BTreeMap::new(), failed: None };
        if let Err(error) = look.processes(ctx) {
            look.failed = Some(format!("cannot see which programs are running: {error}"));
        }
        look.containers(ctx);
        look
    }

    pub fn is_fresh(&self) -> bool {
        self.taken.elapsed() < FRESH
    }

    /// Whether a program uses `path` or anything below it. `path` has its links
    /// followed, like the paths in `/proc`.
    pub fn check(&self, path: &Path) -> Check {
        let next = self.open.range(path.to_owned()..).next();
        if let Some((_, program)) = next.filter(|(open, _)| open.starts_with(path)) {
            return Check::Yes(format!("In use by {program}"));
        }
        match &self.failed {
            Some(error) => Check::Unclear(error.clone()),
            None => Check::No,
        }
    }

    fn processes(&mut self, ctx: &Ctx) -> io::Result<()> {
        let me = fs::metadata(&ctx.paths.home)?.uid();
        let mut seen = false;
        for entry in fs::read_dir(ctx.paths.system("/proc"))? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(pid) = name.parse::<u32>() else { continue };
            seen = true;
            if pid != std::process::id() {
                self.process(&entry.path(), me);
            }
        }
        if seen { Ok(()) } else { Err(io::Error::other("/proc lists no programs")) }
    }

    /// Records all that can be read. Processes come and go, so a missing file is
    /// normal. A refusal from one of our own is not, unless the kernel gave the
    /// process to root or it is the session's service manager.
    fn process(&mut self, dir: &Path, me: u32) {
        let program = fs::read_to_string(dir.join("comm")).unwrap_or_default().trim().to_owned();
        let program = if program.is_empty() { "a running program".to_owned() } else { program };
        for word in fs::read(dir.join("cmdline")).unwrap_or_default().split(|byte| *byte == 0) {
            let word = String::from_utf8_lossy(word);
            // `--dir=/some/path` names a path too.
            let path = word.split_once('=').map_or(&*word, |(_, value)| value);
            if let Some(path) =
                path.starts_with('/').then(|| guard::real(Path::new(path)).ok()).flatten()
            {
                self.open.insert(path, program.clone());
            }
        }
        let files = dir.join("fd");
        let mine = |path: &Path| fs::symlink_metadata(path).is_ok_and(|meta| meta.uid() == me);
        let readable = mine(dir) && mine(&files);
        let mut refused = None;
        let mut links: Vec<_> = ["cwd", "root", "exe"].map(|link| dir.join(link)).into();
        match fs::read_dir(&files) {
            Ok(entries) => links.extend(entries.flatten().map(|entry| entry.path())),
            Err(error) => refused = Some(error),
        }
        for link in links {
            match fs::read_link(link) {
                Ok(path) => self.add(path, &program),
                Err(error) if is_gone(&error) => {}
                Err(error) => refused = Some(error),
            }
        }
        match fs::read(dir.join("maps")) {
            Ok(maps) => {
                for line in String::from_utf8_lossy(&maps).lines() {
                    if let Some(start) = line.find('/') {
                        self.add(PathBuf::from(&line[start..]), &program);
                    }
                }
            }
            Err(error) => refused = Some(error),
        }
        if let Some(error) = refused.filter(|error| readable && !is_gone(error))
            && !is_session_manager(dir)
        {
            self.failed = Some(format!("cannot see which files {program} uses: {error}"));
        }
    }

    fn add(&mut self, path: PathBuf, program: &str) {
        // Sockets and pipes have no path, and everything is below `/`.
        if path.is_absolute() && path != Path::new("/") {
            self.open.entry(path).or_insert_with(|| program.to_owned());
        }
    }

    /// Folders that running containers see. Without Docker there are none.
    fn containers(&mut self, ctx: &Ctx) {
        if !ctx.have("docker") {
            return;
        }
        let Ok(ids) = ctx.cmd("docker").args(["ps", "-q"]).lines() else { return };
        if ids.is_empty() {
            return;
        }
        let format = r#"{{$name := .Name}}{{range .Mounts}}{{$name}}|{{.Source}}{{"\n"}}{{end}}"#;
        match ctx.cmd("docker").args(["inspect", "--format", format]).args(&ids).lines() {
            Ok(lines) => {
                for (name, source) in lines.iter().filter_map(|line| line.split_once('|')) {
                    let name = name.trim_start_matches('/');
                    self.add(source.into(), &format!("the container {name}"));
                }
            }
            Err(error) => {
                self.failed = Some(format!("cannot see what running containers use: {error}"));
            }
        }
    }
}

/// The process ended while it was read.
fn is_gone(error: &io::Error) -> bool {
    const NO_SUCH_PROCESS: i32 = 3;
    error.kind() == io::ErrorKind::NotFound || error.raw_os_error() == Some(NO_SUCH_PROCESS)
}

/// The user's systemd and its login helper run as the user with extra rights, so
/// the kernel refuses to show their files. They only start other programs.
fn is_session_manager(dir: &Path) -> bool {
    fs::read_to_string(dir.join("cgroup")).is_ok_and(|text| {
        text.lines().any(|line| line.contains("/user@") && line.ends_with(".service/init.scope"))
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use lm_core::testkit::Sandbox;

    use super::*;

    fn process(sandbox: &Sandbox, pid: u32, cwd: &Path) -> PathBuf {
        let base = format!("root/proc/{pid}");
        sandbox.write(&format!("{base}/comm"), "editor\n");
        sandbox.write(&format!("{base}/maps"), "");
        let dir = sandbox.dir().join(base);
        fs::create_dir(dir.join("fd")).unwrap();
        symlink(cwd, dir.join("cwd")).unwrap();
        dir
    }

    #[test]
    fn finds_every_way_to_use_a_file() {
        let sandbox = Sandbox::new();
        let dir = process(&sandbox, 7, Path::new("/work/here"));
        symlink("/open/file", dir.join("fd/3")).unwrap();
        symlink("socket:[1]", dir.join("fd/4")).unwrap();
        sandbox.write("root/proc/7/maps", "7f-8f r-xp 00000000 00:1b 42    /lib dir/x.so\n");
        let named = sandbox.write("home/named/file", "");
        sandbox.write("root/proc/7/cmdline", &format!("editor\0--file={}\0", named.display()));
        let look = InUse::look(&sandbox.ctx());
        for used in ["/work", "/work/here", "/open/file", "/lib dir"] {
            assert_eq!(look.check(Path::new(used)), Check::Yes("In use by editor".into()), "{used}");
        }
        assert!(matches!(look.check(named.parent().unwrap()), Check::Yes(_)));
        for free in ["/work/here/below", "/ope", "/other"] {
            assert_eq!(look.check(Path::new(free)), Check::No, "{free}");
        }
    }

    #[test]
    fn a_failed_look_is_unclear() {
        let sandbox = Sandbox::new();
        let unclear = |sandbox: &Sandbox| {
            matches!(InUse::look(&sandbox.ctx()).check(Path::new("/x")), Check::Unclear(_))
        };
        assert!(unclear(&sandbox), "no /proc");
        fs::create_dir(sandbox.root().join("proc")).unwrap();
        assert!(unclear(&sandbox), "empty /proc");
        let dir = process(&sandbox, 7, Path::new("/work"));
        assert!(!unclear(&sandbox));
        fs::set_permissions(dir.join("fd"), fs::Permissions::from_mode(0o0)).unwrap();
        assert!(unclear(&sandbox), "unreadable process");
        fs::set_permissions(dir.join("fd"), fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn refuse(dir: &Path) {
        fs::set_permissions(dir.join("fd"), fs::Permissions::from_mode(0o0)).unwrap();
    }

    #[test]
    fn one_unreadable_program_does_not_hide_the_others() {
        let sandbox = Sandbox::new();
        for pid in 7..12 {
            process(&sandbox, pid, Path::new(&format!("/work/{pid}")));
        }
        refuse(&sandbox.root().join("proc/9"));
        let look = InUse::look(&sandbox.ctx());
        for pid in 7..12 {
            let path = format!("/work/{pid}");
            assert_eq!(look.check(Path::new(&path)), Check::Yes("In use by editor".into()), "{path}");
        }
        let Check::Unclear(why) = look.check(Path::new("/x")) else { panic!("must be unclear") };
        assert!(why.starts_with("cannot see which files editor uses: "), "{why}");
    }

    #[test]
    fn the_session_manager_may_be_unreadable() {
        let sandbox = Sandbox::new();
        refuse(&process(&sandbox, 7, Path::new("/work")));
        let scope = "0::/user.slice/user-1000.slice/user@1000.service";
        sandbox.write("root/proc/7/cgroup", &format!("{scope}/init.scope\n"));
        assert_eq!(InUse::look(&sandbox.ctx()).check(Path::new("/x")), Check::No);
        sandbox.write("root/proc/7/cgroup", &format!("{scope}/app.slice/init.scope.service\n"));
        let look = InUse::look(&sandbox.ctx());
        assert!(matches!(look.check(Path::new("/x")), Check::Unclear(_)));
    }

    #[test]
    fn a_running_container_uses_its_folders() {
        let sandbox = Sandbox::new();
        process(&sandbox, 7, Path::new("/work"));
        sandbox.fake("docker", "case $1 in ps) echo abc ;; inspect) echo '/web|/data/site' ;; esac");
        let look = InUse::look(&sandbox.ctx());
        assert_eq!(look.check(Path::new("/data")), Check::Yes("In use by the container web".into()));
        sandbox.fake("docker", "case $1 in ps) echo abc ;; inspect) exit 1 ;; esac");
        let look = InUse::look(&sandbox.ctx());
        assert!(matches!(look.check(Path::new("/data")), Check::Unclear(_)));
    }
}

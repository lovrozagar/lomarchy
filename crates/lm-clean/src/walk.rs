//! One pass over the files of an item: what deleting frees, when it was last
//! used, and the git checkouts in it. It only looks, and never follows a link.

use std::{
    collections::{HashMap, HashSet},
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, SystemTime},
};

use lm_core::Ctx;
use walkdir::WalkDir;

const DAY: Duration = Duration::from_secs(86_400);
/// Archives of packages use dates like these for "no date".
const FIRST_REAL_DATE: Duration = Duration::from_secs(10 * 365 * 86_400);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Walked {
    /// Bytes on disk that deleting gives back.
    pub frees: u64,
    /// Bytes that stay, because the files are also linked from elsewhere.
    pub shared: u64,
    pub files: u64,
    pub newest: Option<SystemTime>,
    /// Git checkouts and bare repos, by folder.
    pub repos: Vec<PathBuf>,
    /// Another drive is mounted here.
    pub mount: Option<PathBuf>,
    pub error: Option<String>,
}

/// What a walk has to know.
#[derive(Default)]
pub struct Walker {
    /// Mounts that do not record when a file was read, longest path first.
    mounts: Vec<(PathBuf, bool)>,
    /// Folders `lm` changed itself, so their dates say nothing.
    pub touched: HashSet<PathBuf>,
    pub stop: AtomicBool,
}

impl Walker {
    pub fn new(ctx: &Ctx) -> Self {
        let text = fs::read_to_string(ctx.paths.system("/proc/self/mounts")).unwrap_or_default();
        let mut mounts: Vec<_> = text
            .lines()
            .filter_map(|line| {
                let mut fields = line.split(' ').skip(1);
                let path = PathBuf::from(fields.next()?.replace("\\040", " "));
                let options = fields.nth(1)?;
                Some((path, !options.split(',').any(|option| option == "noatime")))
            })
            .collect();
        // A later mount hides an earlier one on the same folder.
        mounts.reverse();
        mounts.sort_by_key(|(path, _)| std::cmp::Reverse(path.components().count()));
        Self { mounts, ..Self::default() }
    }

    /// Whether reading a file here updates its access time, at least once a day.
    fn records_reads(&self, path: &Path) -> bool {
        self.mounts.iter().find(|(mount, _)| path.starts_with(mount)).is_some_and(|(_, reads)| *reads)
    }

    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    pub fn walk(&self, paths: &[PathBuf]) -> Walked {
        let mut walked = Walked::default();
        let mut links: HashMap<(u64, u64), (u64, u64, u64)> = HashMap::new();
        for path in paths {
            let reads = self.records_reads(path);
            let drive = match path.parent().map(fs::metadata) {
                Some(Ok(parent)) => Some(parent.dev()),
                _ => None,
            };
            let mut entries =
                WalkDir::new(path).follow_links(false).follow_root_links(false).into_iter();
            while let Some(entry) = entries.next() {
                if self.stopped() {
                    walked.error.get_or_insert_with(|| "the scan was stopped".into());
                    return walked;
                }
                let found = entry.and_then(|entry| entry.metadata().map(|meta| (entry, meta)));
                let (entry, meta) = match found {
                    Ok(found) => found,
                    Err(error) => {
                        let place = error.path().unwrap_or(path).display().to_string();
                        walked.error.get_or_insert_with(|| format!("cannot read {place}"));
                        continue;
                    }
                };
                if drive.is_some_and(|drive| drive != meta.dev()) {
                    walked.mount.get_or_insert_with(|| entry.path().to_owned());
                    if meta.is_dir() {
                        entries.skip_current_dir();
                    }
                    continue;
                }
                let bytes = meta.blocks() * 512;
                if meta.is_dir() || meta.nlink() == 1 {
                    walked.frees += bytes;
                } else {
                    links.entry((meta.dev(), meta.ino())).or_insert((0, meta.nlink(), bytes)).0 += 1;
                }
                walked.files += u64::from(!meta.is_dir());
                if !self.touched.contains(entry.path()) {
                    let read = meta.accessed().ok().filter(|_| reads && meta.is_file());
                    walked.newest = walked.newest.max(meta.modified().ok()).max(read);
                }
                let name = entry.file_name();
                if let Some(parent) = entry.path().parent() {
                    let bare = name == "HEAD"
                        && !parent.ends_with(".git")
                        && parent.join("objects").is_dir()
                        && parent.join("refs").is_dir();
                    if name == ".git" || bare {
                        walked.repos.push(parent.to_owned());
                    }
                }
            }
        }
        for (seen, all, bytes) in links.into_values() {
            *(if seen >= all { &mut walked.frees } else { &mut walked.shared }) += bytes;
        }
        walked.repos.sort();
        walked.repos.dedup();
        walked
    }
}

impl Walked {
    /// The last use, unless the dates cannot be believed.
    pub fn last_use(&self, now: SystemTime) -> Result<SystemTime, String> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        match self.newest {
            Some(time) if time > now + DAY => Err("a file in it has a date in the future".into()),
            Some(time) if time > SystemTime::UNIX_EPOCH + FIRST_REAL_DATE => Ok(time),
            _ => Err("its files have no usable date".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use lm_core::testkit::Sandbox;

    use super::*;
    use crate::testing::age;

    #[test]
    fn counts_disk_use_once_per_hard_link() {
        let sandbox = Sandbox::new();
        let text = "x".repeat(40_000);
        let store = sandbox.write("home/store/a", &text);
        sandbox.write("home/store/b", &text);
        fs::hard_link(&store, sandbox.home().join("store/a2")).unwrap();
        let project = sandbox.home().join("project");
        fs::create_dir(&project).unwrap();
        fs::hard_link(sandbox.home().join("store/b"), project.join("b")).unwrap();
        let walker = Walker::new(&sandbox.ctx());
        let blocks = |path: &Path| fs::metadata(path).unwrap().blocks() * 512;
        let folders = blocks(&sandbox.home().join("store"));
        let one = walker.walk(&[sandbox.home().join("store")]);
        assert_eq!((one.frees, one.shared), (blocks(&store) + folders, blocks(&store)));
        let both = walker.walk(&[sandbox.home().join("store"), project.clone()]);
        assert_eq!((both.frees, both.shared), (2 * blocks(&store) + folders + blocks(&project), 0));
    }

    #[test]
    fn never_follows_links() {
        let sandbox = Sandbox::new();
        sandbox.write("home/outside/big", &"x".repeat(100_000));
        sandbox.write("home/item/small", "x");
        symlink(sandbox.home().join("outside"), sandbox.home().join("item/link")).unwrap();
        symlink(sandbox.home().join("outside"), sandbox.home().join("root-link")).unwrap();
        let walker = Walker::new(&sandbox.ctx());
        assert!(walker.walk(&[sandbox.home().join("item")]).frees < 50_000);
        assert_eq!(walker.walk(&[sandbox.home().join("root-link")]).files, 1);
    }

    #[test]
    fn last_use_is_the_newest_date_below() {
        let sandbox = Sandbox::new();
        let old = sandbox.write("home/item/deep/old", "x");
        let new = sandbox.write("home/item/new", "x");
        age(&sandbox.home().join("item"), 90);
        let now = SystemTime::now();
        let walker = Walker::new(&sandbox.ctx());
        let days = |walker: &Walker| {
            let time = walker.walk(&[sandbox.home().join("item")]).last_use(now)?;
            Ok::<_, String>(now.duration_since(time).unwrap().as_secs() / 86_400)
        };
        assert_eq!(days(&walker), Ok(90));
        fs::File::open(&new).unwrap().set_modified(now - 3 * DAY).unwrap();
        assert_eq!(days(&walker), Ok(3));
        fs::File::open(&new).unwrap().set_modified(now + 3 * DAY).unwrap();
        assert!(days(&walker).unwrap_err().contains("future"));
        fs::File::open(&new).unwrap().set_modified(now - 90 * DAY).unwrap();
        fs::set_permissions(old.parent().unwrap(), fs::Permissions::from_mode(0o0)).unwrap();
        let result = days(&walker);
        fs::set_permissions(old.parent().unwrap(), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(result.unwrap_err().contains("cannot read"));
        assert!(Walked::default().last_use(now).is_err());
    }

    #[test]
    fn reading_counts_only_where_it_is_recorded() {
        let sandbox = Sandbox::new();
        let file = sandbox.write("home/item/x", "x");
        age(&sandbox.home().join("item"), 90);
        let now = SystemTime::now();
        let times = fs::FileTimes::new().set_accessed(now - 5 * DAY);
        fs::File::open(file).unwrap().set_times(times).unwrap();
        for (options, days) in [("rw,relatime", 5), ("rw,noatime", 90)] {
            sandbox.write("root/proc/self/mounts", &format!("disk / btrfs {options} 0 0\n"));
            let walked = Walker::new(&sandbox.ctx()).walk(&[sandbox.home().join("item")]);
            let last = walked.last_use(now).unwrap();
            assert_eq!(now.duration_since(last).unwrap().as_secs() / 86_400, days, "{options}");
        }
    }
}

//! Moving things to the Trash, by the freedesktop rules that file managers use.

use std::{
    fmt::Write as _,
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
};

use lm_core::{Context, Ctx, Result, bail};

pub fn put(ctx: &Ctx, path: &Path) -> Result<()> {
    let trash = ctx.paths.home.join(".local/share/Trash");
    fs::create_dir_all(trash.join("files"))?;
    fs::create_dir_all(trash.join("info"))?;
    if fs::symlink_metadata(path)?.dev() != fs::metadata(trash.join("files"))?.dev() {
        // Every other drive has a Trash of its own, which gio knows how to find.
        ctx.cmd("gio").args(["trash", "--"]).arg(path).change().text()?;
        return Ok(());
    }
    let name = path.file_name().with_context(|| format!("{} has no name", path.display()))?;
    let name = name.to_string_lossy();
    let date = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S");
    let note = format!("[Trash Info]\nPath={}\nDeletionDate={date}\n", encode(path));
    for number in 1..10_000 {
        let name = if number == 1 { name.to_string() } else { format!("{name}.{number}") };
        let (info, file) =
            (trash.join("info").join(format!("{name}.trashinfo")), trash.join("files").join(name));
        // Whoever creates the note owns the name.
        let mut created = match OpenOptions::new().write(true).create_new(true).open(&info) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            other => other?,
        };
        if file.symlink_metadata().is_ok() {
            fs::remove_file(&info)?;
            continue;
        }
        let moved = created.write_all(note.as_bytes()).and_then(|()| fs::rename(path, &file));
        if let Err(error) = moved {
            fs::remove_file(&info)?;
            return Err(error).with_context(|| format!("cannot move {} to the Trash", path.display()));
        }
        return Ok(());
    }
    bail!("the Trash holds too many items named {name}")
}

/// The path with everything but plain characters written as `%20`.
fn encode(path: &Path) -> String {
    path.as_os_str().as_bytes().iter().fold(String::new(), |mut out, byte| {
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(byte) {
            out.push(char::from(*byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
        out
    })
}

#[cfg(test)]
mod tests {
    use lm_core::testkit::Sandbox;

    use super::*;

    #[test]
    fn keeps_the_way_back() {
        let sandbox = Sandbox::new();
        let trash = "home/.local/share/Trash";
        for text in ["one", "two"] {
            let path = sandbox.write("home/Old stuff/a ä.txt", text);
            put(&sandbox.ctx(), &path).unwrap();
            assert!(!path.exists());
        }
        assert_eq!(sandbox.read(&format!("{trash}/files/a ä.txt")), "one");
        assert_eq!(sandbox.read(&format!("{trash}/files/a ä.txt.2")), "two");
        let info = sandbox.read(&format!("{trash}/info/a ä.txt.2.trashinfo"));
        assert!(info.starts_with("[Trash Info]\nPath=/"), "{info}");
        assert!(info.contains("/Old%20stuff/a%20%C3%A4.txt\nDeletionDate=2"), "{info}");
    }

    #[test]
    fn a_failed_move_leaves_no_note() {
        let sandbox = Sandbox::new();
        sandbox.write("home/.local/share/Trash/files/x", "left behind");
        let path = sandbox.write("home/x", "new");
        put(&sandbox.ctx(), &path).unwrap();
        assert_eq!(sandbox.read("home/.local/share/Trash/files/x"), "left behind");
        assert_eq!(sandbox.read("home/.local/share/Trash/files/x.2"), "new");
        assert!(put(&sandbox.ctx(), &path).is_err(), "it is gone already");
        assert!(!sandbox.exists("home/.local/share/Trash/info/x.trashinfo"));
    }
}

//! Installed apps, read from their `.desktop` entries.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use lm_core::Ctx;
use regex::escape;

/// A `.desktop` entry that can be started.
pub struct Entry {
    /// The file name without `.desktop`, with folders joined by `-`.
    pub id: String,
    pub path: PathBuf,
    pub name: String,
    /// Not shown in menus.
    pub no_display: bool,
    pub takes_args: bool,
    /// Matches the classes its windows can have.
    pub class: String,
}

/// Every installed app. An entry replaces the ones with its id in later folders.
pub fn entries(ctx: &Ctx) -> Vec<Entry> {
    let mut files = BTreeMap::new();
    for folder in folders(ctx) {
        collect(&folder, "", &mut files);
    }
    files.into_iter().filter_map(|(id, path)| read(id, path)).collect()
}

fn folders(ctx: &Ctx) -> Vec<PathBuf> {
    let set = |key: &str| ctx.env(key).filter(|value| !value.is_empty());
    let personal = set("XDG_DATA_HOME").map_or(ctx.paths.home.join(".local/share"), PathBuf::from);
    let shared = set("XDG_DATA_DIRS").unwrap_or("/usr/local/share:/usr/share");
    std::iter::once(personal)
        .chain(shared.split(':').filter(|dir| !dir.is_empty()).map(|dir| ctx.paths.system(dir)))
        .map(|dir| dir.join("applications"))
        .collect()
}

fn collect(folder: &Path, prefix: &str, files: &mut BTreeMap<String, PathBuf>) {
    let Ok(children) = std::fs::read_dir(folder) else { return };
    for child in children.flatten() {
        let path = child.path();
        let name = child.file_name().to_string_lossy().into_owned();
        // A linked folder could lead back here; a linked entry is fine.
        if child.file_type().is_ok_and(|kind| kind.is_dir()) {
            collect(&path, &format!("{prefix}{name}-"), files);
        } else if let Some(id) = name.strip_suffix(".desktop") {
            files.entry(format!("{prefix}{id}")).or_insert(path);
        }
    }
}

fn read(id: String, path: PathBuf) -> Option<Entry> {
    let bytes = std::fs::read(&path).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let fields = main_group(&text);
    let field = |key: &str| fields.get(key).copied().filter(|value| !value.is_empty());
    let on = |key: &str| field(key) == Some("true");
    if on("Hidden") || field("Type").is_some_and(|kind| kind != "Application") {
        return None;
    }
    let exec = words(field("Exec")?);
    Some(Entry {
        name: field("Name")?.to_owned(),
        no_display: on("NoDisplay"),
        takes_args: exec.iter().any(|word| ["%f", "%F", "%u", "%U"].iter().any(|f| word.contains(f))),
        class: classes(&id, field("StartupWMClass"), &exec),
        id,
        path,
    })
}

fn main_group(text: &str) -> BTreeMap<&str, &str> {
    text.lines()
        .map(str::trim)
        .skip_while(|line| *line != "[Desktop Entry]")
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.trim(), value.trim()))
        .collect()
}

/// Splits an `Exec` line, with its double quotes and backslashes.
fn words(exec: &str) -> Vec<String> {
    let mut words = vec![];
    let mut word: Option<String> = None;
    let mut quoted = false;
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            '\\' => word.get_or_insert_default().extend(chars.next()),
            c if c.is_whitespace() && !quoted => words.extend(word.take()),
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

/// A window's class is its app's id, what the entry says, the program when it is
/// started without options of its own, or for a web app its address.
fn classes(id: &str, stated: Option<&str>, exec: &[String]) -> String {
    let mut classes = vec![escape(id)];
    classes.extend(stated.map(escape));
    if let Some(site) = web_app(exec) {
        classes.push(format!("[a-z-]+-{}-.*", escape(&site)));
    } else if stated.is_none()
        && let Some((program, args)) = exec.split_first()
        && args.iter().all(|arg| arg.starts_with('%'))
        && let Some(name) = Path::new(program).file_name()
    {
        classes.push(escape(&name.to_string_lossy()));
    }
    format!("(?i)^({})$", classes.join("|"))
}

/// The part of a web app's class that Chromium browsers make from its address:
/// `https://example.com/a/b?c` becomes `example.com__a_b`.
fn web_app(exec: &[String]) -> Option<String> {
    let launcher = |word: &String| word.ends_with("omarchy-launch-webapp");
    let address = exec
        .iter()
        .find_map(|word| word.strip_prefix("--app="))
        .or_else(|| exec.first().filter(|word| launcher(word)).and(exec.get(1)).map(String::as_str))?;
    let (_, rest) = address.split_once("://")?;
    let rest = rest.split(['?', '#']).next()?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.split(':').next()?.to_lowercase();
    Some(format!("{host}__{}", path.replace('/', "_")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_words() {
        assert_eq!(words(r#"app  "a b" c\ d "" %U"#), ["app", "a b", "c d", "", "%U"]);
        assert!(words("  ").is_empty());
    }

    #[test]
    fn web_app_classes() {
        let site = |exec: &str| web_app(&words(exec));
        let launch = |address: &str| site(&format!("omarchy-launch-webapp \"{address}\""));
        assert_eq!(launch("https://example.com").as_deref(), Some("example.com__"));
        assert_eq!(launch("https://example.com/").as_deref(), Some("example.com__"));
        assert_eq!(launch("https://Example.com:80/a/@b?q=/x").as_deref(), Some("example.com__a_@b"));
        assert_eq!(site("browser --app=https://example.com/a").as_deref(), Some("example.com__a"));
        assert_eq!(site("browser https://example.com"), None);
        assert_eq!(site("omarchy-launch-webapp"), None);
    }
}

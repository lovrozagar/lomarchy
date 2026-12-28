//! What people paste when asked for a repo: git URLs, pages copied from the
//! browser, `owner/repo`, and folders.

use std::path::PathBuf;

use lm_core::{Ctx, Result};

use crate::support::{folder, refused};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// What git gets and what is shown. Never holds a password.
    pub url: String,
    pub place: Place,
    /// A login that was part of the pasted URL.
    pub login: Option<Login>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Login {
    pub user: String,
    pub password: String,
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Login({})", self.user)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    Folder(PathBuf),
    Server { scheme: Scheme, user: Option<String>, host: String, port: Option<String>, path: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    Https,
    Http,
    /// `ssh://host/path`
    Ssh,
    /// `host:path`, SSH too. Its paths start in the home folder there.
    Scp,
    Git,
}

/// Pages below a repo on GitHub, GitLab, Gitea, Bitbucket and others.
const PAGES: &[&str] = &[
    "-",
    "actions",
    "blob",
    "branches",
    "commit",
    "commits",
    "issues",
    "merge_requests",
    "pull",
    "pulls",
    "raw",
    "releases",
    "settings",
    "src",
    "tags",
    "tree",
    "wiki",
];

impl Link {
    pub fn parse(ctx: &Ctx, text: &str) -> Result<Self> {
        let text = text.trim().trim_matches(['"', '\'', '<', '>']);
        let text = text.strip_prefix("git clone ").unwrap_or(text).trim();
        if text.is_empty() || text.starts_with('-') || text.chars().any(char::is_control) {
            return Err(refused(format!("`{}` is not a link to a repo", text.escape_debug())));
        }
        if let Some(path) = text.strip_prefix("file://") {
            return Ok(Self { url: text.into(), place: Place::Folder(path.into()), login: None });
        }
        for (prefix, scheme) in [
            ("https://", Scheme::Https),
            ("http://", Scheme::Http),
            ("ssh://", Scheme::Ssh),
            ("git+ssh://", Scheme::Ssh),
            ("git://", Scheme::Git),
        ] {
            if let Some(rest) = text.strip_prefix(prefix) {
                return server(text, scheme, rest);
            }
        }
        if text.contains("://") {
            return Err(refused(format!("`{text}` is not an address git can use")));
        }
        if text.starts_with(['/', '~', '.']) {
            return at_folder(folder(ctx, text)?);
        }
        if let Some((host, path)) = text.split_once(':')
            && !host.contains('/')
            && !path.is_empty()
            && !path.starts_with(':')
        {
            let (user, host) = split_user(host);
            let user = user.map(str::to_owned);
            return Ok(Self::on(Scheme::Scp, user, host.into(), None, path.into(), None));
        }
        let parts: Vec<_> = text.trim_end_matches('/').split('/').collect();
        match parts[..] {
            // Browsers copy addresses without `https://` too.
            [host, _, ..] if host.contains('.') => server(text, Scheme::Https, text),
            [owner, repo] if is_name(owner) && is_name(repo) => {
                Ok(Self::github(owner, repo.trim_end_matches(".git")))
            }
            _ => {
                let path = folder(ctx, text)?;
                if path.is_dir() {
                    return at_folder(path);
                }
                Err(refused(format!("`{text}` is not a link to a repo or a folder")))
            }
        }
    }

    pub fn github(owner: &str, repo: &str) -> Self {
        Self::on(Scheme::Https, None, "github.com".into(), None, format!("{owner}/{repo}"), None)
    }

    fn on(
        scheme: Scheme,
        user: Option<String>,
        host: String,
        port: Option<String>,
        path: String,
        login: Option<Login>,
    ) -> Self {
        let at = user.as_ref().map(|user| format!("{user}@")).unwrap_or_default();
        let colon = port.as_ref().map(|port| format!(":{port}")).unwrap_or_default();
        let rest = path.trim_start_matches('/');
        let url = match scheme {
            Scheme::Scp => format!("{at}{host}:{path}"),
            Scheme::Ssh => format!("ssh://{at}{host}{colon}/{rest}"),
            Scheme::Https => format!("https://{at}{host}{colon}/{rest}"),
            Scheme::Http => format!("http://{at}{host}{colon}/{rest}"),
            Scheme::Git => format!("git://{at}{host}{colon}/{rest}"),
        };
        Self { url, place: Place::Server { scheme, user, host, port, path }, login }
    }

    pub fn is_github(&self) -> bool {
        matches!(&self.place, Place::Server { host, .. } if host == "github.com")
    }

    pub fn host(&self) -> &str {
        match &self.place {
            Place::Folder(_) => "this computer",
            Place::Server { host, .. } => host,
        }
    }

    pub fn is_ssh(&self) -> bool {
        matches!(self.place, Place::Server { scheme: Scheme::Ssh | Scheme::Scp, .. })
    }

    /// The same repo through HTTPS, where a token works.
    pub fn over_https(&self) -> Self {
        match &self.place {
            Place::Server { scheme: Scheme::Ssh | Scheme::Scp | Scheme::Git, host, path, .. } => {
                Self::on(Scheme::Https, None, host.clone(), None, path.clone(), self.login.clone())
            }
            _ => self.clone(),
        }
    }

    /// The same repo through SSH, where a key works.
    pub fn over_ssh(&self) -> Self {
        match &self.place {
            _ if self.is_ssh() => self.clone(),
            Place::Folder(_) => self.clone(),
            Place::Server { host, path, .. } => {
                Self::on(Scheme::Scp, Some("git".into()), host.clone(), None, path.clone(), None)
            }
        }
    }

    /// A page such as `owner/repo`, not a path on someone's own server.
    pub fn has_https(&self) -> bool {
        match &self.place {
            Place::Folder(_) => false,
            Place::Server { user, path, .. } if self.is_ssh() => {
                user.as_deref() == Some("git") && !path.starts_with(['/', '~']) && path.contains('/')
            }
            Place::Server { .. } => true,
        }
    }

    /// Whether both name the same repo, whichever way they reach it.
    pub fn same(&self, other: &Self) -> bool {
        self.key() == other.key()
    }

    fn key(&self) -> String {
        match &self.place {
            Place::Folder(path) => {
                std::fs::canonicalize(path).unwrap_or_else(|_| path.clone()).display().to_string()
            }
            Place::Server { host, path, .. } => {
                let path = path.trim_matches('/');
                format!("{host}/{}", path.strip_suffix(".git").unwrap_or(path)).to_lowercase()
            }
        }
    }
}

fn at_folder(path: PathBuf) -> Result<Link> {
    Ok(Link { url: path.display().to_string(), place: Place::Folder(path), login: None })
}

fn is_name(text: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    !text.is_empty() && !text.starts_with('.') && text.chars().all(plain)
}

fn split_user(text: &str) -> (Option<&str>, &str) {
    match text.rsplit_once('@') {
        Some((user, host)) => (Some(user), host),
        None => (None, text),
    }
}

/// `rest` is everything after `scheme://`.
fn server(text: &str, scheme: Scheme, rest: &str) -> Result<Link> {
    let bad = || refused(format!("`{}` is not a link to a repo", without_login(text)));
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let (host, path) = rest.split_once('/').ok_or_else(bad)?;
    let (user, host) = split_user(host);
    let (host, port) = match host.rsplit_once(':') {
        Some((host, port)) => (host, Some(port.to_owned()).filter(|port| !port.is_empty())),
        None => (host, None),
    };
    let host = host.to_lowercase();
    let github = matches!(host.as_str(), "github.com" | "www.github.com");
    let host = if github { "github.com".into() } else { host };
    let scheme = if github && scheme == Scheme::Http { Scheme::Https } else { scheme };
    if host.is_empty() || host.starts_with('-') || path.trim_matches('/').is_empty() {
        return Err(bad());
    }
    let web = matches!(scheme, Scheme::Https | Scheme::Http);
    let path = if web { repo_of_page(&host, path) } else { path.trim_end_matches('/').to_owned() };
    if host == "github.com" && path.split('/').count() != 2 {
        return Err(refused(format!("`{}` is a GitHub page, but not a repo", without_login(text))));
    }
    let (user, password) = match user.map(|user| user.split_once(':').unwrap_or((user, ""))) {
        Some((user, password)) => (Some(decode(user)), decode(password)),
        None => (None, String::new()),
    };
    if web && !password.is_empty() {
        let login = Login { user: user.unwrap_or_default(), password };
        return Ok(Link::on(scheme, None, host, port, path, Some(login)));
    }
    Ok(Link::on(scheme, user, host, port, path, None))
}

fn repo_of_page(host: &str, path: &str) -> String {
    let parts: Vec<_> = path.split('/').filter(|part| !part.is_empty()).collect();
    let end = if let Some(at) = parts.iter().position(|part| part.ends_with(".git")) {
        at + 1
    } else if host == "github.com" {
        parts.len().min(2)
    } else {
        let page = parts.iter().skip(2).position(|part| PAGES.contains(part));
        page.map_or(parts.len(), |at| at + 2)
    };
    parts[..end].join("/")
}

/// Undoes `%40` and the like in a user name or password.
fn decode(text: &str) -> String {
    let mut bytes = vec![];
    let mut rest = text.as_bytes();
    while let Some((&first, tail)) = rest.split_first() {
        let hex = tail.get(..2).and_then(|pair| std::str::from_utf8(pair).ok());
        match hex.and_then(|pair| u8::from_str_radix(pair, 16).ok()).filter(|_| first == b'%') {
            Some(byte) => {
                bytes.push(byte);
                rest = &tail[2..];
            }
            None => {
                bytes.push(first);
                rest = tail;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Hides the user and password of a URL, for messages.
pub fn without_login(url: &str) -> String {
    let start = url.find("://").map_or(0, |at| at + 3);
    let end = url[start..].find('/').map_or(url.len(), |at| start + at);
    match url[start..end].rfind('@') {
        Some(at) if url[start..start + at].contains(':') => {
            format!("{}{}", &url[..start], &url[start + at + 1..])
        }
        _ => url.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use lm_core::testkit::Sandbox;

    use super::*;

    fn url(text: &str) -> String {
        Link::parse(&Sandbox::new().ctx(), text).unwrap_or_else(|error| panic!("{text}: {error}")).url
    }

    #[test]
    fn understands_what_people_paste() {
        let cases = [
            ("ann/setup", "https://github.com/ann/setup"),
            ("ann/setup.git", "https://github.com/ann/setup"),
            ("ann/setup/", "https://github.com/ann/setup"),
            ("github.com/ann/setup", "https://github.com/ann/setup"),
            ("  https://github.com/ann/setup\n", "https://github.com/ann/setup"),
            ("https://github.com/ann/setup.git", "https://github.com/ann/setup.git"),
            ("https://www.github.com/ann/setup/", "https://github.com/ann/setup"),
            ("https://github.com/ann/setup/tree/main/home", "https://github.com/ann/setup"),
            ("https://github.com/ann/setup?tab=readme-ov-file#x", "https://github.com/ann/setup"),
            ("https://gitlab.com/a/b/c/-/tree/main?ref_type=heads", "https://gitlab.com/a/b/c"),
            ("https://gitlab.com/a/b/", "https://gitlab.com/a/b"),
            ("https://codeberg.org/ann/setup/src/branch/main", "https://codeberg.org/ann/setup"),
            ("https://bitbucket.org/ann/setup/src/main/", "https://bitbucket.org/ann/setup"),
            ("https://git.example.com:3000/ann/setup", "https://git.example.com:3000/ann/setup"),
            ("https://example.com/git/src/setup.git", "https://example.com/git/src/setup.git"),
            ("https://ann@example.com/x/y", "https://ann@example.com/x/y"),
            ("git clone git@example.com:ann/setup.git", "git@example.com:ann/setup.git"),
            ("server:/srv/setup.git", "server:/srv/setup.git"),
            ("ssh://git@example.com/ann/setup.git", "ssh://git@example.com/ann/setup.git"),
            ("ssh://ann@example.com/srv/setup.git", "ssh://ann@example.com/srv/setup.git"),
            ("ssh://git@example.com:2222/ann/setup.git", "ssh://git@example.com:2222/ann/setup.git"),
            ("file:///mnt/stick/setup.git", "file:///mnt/stick/setup.git"),
            ("/mnt/stick/setup/", "/mnt/stick/setup"),
        ];
        for (text, expected) in cases {
            assert_eq!(url(text), expected, "{text}");
        }
    }

    #[test]
    fn refuses_what_is_no_link() {
        let ctx = Sandbox::new().ctx();
        for text in [
            "hello",
            "--upload-pack=x",
            "https://github.com/ann",
            "https://example.com/",
            "https://example.com",
            "ext::sh -c x",
            "ftp://example.com/x/y",
            "a b/c",
            "a/b/c",
        ] {
            let error = Link::parse(&ctx, text).unwrap_err();
            assert!(crate::support::is_refused(&error), "{text}");
        }
    }

    #[test]
    fn a_pasted_password_is_kept_apart() {
        let ctx = Sandbox::new().ctx();
        let link = Link::parse(&ctx, "https://ann:p%40ss@example.com/a/b").unwrap();
        assert_eq!(link.url, "https://example.com/a/b");
        assert_eq!(link.login, Some(Login { user: "ann".into(), password: "p@ss".into() }));
        assert!(!format!("{link:?}").contains("p@ss"));
        let error = Link::parse(&ctx, "https://ann:p4ss@github.com/a").unwrap_err();
        assert!(!format!("{error:#}").contains("p4ss"));
        assert_eq!(without_login("https://u:p@example.com/x"), "https://example.com/x");
        assert_eq!(without_login("git@example.com:x/y"), "git@example.com:x/y");
    }

    #[test]
    fn knows_the_same_repo_and_switches_the_way_there() {
        let ctx = Sandbox::new().ctx();
        let link = |text| Link::parse(&ctx, text).unwrap();
        assert!(link("git@github.com:Ann/setup.git").same(&link("ann/setup")));
        assert!(!link("ann/other").same(&link("ann/setup")));
        assert_eq!(link("git@example.com:a/b.git").over_https().url, "https://example.com/a/b.git");
        assert_eq!(link("https://example.com:3000/a/b").over_ssh().url, "git@example.com:a/b");
        assert!(link("git@example.com:a/b").has_https() && !link("ann@server:/srv/x.git").has_https());
        assert!(link("ann/setup").is_github() && !link("https://example.com/a/b").is_github());
    }

    #[test]
    fn folders_are_found() {
        let sandbox = Sandbox::new();
        let link = Link::parse(&sandbox.ctx(), "~/stick/setup").unwrap();
        assert_eq!(link.place, Place::Folder(sandbox.home().join("stick/setup")));
    }
}

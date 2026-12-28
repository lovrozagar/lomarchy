//! What a file or folder looks like, to decide whether to offer it.

use std::{fs, io::Read, path::Path};

/// Names that hold credentials whatever is in them.
const SECRET_NAMES: &[&str] = &[
    ".git-credentials",
    ".netrc",
    ".pgpass",
    ".pypirc",
    "auth.json",
    "cookie",
    "cookies",
    "id_dsa",
    "id_ecdsa",
    "id_ed25519",
    "id_rsa",
];
const SECRET_ENDINGS: &[&str] =
    &[".gpg", ".jks", ".kdbx", ".key", ".keyring", ".keystore", ".ovpn", ".p12", ".pem", ".pfx", ".ppk"];
const SECRET_WORDS: &[&str] = &["credential", "password", "passwd", "secret", "token"];
/// Starts of tokens that well-known services hand out.
const TOKENS: &[&str] = &[
    "AKIA",
    "AIza",
    "dckr_pat_",
    "ghp_",
    "gho_",
    "ghs_",
    "ghu_",
    "github_pat_",
    "glpat-",
    "hf_",
    "npm_",
    "sk-",
    "sk_live_",
    "xoxb-",
    "xoxp-",
    "ya29.",
];
/// Ends of setting names whose value is a credential.
const SECRET_KEYS: &[&str] = &[
    "accesskey",
    "apikey",
    "passphrase",
    "passwd",
    "password",
    "privatekey",
    "secret",
    "secretkey",
    "token",
];
const READ_AT_MOST: u64 = 512 * 1024;

/// Things only a browser or an app built on one keeps in its folder.
const PROFILE: &[&str] = &[
    "Cache",
    "Code Cache",
    "Cookies",
    "Crashpad",
    "First Run",
    "GPUCache",
    "IndexedDB",
    "Local State",
    "Local Storage",
    "NativeMessagingHosts",
    "Service Worker",
    "Session Storage",
    "SingletonLock",
    "key4.db",
    "places.sqlite",
    "profiles.ini",
];

pub fn is_profile(name: &str) -> bool {
    PROFILE.contains(&name)
}

/// The start of a file, or None when it cannot be read.
fn start(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let mut bytes = vec![];
    fs::File::open(path).ok()?.take(limit).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

pub fn is_text(path: &Path) -> bool {
    path.is_file() && start(path, 1024).is_some_and(|bytes| !bytes.contains(&0))
}

pub fn is_script(path: &Path) -> bool {
    start(path, 1024).is_some_and(|bytes| bytes.starts_with(b"#!") && !bytes.contains(&0))
}

/// Whether a file looks like it holds a credential.
pub fn is_credential(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    if SECRET_NAMES.contains(&name.as_str())
        || SECRET_ENDINGS.iter().any(|ending| name.ends_with(ending))
        || SECRET_WORDS.iter().any(|word| name.contains(word))
    {
        return true;
    }
    if !path.is_file() {
        return false;
    }
    let Some(bytes) = start(path, READ_AT_MOST) else { return false };
    !bytes.contains(&0) && String::from_utf8_lossy(&bytes).lines().any(is_secret_line)
}

fn is_secret_line(line: &str) -> bool {
    if line.contains("-----BEGIN ") && line.contains("PRIVATE KEY-----") {
        return true;
    }
    let split = |c: char| c.is_whitespace() || "\"'`=:,;()[]{}<>@/".contains(c);
    if line.split(split).any(is_token) {
        return true;
    }
    let Some((key, value)) = line.split_once(['=', ':']) else { return false };
    let key: String = key.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_lowercase();
    if !SECRET_KEYS.iter().any(|ending| key.ends_with(ending)) {
        return false;
    }
    let value = value.trim().trim_end_matches([',', ';']).trim_matches(['"', '\'']);
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_.+/=~!#%&*^@".contains(c);
    // A path, a variable or a word is a setting; a mix of letters and digits is
    // a value nobody would type as one.
    value.len() >= 8
        && value.chars().all(plain)
        && !value.starts_with(['/', '~', '.'])
        && value.chars().any(|c| c.is_ascii_digit())
        && value.chars().any(|c| c.is_ascii_alphabetic())
}

fn is_token(word: &str) -> bool {
    TOKENS.iter().any(|start| {
        word.strip_prefix(start).is_some_and(|rest| {
            rest.len() >= 16
                && rest.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
                && rest.chars().any(|c| c.is_ascii_digit())
        })
    })
}

#[cfg(test)]
mod tests {
    use lm_core::testkit::Sandbox;

    use super::*;

    #[test]
    fn finds_credentials_by_name_and_content() {
        let sandbox = Sandbox::new();
        // Joined here so that no scanner takes this file for a leak.
        let token = format!("github.com:\n  oauth_token: gho{}\n", "_0123456789abcdefABCD");
        let key = format!("-----BEGIN OPENSSH {}-----\n", "PRIVATE KEY");
        let yes = [
            ("a/id_ed25519", "x"),
            ("a/work.pem", "x"),
            ("a/my-token.txt", "x"),
            ("a/hosts.yml", token.as_str()),
            ("a/one.conf", "API_KEY = \"a1b2c3d4e5f6\"\n"),
            ("a/two.sh", "export SERVICE_TOKEN=abc123def456\n"),
            ("a/three", key.as_str()),
        ];
        for (path, text) in yes {
            assert!(is_credential(&sandbox.write(path, text)), "{path}");
        }
        let no = [
            ("b/one.conf", "token = $TOKEN\npassword_file = /etc/x1/password\n"),
            ("b/two.conf", "password-store = basic\nkey = SUPER1234567\nmonkey: abc12345678\n"),
            ("b/three.md", "Run sk-learn with the disk-0123456789abcdefgh option\n"),
            ("b/four.lua", "bind(\"SUPER + T\", 'exec')\n"),
        ];
        for (path, text) in no {
            assert!(!is_credential(&sandbox.write(path, text)), "{path}");
        }
    }
}

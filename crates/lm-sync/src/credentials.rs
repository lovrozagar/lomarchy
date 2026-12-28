//! Recognizing credentials, so they are not committed in the clear.

use std::path::Path;

use lm_core::{Config, Result};
use regex::bytes::Regex;

/// Refused everywhere, also below `secrets/`.
const PRIVATE_KEYS: &[(&str, &str)] = &[
    ("private key", r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY"),
    ("PuTTY private key", r"PuTTY-User-Key-File-[0-9]"),
    ("age private key", r"AGE-SECRET-KEY-(?:PQ-)?1[0-9A-Za-z]{20,}"),
];

const TOKENS: &[(&str, &str)] = &[
    ("GitHub token", r"\bgh[pousr]_[A-Za-z0-9]{30,}|\bgithub_pat_[A-Za-z0-9_]{10,}"),
    ("GitLab token", r"\bgl(?:pat|dt|rt|ptt|cbt)-[A-Za-z0-9_-]{10,}"),
    ("API key", r"\bsk-[A-Za-z0-9_-]{20,}|\bsk-ant-[A-Za-z0-9_-]{5,}"),
    ("Slack token", r"\bxox[abeoprs]-[A-Za-z0-9-]{8,}|\bxapp-[0-9]-[A-Za-z0-9-]{10,}"),
    (
        "webhook address",
        r"hooks\.slack\.com/services/T\w+/B\w+/\w+|discord(?:app)?\.com/api/webhooks/\d+/[\w-]+",
    ),
    ("AWS key", r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b"),
    ("AWS secret key", r#"(?i)aws_secret_access_key["']?\s*[=:]\s*["']?[A-Za-z0-9/+]{40}"#),
    ("Google key", r"\bAIza[0-9A-Za-z_-]{35}|\bya29\.[0-9A-Za-z_-]{20,}|\bGOCSPX-[0-9A-Za-z_-]{20,}"),
    ("npm token", r"\bnpm_[A-Za-z0-9]{36}|_authToken\s*=\s*[A-Za-z0-9_-]{16,}"),
    ("PyPI token", r"\bpypi-[A-Za-z0-9_-]{50,}"),
    ("Hugging Face token", r"\bhf_[A-Za-z0-9]{30,}"),
    ("Stripe key", r"\b[rs]k_(?:live|test)_[A-Za-z0-9]{16,}|\bwhsec_[A-Za-z0-9]{24,}"),
    ("SendGrid key", r"\bSG\.[A-Za-z0-9_-]{16,}\.[A-Za-z0-9_-]{16,}"),
    ("DigitalOcean token", r"\bdo[opr]_v1_[a-f0-9]{64}"),
    ("Docker token", r"\bdckr_pat_[A-Za-z0-9_-]{20,}"),
    ("Tailscale key", r"\btskey-[a-z]+-[A-Za-z0-9-]{10,}"),
    ("Telegram bot token", r"\b[0-9]{8,10}:AA[A-Za-z0-9_-]{33}"),
    ("Shopify token", r"\bshp(?:at|ca|pa|ss)_[a-fA-F0-9]{32}"),
    ("Vault token", r"\bhvs\.[A-Za-z0-9_-]{24,}"),
    ("Linear key", r"\blin_api_[A-Za-z0-9]{32,}"),
    ("xAI key", r"\bxai-[A-Za-z0-9]{40,}"),
    ("signed token", r"\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}"),
    ("WireGuard key", r"(?i)\b(?:PrivateKey|PresharedKey)\s*=\s*[A-Za-z0-9+/]{43}="),
    ("password in an address", r#"https?://[^\s/:@"'$<{]+:[^\s/@"'$<{]{8,}@"#),
];

/// Files that are credentials by name, whatever is in them.
const NAMES: &[&str] = &[
    ".env",
    ".git-credentials",
    ".netrc",
    ".pgpass",
    ".vault-token",
    "Cookies",
    "Login Data",
    "cookies.sqlite",
    "key4.db",
    "logins.json",
];
const PLACES: &[&str] = &[
    ".aws/credentials",
    ".config/gcloud",
    ".config/gh/hosts.yml",
    ".config/glab-cli/config.yml",
    ".config/rclone/rclone.conf",
    ".docker/config.json",
    ".gnupg",
    ".kube/config",
];
const ENDINGS: &[&str] = &["jks", "kdbx", "keystore", "p12", "pfx"];
/// What in `~/.ssh` is not a key.
const PUBLIC_SSH: &[&str] = &["allowed_signers", "authorized_keys", "config", "environment", "rc"];

pub struct Scanner {
    keys: Vec<(String, Regex)>,
    tokens: Vec<(String, Regex)>,
    allow: Vec<String>,
}

/// Where something was found. Only the first characters are kept.
pub struct Hit {
    pub line: usize,
    pub what: String,
    pub start: String,
}

impl Scanner {
    pub fn new(config: &Config) -> Result<Self> {
        let compile = |list: &[(&str, &str)]| {
            list.iter()
                .map(|(name, pattern)| Ok(((*name).to_owned(), Regex::new(pattern)?)))
                .collect::<Result<Vec<_>>>()
        };
        let mut tokens = vec![];
        if config.save.secret_scan {
            tokens = compile(TOKENS)?;
            for pattern in &config.save.secret_patterns {
                tokens.push((format!("match for {pattern}"), Regex::new(pattern)?));
            }
        }
        let allow = config
            .save
            .secret_allow
            .iter()
            .map(|path| path.strip_prefix("~/").unwrap_or(path).trim_end_matches('/').to_owned());
        Ok(Self { keys: compile(PRIVATE_KEYS)?, tokens, allow: allow.collect() })
    }

    /// Checks a file of the repo. `path` is relative to the repo.
    pub fn repo_file(&self, config: &Config, path: &str, bytes: &[u8]) -> Vec<Hit> {
        if path.starts_with("secrets/") {
            let encrypted = [&b"age-encryption.org/v1"[..], b"-----BEGIN AGE ENCRYPTED FILE-----"]
                .iter()
                .any(|start| bytes.starts_with(start));
            let mut hits = find(&self.keys, bytes);
            if !encrypted {
                hits.extend(find(&self.tokens, bytes));
            }
            return hits;
        }
        if !config.save.secret_scan || self.allows(path) || self.allows(&live(path)) {
            return vec![];
        }
        self.content(bytes)
    }

    /// Whether `path`, as in the config, is listed in `save.secretAllow`.
    pub fn allows(&self, path: &str) -> bool {
        self.allow.iter().any(|allowed| Path::new(path).starts_with(allowed))
    }

    pub fn content(&self, bytes: &[u8]) -> Vec<Hit> {
        let mut hits = find(&self.keys, bytes);
        hits.extend(find(&self.tokens, bytes));
        hits
    }
}

fn find(patterns: &[(String, Regex)], bytes: &[u8]) -> Vec<Hit> {
    let mut hits = vec![];
    for (what, pattern) in patterns {
        for found in pattern.find_iter(bytes).filter(|found| !found.is_empty()) {
            let line = bytes[..found.start()].iter().filter(|byte| **byte == b'\n').count() + 1;
            let text = String::from_utf8_lossy(found.as_bytes());
            let start = text.chars().take(4.min(text.chars().count() / 3)).collect();
            hits.push(Hit { line, what: what.clone(), start });
        }
    }
    hits.sort_by_key(|hit| hit.line);
    hits.dedup_by_key(|hit| hit.line);
    hits
}

/// The path on the machine of a copy in the repo, as the config writes it.
fn live(path: &str) -> String {
    let shared = match path.strip_prefix("hosts/") {
        Some(rest) => rest.split_once('/').map_or("", |(_, rest)| rest),
        None => path,
    };
    match (shared.strip_prefix("home/"), shared.strip_prefix("system/")) {
        (Some(path), _) => path.to_owned(),
        (_, Some(path)) => format!("/{path}"),
        _ => String::new(),
    }
}

/// Whether a file is a credential by its name alone. `path` is as in the config.
pub fn by_name(path: &str) -> bool {
    let path = Path::new(path);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if path.starts_with(".ssh") {
        let public = PUBLIC_SSH.contains(&&*name)
            || name.starts_with("known_hosts")
            || name.ends_with(".pub")
            || path.starts_with(".ssh/config.d");
        return !public;
    }
    let ending = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    NAMES.contains(&&*name)
        || ENDINGS.contains(&&*ending)
        || PLACES.iter().any(|place| path.starts_with(place))
}

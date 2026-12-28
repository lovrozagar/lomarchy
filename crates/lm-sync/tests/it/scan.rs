use super::*;

/// Built from parts, so this file does not look like a credential itself.
fn token() -> String {
    format!("ghp_{}", "a1B2".repeat(9))
}

fn private_key() -> String {
    format!("-----BEGIN OPENSSH {} KEY-----\nabc\n", "PRIVATE")
}

fn refused(sandbox: &Sandbox, name: &str) -> String {
    let run = output(sandbox, &["save"]);
    assert_eq!(run.code, 1, "{name}: {}", run.stderr);
    assert!(run.stderr.contains(name), "{name}: {}", run.stderr);
    run.stderr
}

#[test]
fn a_credential_stops_the_commit_and_is_not_printed() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#""a b""#);
    save(&sandbox);
    let head = sandbox.git(&["rev-parse", "HEAD"]);
    sandbox.write("repo/mine", "staged by the user");
    sandbox.git(&["add", "mine"]);
    sandbox.write("home/a b", &format!("one\nkey = {}\n", token()));
    let text = refused(&sandbox, "home/a b:2");
    assert!(!text.contains(&token()[..12]), "{text}");
    for hint in ["lm secret add", "secretAllow"] {
        assert!(text.contains(hint), "{text}");
    }
    assert_eq!(sandbox.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(sandbox.git(&["diff", "--cached", "--name-only"]), "mine");

    // Taking the credential out of the file is enough to go on.
    sandbox.write("home/a b", "one\n");
    save(&sandbox);
    assert_eq!(sandbox.read("repo/home/a b"), "one\n");
}

#[test]
fn ignoring_the_file_is_enough_too() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#""d""#);
    sandbox.write("home/d/token", &token());
    refused(&sandbox, "home/d/token:1");
    sandbox.config(r#"{ "version": 1, "files": { "track": ["d"], "ignore": ["token"] } }"#);
    save(&sandbox);
    assert!(!sandbox.exists("repo/home/d/token"));
}

#[test]
fn well_known_credentials_are_recognized() {
    let a = |count: usize| "a1B2".repeat(count.div_ceil(4))[..count].to_owned();
    let samples = [
        format!("github_{}_{}", "pat", a(30)),
        format!("glp{}-{}", "at", a(20)),
        format!("sk{}{}", "-", a(30)),
        format!("sk-{}-{}", "ant", a(30)),
        format!("xox{}-{}", "b", a(20)),
        format!("AK{}{}", "IA", "A1B2C3D4E5F6G7H8"),
        format!("AI{}{}", "za", a(35)),
        format!("npm{}{}", "_", a(36)),
        format!("sk_{}_{}", "live", a(24)),
        format!("AGE-SECRET-{}-1{}", "KEY", "QPZRY9X8".repeat(7)),
        format!("https://user:{}@example.com/x", a(12)),
        private_key(),
    ];
    let sandbox = Sandbox::new();
    track(&sandbox, r#""a""#);
    for sample in samples {
        sandbox.write("home/a", &format!("x\n{sample}\n"));
        refused(&sandbox, "home/a:2");
    }
    for harmless in [
        "task-runner-with-a-very-long-name",
        "https://example.com:8080/a@b",
        "https://$USER:$PASSWORD@example.com",
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAA user@testhost",
        "age1qpzry9x8gf2tvdw0s3jn54khce6mua7l",
    ] {
        sandbox.write("home/a", harmless);
        save(&sandbox);
    }
}

#[test]
fn own_patterns_allowed_files_and_switching_it_off() {
    let with = |save: &str, text: &str| {
        let sandbox = Sandbox::new();
        sandbox.write("home/d/a", text);
        sandbox.config(&format!(
            r#"{{ "version": 1, "save": {{ {save} }}, "files": {{ "track": ["d"] }} }}"#
        ));
        sandbox
    };
    refused(&with(r#""secretPatterns": ["corp-[0-9]{8}"]"#, "corp-12345678"), "home/d/a:1");
    for allow in ["d/a", "~/d", "home/d/a"] {
        save(&with(&format!(r#""secretAllow": ["{allow}"]"#), &token()));
    }
    refused(&with(r#""secretAllow": ["d/ab"]"#, &token()), "home/d/a:1");
    save(&with(r#""secretScan": false"#, &token()));
}

#[test]
fn only_encrypted_files_belong_in_secrets() {
    let sandbox = Sandbox::new();
    sandbox.write("repo/secrets/key.age", "age-encryption.org/v1\n-> scrypt x 18\nabc\n");
    sandbox.write("repo/secrets/recipient.txt", "age1qpzry9x8gf2tvdw0s3jn54khce6mua7l\n");
    save(&sandbox);
    assert!(committed(&sandbox).contains(&"secrets/key.age".into()));
    sandbox.write("repo/secrets/files/.ssh/id_ed25519", &private_key());
    refused(&sandbox, "secrets/files/.ssh/id_ed25519:1");
    for save in [r#""secretAllow": ["secrets"]"#, r#""secretScan": false"#] {
        sandbox.config(&format!(r#"{{ "version": 1, "save": {{ {save} }} }}"#));
        refused(&sandbox, "secrets/files/.ssh/id_ed25519:1");
    }
}

#[test]
fn files_of_yours_in_the_repo_are_scanned_too() {
    let sandbox = Sandbox::new();
    sandbox.write("repo/installers/tool.sh", &format!("TOKEN={}\n", token()));
    refused(&sandbox, "installers/tool.sh:1");
    // Not hidden by attributes or a zero byte.
    sandbox.write("repo/installers/tool.sh", "\n");
    sandbox.write("repo/home/.gitattributes", "* -diff\n");
    sandbox.write("repo/home/data", &format!("\0\n{}\n", token()));
    refused(&sandbox, "home/data:2");
}

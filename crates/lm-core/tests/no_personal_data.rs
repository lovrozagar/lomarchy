//! The program knows nothing about any one user. The words to look for are
//! personal themselves, so they live in the untracked `tests/private/words.txt`.

use std::{path::Path, process::Command};

#[test]
fn no_personal_data() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let Ok(words) = std::fs::read_to_string(root.join("tests/private/words.txt")) else { return };
    let words: Vec<_> =
        words.lines().map(|word| word.trim().to_lowercase()).filter(|w| !w.is_empty()).collect();
    assert!(!words.is_empty());
    let list = Command::new("git")
        .args(["ls-files", "-z", "--cached", "--others", "--exclude-standard"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(list.status.success());
    let mut found = vec![];
    let names = String::from_utf8(list.stdout).unwrap();
    for name in names.split('\0').filter(|name| !name.is_empty()) {
        let Ok(bytes) = std::fs::read(root.join(name)) else { continue };
        let text = String::from_utf8_lossy(&bytes).to_lowercase();
        for (number, line) in std::iter::once(name).chain(text.lines()).enumerate() {
            // The install address is the one place the owner's name belongs.
            let line = line.to_lowercase().replace("lovrozagar/lomarchy", "");
            for word in words.iter().filter(|word| line.contains(*word)) {
                found.push(format!("{name}:{number}: {word}"));
            }
        }
    }
    assert!(found.is_empty(), "personal data:\n{}", found.join("\n"));
}

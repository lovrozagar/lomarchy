//! Syntax of JSON, JSONC and TOML files.

use std::path::Path;

use serde::de::IgnoredAny;

/// The first error with its line, or None for a valid file or another format.
pub fn error(path: &Path, bytes: &[u8]) -> Option<(usize, String)> {
    let extension = path.extension()?.to_str()?;
    if !matches!(extension, "json" | "jsonc" | "toml") {
        return None;
    }
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text.trim_start_matches('\u{feff}'),
        Err(error) => return Some((line(bytes, error.valid_up_to()), "not valid UTF-8 text".into())),
    };
    if extension == "toml" {
        let error = toml::from_str::<toml::Table>(text).err()?;
        let at = error.span().map_or(0, |span| span.start);
        return Some((line(text.as_bytes(), at), error.message().to_owned()));
    }
    // Many programs, editors among them, keep comments in files named `.json`.
    let error = serde_json::from_str::<IgnoredAny>(&plain(text)).err()?;
    let message = error.to_string();
    let message = message.split(" at line ").next().unwrap_or_default().to_owned();
    Some((error.line().max(1), message))
}

fn line(bytes: &[u8], offset: usize) -> usize {
    bytes.iter().take(offset).filter(|byte| **byte == b'\n').count() + 1
}

/// Blanks out comments and trailing commas, keeping every line in its place.
fn plain(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    // Where the comma behind the last value is, while only space and comments follow it.
    let mut comma = None;
    let mut last = ',';
    while let Some(c) = rest.chars().next() {
        let length = match c {
            '"' => string_length(rest),
            '/' if rest.starts_with("//") => rest.find('\n').unwrap_or(rest.len()),
            '/' if rest.starts_with("/*") => rest.find("*/").map_or(rest.len(), |end| end + 2),
            _ => c.len_utf8(),
        };
        let (part, after) = rest.split_at(length);
        rest = after;
        if c == '/' && length > 1 {
            plain.extend(part.chars().map(|c| if c == '\n' { '\n' } else { ' ' }));
            continue;
        }
        match (c, comma) {
            (']' | '}', Some(at)) => plain.replace_range(at..=at, " "),
            _ if c.is_whitespace() => {
                plain.push_str(part);
                continue;
            }
            _ => {}
        }
        comma = (c == ',' && !"[{,:".contains(last)).then_some(plain.len());
        last = c;
        plain.push_str(part);
    }
    plain
}

/// Length of the string at the start of `text`, quotes included.
fn string_length(text: &str) -> usize {
    let mut escaped = false;
    for (at, c) in text.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => return at + 1,
            _ => {}
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(name: &str, text: &str) -> Option<usize> {
        error(Path::new(name), text.as_bytes()).map(|(line, _)| line)
    }

    #[test]
    fn json_with_comments_and_trailing_commas() {
        let text = "// a\n{ /* b \n */ \"x\": [1, 2, // c\n ], \"u\": \"http://x, }\\\" /*\", }";
        assert_eq!(check("a.json", text), None);
        assert_eq!(check("a.jsonc", "\u{feff}{}"), None);
    }

    #[test]
    fn broken_json_names_the_line() {
        assert_eq!(check("a.json", "{\n  \"a\": 1\n  \"b\": 2\n}"), Some(3));
        assert_eq!(check("a.json", "/* x\n */\n{ a: 1 }"), Some(3));
        assert_eq!(check("a.json", ""), Some(1));
        assert_eq!(check("a.json", "[,]"), Some(1));
        assert_eq!(check("a.json", "[1,,]"), Some(1));
        assert_eq!(check("a.json", "{} /"), Some(1));
        assert_eq!(check("a.json", "{\n\"open"), Some(2));
    }

    #[test]
    fn toml_and_other_files() {
        assert_eq!(check("a.toml", "a = 1\n[b]\nc = 'x'"), None);
        assert_eq!(check("a.toml", "a = 1\nb = \n"), Some(2));
        assert_eq!(check("a.conf", "{"), None);
        assert_eq!(check("json", "{"), None);
        assert_eq!(error(Path::new("a.json"), b"{\n\"\xff\"}").map(|(line, _)| line), Some(2));
    }
}

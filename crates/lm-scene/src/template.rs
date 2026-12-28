//! The script `lm scene add` writes.

use std::fmt::Write;

/// `start` holds bash lines; empty means a script that only says what to do.
pub fn script(name: &str, start: &[String]) -> String {
    let mut lines = String::new();
    if start.is_empty() {
        let _ = writeln!(lines, "    echo \"{name}: nothing to start yet; run: lm scene edit {name}\"");
    }
    for line in start {
        let _ = writeln!(lines, "    {line}");
    }
    format!(
        r#"#!/bin/bash
# The scene "{name}". `lm scene start {name}` runs this script with "start",
# `lm scene stop {name}` with "stop". It runs in the config repo folder.
# Any exit code but 0 is reported as a failure.
set -euo pipefail

case ${{1:-}} in
  start)
    # Each line opens an app and waits for its window. More ways to do it:
    # lm window open Files --workspace 2
    # lm window open Chromium --workspace 1 -- https://example.com
    # lm window focus Files
{lines}    ;;
  stop)
    # Undo what start did, such as closing a connection.
    echo "{name}: nothing to stop"
    ;;
  *)
    echo "usage: {name} start|stop" >&2
    exit 2
    ;;
esac
"#
    )
}

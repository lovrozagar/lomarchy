//! Your own tasks, from `clean.rules`.

use lm_core::{Result, config::CleanRule};

use super::Finder;
use crate::{
    glob,
    item::{Found, Line},
};

pub fn find(f: Finder<'_>, rule: &CleanRule) -> Result<Vec<Found>> {
    let home = glob::escape(&f.ctx.paths.home.display().to_string());
    let mut paths = vec![];
    for pattern in &rule.paths {
        let pattern = match pattern.strip_prefix("~/") {
            Some(rest) => format!("{home}/{rest}"),
            None if pattern.starts_with('/') => pattern.clone(),
            None if pattern == "~" => home.clone(),
            None => format!("{home}/{pattern}"),
        };
        paths.extend(glob::expand(&pattern)?);
    }
    paths.sort();
    paths.dedup();
    let item = || Found::new(&rule.name, &rule.name, rule.comes_back, f.setting);
    match &rule.command {
        None => Ok(paths.into_iter().map(|path| item().path(path)).collect()),
        // The command runs once and covers everything the rule names.
        Some(command) if !paths.is_empty() => {
            let checkouts = item().checkouts;
            let mut item = item().run([Line::new(&["bash", "-c", command])]);
            item.checkouts = checkouts;
            item.paths = paths;
            item.permanent = true;
            Ok(vec![item])
        }
        Some(_) => Ok(vec![]),
    }
}

//! Saving `Y` and `N` to `lomarchy.jsonc`.

use lm_core::{Ctx, Result, config::CleanTask};
use serde_json::{Value, json};

use crate::review::Answers;

pub fn save(ctx: &Ctx, answers: &Answers) -> Result<()> {
    if *answers == Answers::default() || ctx.opts.dry_run {
        return Ok(());
    }
    let mut file = ctx.config_file()?;
    let clean = file.config()?.clean;
    for name in &answers.go {
        if let Some(rule) = clean.rules.iter().position(|rule| rule.name == *name) {
            file.set(&format!("clean.rules.{rule}.decide"), &json!("go"))?;
            continue;
        }
        let Ok(task) = name.parse::<CleanTask>() else { continue };
        let key = format!("clean.tasks.{name}");
        if matches!(file.written(&key)?, Some(Value::Object(_))) {
            file.set(&format!("{key}.decide"), &json!("go"))?;
        } else {
            // The short form has no room for it, and a deep task has to stay deep.
            file.set(&key, &json!({ "run": clean.task(task).run, "decide": "go" }))?;
        }
    }
    for path in &answers.keep {
        file.push("clean.keep", &json!(ctx.paths.tilde(path)))?;
    }
    file.write()
}

#[cfg(test)]
mod tests {
    use lm_core::testkit::Sandbox;

    use super::*;

    #[test]
    fn writes_only_what_was_answered() {
        let sandbox = Sandbox::new();
        sandbox.config(
            r#"{
  "version": 1,
  // mine
  "clean": {
    "tasks": { "npm": { "staleDays": 3 }, "uv": "deep" },
    "rules": [{ "name": "builds", "paths": ["~/b/*"] }]
  }
}"#,
        );
        let answers = Answers {
            go: ["npm", "uv", "go-modules", "builds"].map(String::from).into(),
            keep: vec![sandbox.home().join("Downloads/x"), "/mnt/y".into()],
        };
        save(&sandbox.ctx(), &answers).unwrap();
        let text = sandbox.read("repo/lomarchy.jsonc");
        assert!(text.contains("// mine"));
        let config = sandbox.ctx().config().unwrap().clean;
        let task = |id| serde_json::to_value(config.task(id)).unwrap();
        assert_eq!(task(CleanTask::Npm), json!({ "run": "on", "staleDays": 3, "decide": "go" }));
        assert_eq!(task(CleanTask::Uv), json!({ "run": "deep", "staleDays": null, "decide": "go" }));
        assert_eq!(task(CleanTask::GoModules)["run"], "deep");
        assert_eq!(serde_json::to_value(config.rules[0].decide).unwrap(), "go");
        assert_eq!(config.keep, ["~/Downloads/x", "/mnt/y"]);
    }

    #[test]
    fn nothing_answered_leaves_the_file_alone() {
        let mut sandbox = Sandbox::new();
        let before = sandbox.read("repo/lomarchy.jsonc");
        save(&sandbox.ctx(), &Answers::default()).unwrap();
        sandbox.opts.dry_run = true;
        save(&sandbox.ctx(), &Answers { go: ["npm".to_owned()].into(), keep: vec![] }).unwrap();
        assert_eq!(sandbox.read("repo/lomarchy.jsonc"), before);
    }
}

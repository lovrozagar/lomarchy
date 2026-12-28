//! Apps by name: the ones in `windows.appsFile`, then the installed ones.

use std::path::Path;

use lm_core::{Ctx, Failure, Result, config::Windows};
use regex::Regex;
use serde::Deserialize;

use crate::{
    desktop::{self, Entry},
    hypr::Window,
    names::{closest, quote},
};

pub struct App {
    pub name: String,
    /// A line for bash.
    pub launch: String,
    pub source: Source,
    rule: Rule,
}

pub enum Source {
    AppsFile,
    /// An installed app. Its windows' class is worked out, so it can be wrong.
    Installed {
        id: String,
        no_display: bool,
        takes_args: bool,
    },
}

/// Which windows belong to an app: the class or the title fits, and the tags do.
struct Rule {
    class: Option<Regex>,
    title: Option<Regex>,
    tag: String,
    exclude: Vec<String>,
}

/// One item of the apps file. Other programs may keep more in it.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Item {
    name: String,
    launch: String,
    class: String,
    title: String,
    tag: String,
    exclude_tag: String,
}

impl Rule {
    fn fits(&self, window: &Window) -> bool {
        let class = |rule: &Regex| rule.is_match(&window.class) || rule.is_match(&window.initial_class);
        // Hyprland marks tags set by a rule with a star.
        let tagged = |tag: &str| window.tags.iter().any(|have| have.trim_end_matches('*') == tag);
        (self.class.as_ref().is_some_and(class)
            || self.title.as_ref().is_some_and(|rule| rule.is_match(&window.title)))
            && (self.tag.is_empty() || tagged(&self.tag))
            && !self.exclude.iter().any(|tag| tagged(tag))
    }
}

impl App {
    pub fn owns(&self, window: &Window) -> bool {
        self.rule.fits(window)
    }

    fn is_id(&self, word: &str) -> bool {
        matches!(&self.source, Source::Installed { id, .. } if same(id, word))
    }

    fn from_item(item: Item, file: &str) -> Result<Self> {
        let rule = |key: &str, text: &str| {
            let rule = (!text.is_empty()).then(|| Regex::new(text)).transpose();
            rule.map_err(|_| {
                let name = &item.name;
                Failure::usage(format!(
                    "{file}: {key} of {name} is not a valid regular expression: {text}"
                ))
            })
        };
        let rule = Rule {
            class: rule("class", &item.class)?,
            title: rule("title", &item.title)?,
            tag: item.tag.trim().to_owned(),
            exclude: item
                .exclude_tag
                .split(',')
                .map(str::trim)
                .filter(|tag| !tag.is_empty())
                .map(str::to_owned)
                .collect(),
        };
        Ok(Self { name: item.name, launch: item.launch, source: Source::AppsFile, rule })
    }

    fn from_entry(entry: Entry) -> Result<Self> {
        let rule = Rule {
            class: Some(Regex::new(&entry.class)?),
            title: None,
            tag: String::new(),
            exclude: vec![],
        };
        Ok(Self {
            name: entry.name,
            launch: format!("uwsm-app -- {}", quote(&entry.path.to_string_lossy())),
            source: Source::Installed {
                id: entry.id,
                no_display: entry.no_display,
                takes_args: entry.takes_args,
            },
            rule,
        })
    }
}

/// Every known app. The first one with a name is the one meant by it.
pub struct Apps(Vec<App>);

impl Apps {
    pub fn load(ctx: &Ctx, settings: &Windows) -> Result<Self> {
        let mut apps = vec![];
        if let Some(file) = &settings.apps_file {
            let path = ctx.paths.expand(file);
            let shown = ctx.paths.tilde(&path);
            for item in read(&path, &shown)? {
                apps.push(App::from_item(item, &shown)?);
            }
        }
        let mut entries = desktop::entries(ctx);
        entries.sort_by_key(|entry| entry.no_display);
        for entry in entries {
            apps.push(App::from_entry(entry)?);
        }
        Ok(Self(apps))
    }

    fn position(&self, word: &str) -> Option<usize> {
        let named = self.0.iter().position(|app| same(&app.name, word));
        named.or_else(|| self.0.iter().position(|app| app.is_id(word)))
    }

    /// The app called `word`, or an error with the closest names.
    pub fn find(&self, word: &str) -> Result<&App> {
        let Some(index) = self.position(word) else {
            let hidden = |app: &App| matches!(app.source, Source::Installed { no_display: true, .. });
            let names = self.0.iter().filter(|app| !hidden(app)).map(|app| app.name.as_str());
            let near = closest(word, names);
            return Err(Failure::usage(if near.is_empty() {
                format!("there is no app named `{word}`")
            } else {
                format!("there is no app named `{word}`; the closest are: {}", near.join(", "))
            }));
        };
        let app = &self.0[index];
        if app.rule.class.is_none() && app.rule.title.is_none() {
            return Err(Failure::usage(format!("{} has no `class` in windows.appsFile", app.name)));
        }
        Ok(app)
    }

    /// What to call the app of a window, so that `find` returns that app again.
    pub fn name_of(&self, window: &Window) -> Option<&str> {
        let owners = || self.0.iter().enumerate().filter(|(_, app)| app.owns(window));
        let (index, app) = owners()
            .find(|(_, app)| matches!(app.source, Source::AppsFile))
            .or_else(|| owners().find(|(_, app)| app.is_id(&window.class)))
            .or_else(|| owners().next())?;
        match &app.source {
            Source::Installed { id, .. } if self.position(&app.name) != Some(index) => Some(id),
            _ => Some(&app.name),
        }
    }
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn read(path: &Path, shown: &str) -> Result<Vec<Item>> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| Failure::usage(format!("cannot read windows.appsFile, {shown}: {error}")))?;
    let items: Vec<Item> = serde_json::from_str(&text)
        .map_err(|error| Failure::usage(format!("{shown} is not a valid list of apps: {error}")))?;
    if let Some(index) = items.iter().position(|item| item.name.is_empty()) {
        return Err(Failure::usage(format!("{shown}: app number {} has no name", index + 1)));
    }
    Ok(items)
}

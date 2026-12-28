//! Hyprland through `hyprctl`. Its config is Lua, and so are its dispatchers.

use lm_core::{Context, Ctx, Result, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Window {
    pub address: String,
    #[serde(default)]
    pub mapped: bool,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub at: (i64, i64),
    pub workspace: Workspace,
    #[serde(default)]
    pub class: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub initial_class: String,
    #[serde(default)]
    pub grouped: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    /// 0 is the focused window, 1 the one before it, and so on.
    #[serde(rename = "focusHistoryID")]
    pub focus_order: i64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Workspace {
    pub id: i64,
    pub name: String,
}

impl Workspace {
    /// The opposite of `selector`, for a window that was just moved there.
    pub fn from_selector(selector: &str) -> Self {
        let id = selector.parse().unwrap_or(-1);
        Self { id, name: selector.strip_prefix("name:").unwrap_or(selector).to_owned() }
    }

    /// The way `--workspace` and Hyprland name it: `3`, `name:x` or `special:x`.
    pub fn selector(&self) -> String {
        if self.id > 0 {
            self.id.to_string()
        } else if self.name.starts_with("special") {
            self.name.clone()
        } else {
            format!("name:{}", self.name)
        }
    }
}

/// Reads a `--workspace` value into the form of `Workspace::selector`.
pub fn workspace(text: &str) -> Result<String, String> {
    if let Ok(id) = text.parse::<i32>()
        && id > 0
    {
        return Ok(id.to_string());
    }
    if text == "special" {
        return Ok("special:special".into());
    }
    let name = text.strip_prefix("special:").or_else(|| text.strip_prefix("name:"));
    match name {
        Some(name)
            if !name.is_empty() && !name.contains(['"', '\\']) && !name.contains(char::is_control) =>
        {
            Ok(text.to_owned())
        }
        _ => Err("use a number from 1, name:<name> or special:<name>".into()),
    }
}

/// A window as `--json` prints it.
#[derive(Serialize)]
pub struct Shown<'a> {
    pub app: Option<&'a str>,
    pub class: &'a str,
    pub title: &'a str,
    pub workspace: String,
    pub address: &'a str,
    pub focused: bool,
}

impl Window {
    pub fn shown<'a>(&'a self, app: Option<&'a str>) -> Shown<'a> {
        Shown {
            app,
            class: &self.class,
            title: &self.title,
            workspace: self.workspace.selector(),
            address: &self.address,
            focused: self.focus_order == 0,
        }
    }

    /// Windows waiting behind another one of their group are hidden but open.
    /// Other hidden ones, such as a terminal swallowed by its app, are not.
    fn is_open(&self) -> bool {
        self.mapped && (!self.hidden || !self.grouped.is_empty())
    }
}

/// The open windows, most recently focused first.
pub fn windows(ctx: &Ctx) -> Result<Vec<Window>> {
    let mut windows: Vec<Window> = query(ctx, "clients")?;
    windows.retain(Window::is_open);
    windows.sort_by_key(|window| window.focus_order);
    Ok(windows)
}

pub fn active_workspace(ctx: &Ctx) -> Result<String> {
    Ok(query::<Workspace>(ctx, "activeworkspace")?.selector())
}

fn query<T: DeserializeOwned>(ctx: &Ctx, what: &str) -> Result<T> {
    let output = ctx.cmd("hyprctl").args(["-j", what]).capture()?;
    if !output.ok() {
        let detail = format!("{}{}", output.stdout, output.stderr);
        bail!("cannot reach Hyprland; run this inside your desktop session ({})", detail.trim());
    }
    serde_json::from_str(&output.stdout)
        .with_context(|| format!("hyprctl -j {what} printed something unexpected"))
}

pub fn focus(ctx: &Ctx, window: &Window) -> Result<()> {
    dispatch(ctx, &format!(r#"hl.dsp.focus({{ window = "address:{}" }})"#, window.address))
}

/// Moves a window without following it there.
pub fn move_to(ctx: &Ctx, window: &Window, workspace: &str) -> Result<()> {
    let address = &window.address;
    dispatch(
        ctx,
        &format!(
            r#"hl.dsp.window.move({{ workspace = "{workspace}", follow = false, window = "address:{address}" }})"#
        ),
    )
}

fn dispatch(ctx: &Ctx, action: &str) -> Result<()> {
    let output = ctx.cmd("hyprctl").args(["dispatch", action]).change().capture()?;
    let answer = format!("{}{}", output.stdout, output.stderr);
    if !output.ok() || answer.contains("error:") {
        bail!("Hyprland refused `{action}`: {}", answer.trim());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspaces() {
        assert_eq!(workspace("07").as_deref(), Ok("7"));
        assert_eq!(workspace("special").as_deref(), Ok("special:special"));
        assert_eq!(workspace("name:work").as_deref(), Ok("name:work"));
        for bad in ["", "0", "-3", "+1x", "work", "name:", "special:", "special:a\"", "name:a\nb"] {
            assert!(workspace(bad).is_err(), "{bad:?}");
        }
        let named = |id, name: &str| Workspace { id, name: name.into() }.selector();
        assert_eq!(named(3, "three"), "3");
        assert_eq!(named(-1337, "work"), "name:work");
        assert_eq!(named(-98, "special:notes"), "special:notes");
    }
}

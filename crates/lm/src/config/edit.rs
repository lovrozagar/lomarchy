//! `lm config edit`

use std::path::{Path, PathBuf};

use lm_core::{Ctx, Failure, Result, bail, ignore::Ignore};

use super::{
    after_change,
    areas::{self, OWN, Place},
    files,
};
use crate::entry::closest;

pub fn run(ctx: &Ctx, area: Option<&str>) -> Result<()> {
    let file = ctx.config_file()?;
    let Some(area) = area.filter(|area| !area.eq_ignore_ascii_case(OWN)) else {
        // An invalid config must still open, so it can be fixed.
        let before = file.config().ok();
        open(ctx, &file.path, false)?;
        if !ctx.opts.dry_run {
            let now = ctx.config()?;
            after_change(ctx, &before.unwrap_or_else(|| now.clone()), &now)?;
        }
        return Ok(());
    };
    let config = file.config()?;
    let places = areas::places(ctx, &config, file.text())?;
    let ignore = Ignore::new(&config.files.ignore)?;
    let mut found = find(ctx, &places, area, &ignore)?;
    let index = match found.len() {
        0 => bail!("`{area}` has no files on this machine; lm apply brings them"),
        1 => 0,
        _ => {
            let names: Vec<_> = found.iter().map(|(path, _)| ctx.paths.tilde(path)).collect();
            if !ctx.ui.has_terminal() {
                return Err(Failure::usage(format!(
                    "`{area}` has {} files; name one of them:\n  {}",
                    names.len(),
                    names.join("\n  ")
                )));
            }
            let names: Vec<_> = names.iter().map(String::as_str).collect();
            ctx.ui.choose(&format!("Which file of `{area}`?"), &names)?
        }
    };
    let (path, system) = found.swap_remove(index);
    open(ctx, &path, system)
}

/// The files meant by an area name, a tracked path or a file name, and whether
/// they belong to root.
fn find(ctx: &Ctx, places: &[Place], wanted: &str, ignore: &Ignore) -> Result<Vec<(PathBuf, bool)>> {
    let inside = |place: &Place| {
        let system = place.system;
        files(&place.here, ignore).into_iter().map(move |path| (path, system)).collect::<Vec<_>>()
    };
    let of = |chosen: &dyn Fn(&Place) -> bool| {
        let chosen: Vec<_> = places.iter().filter(|place| chosen(place)).collect();
        (!chosen.is_empty()).then(|| chosen.into_iter().flat_map(inside).collect::<Vec<_>>())
    };
    if let Some(found) = of(&|place| place.area.eq_ignore_ascii_case(wanted)) {
        return Ok(found);
    }
    if let Some(found) = of(&|place| ends_with(&place.path, wanted)) {
        return Ok(found);
    }
    let mut found: Vec<_> = places.iter().flat_map(inside).collect();
    found.retain(|(path, _)| ends_with(&ctx.paths.tilde(path), wanted));
    if !found.is_empty() {
        return Ok(found);
    }
    let mut names: Vec<_> = places.iter().map(|place| place.area.as_str()).collect();
    names.dedup();
    let hint =
        closest(wanted, &names).map(|name| format!(" Did you mean `{name}`?")).unwrap_or_default();
    Err(Failure::usage(format!("`{wanted}` is not a settings area.{hint}\nAreas: {}", names.join(", "))))
}

/// Whether `path` ends in the whole parts of `wanted`. The ending, such as
/// `.lua`, may be left out.
fn ends_with(path: &str, wanted: &str) -> bool {
    let path = Path::new(path.trim_end_matches('/'));
    let wanted = wanted.trim_end_matches('/').trim_start_matches("~/");
    !wanted.is_empty() && (path.ends_with(wanted) || path.with_extension("").ends_with(wanted))
}

/// `$VISUAL`, `$EDITOR`, then the editor chosen in Omarchy.
fn editor(ctx: &Ctx) -> Result<String> {
    if let Some(editor) = ["VISUAL", "EDITOR"]
        .into_iter()
        .filter_map(|key| ctx.env(key))
        .find(|value| !value.trim().is_empty())
    {
        return Ok(editor.to_owned());
    }
    let launcher = ctx.paths.omarchy.join("bin/omarchy-launch-editor");
    match ctx.which("omarchy-launch-editor").or_else(|| ctx.which(&launcher.to_string_lossy())) {
        Some(launcher) => Ok(format!("{} --inline", launcher.display())),
        None => bail!("no editor found; set EDITOR to the one you use"),
    }
}

fn open(ctx: &Ctx, path: &Path, system: bool) -> Result<()> {
    let editor = editor(ctx)?;
    if system {
        let shown = ctx.paths.tilde(path);
        ctx.ui.info(format!("{shown} belongs to root and opens with sudo"));
        if !ctx.opts.dry_run && !ctx.ui.confirm("Open it?")? {
            return Ok(());
        }
        return ctx.cmd("sudo").arg("-e").arg(path).env("SUDO_EDITOR", &editor).change().run();
    }
    // The variable may hold arguments, such as `code --wait`.
    ctx.shell(&format!("{editor} \"$@\"")).arg("lm").arg(path).change().run()
}

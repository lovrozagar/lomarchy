//! Windows and scenes.

mod apps;
mod desktop;
mod hypr;
mod names;
mod open;
mod scene;
mod template;
mod window;

use lm_core::Def;

pub fn commands() -> Vec<Def> {
    vec![scene::def(), window::def()]
}

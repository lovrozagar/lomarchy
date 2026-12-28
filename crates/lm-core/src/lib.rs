//! Shared base of `lm`. Every other crate builds on this one and none of them
//! reads the environment, runs programs or asks questions in another way.

pub mod cli;
pub mod config;
pub mod config_file;
pub mod ctx;
pub mod exec;
pub mod failure;
pub mod fsx;
pub mod git;
pub mod ignore;
pub mod paths;
pub mod record;
pub mod size;
pub mod state;
#[cfg(feature = "testkit")]
pub mod testkit;
pub mod tracked;
pub mod ui;

pub use anyhow::{Context, Result, anyhow, bail};
pub use cli::{Def, Exit, Section};
pub use config::Config;
pub use config_file::ConfigFile;
pub use ctx::Ctx;
pub use failure::Failure;
pub use paths::Paths;
pub use record::{Record, Side};
pub use size::Size;
pub use ui::Ui;

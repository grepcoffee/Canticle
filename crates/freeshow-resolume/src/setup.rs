//! Finding, configuring and launching Resolume Arena on this Mac.
//! (resolume: agent R1 implements; this file is the contract.)

use std::path::{Path, PathBuf};

/// Default install location.
pub const ARENA_APP: &str = "/Applications/Resolume Arena/Arena.app";

/// Where Arena keeps its Preferences XML (`~/Documents/Resolume Arena/Preferences`).
pub fn prefs_dir() -> Option<PathBuf> {
    None
}

pub fn arena_installed(_app: &Path) -> bool {
    false
}

/// Whether an Arena process is running.
pub fn arena_running() -> bool {
    false
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Readiness {
    NotInstalled,
    /// Webserver or OSC input is switched off in Arena's Preferences.
    NeedsSetup,
    /// Preferences are right; Arena may or may not be running.
    Ready,
}

/// Read Arena's Preferences (`server.xml`, `osc.xml`) and report whether ProWorship can
/// drive it with `rest_port`/`osc_port`.
pub fn readiness(_app: &Path, _prefs: &Path, _rest_port: u16, _osc_port: u16) -> Readiness {
    Readiness::NotInstalled
}

/// Switch on Arena's webserver (127.0.0.1 only, `rest_port`) and OSC input (`osc_port`),
/// keeping a `.proworship-backup` copy of each file the first time. Refuses while Arena is
/// running, because Arena overwrites its Preferences on quit.
pub fn enable_local_control(_prefs: &Path, _rest_port: u16, _osc_port: u16) -> anyhow::Result<()> {
    anyhow::bail!("not implemented")
}

/// Launch Arena hidden in the background (`open -g -j -a <app>`).
pub fn launch_hidden(_app: &Path) -> anyhow::Result<()> {
    anyhow::bail!("not implemented")
}

/// Ask Arena to quit normally (AppleScript `quit`), so it saves its own state.
pub fn quit_arena() -> anyhow::Result<()> {
    anyhow::bail!("not implemented")
}

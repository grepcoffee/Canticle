//! Locates Canticle's config directory (JSON stores: shows.json, settings.json, etc.)
//! and data directory (Shows/, Bibles/, Audio/ — relocatable via `config.json`'s `dataPath`).
//!
//! The on-disk shape matches FreeShow so shows and plans can be imported, but Canticle
//! keeps its own library under `~/Library/Application Support/ProWorship` (the app's
//! pre-rename name, kept so existing libraries carry over) and does not share a live
//! folder with FreeShow.

use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct DataPaths {
    /// Holds shows.json, settings.json, projects.json, themes.json, etc.
    pub config_dir: PathBuf,
    /// Holds Shows/, Bibles/, Audio/, Backups/, Config/ - the portable, user-relocatable data folder.
    pub data_dir: PathBuf,
}

impl DataPaths {
    pub fn shows_dir(&self) -> PathBuf {
        self.data_dir.join("Shows")
    }
}

#[derive(Debug, Deserialize)]
struct ElectronConfig {
    #[serde(rename = "dataPath")]
    data_path: Option<String>,
}

/// The user's home folder: `HOME`, or `USERPROFILE` on Windows.
pub fn home_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").filter(|home| !home.is_empty());
    #[cfg(windows)]
    let home = home.or_else(|| std::env::var_os("USERPROFILE").filter(|home| !home.is_empty()));
    home.map(PathBuf::from)
}

/// Per-user application data root: `~/Library/Application Support` on macOS, `%APPDATA%`
/// on Windows, `$XDG_DATA_HOME` (default `~/.local/share`) on Linux and other systems.
pub fn app_support_root() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        home_dir().map(|home| home.join("Library/Application Support"))
    }
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA")
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .or_else(|| home_dir().map(|home| home.join("AppData").join("Roaming")))
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
            .or_else(|| home_dir().map(|home| home.join(".local/share")))
    }
}

/// The library folder, `<app support>/ProWorship` (the name kept from before the rename).
pub fn default_config_dir() -> anyhow::Result<PathBuf> {
    app_support_root()
        .map(|root| root.join("ProWorship"))
        .ok_or_else(|| anyhow::anyhow!("could not find the home folder"))
}

pub fn resolve(config_dir: Option<&Path>) -> anyhow::Result<DataPaths> {
    let config_dir = match config_dir {
        Some(p) => p.to_path_buf(),
        None => default_config_dir()?,
    };

    let config_json = config_dir.join("config.json");
    let data_dir = if config_json.exists() {
        let raw = std::fs::read_to_string(&config_json)?;
        let config: ElectronConfig = serde_json::from_str(&raw)?;
        match config.data_path {
            Some(p) => PathBuf::from(p),
            None => config_dir.clone(),
        }
    } else {
        config_dir.clone()
    };

    Ok(DataPaths {
        config_dir,
        data_dir,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_library_is_canticle_not_freeshow() {
        let dir = default_config_dir().unwrap();
        #[cfg(target_os = "macos")]
        assert!(dir.ends_with("Library/Application Support/ProWorship"));
        assert!(dir.ends_with("ProWorship"));
        assert!(!dir.to_string_lossy().contains("freeshow"));
    }
}

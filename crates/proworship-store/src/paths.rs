//! Locates ProWorship's config directory (JSON stores: shows.json, settings.json, etc.)
//! and data directory (Shows/, Bibles/, Audio/ — relocatable via `config.json`'s `dataPath`).
//!
//! The on-disk shape matches FreeShow so shows and plans can be imported, but ProWorship
//! keeps its own library under Application Support/`ProWorship` and does not share a live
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

/// macOS-only for now, matching this machine - Windows (`%APPDATA%`) and Linux
/// (`~/.config`) equivalents are a small follow-up once this needs to run there.
pub fn default_config_dir() -> anyhow::Result<PathBuf> {
    let home = std::env::var("HOME").map_err(|_| anyhow::anyhow!("HOME not set"))?;
    Ok(PathBuf::from(home).join("Library/Application Support/ProWorship"))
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
    fn default_library_is_proworship_not_freeshow() {
        let dir = default_config_dir().unwrap();
        assert!(dir.ends_with("Library/Application Support/ProWorship"));
        assert!(!dir.to_string_lossy().contains("freeshow"));
    }
}

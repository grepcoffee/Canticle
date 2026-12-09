//! Locates a real FreeShow installation's config directory (electron-store JSON files:
//! shows.json, settings.json, etc.) and data directory (Shows/, Bibles/, Audio/ - the
//! user-visible, user-relocatable folder configured via `config.json`'s `dataPath`).
//!
//! Mirrors `src/electron/data/store.ts`'s `createStores()` at a basic level: this covers
//! the common case (config dir exists, config.json names a valid data path), not every
//! fallback/migration branch (old pre-1.5.3 locations, Downloads fallback, etc.) - those
//! can be added here if real migration from an old installation is ever needed.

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

/// macOS-only for now, matching this dev machine - Windows (`%APPDATA%`) and Linux
/// (`~/.config`) equivalents are a small follow-up once this needs to run there.
pub fn default_config_dir() -> anyhow::Result<PathBuf> {
    let home = std::env::var("HOME").map_err(|_| anyhow::anyhow!("HOME not set"))?;
    Ok(PathBuf::from(home).join("Library/Application Support/freeshow"))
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

    Ok(DataPaths { config_dir, data_dir })
}

//! Task #15: loads `overlays.json`/`templates.json` - plain `{ id: entry }` maps, same
//! shape and loading pattern as `shows::list_shows`.

use crate::paths::DataPaths;
use freeshow_model::{Overlays, Templates};

pub fn load_overlays(paths: &DataPaths) -> anyhow::Result<Overlays> {
    let raw = std::fs::read_to_string(paths.config_dir.join("overlays.json"))?;
    Ok(serde_json::from_str(&raw)?)
}

/// Atomically replace the library's props in `overlays.json`.
pub fn save_overlays(paths: &DataPaths, overlays: &Overlays) -> anyhow::Result<()> {
    crate::atomic::save_json(&paths.config_dir.join("overlays.json"), overlays)
}

/// Write `templates.json` (FreeShow's themes), replacing the file atomically.
pub fn save_templates(paths: &DataPaths, templates: &Templates) -> anyhow::Result<()> {
    let path = paths.config_dir.join("templates.json");
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(templates)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

pub fn load_templates(paths: &DataPaths) -> anyhow::Result<Templates> {
    let raw = std::fs::read_to_string(paths.config_dir.join("templates.json"))?;
    Ok(serde_json::from_str(&raw)?)
}

//! Task #17 (Calendar drawer tab): `projects.json` - every project the real app knows
//! about, each with a `created` timestamp, which is exactly what the real Calendar tab
//! groups by day. Same load/save pattern as `shows::list_shows`/`settings::save_settings`.

use crate::paths::DataPaths;
use canticle_model::ProjectsFile;
use std::path::Path;

pub fn load_projects(paths: &DataPaths) -> anyhow::Result<ProjectsFile> {
    let raw = std::fs::read_to_string(paths.config_dir.join("projects.json"))?;
    Ok(serde_json::from_str(&raw)?)
}

pub fn save_projects(config_dir: &Path, projects: &ProjectsFile) -> anyhow::Result<()> {
    crate::refuse_if_library_writes_blocked()?;
    crate::atomic::save_json(&config_dir.join("projects.json"), projects)
}

//! Task #17 (Scripture drawer tab): loads real `.fsb` Bible files - a `[id, Bible]`
//! tuple, same on-disk shape as `.show` files (see `shows::load_show`).

use crate::paths::DataPaths;
use proworship_model::Bible;
use std::path::PathBuf;

/// Bible files live directly under `<dataDir>/Bibles/*.fsb`.
pub fn list_bibles(paths: &DataPaths) -> Vec<PathBuf> {
    let dir = paths.data_dir.join("Bibles");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("fsb"))
        .collect()
}

pub fn load_bible(path: &std::path::Path) -> anyhow::Result<(String, Bible)> {
    let raw = std::fs::read_to_string(path)?;
    let value: serde_json::Value = serde_json::from_str(&raw)?;
    let arr = value
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("{path:?} is not a [id, bible] array"))?;
    let id = arr
        .first()
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("{path:?} missing id"))?
        .to_string();
    let bible: Bible = serde_json::from_value(
        arr.get(1)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("{path:?} missing bible object"))?,
    )?;
    Ok((id, bible))
}

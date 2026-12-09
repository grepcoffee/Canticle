use proworship_model::VisualsDeck;
use std::{fs, io, path::Path};

pub fn load_visuals(config_dir: &Path) -> anyhow::Result<VisualsDeck> {
    match fs::read(config_dir.join("visuals.json")) {
        Ok(raw) => Ok(serde_json::from_slice(&raw)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(VisualsDeck::default()),
        Err(error) => Err(error.into()),
    }
}

pub fn save_visuals(config_dir: &Path, deck: &VisualsDeck) -> anyhow::Result<()> {
    crate::atomic::save_json(&config_dir.join("visuals.json"), deck)
}

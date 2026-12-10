use proworship_model::VisualsDeck;
use std::{fs, io, path::Path};

pub fn load_visuals(config_dir: &Path) -> anyhow::Result<VisualsDeck> {
    match fs::read(config_dir.join("visuals.json")) {
        Ok(raw) => {
            let mut deck: VisualsDeck = serde_json::from_slice(&raw)?;
            deck.sanitize();
            Ok(deck)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(VisualsDeck::default()),
        Err(error) => Err(error.into()),
    }
}

pub fn save_visuals(config_dir: &Path, deck: &VisualsDeck) -> anyhow::Result<()> {
    crate::atomic::save_json(&config_dir.join("visuals.json"), deck)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loading_clamps_hand_edited_values() {
        let dir =
            std::env::temp_dir().join(format!("proworship-visuals-load-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("visuals.json"),
            r#"{"layers":[{"id":"a","name":"A","opacity":0.5,"fadeMs":0,
                "opacityLfo":{"beats":0.001},
                "effects":[{"type":"strobe","beats":0.0001}]}],
               "columns":[],"clips":[],"tempo":{"bpm":9000}}"#,
        )
        .unwrap();
        let deck = load_visuals(&dir).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(deck.tempo.bpm, proworship_model::Tempo::MAX_BPM);
        let layer = &deck.layers[0];
        assert_eq!(
            layer.opacity_lfo.unwrap().beats,
            proworship_model::Lfo::MIN_BEATS
        );
        assert_eq!(
            layer.effects[0].kind,
            proworship_model::EffectKind::Strobe {
                beats: proworship_model::EffectKind::MIN_STROBE_BEATS,
                color: [255, 255, 255]
            }
        );
    }
}

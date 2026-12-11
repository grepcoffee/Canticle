use canticle_model::VisualsDeck;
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
    crate::forward::save_json_keeping_unknown(&config_dir.join("visuals.json"), deck)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loading_clamps_hand_edited_values() {
        let dir =
            std::env::temp_dir().join(format!("canticle-visuals-load-{}", std::process::id()));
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
        assert_eq!(deck.tempo.bpm, canticle_model::Tempo::MAX_BPM);
        let layer = &deck.layers[0];
        assert_eq!(
            layer.opacity_lfo.unwrap().beats,
            canticle_model::Lfo::MIN_BEATS
        );
        assert_eq!(
            layer.effects[0].kind,
            canticle_model::EffectKind::Strobe {
                beats: canticle_model::EffectKind::MIN_STROBE_BEATS,
                color: [255, 255, 255]
            }
        );
    }

    #[test]
    fn a_newer_visuals_file_loads_and_saves_back_what_this_build_does_not_know() {
        let dir =
            std::env::temp_dir().join(format!("canticle-visuals-newer-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // Written by an imagined newer version: extra fields everywhere, a new effect
        // kind, a new blend mode and LFO shape, and fields this build requires left out.
        fs::write(
            dir.join("visuals.json"),
            r#"{"layers":[{"id":"a","name":"Loops","blend":"overlay","glow":0.4,
                  "opacityLfo":{"shape":"bounce","beats":4},
                  "effects":[{"type":"kaleidoscope","segments":6,"amount":0.5,"enabled":false},
                             {"type":"hue","degrees":30}]}],
                "clips":[{"id":"c","layerId":"a","columnId":"k","path":"/loops/sky.mp4",
                  "name":"Sky","speed":1.5,
                  "effects":[{"type":"strobe","beats":2,"shape":"square"}]}],
                "columns":[{"id":"k","name":"Opening","color":"teal"}],
                "tempo":{"bpm":72,"swing":0.1},
                "midiSync":{"port":"IAC"}}"#,
        )
        .unwrap();
        let mut deck = load_visuals(&dir).unwrap();

        let layer = &deck.layers[0];
        assert_eq!(layer.blend, canticle_model::BlendMode::Normal);
        assert_eq!(layer.opacity, 1.0, "missing opacity defaults to full");
        assert_eq!(layer.fade_ms, 1000, "missing fade defaults");
        assert_eq!(
            layer.opacity_lfo.unwrap().shape,
            canticle_model::LfoShape::Sine
        );
        assert_eq!(layer.effects.len(), 2);
        assert_eq!(layer.effects[0].kind, canticle_model::EffectKind::Unknown);
        assert!(!layer.effects[0].enabled);
        assert_eq!(
            layer.effects[1].kind,
            canticle_model::EffectKind::Hue { degrees: 30.0 }
        );
        assert_eq!(deck.clips[0].path, "/loops/sky.mp4");
        assert_eq!(deck.tempo.bpm, 72.0);

        deck.layers[0].effects[0].enabled = true;
        deck.layers[0].name = "Loops 2".into();
        save_visuals(&dir, &deck).unwrap();
        let saved: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("visuals.json")).unwrap()).unwrap();
        let reloaded = load_visuals(&dir).unwrap();
        fs::remove_dir_all(&dir).unwrap();

        assert_eq!(saved["midiSync"], serde_json::json!({"port": "IAC"}));
        assert_eq!(saved["tempo"]["swing"], 0.1);
        let layer = &saved["layers"][0];
        assert_eq!(layer["name"], "Loops 2");
        assert_eq!(layer["glow"], 0.4);
        assert_eq!(
            layer["effects"][0],
            serde_json::json!({"type": "kaleidoscope", "segments": 6, "amount": 0.5, "enabled": true}),
            "the unknown effect is written back, with this build's edits"
        );
        assert_eq!(saved["clips"][0]["speed"], 1.5);
        assert_eq!(saved["columns"][0]["color"], "teal");
        assert_eq!(reloaded.layers[0].effects.len(), 2);
    }
}

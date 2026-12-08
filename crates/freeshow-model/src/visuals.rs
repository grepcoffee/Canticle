//! Visuals deck: a grid of motion loops and stills that plays on its own layers under the
//! slides, independently of the lyrics (the job churches otherwise give a separate VJ app).
//!
//! Rows are [`VisualLayer`]s (bottom layer first), columns are [`VisualColumn`]s (a song or
//! a moment in the service), and each filled cell is a [`VisualClip`]. Triggering a column
//! starts every clip in it at once. Saved as `visuals.json` in the config folder.

use serde::{Deserialize, Serialize};

/// How a layer is combined with everything beneath it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BlendMode {
    /// Ordinary "over": the layer covers what's below, by its opacity.
    #[default]
    Normal,
    /// Adds light: good for particles, light leaks and flares on black.
    Add,
    /// Brightens without blowing out: textures and overlays on black.
    Screen,
    /// Darkens: paper, grain and vignette textures on white.
    Multiply,
}

impl BlendMode {
    pub const ALL: [BlendMode; 4] = [BlendMode::Normal, BlendMode::Add, BlendMode::Screen, BlendMode::Multiply];

    pub fn label(self) -> &'static str {
        match self {
            BlendMode::Normal => "Normal",
            BlendMode::Add => "Add",
            BlendMode::Screen => "Screen",
            BlendMode::Multiply => "Multiply",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisualLayer {
    pub id: String,
    pub name: String,
    /// 0.0–1.0.
    pub opacity: f32,
    #[serde(default)]
    pub blend: BlendMode,
    /// Crossfade time when this layer switches clips, in milliseconds.
    pub fade_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisualColumn {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisualClip {
    pub id: String,
    pub layer_id: String,
    pub column_id: String,
    /// Absolute path of a video or still image.
    pub path: String,
    pub name: String,
    /// Set when this cell starts a clip in Resolume Arena instead of playing `path`
    /// locally (`path` is then empty).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arena: Option<ArenaRef>,
}

/// A clip or column in Resolume Arena, by Arena's stable id. `name` is what it was called
/// when picked, shown if Arena is offline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArenaRef {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisualsDeck {
    /// Bottom layer first.
    pub layers: Vec<VisualLayer>,
    pub columns: Vec<VisualColumn>,
    pub clips: Vec<VisualClip>,
    /// Show id → column to start when that show's first slide goes live.
    #[serde(default)]
    pub song_columns: std::collections::BTreeMap<String, String>,
    /// While any visual layer is playing, hide the slides' own backgrounds.
    #[serde(default = "default_true")]
    pub override_slide_backgrounds: bool,
    /// Show id → Resolume Arena column to start when that show's first slide goes live.
    #[serde(default)]
    pub song_arena_columns: std::collections::BTreeMap<String, ArenaRef>,
}

fn default_true() -> bool {
    true
}

impl Default for VisualsDeck {
    /// Two layers (Background, Overlay) and three empty columns: enough to start dragging
    /// loops in without any setup.
    fn default() -> Self {
        VisualsDeck {
            layers: vec![
                VisualLayer { id: "layer-1".into(), name: "Background".into(), opacity: 1.0, blend: BlendMode::Normal, fade_ms: 1000 },
                VisualLayer { id: "layer-2".into(), name: "Overlay".into(), opacity: 1.0, blend: BlendMode::Screen, fade_ms: 1000 },
            ],
            columns: (1..=3).map(|n| VisualColumn { id: format!("column-{n}"), name: format!("Column {n}") }).collect(),
            clips: Vec::new(),
            song_columns: Default::default(),
            override_slide_backgrounds: true,
            song_arena_columns: Default::default(),
        }
    }
}

impl VisualsDeck {
    pub fn layer(&self, id: &str) -> Option<&VisualLayer> {
        self.layers.iter().find(|l| l.id == id)
    }

    pub fn clip(&self, id: &str) -> Option<&VisualClip> {
        self.clips.iter().find(|c| c.id == id)
    }

    /// The clip in a cell, if any.
    pub fn clip_at(&self, layer_id: &str, column_id: &str) -> Option<&VisualClip> {
        self.clips.iter().find(|c| c.layer_id == layer_id && c.column_id == column_id)
    }

    /// Every clip in a column, in layer order (bottom first).
    pub fn column_clips(&self, column_id: &str) -> Vec<&VisualClip> {
        self.layers.iter().filter_map(|l| self.clip_at(&l.id, column_id)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_deck_round_trips_and_reads_old_files() {
        let deck = VisualsDeck::default();
        let json = serde_json::to_string(&deck).unwrap();
        assert_eq!(serde_json::from_str::<VisualsDeck>(&json).unwrap(), deck);
        // A file without the optional fields still loads.
        let old: VisualsDeck = serde_json::from_str(r#"{"layers":[{"id":"a","name":"A","opacity":0.5,"fadeMs":0}],"columns":[],"clips":[]}"#).unwrap();
        assert_eq!(old.layers[0].blend, BlendMode::Normal);
        assert!(old.override_slide_backgrounds);
    }

    #[test]
    fn column_clips_follow_layer_order() {
        let mut deck = VisualsDeck::default();
        deck.clips.push(VisualClip { id: "c2".into(), layer_id: "layer-2".into(), column_id: "column-1".into(), path: "/b.mp4".into(), name: "B".into(), arena: None });
        deck.clips.push(VisualClip { id: "c1".into(), layer_id: "layer-1".into(), column_id: "column-1".into(), path: "/a.mp4".into(), name: "A".into(), arena: None });
        let ids: Vec<_> = deck.column_clips("column-1").iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["c1", "c2"]);
        assert!(deck.clip_at("layer-1", "column-2").is_none());
    }
}

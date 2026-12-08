//! Visuals deck runtime: what each deck layer is playing, crossfades between clips, and the
//! actions the deck UI sends. Persistence of `visuals.json` lives here too.
//! (visuals-deck: agent V2 implements.)

use eframe::egui;
use freeshow_compositor::visuals_paint::VisualLayerFrame;
use freeshow_model::{BlendMode, VisualsDeck};

/// Every change the deck UI can ask for. The UI only returns these; `apply_visuals_action`
/// applies them (and saves `visuals.json` for edits).
#[derive(Debug, Clone, PartialEq)]
pub(super) enum VisualsAction {
    /// Start one clip on its layer (crossfading from whatever that layer was playing).
    TriggerClip(String),
    /// Start every clip in a column; layers with no clip in that column keep playing.
    TriggerColumn(String),
    ClearLayer(String),
    ClearAll,
    SetOpacity(String, f32),
    SetBlend(String, BlendMode),
    SetFade(String, u32),
    /// Add files to a layer starting at a column (extra files fill the next columns,
    /// adding columns as needed).
    AddClips { layer_id: String, column_id: String, paths: Vec<std::path::PathBuf> },
    /// Move a clip to another cell (swaps with a clip already there).
    MoveClip { clip_id: String, layer_id: String, column_id: String },
    RemoveClip(String),
    RenameClip(String, String),
    AddLayer,
    RemoveLayer(String),
    RenameLayer(String, String),
    AddColumn,
    RemoveColumn(String),
    RenameColumn(String, String),
    /// Use a column as a show's visual (started when its first slide goes live); `None` clears.
    SetSongColumn { show_id: String, column_id: Option<String> },
    SetOverrideSlideBackgrounds(bool),
}

/// What is playing now. Not saved: visuals start stopped on launch.
#[derive(Debug, Default)]
pub(super) struct VisualsLive {
    // visuals-deck: agent V2 fills in.
}

impl VisualsLive {
    /// Clip id playing on a layer, if any.
    pub(super) fn playing(&self, _layer_id: &str) -> Option<&str> {
        None
    }

    /// Whether any layer is playing.
    pub(super) fn is_active(&self) -> bool {
        false
    }

    /// Per-layer frames for the compositor, bottom layer first.
    pub(super) fn frames(&self, _deck: &VisualsDeck) -> Vec<VisualLayerFrame> {
        Vec::new()
    }
}

impl super::FreeShowApp {
    pub(super) fn apply_visuals_action(&mut self, _action: VisualsAction) {}

    /// Keep repainting while a crossfade runs.
    pub(super) fn visuals_tick(&mut self, _ctx: &egui::Context) {}
}

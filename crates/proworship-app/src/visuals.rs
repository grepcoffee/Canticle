//! Visuals deck runtime: what each deck layer is playing, crossfades between clips, and the
//! actions the deck UI sends.

use super::resolume::ResolumeLink;
use eframe::egui;
use proworship_compositor::{background_paint::is_video_path, visuals_paint::VisualLayerFrame};
use proworship_model::{ArenaRef, BlendMode, VisualClip, VisualColumn, VisualLayer, VisualsDeck};
use proworship_resolume::Command;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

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
    AddClips {
        layer_id: String,
        column_id: String,
        paths: Vec<PathBuf>,
    },
    /// Move a clip to another cell (swaps with a clip already there).
    MoveClip {
        clip_id: String,
        layer_id: String,
        column_id: String,
    },
    SetArenaClip {
        layer_id: String,
        column_id: String,
        clip: ArenaRef,
    },
    RemoveClip(String),
    RenameClip(String, String),
    AddLayer,
    RemoveLayer(String),
    RenameLayer(String, String),
    AddColumn,
    RemoveColumn(String),
    RenameColumn(String, String),
    /// Use a column as a show's visual (started when its first slide goes live); `None` clears.
    SetSongColumn {
        show_id: String,
        column_id: Option<String>,
    },
    SetSongArenaColumn {
        show_id: String,
        column: Option<ArenaRef>,
    },
    SetOverrideSlideBackgrounds(bool),
}

/// Playback state is separate from the deck so opening the app starts it stopped.
#[derive(Debug, Default)]
pub(super) struct VisualsLive {
    layers: HashMap<String, PlayingLayer>,
    presented_show: Option<String>,
}

#[derive(Debug)]
struct PlayingLayer {
    current: Option<String>,
    previous: Option<String>,
    fade_started: Option<Instant>,
}

impl PlayingLayer {
    fn fade_at(&self, fade_ms: u32, now: Instant) -> f32 {
        match self.fade_started {
            Some(started) if fade_ms > 0 => {
                let elapsed = now.saturating_duration_since(started);
                (elapsed.as_secs_f32() / Duration::from_millis(u64::from(fade_ms)).as_secs_f32())
                    .min(1.0)
            }
            _ => 1.0,
        }
    }
}

impl VisualsLive {
    /// Clip id playing on a layer, if any.
    pub(super) fn playing(&self, layer_id: &str) -> Option<&str> {
        self.layers.get(layer_id)?.current.as_deref()
    }

    /// Includes layers still fading out.
    pub(super) fn is_active(&self) -> bool {
        !self.layers.is_empty()
    }

    /// Per-layer frames for the compositor, bottom layer first.
    pub(super) fn frames(&self, deck: &VisualsDeck) -> Vec<VisualLayerFrame> {
        self.frames_at(deck, Instant::now())
    }

    fn frames_at(&self, deck: &VisualsDeck, now: Instant) -> Vec<VisualLayerFrame> {
        let path_for = |id: &str| {
            deck.clip(id)
                .filter(|clip| clip.arena.is_none())
                .map(|clip| clip.path.clone())
        };
        deck.layers
            .iter()
            .filter_map(|layer| {
                let playing = self.layers.get(&layer.id)?;
                let fade = playing.fade_at(layer.fade_ms, now);
                let path = playing.current.as_deref().and_then(path_for);
                let previous = playing
                    .previous
                    .as_deref()
                    .filter(|_| fade < 1.0)
                    .and_then(path_for);
                if path.is_none() && previous.is_none() {
                    return None;
                }
                Some(VisualLayerFrame {
                    layer_id: layer.id.clone(),
                    path,
                    previous,
                    fade,
                    opacity: layer.opacity,
                    blend: layer.blend,
                })
            })
            .collect()
    }

    fn trigger_clip(
        &mut self,
        deck: &VisualsDeck,
        clip: &VisualClip,
        now: Instant,
        arena: &ResolumeLink,
    ) {
        if let Some(clip) = &clip.arena {
            arena.send(Command::ConnectClip(clip.id));
            return;
        }
        let Some(layer) = deck.layer(&clip.layer_id) else {
            return;
        };
        if self.playing(&layer.id) == Some(&clip.id) {
            return;
        }
        let previous = self.layers.remove(&layer.id).and_then(|playing| {
            let still_fading = playing.fade_at(layer.fade_ms, now) < 1.0;
            playing
                .current
                .or(playing.previous.filter(|_| still_fading))
        });
        // A clip can be triggered again while it is fading out. Keep its decoder by
        // treating it as current once more, with no transition between identical paths.
        let previous = previous.filter(|id| layer.fade_ms > 0 && id != &clip.id);
        let fade_started = previous.as_ref().map(|_| now);
        self.layers.insert(
            layer.id.clone(),
            PlayingLayer {
                current: Some(clip.id.clone()),
                previous,
                fade_started,
            },
        );
    }

    fn trigger_column(
        &mut self,
        deck: &VisualsDeck,
        column_id: &str,
        now: Instant,
        arena: &ResolumeLink,
    ) {
        for clip in deck.column_clips(column_id) {
            self.trigger_clip(deck, clip, now, arena);
        }
    }

    fn clear_layer(&mut self, layer: &VisualLayer, now: Instant) {
        if layer.fade_ms == 0 {
            self.layers.remove(&layer.id);
            return;
        }
        let Some(playing) = self.layers.get_mut(&layer.id) else {
            return;
        };
        if let Some(current) = playing.current.take() {
            playing.previous = Some(current);
            playing.fade_started = Some(now);
        }
    }

    fn finish_fades(&mut self, deck: &VisualsDeck, now: Instant) {
        self.layers.retain(|id, playing| {
            let Some(layer) = deck.layer(id) else {
                return false;
            };
            if playing.fade_at(layer.fade_ms, now) >= 1.0 {
                playing.previous = None;
                playing.fade_started = None;
            }
            playing.current.is_some() || playing.previous.is_some()
        });
    }

    fn reconcile(&mut self, deck: &VisualsDeck, now: Instant) {
        self.layers.retain(|layer_id, playing| {
            let on_layer = |id: &str| deck.clip(id).is_some_and(|clip| clip.layer_id == *layer_id);
            if playing.current.as_deref().is_some_and(|id| !on_layer(id)) {
                return false;
            }
            if playing.previous.as_deref().is_some_and(|id| !on_layer(id)) {
                playing.previous = None;
                playing.fade_started = None;
            }
            true
        });
        self.finish_fades(deck, now);
    }

    fn show_went_live(
        &mut self,
        deck: &VisualsDeck,
        show_id: &str,
        now: Instant,
        arena: &ResolumeLink,
    ) {
        if self.presented_show.as_deref() == Some(show_id) {
            return;
        }
        self.presented_show = Some(show_id.to_owned());
        if let Some(column) = deck.song_columns.get(show_id) {
            self.trigger_column(deck, column, now, arena);
        }
        if let Some(column) = deck.song_arena_columns.get(show_id) {
            arena.send(Command::ConnectColumn(column.id));
        }
    }
}

pub(super) fn frames_need_repaint(frames: &[VisualLayerFrame]) -> bool {
    frames
        .iter()
        .any(|layer| layer.fade < 1.0 || layer.path.as_deref().is_some_and(is_video_path))
}

fn add_column(deck: &mut VisualsDeck) {
    deck.columns.push(VisualColumn {
        id: super::uid(),
        name: format!("Column {}", deck.columns.len() + 1),
    });
}

fn add_clips(deck: &mut VisualsDeck, layer_id: &str, column_id: &str, paths: Vec<PathBuf>) {
    if deck.layer(layer_id).is_none() {
        return;
    }
    let Some(start) = deck
        .columns
        .iter()
        .position(|column| column.id == column_id)
    else {
        return;
    };
    let media = paths.into_iter().filter_map(|path| {
        if !is_video_path(&path.to_string_lossy())
            && !image::ImageFormat::from_path(&path).is_ok_and(|format| format.reading_enabled())
        {
            return None;
        }
        let name = path.file_stem()?.to_string_lossy().into_owned();
        let path = std::path::absolute(path)
            .ok()?
            .to_string_lossy()
            .into_owned();
        Some((path, name))
    });
    for (column, (path, name)) in (start..).zip(media) {
        if column == deck.columns.len() {
            add_column(deck);
        }
        let column_id = &deck.columns[column].id;
        deck.clips
            .retain(|clip| clip.layer_id != layer_id || clip.column_id != *column_id);
        deck.clips.push(VisualClip {
            id: super::uid(),
            layer_id: layer_id.to_owned(),
            column_id: column_id.clone(),
            path,
            name,
            arena: None,
        });
    }
}

fn move_clip(deck: &mut VisualsDeck, clip_id: &str, layer_id: String, column_id: String) {
    if deck.layer(&layer_id).is_none() || !deck.columns.iter().any(|column| column.id == column_id)
    {
        return;
    }
    let Some(from) = deck.clips.iter().position(|clip| clip.id == clip_id) else {
        return;
    };
    let to = deck
        .clips
        .iter()
        .position(|clip| clip.layer_id == layer_id && clip.column_id == column_id);
    let old_layer = std::mem::replace(&mut deck.clips[from].layer_id, layer_id);
    let old_column = std::mem::replace(&mut deck.clips[from].column_id, column_id);
    if let Some(to) = to.filter(|&to| to != from) {
        deck.clips[to].layer_id = old_layer;
        deck.clips[to].column_id = old_column;
    }
}

fn edit_deck(deck: &mut VisualsDeck, action: VisualsAction) {
    match action {
        VisualsAction::SetOpacity(id, opacity) => {
            let layer = deck.layers.iter_mut().find(|layer| layer.id == id);
            if let Some(layer) = layer.filter(|_| opacity.is_finite()) {
                layer.opacity = opacity.clamp(0.0, 1.0);
            }
        }
        VisualsAction::SetBlend(id, blend) => {
            if let Some(layer) = deck.layers.iter_mut().find(|layer| layer.id == id) {
                layer.blend = blend;
            }
        }
        VisualsAction::SetFade(id, fade_ms) => {
            if let Some(layer) = deck.layers.iter_mut().find(|layer| layer.id == id) {
                layer.fade_ms = fade_ms;
            }
        }
        VisualsAction::AddClips {
            layer_id,
            column_id,
            paths,
        } => add_clips(deck, &layer_id, &column_id, paths),
        VisualsAction::MoveClip {
            clip_id,
            layer_id,
            column_id,
        } => move_clip(deck, &clip_id, layer_id, column_id),
        VisualsAction::SetArenaClip {
            layer_id,
            column_id,
            clip,
        } => {
            if deck.layer(&layer_id).is_some()
                && deck.columns.iter().any(|column| column.id == column_id)
            {
                deck.clips
                    .retain(|other| other.layer_id != layer_id || other.column_id != column_id);
                deck.clips.push(VisualClip {
                    id: super::uid(),
                    layer_id,
                    column_id,
                    path: String::new(),
                    name: clip.name.clone(),
                    arena: Some(clip),
                });
            }
        }
        VisualsAction::RemoveClip(id) => deck.clips.retain(|clip| clip.id != id),
        VisualsAction::RenameClip(id, name) => {
            if let Some(clip) = deck.clips.iter_mut().find(|clip| clip.id == id) {
                clip.name = name;
            }
        }
        VisualsAction::AddLayer => {
            deck.layers.push(VisualLayer {
                id: super::uid(),
                name: format!("Layer {}", deck.layers.len() + 1),
                opacity: 1.0,
                blend: BlendMode::Normal,
                fade_ms: 1000,
            });
        }
        VisualsAction::RemoveLayer(id) => {
            deck.layers.retain(|layer| layer.id != id);
            deck.clips.retain(|clip| clip.layer_id != id);
        }
        VisualsAction::RenameLayer(id, name) => {
            if let Some(layer) = deck.layers.iter_mut().find(|layer| layer.id == id) {
                layer.name = name;
            }
        }
        VisualsAction::AddColumn => add_column(deck),
        VisualsAction::RemoveColumn(id) => {
            deck.columns.retain(|column| column.id != id);
            deck.clips.retain(|clip| clip.column_id != id);
            deck.song_columns.retain(|_, column_id| *column_id != id);
        }
        VisualsAction::RenameColumn(id, name) => {
            if let Some(column) = deck.columns.iter_mut().find(|column| column.id == id) {
                column.name = name;
            }
        }
        VisualsAction::SetSongColumn { show_id, column_id } => match column_id {
            Some(id) if deck.columns.iter().any(|column| column.id == id) => {
                deck.song_columns.insert(show_id, id);
            }
            None => {
                deck.song_columns.remove(&show_id);
            }
            Some(_) => {}
        },
        VisualsAction::SetSongArenaColumn { show_id, column } => match column {
            Some(column) => {
                deck.song_arena_columns.insert(show_id, column);
            }
            None => {
                deck.song_arena_columns.remove(&show_id);
            }
        },
        VisualsAction::SetOverrideSlideBackgrounds(value) => {
            deck.override_slide_backgrounds = value
        }
        VisualsAction::TriggerClip(_)
        | VisualsAction::TriggerColumn(_)
        | VisualsAction::ClearLayer(_)
        | VisualsAction::ClearAll => unreachable!("playback actions do not edit the deck"),
    }
}

impl super::ProWorshipApp {
    pub(super) fn apply_visuals_action(&mut self, action: VisualsAction) {
        let now = Instant::now();
        match action {
            VisualsAction::TriggerClip(id) => {
                if let Some(clip) = self.visuals_deck.clip(&id) {
                    self.visuals_live
                        .trigger_clip(&self.visuals_deck, clip, now, &self.resolume);
                }
            }
            VisualsAction::TriggerColumn(id) => {
                self.visuals_live
                    .trigger_column(&self.visuals_deck, &id, now, &self.resolume)
            }
            VisualsAction::ClearLayer(id) => {
                if let Some(layer) = self.visuals_deck.layer(&id) {
                    self.visuals_live.clear_layer(layer, now);
                }
            }
            VisualsAction::ClearAll => {
                for layer in &self.visuals_deck.layers {
                    self.visuals_live.clear_layer(layer, now);
                }
            }
            edit => {
                let mut deck = self.visuals_deck.clone();
                edit_deck(&mut deck, edit);
                if deck == self.visuals_deck {
                    return;
                }
                let save = self
                    .paths
                    .as_ref()
                    .ok()
                    .filter(|_| !self.visuals_demo && !self.resolume.is_demo())
                    .map(|paths| proworship_store::save_visuals(&paths.config_dir, &deck));
                if let Some(Err(error)) = save {
                    self.library_message = Some(crate::notice::LibraryNotice::error(format!("Could not save visuals.json: {error}")));
                    return;
                }
                self.visuals_deck = deck;
                self.visuals_live.reconcile(&self.visuals_deck, now);
            }
        }
    }

    pub(super) fn visuals_show_went_live(&mut self, show_id: &str) {
        self.visuals_live.show_went_live(
            &self.visuals_deck,
            show_id,
            Instant::now(),
            &self.resolume,
        );
    }

    pub(super) fn visuals_no_live_show(&mut self) {
        self.visuals_live.presented_show = None;
    }

    pub(super) fn visuals_frames(&self) -> Vec<VisualLayerFrame> {
        if self.visuals_live.is_active() {
            self.visuals_live.frames(&self.visuals_deck)
        } else {
            Vec::new()
        }
    }

    pub(super) fn visuals_tick(&mut self, ctx: &egui::Context) -> Vec<VisualLayerFrame> {
        let now = Instant::now();
        self.visuals_live.finish_fades(&self.visuals_deck, now);
        let frames = self.visuals_live.frames_at(&self.visuals_deck, now);
        if frames_need_repaint(&frames) {
            ctx.request_repaint();
        }
        frames
    }

    pub(super) fn load_visuals_demo(&mut self, dir: &Path) -> std::io::Result<()> {
        let mut paths = std::fs::read_dir(dir)?
            .collect::<std::io::Result<Vec<_>>>()?
            .into_iter()
            .map(|entry| entry.path())
            .filter(|path| path.is_file())
            .collect::<Vec<_>>();
        paths.sort();

        self.visuals_demo = true;
        self.visuals_deck = VisualsDeck::default();
        self.visuals_live = VisualsLive::default();
        let layer_id = self.visuals_deck.layers[0].id.clone();
        let column_id = self.visuals_deck.columns[0].id.clone();
        self.apply_visuals_action(VisualsAction::AddClips {
            layer_id,
            column_id: column_id.clone(),
            paths,
        });
        self.apply_visuals_action(VisualsAction::TriggerColumn(column_id));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{library_actions, ProWorshipApp, OutputWindow};

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("proworship-visuals-{}", crate::uid()));
            std::fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn playback_deck() -> VisualsDeck {
        let mut deck = VisualsDeck::default();
        add_clips(
            &mut deck,
            "layer-1",
            "column-1",
            vec!["/first.png".into(), "/second.mov".into()],
        );
        add_clips(
            &mut deck,
            "layer-2",
            "column-1",
            vec!["/overlay.png".into()],
        );
        deck
    }

    #[test]
    fn trigger_retrigger_crossfade_and_clear_follow_layer_duration() {
        let arena = ResolumeLink::default();
        let mut deck = playback_deck();
        deck.layers[0].opacity = 0.5;
        deck.layers[0].blend = BlendMode::Add;
        let mut live = VisualsLive::default();
        let now = Instant::now();
        let first = deck.clip_at("layer-1", "column-1").unwrap();
        let second = deck.clip_at("layer-1", "column-2").unwrap();
        live.trigger_clip(&deck, first, now, &arena);
        assert_eq!(live.playing("layer-1"), Some(first.id.as_str()));
        assert_eq!(live.frames_at(&deck, now)[0].fade, 1.0);
        let switched = now + Duration::from_secs(2);
        let midpoint = switched + Duration::from_millis(500);
        live.trigger_clip(&deck, second, switched, &arena);
        live.trigger_clip(&deck, second, midpoint, &arena);
        let expected = VisualLayerFrame {
            layer_id: "layer-1".into(),
            path: Some(second.path.clone()),
            previous: Some(first.path.clone()),
            fade: 0.5,
            opacity: 0.5,
            blend: BlendMode::Add,
        };
        assert_eq!(live.frames_at(&deck, midpoint), [expected]);
        let finished = switched + Duration::from_secs(1);
        let frame = live.frames_at(&deck, finished).pop().unwrap();
        assert_eq!(frame.fade, 1.0);
        assert!(frame.previous.is_none());
        assert!(
            frames_need_repaint(&[frame]),
            "a playing video keeps repainting"
        );

        live.clear_layer(&deck.layers[0], finished);
        let mid_clear = finished + Duration::from_millis(500);
        live.clear_layer(&deck.layers[0], mid_clear);
        assert!(live.is_active());
        assert_eq!(live.playing("layer-1"), None);
        let frames = live.frames_at(&deck, mid_clear);
        assert_eq!(frames[0].fade, 0.5);
        assert!(frames[0].path.is_none());
        assert_eq!(frames[0].previous.as_deref(), Some(second.path.as_str()));
        assert!(frames_need_repaint(&frames));
        let cleared = finished + Duration::from_secs(1);
        assert!(live.frames_at(&deck, cleared).is_empty());
        live.finish_fades(&deck, cleared);
        assert!(!live.is_active());
    }

    #[test]
    fn zero_duration_switch_and_clear_are_instant() {
        let arena = ResolumeLink::default();
        let mut deck = playback_deck();
        deck.layers[0].fade_ms = 0;
        let mut live = VisualsLive::default();
        let now = Instant::now();
        let first = deck.clip_at("layer-1", "column-1").unwrap();
        live.trigger_clip(&deck, first, now, &arena);
        let frames = live.frames_at(&deck, now);
        assert_eq!(frames[0].fade, 1.0);
        assert!(!frames_need_repaint(&frames));
        live.trigger_clip(
            &deck,
            deck.clip_at("layer-1", "column-2").unwrap(),
            now,
            &arena,
        );
        let frame = live.frames_at(&deck, now).pop().unwrap();
        assert_eq!(frame.fade, 1.0);
        assert!(frame.previous.is_none());
        live.clear_layer(&deck.layers[0], now);
        assert!(!live.is_active());
        assert!(live.frames_at(&deck, now).is_empty());
    }

    #[test]
    fn column_trigger_leaves_unoccupied_layers_playing() {
        let arena = ResolumeLink::default();
        let deck = playback_deck();
        let mut live = VisualsLive::default();
        let now = Instant::now();
        live.trigger_column(&deck, "column-1", now, &arena);
        let overlay = deck.clip_at("layer-2", "column-1").unwrap();
        assert_eq!(live.playing("layer-2"), Some(overlay.id.as_str()));
        let later = now + Duration::from_secs(1);
        live.trigger_column(&deck, "column-2", later, &arena);
        let frames = live.frames_at(&deck, later);
        assert_eq!(frames.len(), 2);
        assert_eq!(
            frames[0].path,
            Some(deck.clip_at("layer-1", "column-2").unwrap().path.clone())
        );
        assert_eq!(frames[0].fade, 0.0);
        assert_eq!(frames[1].path, Some(overlay.path.clone()));
        assert_eq!(frames[1].fade, 1.0);
    }

    #[test]
    fn add_clips_fills_columns_and_skips_files_the_compositor_cannot_play() {
        let mut deck = VisualsDeck::default();
        add_clips(
            &mut deck,
            "layer-1",
            "column-2",
            vec![
                "/First.PNG".into(),
                "/readme.txt".into(),
                "/sound.mp3".into(),
                "/second.MP4".into(),
                "/third.jpg".into(),
            ],
        );
        assert_eq!(deck.columns.len(), 4);
        assert_eq!(deck.clips.len(), 3);
        assert!(deck.clip_at("layer-1", "column-1").is_none());
        for (column, name) in deck
            .columns
            .iter()
            .skip(1)
            .zip(["First", "second", "third"])
        {
            assert_eq!(deck.clip_at("layer-1", &column.id).unwrap().name, name);
        }
    }

    #[test]
    fn removing_playing_clip_and_layer_reconciles_live_frames() {
        let scratch = Scratch::new();
        let mut app = ProWorshipApp::with_config(Some(&scratch.0), false);
        app.visuals_deck = playback_deck();
        app.apply_visuals_action(VisualsAction::TriggerColumn("column-1".into()));
        let first = app.visuals_live.playing("layer-1").unwrap().to_owned();
        app.apply_visuals_action(VisualsAction::RemoveClip(first.clone()));
        assert!(app.visuals_deck.clip(&first).is_none());
        assert_eq!(app.visuals_live.playing("layer-1"), None);
        assert_eq!(app.visuals_frames().len(), 1);
        let overlay = app.visuals_live.playing("layer-2").unwrap().to_owned();
        app.apply_visuals_action(VisualsAction::RemoveLayer("layer-2".into()));
        assert!(app.visuals_deck.clip(&overlay).is_none());
        assert!(!app.visuals_live.is_active());
        assert!(app.visuals_frames().is_empty());
    }

    #[test]
    fn moving_playing_clips_preserves_same_layer_playback_and_stops_cross_layer_swaps() {
        let scratch = Scratch::new();
        let mut app = ProWorshipApp::with_config(Some(&scratch.0), false);
        app.visuals_deck = playback_deck();
        app.apply_visuals_action(VisualsAction::TriggerColumn("column-1".into()));
        let first = app.visuals_live.playing("layer-1").unwrap().to_owned();
        let overlay = app.visuals_live.playing("layer-2").unwrap().to_owned();
        app.apply_visuals_action(VisualsAction::MoveClip {
            clip_id: first.clone(),
            layer_id: "layer-1".into(),
            column_id: "column-3".into(),
        });
        assert_eq!(app.visuals_live.playing("layer-1"), Some(first.as_str()));
        app.apply_visuals_action(VisualsAction::MoveClip {
            clip_id: first.clone(),
            layer_id: "layer-2".into(),
            column_id: "column-1".into(),
        });
        assert_eq!(
            app.visuals_deck.clip_at("layer-2", "column-1").unwrap().id,
            first
        );
        assert_eq!(
            app.visuals_deck.clip_at("layer-1", "column-3").unwrap().id,
            overlay
        );
        assert!(!app.visuals_live.is_active());
    }

    #[test]
    fn arena_cells_route_both_trigger_actions_without_creating_local_frames() {
        let scratch = Scratch::new();
        let mut app = ProWorshipApp::with_config(Some(&scratch.0), false);
        app.visuals_deck = playback_deck();
        let arena_clip = ArenaRef {
            id: 42,
            name: "Ocean Light".into(),
        };
        app.apply_visuals_action(VisualsAction::SetArenaClip {
            layer_id: "layer-2".into(),
            column_id: "column-1".into(),
            clip: arena_clip.clone(),
        });
        let clip = app.visuals_deck.clip_at("layer-2", "column-1").unwrap();
        assert_eq!(clip.arena.as_ref(), Some(&arena_clip));
        assert!(clip.path.is_empty());
        assert_eq!(
            ProWorshipApp::with_config(Some(&scratch.0), false).visuals_deck,
            app.visuals_deck
        );
        app.apply_visuals_action(VisualsAction::TriggerClip(clip.id.clone()));
        assert!(app.visuals_frames().is_empty());
        assert!(!app.visuals_live.is_active());
        app.apply_visuals_action(VisualsAction::TriggerColumn("column-1".into()));
        assert_eq!(app.visuals_live.playing("layer-2"), None);
        assert_eq!(app.visuals_frames().len(), 1);
        assert_eq!(app.visuals_frames()[0].path.as_deref(), Some("/first.png"));
        assert_eq!(
            *app.resolume.sent_commands.borrow(),
            [Command::ConnectClip(42), Command::ConnectClip(42)]
        );
    }

    #[test]
    fn song_column_triggers_on_assignment_and_plan_show_change_only() {
        let scratch = Scratch::new();
        let paths = proworship_store::resolve(Some(&scratch.0)).unwrap();
        library_actions::initialize(&paths).unwrap();
        let (first, _) = library_actions::create_show_with_lyrics(
            &paths,
            "First",
            "First verse\n\nSecond verse",
            proworship_model::resplit::LyricSplit::WholeSection,
        )
        .unwrap();
        let (second, _) = library_actions::create_show(&paths, "Second").unwrap();
        let mut app = ProWorshipApp::with_config(Some(&scratch.0), false);
        app.outputs
            .push(OutputWindow::blank(egui::ViewportId::from_hash_of(
                "visuals-test",
            )));
        app.visuals_deck = playback_deck();
        app.visuals_deck
            .song_columns
            .insert(first.clone(), "column-1".into());
        app.visuals_deck
            .song_columns
            .insert(second.clone(), "column-2".into());
        for (id, show) in [(101, &first), (102, &second)] {
            app.apply_visuals_action(VisualsAction::SetSongArenaColumn {
                show_id: show.clone(),
                column: Some(ArenaRef {
                    id,
                    name: format!("Arena {id}"),
                }),
            });
        }
        let first_index = app.listing_index_for_show_id(&first).unwrap();
        let second_index = app.listing_index_for_show_id(&second).unwrap();
        let first_clip = app
            .visuals_deck
            .clip_at("layer-1", "column-1")
            .unwrap()
            .id
            .clone();
        let second_clip = app
            .visuals_deck
            .clip_at("layer-1", "column-2")
            .unwrap()
            .id
            .clone();

        app.select(first_index);
        app.assign_output_source(0, Some(first_index));
        assert_eq!(
            app.visuals_live.playing("layer-1"),
            Some(first_clip.as_str())
        );
        app.apply_visuals_action(VisualsAction::TriggerClip(second_clip.clone()));
        app.goto_slide(1);
        assert_eq!(app.outputs[0].slide_index, Some(1));
        assert_eq!(
            app.visuals_live.playing("layer-1"),
            Some(second_clip.as_str())
        );
        app.assign_output_source(0, Some(first_index));
        assert_eq!(
            app.visuals_live.playing("layer-1"),
            Some(second_clip.as_str())
        );
        app.add_output_window();
        app.assign_output_source(1, Some(first_index));
        assert_eq!(
            app.visuals_live.playing("layer-1"),
            Some(second_clip.as_str())
        );

        app.apply_visuals_action(VisualsAction::TriggerClip(first_clip.clone()));
        app.present_plan_slide(1, second_index, 0);
        assert_eq!(app.outputs[0].source.as_deref(), Some(second.as_str()));
        assert_eq!(
            app.visuals_live.playing("layer-1"),
            Some(second_clip.as_str())
        );
        app.present_plan_slide(0, first_index, 0);
        assert_eq!(
            app.visuals_live.playing("layer-1"),
            Some(first_clip.as_str())
        );
        assert_eq!(
            *app.resolume.sent_commands.borrow(),
            [
                Command::ConnectColumn(101),
                Command::ConnectColumn(102),
                Command::ConnectColumn(101)
            ]
        );
    }

    #[test]
    fn visuals_round_trip_persists_edits_and_starts_stopped() {
        let scratch = Scratch::new();
        let mut app = ProWorshipApp::with_config(Some(&scratch.0), false);
        let file = scratch.0.join("visuals.json");
        assert_eq!(app.visuals_deck, VisualsDeck::default());
        app.apply_visuals_action(VisualsAction::TriggerColumn("column-1".into()));
        assert!(!file.exists());
        app.apply_visuals_action(VisualsAction::AddClips {
            layer_id: "layer-1".into(),
            column_id: "column-1".into(),
            paths: vec!["/loop.webm".into()],
        });
        app.apply_visuals_action(VisualsAction::SetSongColumn {
            show_id: "song".into(),
            column_id: Some("column-1".into()),
        });
        app.apply_visuals_action(VisualsAction::SetSongArenaColumn {
            show_id: "song".into(),
            column: Some(ArenaRef {
                id: 55,
                name: "Opening".into(),
            }),
        });
        app.apply_visuals_action(VisualsAction::SetOverrideSlideBackgrounds(false));
        let stored = std::fs::read(&file).unwrap();
        app.apply_visuals_action(VisualsAction::TriggerColumn("column-1".into()));
        assert!(app.visuals_live.is_active());
        assert_eq!(std::fs::read(&file).unwrap(), stored);
        let reopened = ProWorshipApp::with_config(Some(&scratch.0), false);
        assert_eq!(reopened.visuals_deck, app.visuals_deck);
        assert!(!reopened.visuals_live.is_active());
    }

    #[test]
    fn demo_uses_directory_media_and_leaves_saved_deck_untouched() {
        let scratch = Scratch::new();
        let media = scratch.0.join("media");
        std::fs::create_dir(&media).unwrap();
        for name in ["b.png", "a.mp4", "log.txt"] {
            std::fs::write(media.join(name), []).unwrap();
        }
        let mut app = ProWorshipApp::with_config(Some(&scratch.0), false);
        app.apply_visuals_action(VisualsAction::RenameLayer("layer-1".into(), "Saved".into()));
        let file = scratch.0.join("visuals.json");
        let stored = std::fs::read(&file).unwrap();
        app.load_visuals_demo(&media).unwrap();
        let first = app.visuals_deck.clip_at("layer-1", "column-1").unwrap();
        assert_eq!(first.name, "a");
        assert_eq!(app.visuals_live.playing("layer-1"), Some(first.id.as_str()));
        assert_eq!(app.visuals_deck.clips.len(), 2);
        app.apply_visuals_action(VisualsAction::AddLayer);
        assert_eq!(std::fs::read(&file).unwrap(), stored);
    }
}

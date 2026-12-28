//! Visuals deck runtime: what each deck layer is playing, crossfades between clips, and the
//! actions the deck UI sends.

use super::resolume::ResolumeLink;
use super::visuals_tempo::TempoClock;
use canticle_compositor::{
    background_paint::is_video_path,
    visuals_paint::{EffectFrame, EffectOp, EffectStack, VisualLayerFrame},
};
use canticle_model::{
    modulate, ArenaRef, BlendMode, EffectKind, EffectPreset, Lfo, Tempo, VisualClip, VisualColumn,
    VisualEffect, VisualLayer, VisualsDeck,
};
use canticle_resolume::Command;
use eframe::egui;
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
    SetLayerEffects(String, Vec<VisualEffect>),
    SetClipEffects(String, Vec<VisualEffect>),
    SetOpacityLfo(String, Option<Lfo>),
    /// Crossfade length in beats; `None` uses the layer's time in seconds.
    SetFadeBeats(String, Option<f32>),
    SetAdvanceBars(String, u32),
    SetBpm(f32),
    SetBeatsPerBar(u32),
    /// Tap tempo (playback: changes the BPM from the second tap).
    TapTempo,
    /// Nudge the beat phase ahead (`true`) or back.
    NudgeTempo(bool),
    /// Start a new bar now.
    ResyncTempo,
    /// Follow a BPM drag without saving or telling Arena; `SetBpm` commits it.
    DragBpm(f32),
    /// Halve (0.5) or double (2.0) the tempo, keeping the old beats on the new grid.
    ScaleBpm(f32),
    /// Save an effect stack under a name; a preset with the same name is replaced.
    SaveEffectPreset {
        name: String,
        effects: Vec<VisualEffect>,
    },
    /// Replace a layer's or clip's effects with a copy of a preset's.
    ApplyEffectPreset {
        preset_id: String,
        target: EffectTarget,
    },
    DeleteEffectPreset(String),
}

/// A layer or clip whose effect stack is being edited.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum EffectTarget {
    Layer(String),
    Clip(String),
}

/// Playback state is separate from the deck so opening the app starts it stopped.
#[derive(Debug, Default)]
pub(super) struct VisualsLive {
    layers: HashMap<String, PlayingLayer>,
    presented_show: Option<String>,
    pub(super) clock: TempoClock,
    /// The BPM was changed by a drag that has not been saved or sent to Arena yet.
    bpm_unsaved: bool,
}

#[derive(Debug)]
struct PlayingLayer {
    current: Option<String>,
    previous: Option<String>,
    fade_started: Option<Instant>,
    /// The bar line nearest to when the current clip started, for auto-advance, in the
    /// clock's beats. Moved along whenever the clock jumps (see `VisualsLive::move_clock`).
    anchor_beat: f64,
}

impl PlayingLayer {
    fn fade_at(&self, fade_secs: f32, now: Instant) -> f32 {
        match self.fade_started {
            Some(started) if fade_secs > 0.0 => {
                let elapsed = now.saturating_duration_since(started);
                (elapsed.as_secs_f32() / fade_secs).min(1.0)
            }
            _ => 1.0,
        }
    }
}

fn srgb(color: [u8; 3]) -> [f32; 3] {
    color.map(|channel| f32::from(channel) / 255.0)
}

/// One effect as the compositor should draw it at `beat`, or `None` when it is off.
fn effect_frame(effect: &VisualEffect, beat: f64) -> Option<EffectFrame> {
    if !effect.enabled || !effect.amount.is_finite() {
        return None;
    }
    let mut amount = modulate(effect.lfo, effect.amount.clamp(0.0, 1.0), beat);
    let op = match effect.kind {
        EffectKind::Adjust {
            brightness,
            contrast,
            saturation,
        } => EffectOp::Adjust {
            brightness,
            contrast,
            saturation,
        },
        EffectKind::Hue { degrees } => EffectOp::Hue { degrees },
        EffectKind::Tint { color } => EffectOp::Tint { color: srgb(color) },
        EffectKind::Blur { radius } => EffectOp::Blur {
            radius: radius / 100.0,
        },
        EffectKind::Strobe { beats, color } => {
            amount *= strobe_level(beats, beat);
            EffectOp::Flash { color: srgb(color) }
        }
        // From a newer version: kept in the file, drawn as nothing.
        EffectKind::Unknown => return None,
    };
    Some(EffectFrame { op, amount })
}

/// A flash on every `period` beats that dies away before the next one.
pub(super) fn strobe_level(period: f32, beat: f64) -> f32 {
    let period = f64::from(if period.is_finite() { period } else { 1.0 }.max(1.0 / 16.0));
    let phase = (beat / period).rem_euclid(1.0) as f32;
    if !phase.is_finite() {
        return 0.0;
    }
    (1.0 - phase).powi(4)
}

/// The clip's own effects, then the layer's, resolved at `beat`.
///
/// Which effects fit in the stack is decided before any are resolved, so an effect that
/// is momentarily at zero (a strobe between flashes) never lets one beyond the limit in.
fn effect_stack(clip: Option<&VisualClip>, layer: &VisualLayer, beat: f64) -> EffectStack {
    let mut stack = EffectStack::default();
    let clip_effects = clip.map_or(&[][..], |clip| &clip.effects);
    let included = clip_effects
        .iter()
        .chain(&layer.effects)
        .filter(|effect| effect.enabled)
        .take(MAX_EFFECTS);
    for effect in included {
        if let Some(frame) = effect_frame(effect, beat) {
            stack.push(frame);
        }
    }
    stack
}

/// How many effects a clip and its layer can stack between them.
pub(super) const MAX_EFFECTS: usize = canticle_compositor::visuals_paint::MAX_EFFECTS;

/// How many effects `target` may hold so that it and the stacks it combines with stay
/// within [`MAX_EFFECTS`]: a layer with its longest clip stack, a clip with its layer's.
pub(super) fn effects_room(deck: &VisualsDeck, target: &EffectTarget) -> usize {
    let others = match target {
        EffectTarget::Layer(id) => deck
            .clips
            .iter()
            .filter(|clip| clip.layer_id == *id)
            .map(|clip| clip.effects.len())
            .max()
            .unwrap_or(0),
        EffectTarget::Clip(id) => deck
            .clip(id)
            .and_then(|clip| deck.layer(&clip.layer_id))
            .map_or(0, |layer| layer.effects.len()),
    };
    MAX_EFFECTS.saturating_sub(others)
}

fn save_effect_preset(deck: &mut VisualsDeck, name: &str, mut effects: Vec<VisualEffect>) {
    let name = name.trim();
    if name.is_empty() || effects.is_empty() {
        return;
    }
    sanitize_effects(&mut effects);
    effects.truncate(MAX_EFFECTS);
    let existing = deck
        .effect_preset_named(name)
        .map(|preset| preset.id.clone());
    match existing.and_then(|id| deck.effect_presets.iter_mut().find(|p| p.id == id)) {
        Some(preset) => {
            preset.name = name.to_owned();
            preset.effects = effects;
        }
        None => deck.effect_presets.push(EffectPreset {
            id: super::uid(),
            name: name.to_owned(),
            effects,
        }),
    }
}

fn apply_effect_preset(deck: &mut VisualsDeck, preset_id: &str, target: &EffectTarget) {
    let Some(preset) = deck.effect_preset(preset_id) else {
        return;
    };
    let mut effects = preset.effects.clone();
    sanitize_effects(&mut effects);
    effects.truncate(effects_room(deck, target));
    let stack = match target {
        EffectTarget::Layer(id) => deck
            .layers
            .iter_mut()
            .find(|layer| layer.id == *id)
            .map(|layer| &mut layer.effects),
        EffectTarget::Clip(id) => deck
            .clips
            .iter_mut()
            .find(|clip| clip.id == *id)
            .map(|clip| &mut clip.effects),
    };
    if let Some(stack) = stack {
        *stack = effects;
    }
}

/// Flashes above this rate can trigger photosensitive seizures.
pub(super) const SAFE_FLASHES_PER_SECOND: f32 = 3.0;

/// How often a strobe every `beats` beats flashes at the deck tempo.
pub(super) fn strobe_flashes_per_second(tempo: Tempo, beats: f32) -> f32 {
    let beats = if beats.is_finite() { beats } else { 1.0 }.max(1.0 / 16.0);
    1.0 / (beats * tempo.seconds_per_beat())
}

/// Whether the effects or opacity move with the beat, so the output must keep repainting.
fn tempo_animated(layer: &VisualLayer, clip: Option<&VisualClip>) -> bool {
    let moving = |effect: &VisualEffect| {
        effect.enabled && (effect.lfo.is_some() || matches!(effect.kind, EffectKind::Strobe { .. }))
    };
    layer.opacity_lfo.is_some()
        || layer.effects.iter().any(moving)
        || clip.is_some_and(|clip| clip.effects.iter().any(moving))
}

impl VisualsLive {
    /// Stopped playback with the clock already at the deck's saved tempo.
    pub(super) fn for_deck(deck: &VisualsDeck) -> Self {
        VisualsLive {
            clock: TempoClock::new(deck.tempo.bpm, Instant::now()),
            ..VisualsLive::default()
        }
    }

    /// Keep playing layers and the tempo clock after the saved deck is reloaded.
    pub(super) fn restore_after_reload(&mut self, deck: &VisualsDeck, now: Instant) {
        self.reconcile(deck, now);
        self.clock.set_bpm(deck.tempo.bpm, now);
        self.bpm_unsaved = false;
    }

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
        let local = |id: Option<&str>| deck.clip(id?).filter(|clip| clip.arena.is_none());
        let beat = self.clock.beat_at(now);
        deck.layers
            .iter()
            .filter_map(|layer| {
                let playing = self.layers.get(&layer.id)?;
                let fade = playing.fade_at(deck.fade_secs(layer), now);
                let current = local(playing.current.as_deref());
                let previous = local(playing.previous.as_deref()).filter(|_| fade < 1.0);
                if current.is_none() && previous.is_none() {
                    return None;
                }
                Some(VisualLayerFrame {
                    layer_id: layer.id.clone(),
                    path: current.map(|clip| clip.path.clone()),
                    previous: previous.map(|clip| clip.path.clone()),
                    fade,
                    opacity: modulate(layer.opacity_lfo, layer.opacity, beat),
                    blend: layer.blend,
                    effects: effect_stack(current, layer, beat),
                    previous_effects: effect_stack(previous, layer, beat),
                })
            })
            .collect()
    }

    /// The crossfades still under way, for the output process to carry on.
    fn fades_at(&self, deck: &VisualsDeck, now: Instant) -> Vec<LayerFade> {
        deck.layers
            .iter()
            .filter_map(|layer| {
                let playing = self.layers.get(&layer.id)?;
                let secs = deck.fade_secs(layer);
                if playing.fade_at(secs, now) >= 1.0 {
                    return None;
                }
                Some(LayerFade {
                    layer_id: layer.id.clone(),
                    started_ms: super::output_host::wall_ms(playing.fade_started?),
                    duration_ms: (f64::from(secs) * 1000.0) as u64,
                })
            })
            .collect()
    }

    /// Whether any playing layer moves with the beat.
    fn tempo_animated(&self, deck: &VisualsDeck) -> bool {
        self.layers.iter().any(|(id, playing)| {
            deck.layer(id).is_some_and(|layer| {
                let clip = |id: &Option<String>| id.as_deref().and_then(|id| deck.clip(id));
                tempo_animated(layer, clip(&playing.current))
                    || tempo_animated(layer, clip(&playing.previous))
            })
        })
    }

    /// Change the clock with `change` (tap, nudge, resync), keeping each playing layer's
    /// auto-advance count: anchors move with the beat position, then snap to a bar line.
    pub(super) fn move_clock<T>(
        &mut self,
        deck: &VisualsDeck,
        now: Instant,
        change: impl FnOnce(&mut TempoClock) -> T,
    ) -> T {
        let before = self.clock.beat_at(now);
        let result = change(&mut self.clock);
        let shift = self.clock.beat_at(now) - before;
        let bar = f64::from(deck.tempo.beats_per_bar());
        for playing in self.layers.values_mut() {
            playing.anchor_beat = ((playing.anchor_beat + shift) / bar).round() * bar;
        }
        result
    }

    /// Move layers with auto-advance on to their next clip once their bars are up.
    /// Returns how long until the next advance is due, if any is pending.
    fn advance(
        &mut self,
        deck: &VisualsDeck,
        now: Instant,
        arena: &ResolumeLink,
    ) -> Option<Duration> {
        let beat = self.clock.beat_at(now);
        let bar = f64::from(deck.tempo.beats_per_bar());
        let seconds_per_beat = f64::from(deck.tempo.seconds_per_beat());
        let mut due = Vec::new();
        let mut next: Option<f64> = None;
        for layer in deck.layers.iter().filter(|layer| layer.advance_bars > 0) {
            let Some(playing) = self.layers.get_mut(&layer.id) else {
                continue;
            };
            let Some(current) = playing.current.as_deref() else {
                continue;
            };
            let length = f64::from(layer.advance_bars) * bar;
            // A count from a clock that has since jumped back would never come due:
            // restart it from the current bar.
            if playing.anchor_beat > beat + length {
                playing.anchor_beat = (beat / bar).floor() * bar;
            }
            let mut at = playing.anchor_beat + length;
            if beat >= at {
                match deck.next_clip_on_layer(current) {
                    Some(clip) => due.push(clip.id.clone()),
                    // Nothing to move to: keep counting from the next period.
                    None => {
                        playing.anchor_beat +=
                            ((beat - playing.anchor_beat) / length).floor() * length
                    }
                }
                at = playing.anchor_beat + length;
            }
            let wait = (at - beat).max(0.0) * seconds_per_beat;
            next = Some(next.map_or(wait, |next| next.min(wait)));
        }
        for id in due {
            if let Some(clip) = deck.clip(&id) {
                self.trigger_clip(deck, clip, now, arena);
            }
        }
        next.map(Duration::from_secs_f64)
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
        let fade_secs = deck.fade_secs(layer);
        let previous = self.layers.remove(&layer.id).and_then(|playing| {
            let still_fading = playing.fade_at(fade_secs, now) < 1.0;
            playing
                .current
                .or(playing.previous.filter(|_| still_fading))
        });
        // A clip can be triggered again while it is fading out. Keep its decoder by
        // treating it as current once more, with no transition between identical paths.
        let previous = previous.filter(|id| fade_secs > 0.0 && id != &clip.id);
        let fade_started = previous.as_ref().map(|_| now);
        let bar = f64::from(deck.tempo.beats_per_bar());
        self.layers.insert(
            layer.id.clone(),
            PlayingLayer {
                current: Some(clip.id.clone()),
                previous,
                fade_started,
                anchor_beat: (self.clock.beat_at(now) / bar).round() * bar,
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

    fn clear_layer(&mut self, deck: &VisualsDeck, layer: &VisualLayer, now: Instant) {
        if deck.fade_secs(layer) <= 0.0 {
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
            if playing.fade_at(deck.fade_secs(layer), now) >= 1.0 {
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
        arena.recall_song_look(show_id);
    }
}

/// Clamp and clean an effect list from the UI.
fn sanitize_effects(effects: &mut [VisualEffect]) {
    effects.iter_mut().for_each(VisualEffect::sanitize);
}

/// A layer crossfade in flight. `started_ms` is wall-clock.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct LayerFade {
    pub layer_id: String,
    pub started_ms: u64,
    pub duration_ms: u64,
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
            effects: Vec::new(),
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
                    effects: Vec::new(),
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
            let name = format!("Layer {}", deck.layers.len() + 1);
            deck.layers
                .push(VisualLayer::new(super::uid(), name, BlendMode::Normal));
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
        VisualsAction::SetLayerEffects(id, mut effects) => {
            if let Some(layer) = deck.layers.iter_mut().find(|layer| layer.id == id) {
                sanitize_effects(&mut effects);
                layer.effects = effects;
            }
        }
        VisualsAction::SetClipEffects(id, mut effects) => {
            if let Some(clip) = deck.clips.iter_mut().find(|clip| clip.id == id) {
                sanitize_effects(&mut effects);
                clip.effects = effects;
            }
        }
        VisualsAction::SetOpacityLfo(id, lfo) => {
            if let Some(layer) = deck.layers.iter_mut().find(|layer| layer.id == id) {
                layer.opacity_lfo = lfo.map(|mut lfo| {
                    lfo.sanitize();
                    lfo
                });
            }
        }
        VisualsAction::SetFadeBeats(id, beats) => {
            if let Some(layer) = deck.layers.iter_mut().find(|layer| layer.id == id) {
                layer.fade_beats = beats
                    .filter(|beats| beats.is_finite())
                    .map(|beats| beats.clamp(0.0, 64.0));
            }
        }
        VisualsAction::SetAdvanceBars(id, bars) => {
            if let Some(layer) = deck.layers.iter_mut().find(|layer| layer.id == id) {
                layer.advance_bars = bars.min(64);
            }
        }
        VisualsAction::SetBpm(bpm) => {
            if bpm.is_finite() {
                deck.tempo.bpm = Tempo::clamp_bpm(bpm);
            }
        }
        VisualsAction::SetBeatsPerBar(beats) => deck.tempo.beats_per_bar = beats.clamp(1, 16),
        VisualsAction::SaveEffectPreset { name, effects } => {
            save_effect_preset(deck, &name, effects)
        }
        VisualsAction::ApplyEffectPreset { preset_id, target } => {
            apply_effect_preset(deck, &preset_id, &target)
        }
        VisualsAction::DeleteEffectPreset(id) => {
            deck.effect_presets.retain(|preset| preset.id != id)
        }
        VisualsAction::TriggerClip(_)
        | VisualsAction::TriggerColumn(_)
        | VisualsAction::ClearLayer(_)
        | VisualsAction::ClearAll
        | VisualsAction::TapTempo
        | VisualsAction::NudgeTempo(_)
        | VisualsAction::ResyncTempo
        | VisualsAction::DragBpm(_)
        | VisualsAction::ScaleBpm(_) => unreachable!("playback actions do not edit the deck"),
    }
}

impl super::CanticleApp {
    pub(super) fn apply_visuals_action(&mut self, action: VisualsAction) {
        let now = Instant::now();
        match action {
            VisualsAction::TriggerClip(id) => {
                if let Some(clip) = self.visuals_deck.clip(&id) {
                    self.screen_test.end_for_live_or_clear();
                    self.visuals_live
                        .trigger_clip(&self.visuals_deck, clip, now, &self.resolume);
                }
            }
            VisualsAction::TriggerColumn(id) => {
                self.screen_test.end_for_live_or_clear();
                self.visuals_live
                    .trigger_column(&self.visuals_deck, &id, now, &self.resolume)
            }
            VisualsAction::ClearLayer(id) => {
                if let Some(layer) = self.visuals_deck.layer(&id) {
                    self.visuals_live
                        .clear_layer(&self.visuals_deck, layer, now);
                }
            }
            VisualsAction::ClearAll => {
                for layer in &self.visuals_deck.layers {
                    self.visuals_live
                        .clear_layer(&self.visuals_deck, layer, now);
                }
            }
            VisualsAction::TapTempo => {
                self.resolume.send_if_online(Command::TapTempo);
                let tapped = self
                    .visuals_live
                    .move_clock(&self.visuals_deck, now, |clock| clock.tap(now));
                if let Some(bpm) = tapped {
                    self.apply_visuals_action(VisualsAction::SetBpm(bpm));
                }
            }
            VisualsAction::NudgeTempo(ahead) => {
                self.visuals_live
                    .move_clock(&self.visuals_deck, now, |clock| clock.nudge(ahead));
                self.resolume.send_if_online(Command::NudgeTempo(ahead));
            }
            VisualsAction::ResyncTempo => {
                self.visuals_live
                    .move_clock(&self.visuals_deck, now, |clock| clock.resync(now));
                self.resolume.send_if_online(Command::ResyncTempo);
            }
            VisualsAction::ScaleBpm(factor) => {
                // Scale the deck tempo, which the ½×/2× buttons check, not a clock that
                // may lag behind it.
                self.visuals_live
                    .clock
                    .set_bpm(self.visuals_deck.tempo.bpm, now);
                let before = self.visuals_live.clock;
                let scaled = self
                    .visuals_live
                    .move_clock(&self.visuals_deck, now, |clock| clock.scale_bpm(factor));
                if let Some(bpm) = scaled {
                    self.apply_visuals_action(VisualsAction::SetBpm(bpm));
                    if self.visuals_deck.tempo.bpm != bpm {
                        // The save failed (and its error is shown): put the clock back so
                        // what plays matches the deck in memory and on disk.
                        self.visuals_live
                            .move_clock(&self.visuals_deck, now, |clock| *clock = before);
                    }
                }
            }
            VisualsAction::DragBpm(bpm) => {
                // Follow the drag live; saving and Arena wait for `SetBpm` when it ends.
                let bpm = Tempo::clamp_bpm(bpm);
                if bpm.is_finite() && bpm != self.visuals_deck.tempo.bpm {
                    self.visuals_deck.tempo.bpm = bpm;
                    self.visuals_live.clock.set_bpm(bpm, now);
                    self.visuals_live.bpm_unsaved = true;
                }
            }
            edit => {
                let flush_bpm =
                    matches!(edit, VisualsAction::SetBpm(_)) && self.visuals_live.bpm_unsaved;
                let mut deck = self.visuals_deck.clone();
                edit_deck(&mut deck, edit);
                if deck == self.visuals_deck && !flush_bpm {
                    return;
                }
                let save = self
                    .paths
                    .as_ref()
                    .ok()
                    .filter(|_| {
                        !self.visuals_demo && !self.resolume.is_demo() && !self.practice_active()
                    })
                    .map(|paths| canticle_store::save_visuals(&paths.config_dir, &deck));
                if let Some(Err(error)) = save {
                    self.library_message = Some(crate::notice::LibraryNotice::error(format!(
                        "Could not save visuals.json: {error}"
                    )));
                    return;
                }
                let bpm_changed = flush_bpm || deck.tempo.bpm != self.visuals_deck.tempo.bpm;
                self.visuals_deck = deck;
                if bpm_changed {
                    self.visuals_live.bpm_unsaved = false;
                    let bpm = self.visuals_deck.tempo.bpm;
                    self.visuals_live.clock.set_bpm(bpm, now);
                    self.resolume.send_if_online(Command::SetTempo(bpm));
                }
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
        if self.visuals_live.is_active() {
            self.screen_test.end_for_live_or_clear();
        }
    }

    /// True when Presenter has hidden the Visuals drawer while a clip is still playing,
    /// so the volunteer bar has to offer a stop control.
    pub(super) fn visuals_need_volunteer_stop(&self) -> bool {
        !self.shows(super::app_mode::Panel::Visuals) && self.visuals_live.is_active()
    }

    pub(super) fn stop_all_visuals(&mut self) {
        self.apply_visuals_action(VisualsAction::ClearAll);
    }

    pub(super) fn visuals_no_live_show(&mut self) {
        self.visuals_live.presented_show = None;
    }

    pub(super) fn visuals_fades(&self) -> Vec<LayerFade> {
        self.visuals_live
            .fades_at(&self.visuals_deck, Instant::now())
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
        let live = &mut self.visuals_live;
        live.clock.set_bpm(self.visuals_deck.tempo.bpm, now);
        if let Some(wait) = live.advance(&self.visuals_deck, now, &self.resolume) {
            ctx.request_repaint_after(wait);
        }
        live.finish_fades(&self.visuals_deck, now);
        let frames = live.frames_at(&self.visuals_deck, now);
        if frames_need_repaint(&frames)
            || (!frames.is_empty() && live.tempo_animated(&self.visuals_deck))
        {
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
    use crate::{library_actions, CanticleApp, OutputWindow};

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("canticle-visuals-{}", crate::uid()));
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
            effects: EffectStack::default(),
            previous_effects: EffectStack::default(),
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

        live.clear_layer(&deck, &deck.layers[0], finished);
        let mid_clear = finished + Duration::from_millis(500);
        live.clear_layer(&deck, &deck.layers[0], mid_clear);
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
        live.clear_layer(&deck, &deck.layers[0], now);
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
        let mut app = CanticleApp::with_config(Some(&scratch.0), false);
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
        let mut app = CanticleApp::with_config(Some(&scratch.0), false);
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
        let mut app = CanticleApp::with_config(Some(&scratch.0), false);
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
            CanticleApp::with_config(Some(&scratch.0), false).visuals_deck,
            app.visuals_deck
        );
        app.apply_visuals_action(VisualsAction::TriggerClip(clip.id.clone()));
        assert!(app.visuals_frames().is_empty());
        assert!(!app.visuals_live.is_active());
        app.apply_visuals_action(VisualsAction::TriggerColumn("column-1".into()));
        assert_eq!(app.visuals_live.playing("layer-2"), None);
        assert_eq!(app.visuals_frames().len(), 1);
        // Added clips are stored as absolute paths; on Windows "/first.png" gains a drive.
        let first = std::path::absolute("/first.png").unwrap();
        assert_eq!(
            app.visuals_frames()[0].path.as_deref(),
            Some(first.to_string_lossy().as_ref())
        );
        assert_eq!(
            *app.resolume.sent_commands.borrow(),
            [Command::ConnectClip(42), Command::ConnectClip(42)]
        );
    }

    #[test]
    fn song_column_triggers_on_assignment_and_plan_show_change_only() {
        let scratch = Scratch::new();
        let paths = canticle_store::resolve(Some(&scratch.0)).unwrap();
        library_actions::initialize(&paths).unwrap();
        let (first, _) = library_actions::create_show_with_lyrics(
            &paths,
            "First",
            "First verse\n\nSecond verse",
            canticle_model::resplit::LyricSplit::WholeSection,
        )
        .unwrap();
        let (second, _) = library_actions::create_show(&paths, "Second").unwrap();
        let mut app = CanticleApp::with_config(Some(&scratch.0), false);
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
        let mut app = CanticleApp::with_config(Some(&scratch.0), false);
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
        let reopened = CanticleApp::with_config(Some(&scratch.0), false);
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
        let mut app = CanticleApp::with_config(Some(&scratch.0), false);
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

    #[test]
    fn strobe_flashes_on_the_beat_and_dies_away() {
        assert_eq!(strobe_level(1.0, 3.0), 1.0);
        assert!((strobe_level(1.0, 3.5) - 0.0625).abs() < 1e-6);
        assert!(strobe_level(1.0, 3.99) < 1e-6);
        assert_eq!(strobe_level(2.0, 1.0), 0.0625);
        assert_eq!(strobe_level(f32::NAN, 4.0), 1.0);
        assert_eq!(strobe_level(0.0, f64::NAN), 0.0);
    }

    #[test]
    fn frames_carry_clip_then_layer_effects_and_tempo_modulation() {
        use canticle_model::{LfoShape, VisualEffect};
        let arena = ResolumeLink::default();
        let mut deck = playback_deck();
        let start = Instant::now();
        let mut live = VisualsLive {
            clock: TempoClock::new(120.0, start),
            ..Default::default()
        };
        let clip_id = deck.clip_at("layer-1", "column-1").unwrap().id.clone();
        deck.clips
            .iter_mut()
            .find(|clip| clip.id == clip_id)
            .unwrap()
            .effects = vec![VisualEffect::new(EffectKind::Hue { degrees: 30.0 })];
        let layer = &mut deck.layers[0];
        layer.opacity = 0.8;
        layer.opacity_lfo = Some(Lfo {
            shape: LfoShape::Square,
            beats: 4.0,
            depth: 0.5,
        });
        let mut off = VisualEffect::new(EffectKind::Blur { radius: 2.0 });
        off.enabled = false;
        let mut pulsing = VisualEffect::new(EffectKind::Tint { color: [255, 0, 0] });
        pulsing.lfo = Some(Lfo {
            shape: LfoShape::Saw,
            beats: 4.0,
            depth: 1.0,
        });
        layer.effects = vec![
            off,
            pulsing,
            VisualEffect::new(EffectKind::Strobe {
                beats: 1.0,
                color: [255, 255, 255],
            }),
        ];
        let first = deck.clip(&clip_id).unwrap();
        live.trigger_clip(&deck, first, start, &arena);
        assert!(live.tempo_animated(&deck));

        // Beat 1 (0.5 s at 120 BPM): square LFO still high, saw at 3/4, strobe flashing.
        let frame = live
            .frames_at(&deck, start + Duration::from_millis(500))
            .remove(0);
        assert!((frame.opacity - 0.8).abs() < 1e-6);
        let effects = frame.effects.as_slice();
        assert_eq!(effects.len(), 3);
        assert_eq!(effects[0].op, EffectOp::Hue { degrees: 30.0 });
        assert_eq!(
            effects[1].op,
            EffectOp::Tint {
                color: [1.0, 0.0, 0.0]
            }
        );
        assert!((effects[1].amount - 0.75).abs() < 1e-6);
        assert_eq!(effects[2].op, EffectOp::Flash { color: [1.0; 3] });
        assert!((effects[2].amount - 1.0).abs() < 1e-6);
        // Beat 2.5: square LFO dips to half, strobe has faded out of the stack.
        let frame = live
            .frames_at(&deck, start + Duration::from_millis(1250))
            .remove(0);
        assert!((frame.opacity - 0.4).abs() < 1e-6);
        assert_eq!(frame.effects.as_slice().len(), 3);
        assert!(frame.effects.as_slice()[2].amount < 0.1);

        deck.layers[0].effects.clear();
        deck.layers[0].opacity_lfo = None;
        deck.clips.iter_mut().for_each(|clip| clip.effects.clear());
        assert!(!live.tempo_animated(&deck));
    }

    #[test]
    fn beat_fades_follow_the_tempo() {
        let arena = ResolumeLink::default();
        let mut deck = playback_deck();
        deck.tempo.bpm = 60.0;
        deck.layers[0].fade_beats = Some(2.0);
        let start = Instant::now();
        let mut live = VisualsLive {
            clock: TempoClock::new(60.0, start),
            ..Default::default()
        };
        let first = deck.clip_at("layer-1", "column-1").unwrap().clone();
        let second = deck.clip_at("layer-1", "column-2").unwrap().clone();
        live.trigger_clip(&deck, &first, start, &arena);
        live.trigger_clip(&deck, &second, start, &arena);
        let frame = live
            .frames_at(&deck, start + Duration::from_secs(1))
            .remove(0);
        assert_eq!(frame.fade, 0.5);
        deck.layers[0].fade_beats = Some(0.0);
        live.trigger_clip(&deck, &first, start, &arena);
        assert!(live.frames_at(&deck, start)[0].previous.is_none());
    }

    #[test]
    fn auto_advance_moves_on_at_the_bar_and_skips_arena_cells() {
        let arena = ResolumeLink::default();
        let mut deck = playback_deck();
        deck.layers[0].advance_bars = 2;
        deck.layers[0].fade_ms = 0;
        let start = Instant::now();
        let mut live = VisualsLive {
            clock: TempoClock::new(120.0, start),
            ..Default::default()
        };
        let first = deck.clip_at("layer-1", "column-1").unwrap().id.clone();
        let second = deck.clip_at("layer-1", "column-2").unwrap().id.clone();
        // Triggered just before the bar line, so the count starts on it.
        let triggered = start + Duration::from_millis(1_900);
        live.trigger_clip(&deck, deck.clip(&first).unwrap(), triggered, &arena);
        // Two bars of 4/4 at 120 BPM after beat 4 = 4 s + 2 s.
        let wait = live.advance(&deck, triggered, &arena).unwrap();
        assert!(wait.abs_diff(Duration::from_millis(4_100)) < Duration::from_millis(1));
        live.advance(&deck, start + Duration::from_millis(5_990), &arena);
        assert_eq!(live.playing("layer-1"), Some(first.as_str()));
        live.advance(&deck, start + Duration::from_secs(6), &arena);
        assert_eq!(live.playing("layer-1"), Some(second.as_str()));
        // Wraps back to the first column.
        live.advance(&deck, start + Duration::from_secs(10), &arena);
        assert_eq!(live.playing("layer-1"), Some(first.as_str()));

        // With only Arena cells to move to, the clip stays and the count rolls on.
        let arena_clip = deck.clip_at("layer-1", "column-2").unwrap().id.clone();
        deck.clips
            .iter_mut()
            .find(|clip| clip.id == arena_clip)
            .unwrap()
            .arena = Some(ArenaRef {
            id: 9,
            name: "Arena".into(),
        });
        live.advance(&deck, start + Duration::from_secs(14), &arena);
        assert_eq!(live.playing("layer-1"), Some(first.as_str()));
        assert!(arena.sent_commands.borrow().is_empty());
        deck.layers[0].advance_bars = 0;
        assert_eq!(
            live.advance(&deck, start + Duration::from_secs(30), &arena),
            None
        );
    }

    #[test]
    fn tempo_actions_save_the_bpm_and_follow_arena_only_when_connected() {
        use canticle_model::VisualEffect;
        let scratch = Scratch::new();
        let mut app = CanticleApp::with_config(Some(&scratch.0), false);
        app.apply_visuals_action(VisualsAction::SetBpm(96.0));
        app.apply_visuals_action(VisualsAction::TapTempo);
        app.apply_visuals_action(VisualsAction::NudgeTempo(true));
        app.apply_visuals_action(VisualsAction::ResyncTempo);
        assert!(
            app.resolume.sent_commands.borrow().is_empty(),
            "Arena is not connected"
        );
        app.apply_visuals_action(VisualsAction::SetBeatsPerBar(3));
        app.apply_visuals_action(VisualsAction::SetFadeBeats("layer-1".into(), Some(1.5)));
        app.apply_visuals_action(VisualsAction::SetAdvanceBars("layer-1".into(), 8));
        let mut effect = VisualEffect::new(EffectKind::Adjust {
            brightness: 5.0,
            contrast: f32::NAN,
            saturation: 1.5,
        });
        effect.amount = 2.0;
        app.apply_visuals_action(VisualsAction::SetLayerEffects(
            "layer-1".into(),
            vec![effect],
        ));
        let reopened = CanticleApp::with_config(Some(&scratch.0), false);
        assert_eq!(reopened.visuals_deck, app.visuals_deck);
        let deck = &reopened.visuals_deck;
        assert_eq!(deck.tempo.bpm, 96.0);
        assert_eq!(deck.tempo.beats_per_bar, 3);
        assert_eq!(deck.layers[0].fade_beats, Some(1.5));
        assert_eq!(deck.layers[0].advance_bars, 8);
        assert_eq!(deck.layers[0].effects[0].amount, 1.0);
        assert_eq!(
            deck.layers[0].effects[0].kind,
            EffectKind::Adjust {
                brightness: 1.0,
                contrast: 1.0,
                saturation: 1.5
            }
        );

        let mut demo = CanticleApp::with_config(Some(&scratch.0), false);
        demo.resolume
            .initialize(None, &egui::Context::default(), true);
        demo.apply_visuals_action(VisualsAction::TapTempo);
        demo.apply_visuals_action(VisualsAction::TapTempo);
        demo.apply_visuals_action(VisualsAction::NudgeTempo(false));
        demo.apply_visuals_action(VisualsAction::ResyncTempo);
        demo.apply_visuals_action(VisualsAction::SetBpm(128.0));
        let sent = demo.resolume.sent_commands.borrow();
        assert_eq!(sent[0], Command::TapTempo);
        assert_eq!(sent[1], Command::TapTempo);
        // Two instant taps clamp to the fastest tempo, which is pushed to Arena too.
        assert_eq!(sent[2], Command::SetTempo(canticle_model::Tempo::MAX_BPM));
        assert_eq!(
            sent[3..],
            [
                Command::NudgeTempo(false),
                Command::ResyncTempo,
                Command::SetTempo(128.0)
            ]
        );
    }

    #[test]
    fn tempo_lfos_and_presets_survive_a_restart() {
        use canticle_model::{Lfo, LfoShape, VisualEffect};
        let scratch = Scratch::new();
        let mut app = CanticleApp::with_config(Some(&scratch.0), false);
        app.apply_visuals_action(VisualsAction::SetBpm(87.5));
        let pulse = Lfo {
            shape: LfoShape::Square,
            beats: 2.0,
            depth: 0.4,
        };
        app.apply_visuals_action(VisualsAction::SetOpacityLfo("layer-2".into(), Some(pulse)));
        let mut hue = VisualEffect::new(EffectKind::Hue { degrees: 30.0 });
        hue.lfo = Some(Lfo {
            shape: LfoShape::Saw,
            beats: 8.0,
            depth: 0.75,
        });
        let blur = VisualEffect::new(EffectKind::Blur { radius: 2.0 });
        let stack = vec![hue, blur];
        app.apply_visuals_action(VisualsAction::SetLayerEffects(
            "layer-1".into(),
            stack.clone(),
        ));
        app.apply_visuals_action(VisualsAction::SaveEffectPreset {
            name: " Bridge Haze ".into(),
            effects: stack.clone(),
        });
        // Nothing to save without a name or without effects.
        app.apply_visuals_action(VisualsAction::SaveEffectPreset {
            name: "  ".into(),
            effects: stack.clone(),
        });
        app.apply_visuals_action(VisualsAction::SaveEffectPreset {
            name: "Empty".into(),
            effects: Vec::new(),
        });
        assert_eq!(app.visuals_deck.effect_presets.len(), 1);
        let preset = app.visuals_deck.effect_presets[0].clone();
        assert_eq!(preset.name, "Bridge Haze");
        app.apply_visuals_action(VisualsAction::ApplyEffectPreset {
            preset_id: preset.id.clone(),
            target: EffectTarget::Layer("layer-2".into()),
        });
        assert_eq!(app.visuals_deck.layers[1].effects, stack);

        let reopened = CanticleApp::with_config(Some(&scratch.0), false);
        assert_eq!(reopened.visuals_deck, app.visuals_deck);
        assert_eq!(reopened.visuals_deck.tempo.bpm, 87.5);
        assert_eq!(reopened.visuals_deck.layers[1].opacity_lfo, Some(pulse));
        assert_eq!(reopened.visuals_deck.layers[0].effects, stack);
        assert_eq!(reopened.visuals_deck.effect_presets, vec![preset.clone()]);
        // The clock starts at the saved tempo, before the first frame syncs it.
        assert_eq!(reopened.visuals_live.clock.bpm(), 87.5);

        // Saving under the same name (any case) replaces the stack in place.
        let mut app = reopened;
        let strobe = VisualEffect::new(EffectKind::Strobe {
            beats: 4.0,
            color: [255, 255, 255],
        });
        app.apply_visuals_action(VisualsAction::SaveEffectPreset {
            name: "bridge haze".into(),
            effects: vec![strobe.clone()],
        });
        assert_eq!(app.visuals_deck.effect_presets.len(), 1);
        assert_eq!(app.visuals_deck.effect_presets[0].id, preset.id);
        assert_eq!(app.visuals_deck.effect_presets[0].effects, vec![strobe]);
        app.apply_visuals_action(VisualsAction::DeleteEffectPreset(preset.id.clone()));
        assert!(app.visuals_deck.effect_presets.is_empty());
        let reopened = CanticleApp::with_config(Some(&scratch.0), false);
        assert!(reopened.visuals_deck.effect_presets.is_empty());
    }

    #[test]
    fn presets_apply_to_clips_within_the_effect_limit() {
        use canticle_model::{EffectPreset, VisualEffect};
        let mut deck = playback_deck();
        let hue = VisualEffect::new(EffectKind::Hue { degrees: 10.0 });
        deck.effect_presets.push(EffectPreset {
            id: "big".into(),
            name: "Big".into(),
            effects: vec![hue.clone(); MAX_EFFECTS],
        });
        let clip_id = deck.clips[0].id.clone();
        let layer_id = deck.clips[0].layer_id.clone();
        deck.layers
            .iter_mut()
            .find(|layer| layer.id == layer_id)
            .unwrap()
            .effects = vec![hue; 3];
        edit_deck(
            &mut deck,
            VisualsAction::ApplyEffectPreset {
                preset_id: "big".into(),
                target: EffectTarget::Clip(clip_id.clone()),
            },
        );
        assert_eq!(deck.clip(&clip_id).unwrap().effects.len(), MAX_EFFECTS - 3);
        // An unknown preset or target changes nothing.
        let before = deck.clone();
        edit_deck(
            &mut deck,
            VisualsAction::ApplyEffectPreset {
                preset_id: "gone".into(),
                target: EffectTarget::Clip(clip_id),
            },
        );
        edit_deck(
            &mut deck,
            VisualsAction::ApplyEffectPreset {
                preset_id: "big".into(),
                target: EffectTarget::Layer("gone".into()),
            },
        );
        assert_eq!(deck, before);
    }

    #[test]
    fn half_and_double_time_save_and_follow_arena() {
        let scratch = Scratch::new();
        let mut app = CanticleApp::with_config(Some(&scratch.0), false);
        app.apply_visuals_action(VisualsAction::ScaleBpm(2.0));
        assert_eq!(app.visuals_deck.tempo.bpm, 240.0);
        assert_eq!(app.visuals_live.clock.bpm(), 240.0);
        app.apply_visuals_action(VisualsAction::ScaleBpm(2.0));
        assert_eq!(app.visuals_deck.tempo.bpm, 240.0, "480 is out of range");
        assert!(app.resolume.sent_commands.borrow().is_empty());
        let reopened = CanticleApp::with_config(Some(&scratch.0), false);
        assert_eq!(reopened.visuals_deck.tempo.bpm, 240.0);

        let mut demo = CanticleApp::with_config(Some(&scratch.0), false);
        demo.resolume
            .initialize(None, &egui::Context::default(), true);
        demo.apply_visuals_action(VisualsAction::ScaleBpm(0.5));
        assert_eq!(
            *demo.resolume.sent_commands.borrow(),
            [Command::SetTempo(120.0)]
        );
    }

    #[test]
    fn half_time_that_cannot_be_saved_leaves_the_clock_alone_and_says_so() {
        let scratch = Scratch::new();
        let mut app = CanticleApp::with_config(Some(&scratch.0), false);
        let config_dir = app.paths.as_ref().unwrap().config_dir.clone();
        let visuals_file = config_dir.join("visuals.json");
        let _ = std::fs::remove_file(&visuals_file);
        std::fs::create_dir_all(visuals_file.join("blocked")).unwrap();
        let now = Instant::now();
        let beat = app.visuals_live.clock.beat_at(now);
        app.library_message = None;
        app.apply_visuals_action(VisualsAction::ScaleBpm(0.5));
        assert_eq!(app.visuals_deck.tempo.bpm, 120.0);
        assert_eq!(app.visuals_live.clock.bpm(), 120.0);
        assert!(
            (app.visuals_live.clock.beat_at(now) - beat).abs() < 1e-9,
            "the beat position is back where it was"
        );
        assert!(app.library_message.is_some(), "the save error is shown");
    }

    #[test]
    fn auto_advance_survives_resync_and_tempo_taps_an_hour_in() {
        let arena = ResolumeLink::default();
        let mut deck = playback_deck();
        deck.layers[0].advance_bars = 2;
        deck.layers[0].fade_ms = 0;
        let start = Instant::now();
        let hour = start + Duration::from_secs(3600);
        let mut live = VisualsLive {
            clock: TempoClock::new(120.0, start),
            ..Default::default()
        };
        let first = deck.clip_at("layer-1", "column-1").unwrap().id.clone();
        let second = deck.clip_at("layer-1", "column-2").unwrap().id.clone();
        // Beat 7200 is a bar line; trigger there, then resync a bar later.
        live.trigger_clip(&deck, deck.clip(&first).unwrap(), hour, &arena);
        let resynced = hour + Duration::from_secs(2);
        live.move_clock(&deck, resynced, |clock| clock.resync(resynced));
        // One of the two bars is still to go (2 s at 120 BPM), not 7200 beats.
        let wait = live.advance(&deck, resynced, &arena).unwrap();
        assert!(wait.abs_diff(Duration::from_secs(2)) < Duration::from_millis(1));
        live.advance(&deck, resynced + Duration::from_secs(2), &arena);
        assert_eq!(live.playing("layer-1"), Some(second.as_str()));

        // A tap that slows the tempo to 100 BPM keeps the count going too.
        let mut live = VisualsLive {
            clock: TempoClock::new(120.0, start),
            ..Default::default()
        };
        live.trigger_clip(&deck, deck.clip(&first).unwrap(), hour, &arena);
        let tap = hour + Duration::from_millis(100);
        live.move_clock(&deck, tap, |clock| clock.tap(tap));
        let tap = tap + Duration::from_millis(600);
        let bpm = live.move_clock(&deck, tap, |clock| clock.tap(tap));
        assert_eq!(bpm, Some(100.0));
        deck.tempo.bpm = 100.0;
        // Beat 7201 now; the advance is due at 7208, 7 beats of 0.6 s away.
        let wait = live.advance(&deck, tap, &arena).unwrap();
        assert!(wait.abs_diff(Duration::from_millis(4_200)) < Duration::from_millis(1));
        live.advance(&deck, tap + Duration::from_millis(4_201), &arena);
        assert_eq!(live.playing("layer-1"), Some(second.as_str()));

        // Even a clock that jumps back without re-anchoring cannot stall the count.
        live.clock.resync(tap);
        let wait = live.advance(&deck, tap, &arena).unwrap();
        assert!(wait.abs_diff(Duration::from_millis(4_800)) < Duration::from_millis(1));
    }

    #[test]
    fn effect_stack_keeps_the_same_effects_while_a_strobe_is_dark() {
        use canticle_model::{LfoShape, VisualEffect};
        let mut deck = playback_deck();
        // A strobe gated by a square pulse: at full strength for one beat, then off.
        let mut strobe = VisualEffect::new(EffectKind::Strobe {
            beats: 1.0,
            color: [255, 255, 255],
        });
        strobe.lfo = Some(Lfo {
            shape: LfoShape::Square,
            beats: 2.0,
            depth: 1.0,
        });
        let mut effects = vec![strobe];
        let hue = VisualEffect::new(EffectKind::Hue { degrees: 10.0 });
        effects.extend(std::iter::repeat_n(hue, MAX_EFFECTS));
        deck.layers[0].effects = effects;
        let layer = &deck.layers[0];
        let hue = |stack: &EffectStack| {
            stack
                .as_slice()
                .iter()
                .filter(|frame| matches!(frame.op, EffectOp::Hue { .. }))
                .count()
        };
        let flashing = effect_stack(None, layer, 0.0);
        let dark = effect_stack(None, layer, 1.0);
        assert_eq!(flashing.as_slice().len(), MAX_EFFECTS);
        assert_eq!(dark.as_slice().len(), MAX_EFFECTS - 1);
        assert_eq!(hue(&flashing), MAX_EFFECTS - 1);
        assert_eq!(
            hue(&dark),
            MAX_EFFECTS - 1,
            "the ninth effect must not flicker in"
        );
    }

    #[test]
    fn strobe_rate_follows_the_tempo() {
        let tempo = Tempo {
            bpm: 120.0,
            beats_per_bar: 4,
        };
        assert_eq!(strobe_flashes_per_second(tempo, 1.0), 2.0);
        assert_eq!(strobe_flashes_per_second(tempo, 0.5), 4.0);
        assert!(strobe_flashes_per_second(tempo, 0.5) > SAFE_FLASHES_PER_SECOND);
        assert_eq!(strobe_flashes_per_second(tempo, f32::NAN), 2.0);
    }

    #[test]
    fn dragging_the_bpm_saves_and_tells_arena_once_when_it_ends() {
        let scratch = Scratch::new();
        let mut app = CanticleApp::with_config(Some(&scratch.0), false);
        for bpm in [121.0, 122.5, 124.0] {
            app.apply_visuals_action(VisualsAction::DragBpm(bpm));
        }
        assert_eq!(
            app.visuals_deck.tempo.bpm, 124.0,
            "the deck follows the drag"
        );
        let reopened = CanticleApp::with_config(Some(&scratch.0), false);
        assert_eq!(reopened.visuals_deck.tempo.bpm, 120.0, "not saved mid-drag");
        app.apply_visuals_action(VisualsAction::SetBpm(124.0));
        let reopened = CanticleApp::with_config(Some(&scratch.0), false);
        assert_eq!(reopened.visuals_deck.tempo.bpm, 124.0);

        let mut demo = CanticleApp::with_config(Some(&scratch.0), false);
        demo.resolume
            .initialize(None, &egui::Context::default(), true);
        for bpm in [125.0, 126.0, 127.0] {
            demo.apply_visuals_action(VisualsAction::DragBpm(bpm));
        }
        assert!(demo.resolume.sent_commands.borrow().is_empty());
        demo.apply_visuals_action(VisualsAction::SetBpm(127.0));
        // Ending the drag again (focus lost afterwards) sends nothing more.
        demo.apply_visuals_action(VisualsAction::SetBpm(127.0));
        assert_eq!(
            *demo.resolume.sent_commands.borrow(),
            [Command::SetTempo(127.0)]
        );
    }
}

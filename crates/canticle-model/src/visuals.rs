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
    /// Ordinary "over": the layer covers what's below, by its opacity. Also what a blend
    /// mode from a newer version reads as.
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
    pub const ALL: [BlendMode; 4] = [
        BlendMode::Normal,
        BlendMode::Add,
        BlendMode::Screen,
        BlendMode::Multiply,
    ];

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
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// 0.0–1.0.
    #[serde(default = "one")]
    pub opacity: f32,
    #[serde(default, deserialize_with = "or_default")]
    pub blend: BlendMode,
    /// Crossfade time when this layer switches clips, in milliseconds.
    #[serde(default = "default_fade_ms")]
    pub fade_ms: u32,
    /// When set, the crossfade lasts this many beats at the deck tempo instead of `fade_ms`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade_beats: Option<f32>,
    /// Live effects, applied in order after the clip's own effects.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<VisualEffect>,
    /// Tempo-synced wobble of the layer opacity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity_lfo: Option<Lfo>,
    /// Move to the layer's next clip every this many bars (0 = stay on the clip).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub advance_bars: u32,
}

impl VisualLayer {
    /// A new layer with default settings.
    pub fn new(id: impl Into<String>, name: impl Into<String>, blend: BlendMode) -> Self {
        VisualLayer {
            id: id.into(),
            name: name.into(),
            opacity: 1.0,
            blend,
            fade_ms: default_fade_ms(),
            fade_beats: None,
            effects: Vec::new(),
            opacity_lfo: None,
            advance_bars: 0,
        }
    }
}

fn default_fade_ms() -> u32 {
    1000
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisualColumn {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisualClip {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub layer_id: String,
    #[serde(default)]
    pub column_id: String,
    /// Absolute path of a video or still image.
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub name: String,
    /// Set when this cell starts a clip in Resolume Arena instead of playing `path`
    /// locally (`path` is then empty).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arena: Option<ArenaRef>,
    /// Live effects for this clip only, applied before the layer's effects.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<VisualEffect>,
}

/// A clip or column in Resolume Arena, by Arena's stable id. `name` is what it was called
/// when picked, shown if Arena is offline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArenaRef {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisualsDeck {
    /// Bottom layer first.
    #[serde(default)]
    pub layers: Vec<VisualLayer>,
    #[serde(default)]
    pub columns: Vec<VisualColumn>,
    #[serde(default)]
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
    /// The deck clock that beat-synced fades, LFOs, strobes and auto-advance follow.
    #[serde(default)]
    pub tempo: Tempo,
    /// Saved effect stacks that can be applied to any layer or clip.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effect_presets: Vec<EffectPreset>,
}

/// A named effect stack, with every effect's parameters and LFO, to apply to any layer
/// or clip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectPreset {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub effects: Vec<VisualEffect>,
}

/// A value this build can't read (such as a blend mode added by a newer version) reads as
/// the default instead of failing the whole file. The raw value is not kept: [`BlendMode`]
/// and [`LfoShape`] are `Copy` enums used everywhere by value, and giving them a variant
/// that holds a `String` would cost that for one rarely seen case.
fn or_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(T::deserialize(value).unwrap_or_default())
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
                VisualLayer::new("layer-1", "Background", BlendMode::Normal),
                VisualLayer::new("layer-2", "Overlay", BlendMode::Screen),
            ],
            columns: (1..=3)
                .map(|n| VisualColumn {
                    id: format!("column-{n}"),
                    name: format!("Column {n}"),
                })
                .collect(),
            clips: Vec::new(),
            song_columns: Default::default(),
            override_slide_backgrounds: true,
            song_arena_columns: Default::default(),
            tempo: Tempo::default(),
            effect_presets: Vec::new(),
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
        self.clips
            .iter()
            .find(|c| c.layer_id == layer_id && c.column_id == column_id)
    }

    /// Every clip in a column, in layer order (bottom first).
    pub fn column_clips(&self, column_id: &str) -> Vec<&VisualClip> {
        self.layers
            .iter()
            .filter_map(|l| self.clip_at(&l.id, column_id))
            .collect()
    }

    pub fn effect_preset(&self, id: &str) -> Option<&EffectPreset> {
        self.effect_presets.iter().find(|p| p.id == id)
    }

    /// The preset with this name (ignoring case and surrounding spaces), if any.
    pub fn effect_preset_named(&self, name: &str) -> Option<&EffectPreset> {
        let name = name.trim();
        self.effect_presets
            .iter()
            .find(|p| p.name.trim().eq_ignore_ascii_case(name))
    }

    /// How long a layer's crossfade lasts, in seconds, at the deck tempo.
    pub fn fade_secs(&self, layer: &VisualLayer) -> f32 {
        match layer.fade_beats {
            Some(beats) if beats.is_finite() => beats.max(0.0) * self.tempo.seconds_per_beat(),
            _ => layer.fade_ms as f32 / 1000.0,
        }
    }

    /// The local clip after `clip_id` on its layer, in column order (wrapping), for
    /// auto-advance. Arena cells are skipped. `None` when there is no other clip.
    pub fn next_clip_on_layer(&self, clip_id: &str) -> Option<&VisualClip> {
        let current = self.clip(clip_id)?;
        let start = self
            .columns
            .iter()
            .position(|c| c.id == current.column_id)?;
        let count = self.columns.len();
        (1..count)
            .map(|step| &self.columns[(start + step) % count])
            .filter_map(|column| self.clip_at(&current.layer_id, &column.id))
            .find(|clip| clip.arena.is_none())
    }
}

/// The deck clock. Only the tempo is saved; the beat phase is live state.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Tempo {
    pub bpm: f32,
    pub beats_per_bar: u32,
}

impl Tempo {
    pub const MIN_BPM: f32 = 20.0;
    pub const MAX_BPM: f32 = 300.0;

    pub fn clamp_bpm(bpm: f32) -> f32 {
        if bpm.is_finite() {
            bpm.clamp(Self::MIN_BPM, Self::MAX_BPM)
        } else {
            120.0
        }
    }

    pub fn seconds_per_beat(self) -> f32 {
        60.0 / Self::clamp_bpm(self.bpm)
    }

    pub fn beats_per_bar(self) -> u32 {
        self.beats_per_bar.clamp(1, 16)
    }
}

impl Default for Tempo {
    fn default() -> Self {
        Tempo {
            bpm: 120.0,
            beats_per_bar: 4,
        }
    }
}

/// One live effect in a layer's or clip's stack.
///
/// An effect this build can't read (a newer kind, or parameters it doesn't understand)
/// loads as [`EffectKind::Unknown`]: it draws nothing, and its JSON is written back as it
/// was (with the shared `enabled`/`amount`/`lfo` as edited here), so a newer version still
/// finds it. A known kind read with extra keys (a parameter, or an `lfo` setting, from a
/// newer version) keeps them too and writes them back.
#[derive(Debug, Clone, PartialEq)]
pub struct VisualEffect {
    pub enabled: bool,
    /// Mix between the untouched picture (0.0) and the full effect (1.0).
    pub amount: f32,
    pub kind: EffectKind,
    /// Tempo-synced modulation of `amount`.
    pub lfo: Option<Lfo>,
    /// The effect as read from disk, kept only when `kind` is `Unknown`.
    unknown: Option<serde_json::Map<String, serde_json::Value>>,
    /// Keys a known kind was read with that this build doesn't model.
    extra: EffectExtra,
}

/// Keys of a known effect, and of its `lfo`, that this build doesn't model.
#[derive(Debug, Clone, Default, PartialEq)]
struct EffectExtra {
    /// The `"type"` the keys belong to: they are dropped if the kind is changed.
    kind_type: Option<serde_json::Value>,
    keys: serde_json::Map<String, serde_json::Value>,
    lfo: serde_json::Map<String, serde_json::Value>,
}

impl EffectExtra {
    /// What is in `original` but not in `known` (`original` as read and written back).
    fn new(original: &serde_json::Value, known: &serde_json::Value) -> Self {
        fn missing(
            original: Option<&serde_json::Value>,
            known: Option<&serde_json::Value>,
        ) -> serde_json::Map<String, serde_json::Value> {
            match (original, known) {
                (
                    Some(serde_json::Value::Object(original)),
                    Some(serde_json::Value::Object(known)),
                ) => original
                    .iter()
                    .filter(|(key, _)| !known.contains_key(*key))
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect(),
                _ => serde_json::Map::new(),
            }
        }
        let keys = missing(Some(original), Some(known));
        let lfo = missing(original.get("lfo"), known.get("lfo"));
        if keys.is_empty() && lfo.is_empty() {
            return EffectExtra::default();
        }
        EffectExtra {
            kind_type: known.get("type").cloned(),
            keys,
            lfo,
        }
    }

    /// Adds the kept keys to `object` (a known effect as written by this build).
    fn restore(&self, object: &mut serde_json::Map<String, serde_json::Value>) {
        fn add(
            into: &mut serde_json::Map<String, serde_json::Value>,
            from: &serde_json::Map<String, serde_json::Value>,
        ) {
            for (key, value) in from {
                into.entry(key.clone()).or_insert_with(|| value.clone());
            }
        }
        if object.get("type") == self.kind_type.as_ref() {
            add(object, &self.keys);
        }
        if let Some(serde_json::Value::Object(lfo)) = object.get_mut("lfo") {
            add(lfo, &self.lfo);
        }
    }
}

impl VisualEffect {
    pub fn new(kind: EffectKind) -> Self {
        VisualEffect {
            enabled: true,
            amount: 1.0,
            kind,
            lfo: None,
            unknown: None,
            extra: EffectExtra::default(),
        }
    }
}

/// The on-disk shape of a [`VisualEffect`].
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EffectRepr {
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default = "one")]
    amount: f32,
    #[serde(flatten)]
    kind: EffectKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lfo: Option<Lfo>,
}

impl Serialize for VisualEffect {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let repr = EffectRepr {
            enabled: self.enabled,
            amount: self.amount,
            kind: self.kind,
            lfo: self.lfo,
        };
        match (&self.kind, &self.unknown) {
            (EffectKind::Unknown, Some(original)) => {
                let mut object = original.clone();
                let shared = serde_json::to_value(&repr).map_err(serde::ser::Error::custom)?;
                object.remove("lfo");
                if let serde_json::Value::Object(shared) = shared {
                    object.extend(shared.into_iter().filter(|(key, _)| key != "type"));
                }
                object.serialize(serializer)
            }
            _ => {
                let mut object = match serde_json::to_value(&repr) {
                    Ok(serde_json::Value::Object(object)) => object,
                    Ok(_) => return repr.serialize(serializer),
                    Err(error) => return Err(serde::ser::Error::custom(error)),
                };
                self.extra.restore(&mut object);
                object.serialize(serializer)
            }
        }
    }
}

impl<'de> Deserialize<'de> for VisualEffect {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde_json::Value;
        let value = Value::deserialize(deserializer)?;
        if let Ok(repr) = EffectRepr::deserialize(&value) {
            if repr.kind != EffectKind::Unknown {
                let extra = serde_json::to_value(&repr)
                    .map(|known| EffectExtra::new(&value, &known))
                    .unwrap_or_default();
                return Ok(VisualEffect {
                    enabled: repr.enabled,
                    amount: repr.amount,
                    kind: repr.kind,
                    lfo: repr.lfo,
                    unknown: None,
                    extra,
                });
            }
        }
        let Value::Object(original) = value else {
            return Err(serde::de::Error::custom(
                "a visual effect must be an object",
            ));
        };
        Ok(VisualEffect {
            enabled: original
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            amount: original
                .get("amount")
                .and_then(Value::as_f64)
                .map_or(1.0, |amount| amount as f32),
            kind: EffectKind::Unknown,
            lfo: original
                .get("lfo")
                .and_then(|lfo| Lfo::deserialize(lfo).ok()),
            unknown: Some(original),
            extra: EffectExtra::default(),
        })
    }
}

/// What an effect does, with its parameters. Colours are sRGB bytes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum EffectKind {
    /// Brightness (-1–1, 0 = unchanged), contrast and saturation (0–2, 1 = unchanged).
    Adjust {
        #[serde(default)]
        brightness: f32,
        #[serde(default = "one")]
        contrast: f32,
        #[serde(default = "one")]
        saturation: f32,
    },
    /// Rotate every hue by this many degrees.
    Hue {
        #[serde(default = "default_hue")]
        degrees: f32,
    },
    /// Colourise: keep the picture's light and shade, in one colour.
    Tint {
        #[serde(default = "default_tint")]
        color: [u8; 3],
    },
    /// Soft focus. `radius` is a percentage of the picture height (0–5).
    Blur {
        #[serde(default = "default_blur")]
        radius: f32,
    },
    /// A flash of `color` on every `beats` beats, fading out before the next.
    Strobe {
        #[serde(default = "one")]
        beats: f32,
        #[serde(default = "white")]
        color: [u8; 3],
    },
    /// An effect from a newer version: drawn as nothing, saved back unchanged.
    #[serde(other)]
    Unknown,
}

impl EffectKind {
    /// One of each kind, with its default parameters, in menu order.
    pub fn all() -> [EffectKind; 5] {
        [
            EffectKind::Adjust {
                brightness: 0.0,
                contrast: 1.0,
                saturation: 1.0,
            },
            EffectKind::Hue {
                degrees: default_hue(),
            },
            EffectKind::Tint {
                color: default_tint(),
            },
            EffectKind::Blur {
                radius: default_blur(),
            },
            EffectKind::Strobe {
                beats: 1.0,
                color: white(),
            },
        ]
    }

    pub fn label(&self) -> &'static str {
        match self {
            EffectKind::Adjust { .. } => "Colour Adjust",
            EffectKind::Hue { .. } => "Hue Shift",
            EffectKind::Tint { .. } => "Tint",
            EffectKind::Blur { .. } => "Blur",
            EffectKind::Strobe { .. } => "Strobe",
            EffectKind::Unknown => "Unknown Effect",
        }
    }
}

fn one() -> f32 {
    1.0
}

fn white() -> [u8; 3] {
    [255, 255, 255]
}

fn default_hue() -> f32 {
    90.0
}

fn default_tint() -> [u8; 3] {
    [196, 170, 132]
}

fn default_blur() -> f32 {
    1.0
}

/// Wave shape of a tempo-synced LFO.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LfoShape {
    /// Also what a shape from a newer version reads as.
    #[default]
    Sine,
    Square,
    /// Ramps down from full to nothing over each period.
    Saw,
}

impl LfoShape {
    pub const ALL: [LfoShape; 3] = [LfoShape::Sine, LfoShape::Square, LfoShape::Saw];

    pub fn label(self) -> &'static str {
        match self {
            LfoShape::Sine => "Sine",
            LfoShape::Square => "Square",
            LfoShape::Saw => "Saw",
        }
    }
}

/// A tempo-synced low-frequency oscillator that scales a value between
/// `1 - depth` and 1 of itself once every `beats` beats.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Lfo {
    #[serde(deserialize_with = "or_default")]
    pub shape: LfoShape,
    /// Period in beats.
    pub beats: f32,
    /// 0.0–1.0: how far the value dips.
    pub depth: f32,
}

impl Default for Lfo {
    fn default() -> Self {
        Lfo {
            shape: LfoShape::Sine,
            beats: 4.0,
            depth: 1.0,
        }
    }
}

impl Lfo {
    /// The wave at a beat position, 0.0–1.0. Every shape is at 1.0 on the period's
    /// downbeat, so modulation lines up with the bar.
    pub fn wave(self, beat: f64) -> f32 {
        let period = f64::from(self.beats.max(1.0 / 64.0));
        if !beat.is_finite() || !period.is_finite() {
            return 1.0;
        }
        let phase = (beat / period).rem_euclid(1.0) as f32;
        match self.shape {
            LfoShape::Sine => 0.5 + 0.5 * (phase * std::f32::consts::TAU).cos(),
            LfoShape::Square => {
                if phase < 0.5 {
                    1.0
                } else {
                    0.0
                }
            }
            LfoShape::Saw => 1.0 - phase,
        }
    }

    /// `value` scaled by the wave at `beat`.
    pub fn apply(self, value: f32, beat: f64) -> f32 {
        let depth = if self.depth.is_finite() {
            self.depth.clamp(0.0, 1.0)
        } else {
            0.0
        };
        value * (1.0 - depth * (1.0 - self.wave(beat)))
    }
}

fn finite(value: f32, default: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        default
    }
}

impl Lfo {
    /// Shortest and longest period the editor offers, in beats.
    pub const MIN_BEATS: f32 = 0.25;
    pub const MAX_BEATS: f32 = 64.0;

    /// Clamp a hand-edited or old value into the ranges the editor offers.
    pub fn sanitize(&mut self) {
        self.beats = finite(self.beats, 4.0).clamp(Self::MIN_BEATS, Self::MAX_BEATS);
        self.depth = finite(self.depth, 1.0).clamp(0.0, 1.0);
    }
}

impl EffectKind {
    /// Fastest and slowest strobe period the editor offers, in beats.
    pub const MIN_STROBE_BEATS: f32 = 0.125;
    pub const MAX_STROBE_BEATS: f32 = 16.0;
}

impl VisualEffect {
    /// Clamp a hand-edited or old value into the ranges the editor offers.
    pub fn sanitize(&mut self) {
        self.amount = finite(self.amount, 1.0).clamp(0.0, 1.0);
        if let Some(lfo) = &mut self.lfo {
            lfo.sanitize();
        }
        match &mut self.kind {
            EffectKind::Adjust {
                brightness,
                contrast,
                saturation,
            } => {
                *brightness = finite(*brightness, 0.0).clamp(-1.0, 1.0);
                *contrast = finite(*contrast, 1.0).clamp(0.0, 2.0);
                *saturation = finite(*saturation, 1.0).clamp(0.0, 2.0);
            }
            EffectKind::Hue { degrees } => *degrees = finite(*degrees, 0.0).clamp(-180.0, 180.0),
            EffectKind::Tint { .. } | EffectKind::Unknown => {}
            EffectKind::Blur { radius } => *radius = finite(*radius, 1.0).clamp(0.0, 5.0),
            EffectKind::Strobe { beats, .. } => {
                *beats = finite(*beats, 1.0)
                    .clamp(EffectKind::MIN_STROBE_BEATS, EffectKind::MAX_STROBE_BEATS)
            }
        }
    }
}

impl VisualsDeck {
    /// Clamp everything loaded from disk into the ranges the editor offers, so a
    /// hand-edited or corrupt `visuals.json` cannot drive the output out of range.
    pub fn sanitize(&mut self) {
        self.tempo.bpm = Tempo::clamp_bpm(self.tempo.bpm);
        self.tempo.beats_per_bar = self.tempo.beats_per_bar();
        for layer in &mut self.layers {
            layer.opacity = finite(layer.opacity, 1.0).clamp(0.0, 1.0);
            layer.fade_beats = layer
                .fade_beats
                .filter(|beats| beats.is_finite())
                .map(|beats| beats.clamp(0.0, 64.0));
            layer.advance_bars = layer.advance_bars.min(64);
            if let Some(lfo) = &mut layer.opacity_lfo {
                lfo.sanitize();
            }
            layer.effects.iter_mut().for_each(VisualEffect::sanitize);
        }
        for clip in &mut self.clips {
            clip.effects.iter_mut().for_each(VisualEffect::sanitize);
        }
        for preset in &mut self.effect_presets {
            preset.effects.iter_mut().for_each(VisualEffect::sanitize);
        }
    }
}

/// Apply an optional LFO.
pub fn modulate(lfo: Option<Lfo>, value: f32, beat: f64) -> f32 {
    lfo.map_or(value, |lfo| lfo.apply(value, beat))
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
        deck.clips.push(VisualClip {
            id: "c2".into(),
            layer_id: "layer-2".into(),
            column_id: "column-1".into(),
            path: "/b.mp4".into(),
            name: "B".into(),
            arena: None,
            effects: Vec::new(),
        });
        deck.clips.push(VisualClip {
            id: "c1".into(),
            layer_id: "layer-1".into(),
            column_id: "column-1".into(),
            path: "/a.mp4".into(),
            name: "A".into(),
            arena: None,
            effects: Vec::new(),
        });
        let ids: Vec<_> = deck
            .column_clips("column-1")
            .iter()
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(ids, ["c1", "c2"]);
        assert!(deck.clip_at("layer-1", "column-2").is_none());
    }

    #[test]
    fn effects_round_trip_with_defaults_for_missing_fields() {
        let mut layer = VisualLayer::new("l", "L", BlendMode::Normal);
        layer.fade_beats = Some(2.0);
        layer.advance_bars = 4;
        layer.opacity_lfo = Some(Lfo {
            shape: LfoShape::Square,
            beats: 1.0,
            depth: 0.5,
        });
        for kind in EffectKind::all() {
            layer.effects.push(VisualEffect::new(kind));
        }
        layer.effects[1].enabled = false;
        layer.effects[2].amount = 0.25;
        layer.effects[4].lfo = Some(Lfo::default());
        let json = serde_json::to_value(&layer).unwrap();
        assert_eq!(json["effects"][0]["type"], "adjust");
        assert_eq!(json["effects"][4]["type"], "strobe");
        assert_eq!(json["opacityLfo"]["shape"], "square");
        assert_eq!(json["fadeBeats"], 2.0);
        assert_eq!(serde_json::from_value::<VisualLayer>(json).unwrap(), layer);

        // Every parameter is optional on disk.
        let effect: VisualEffect =
            serde_json::from_str(r#"{"type":"adjust","brightness":0.2}"#).unwrap();
        assert_eq!(
            effect,
            VisualEffect {
                amount: 1.0,
                enabled: true,
                kind: EffectKind::Adjust {
                    brightness: 0.2,
                    contrast: 1.0,
                    saturation: 1.0
                },
                lfo: None,
                unknown: None,
                extra: EffectExtra::default(),
            }
        );
        let effect: VisualEffect =
            serde_json::from_str(r#"{"type":"strobe","enabled":false}"#).unwrap();
        assert_eq!(
            effect.kind,
            EffectKind::Strobe {
                beats: 1.0,
                color: [255, 255, 255]
            }
        );
        assert!(!effect.enabled);
        let lfo: Lfo = serde_json::from_str(r#"{"shape":"saw"}"#).unwrap();
        assert_eq!(
            lfo,
            Lfo {
                shape: LfoShape::Saw,
                ..Lfo::default()
            }
        );

        // A plain layer writes none of the new fields, so older builds still read it.
        let plain = serde_json::to_value(VisualLayer::new("p", "P", BlendMode::Add)).unwrap();
        assert_eq!(plain.as_object().unwrap().len(), 5);
        let old: VisualsDeck = serde_json::from_str(r#"{"layers":[],"columns":[],"clips":[{"id":"c","layerId":"l","columnId":"k","path":"/a.png","name":"A"}]}"#).unwrap();
        assert_eq!(old.tempo, Tempo::default());
        assert!(old.clips[0].effects.is_empty());
    }

    #[test]
    fn unknown_keys_on_a_known_effect_and_its_lfo_survive_a_save() {
        let original = serde_json::json!({
            "type": "hue",
            "degrees": 30.0,
            "newParam": 7,
            "lfo": {"shape": "saw", "beats": 2.0, "depth": 0.5, "phase2": 1},
        });
        let mut effect: VisualEffect = serde_json::from_value(original.clone()).unwrap();
        assert_eq!(effect.kind, EffectKind::Hue { degrees: 30.0 });
        effect.amount = 0.5;
        let saved = serde_json::to_value(&effect).unwrap();
        assert_eq!(saved["newParam"], 7);
        assert_eq!(saved["lfo"]["phase2"], 1);
        assert_eq!(saved["amount"], 0.5);
        assert_eq!(
            serde_json::from_value::<VisualEffect>(saved).unwrap(),
            effect
        );

        // Switching kind drops the old kind's extra parameters; the lfo's stay.
        effect.kind = EffectKind::Blur { radius: 1.0 };
        let saved = serde_json::to_value(&effect).unwrap();
        assert!(saved.get("newParam").is_none());
        assert_eq!(saved["lfo"]["phase2"], 1);
        // Removing the lfo removes its extra keys with it.
        effect.lfo = None;
        assert!(serde_json::to_value(&effect).unwrap().get("lfo").is_none());
    }

    #[test]
    fn lfo_shapes_start_on_the_downbeat_and_scale_by_depth() {
        let lfo = |shape| Lfo {
            shape,
            beats: 4.0,
            depth: 1.0,
        };
        for shape in LfoShape::ALL {
            assert!((lfo(shape).wave(0.0) - 1.0).abs() < 1e-6, "{shape:?}");
            assert!(
                (lfo(shape).wave(8.0) - 1.0).abs() < 1e-6,
                "{shape:?} repeats"
            );
        }
        assert!((lfo(LfoShape::Sine).wave(2.0)).abs() < 1e-6);
        assert!((lfo(LfoShape::Sine).wave(1.0) - 0.5).abs() < 1e-6);
        assert_eq!(lfo(LfoShape::Square).wave(1.9), 1.0);
        assert_eq!(lfo(LfoShape::Square).wave(2.1), 0.0);
        assert!((lfo(LfoShape::Saw).wave(1.0) - 0.75).abs() < 1e-6);
        assert!(
            (lfo(LfoShape::Saw).wave(-1.0) - 0.25).abs() < 1e-6,
            "negative beats wrap"
        );

        let half = Lfo {
            shape: LfoShape::Sine,
            beats: 4.0,
            depth: 0.5,
        };
        assert!((half.apply(0.8, 2.0) - 0.4).abs() < 1e-6);
        assert!((half.apply(0.8, 0.0) - 0.8).abs() < 1e-6);
        assert_eq!(modulate(None, 0.7, 3.0), 0.7);
        let broken = Lfo {
            shape: LfoShape::Sine,
            beats: f32::NAN,
            depth: f32::NAN,
        };
        assert_eq!(broken.apply(0.6, 2.0), 0.6);
    }

    #[test]
    fn fades_in_beats_follow_the_tempo_and_auto_advance_wraps() {
        let mut deck = VisualsDeck::default();
        let mut layer = deck.layers[0].clone();
        assert_eq!(deck.fade_secs(&layer), 1.0);
        layer.fade_beats = Some(2.0);
        deck.tempo.bpm = 90.0;
        assert!((deck.fade_secs(&layer) - 4.0 / 3.0).abs() < 1e-6);
        deck.tempo.bpm = f32::NAN;
        assert_eq!(deck.fade_secs(&layer), 1.0);

        let clip = |id: &str, column: &str, arena: bool| VisualClip {
            id: id.into(),
            layer_id: "layer-1".into(),
            column_id: column.into(),
            path: String::new(),
            name: id.into(),
            arena: arena.then(|| ArenaRef {
                id: 1,
                name: "A".into(),
            }),
            effects: Vec::new(),
        };
        deck.clips = vec![
            clip("a", "column-1", false),
            clip("b", "column-2", true),
            clip("c", "column-3", false),
        ];
        assert_eq!(deck.next_clip_on_layer("a").unwrap().id, "c");
        assert_eq!(deck.next_clip_on_layer("c").unwrap().id, "a");
        deck.clips.truncate(2);
        assert!(deck.next_clip_on_layer("a").is_none());
    }

    #[test]
    fn effect_presets_are_optional_on_disk_and_found_by_name() {
        let mut deck = VisualsDeck::default();
        let plain = serde_json::to_value(&deck).unwrap();
        assert!(
            plain.get("effectPresets").is_none(),
            "a deck without presets writes no new field"
        );
        let mut strobe = VisualEffect::new(EffectKind::Strobe {
            beats: 2.0,
            color: [10, 20, 30],
        });
        strobe.lfo = Some(Lfo {
            shape: LfoShape::Saw,
            beats: 8.0,
            depth: 0.5,
        });
        deck.effect_presets.push(EffectPreset {
            id: "p1".into(),
            name: "Chorus Lift".into(),
            effects: vec![VisualEffect::new(EffectKind::Hue { degrees: 45.0 }), strobe],
        });
        let json = serde_json::to_value(&deck).unwrap();
        assert_eq!(json["effectPresets"][0]["effects"][1]["type"], "strobe");
        let back: VisualsDeck = serde_json::from_value(json).unwrap();
        assert_eq!(back, deck);
        assert_eq!(back.effect_preset_named("  chorus lift ").unwrap().id, "p1");
        assert!(back.effect_preset_named("Verse").is_none());
        assert_eq!(back.effect_preset("p1").unwrap().effects.len(), 2);

        // A preset with no effects listed still loads.
        let old: EffectPreset = serde_json::from_str(r#"{"id":"x","name":"X"}"#).unwrap();
        assert!(old.effects.is_empty());
    }

    #[test]
    fn sanitize_clamps_values_loaded_from_disk() {
        let mut deck = VisualsDeck {
            tempo: Tempo {
                bpm: f32::NAN,
                beats_per_bar: 99,
            },
            ..VisualsDeck::default()
        };
        let layer = &mut deck.layers[0];
        layer.opacity = 4.0;
        layer.fade_beats = Some(f32::INFINITY);
        layer.advance_bars = 1000;
        layer.opacity_lfo = Some(Lfo {
            shape: LfoShape::Square,
            beats: 0.0001,
            depth: -3.0,
        });
        let mut strobe = VisualEffect::new(EffectKind::Strobe {
            beats: 0.001,
            color: white(),
        });
        strobe.amount = 7.0;
        strobe.lfo = Some(Lfo {
            shape: LfoShape::Sine,
            beats: f32::NAN,
            depth: 2.0,
        });
        layer.effects.push(strobe.clone());
        deck.effect_presets.push(EffectPreset {
            id: "p".into(),
            name: "P".into(),
            effects: vec![strobe],
        });
        deck.sanitize();
        assert_eq!(deck.effect_presets[0].effects[0].amount, 1.0);

        assert_eq!(deck.tempo.bpm, 120.0);
        assert_eq!(deck.tempo.beats_per_bar, 16);
        let layer = &deck.layers[0];
        assert_eq!(layer.opacity, 1.0);
        assert_eq!(layer.fade_beats, None);
        assert_eq!(layer.advance_bars, 64);
        let lfo = layer.opacity_lfo.unwrap();
        assert_eq!((lfo.beats, lfo.depth), (Lfo::MIN_BEATS, 0.0));
        let effect = &layer.effects[0];
        assert_eq!(effect.amount, 1.0);
        assert_eq!(
            effect.kind,
            EffectKind::Strobe {
                beats: EffectKind::MIN_STROBE_BEATS,
                color: white()
            }
        );
        let lfo = effect.lfo.unwrap();
        assert_eq!((lfo.beats, lfo.depth), (4.0, 1.0));
    }
}

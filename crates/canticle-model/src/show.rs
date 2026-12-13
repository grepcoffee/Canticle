use crate::common::{Extra, Id, IndexMap, Media, Transition};
use crate::item::Item;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct CustomFont {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "type")]
    pub font_type: Option<String>, // "local" | "google"
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ShowSettings {
    pub active_layout: Id,
    pub template: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_action: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_fonts: Option<Vec<CustomFont>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Timestamps {
    pub created: i64,
    pub modified: Option<i64>,
    pub used: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ShowMeta {
    /// The song's number in its hymnal or song book ("123", "45a").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number: Option<String>,
    /// The hymnal or song book `number` belongs to. Written as `songBook`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub song_book: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub composer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub copyright: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "CCLI")]
    pub ccli: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A show's atomic content unit. `category: null` is distinct from category being unset
/// upstream (TS `null | ID`), so this stays `Option<Id>` with `null` round-tripping the
/// same way serde_json already treats `Option::None`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Show {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>, // "pco" | "churchApps" | "hymnary"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub private: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
    pub category: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quick_access: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference: Option<Value>,
    pub settings: ShowSettings,
    pub timestamps: Timestamps,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
    #[serde(default)]
    pub meta: ShowMeta,
    pub slides: IndexMap<Slide>,
    pub layouts: IndexMap<Layout>,
    #[serde(default)]
    pub media: IndexMap<Media>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub midi: Option<HashMap<Id, Value>>,
    #[serde(flatten)]
    pub extra: Extra,
}

pub type Shows = HashMap<Id, Show>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct SlideSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_image: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<crate::common::Resolution>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Slide {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Id>,
    pub group: Option<String>,
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub global_group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
    #[serde(default)]
    pub settings: SlideSettings,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub children: Option<Vec<Id>>,
    pub notes: String,
    pub items: Vec<Item>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeline: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_dynamic_values: Option<Value>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Layout {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Id>,
    pub name: String,
    pub notes: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeline: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recording: Option<Value>, // deprecated
    pub slides: Vec<SlideData>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SlideActions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slide_actions: Option<Vec<Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receive_midi: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_after_media: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clear_background: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clear_overlays: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clear_audio: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_timers: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trigger: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_timer: Option<bool>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A layout's ordered "playback list" entry - a reference to a slide id plus
/// per-instance overrides (background/overlays/effects/audio/transition for that
/// specific appearance of the slide within this layout).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SlideData {
    pub id: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub children: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_timer: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transition: Option<Transition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_transition: Option<Transition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timer: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overlays: Option<Vec<Id>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effects: Option<Vec<Id>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio: Option<Vec<Id>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actions: Option<SlideActions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bindings: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub break_duration: Option<f64>,
    #[serde(flatten)]
    pub extra: Extra,
}

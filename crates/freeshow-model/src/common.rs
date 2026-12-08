use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;

/// FreeShow IDs are plain uid-generated strings, used as map keys almost everywhere
/// rather than as array indices.
pub type Id = String;

pub type IndexMap<T> = HashMap<Id, T>;

/// Catch-all for fields not yet modeled explicitly - flattened onto a struct so an
/// unrecognized field survives deserialize -> serialize instead of being dropped.
pub type Extra = Map<String, Value>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ItemType {
    Text,
    Media,
    Camera,
    Timer,
    Clock,
    Button,
    Events,
    Weather,
    Variable,
    Web,
    QrCode,
    Icon,
    SlideTracker,
    Visualizer,
    Captions,
    Metronome,
    CurrentOutput,
    Chart,
    Table,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ShowType {
    #[serde(rename = "DIVIDER")]
    Divider,
    Show,
    Image,
    Video,
    Audio,
    Player,
    Section,
    Overlay,
    Effect,
    Pdf,
    Ppt,
    Screen,
    Ndi,
    Camera,
    Folder,
    ShowPlaceholder,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TransitionType {
    None,
    Blur,
    Fade,
    Crossfade,
    Fly,
    Scale,
    Slide,
    Spin,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MediaType {
    Media,
    Video,
    Image,
    Effect,
    Screen,
    Ndi,
    Omt,
    Camera,
    Player,
    Audio,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Resolution {
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Cropping {
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub left: f64,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub crop_type: Option<String>, // "clip" | "ppt"
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Transition {
    #[serde(rename = "type")]
    pub transition_type: TransitionType,
    pub duration: f64,
    pub easing: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fade_in_offset: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delay: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub between: Option<TransitionData>,
    #[serde(rename = "in", skip_serializing_if = "Option::is_none")]
    pub transition_in: Option<TransitionData>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub out: Option<TransitionData>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TransitionData {
    #[serde(rename = "type")]
    pub transition_type: TransitionType,
    pub duration: f64,
    pub easing: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delay: Option<f64>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Media {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera_group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "type")]
    pub media_type: Option<MediaType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_type: Option<String>, // "foreground" | "background"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub muted: Option<bool>,
    #[serde(rename = "loop", skip_serializing_if = "Option::is_none")]
    pub media_loop: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filters: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cloud: Option<HashMap<String, String>>,
    #[serde(flatten)]
    pub extra: Extra,
}

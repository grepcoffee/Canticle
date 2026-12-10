use crate::common::{Cropping, Extra, Id, ItemType};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Chords {
    pub id: String,
    pub pos: i64,
    pub key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TextRun {
    pub value: String,
    pub style: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_type: Option<String>, // "disableTemplate"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_dynamic_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Line {
    pub align: String,
    pub text: Vec<TextRun>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chords: Option<Vec<Chords>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ListItem {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct List {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interval: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<ListItem>>,
}

/// The building block of slide/overlay/template content.
///
/// Upstream this is a loosely-typed TS interface where every field beyond `style` is
/// optional and several (`media`, `variable`, `web`, `tracker`, `actions`, `visualizer`,
/// `captions`, `specialStyle`, `conditions`) are `any`/deeply dynamic. Those stay as
/// [`Value`] here rather than being prematurely over-modeled - the `extra` catch-all
/// covers everything else so round-tripping an existing show never silently drops data.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_id: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lines: Option<Vec<Line>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub list: Option<List>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_fit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_font_size: Option<f64>,
    /// Raw inline CSS string - see `proworship-styles` for the structured-schema bridge.
    pub style: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub align: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub special_style: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cropping: Option<Cropping>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "type")]
    pub item_type: Option<ItemType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decoration: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub src: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flipped: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flipped_y: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blend: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub muted: Option<bool>,
    #[serde(rename = "loop", skip_serializing_if = "Option::is_none")]
    pub media_loop: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_time: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_time: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bindings: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actions: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub click_reveal: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_reveal: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_template: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conditions: Option<Value>,
    /// Everything else: `timer`, `clock`, `events`, `customSvg`, `device`, `variable`,
    /// `web`, `qr_code`, `tracker`, `chords`, `scrolling`, `button`, `weather`,
    /// `visualizer`, `captions`, `language`, `chart`, `table`, and any future field.
    #[serde(flatten)]
    pub extra: Extra,
}

impl Item {
    /// A plain single-line text item with default styling - the common case used by
    /// every importer/generator in this codebase (scripture, timers, legacy-format
    /// converters) that just needs "a text box with this line in it," now a single
    /// constructor instead of the ~30-field literal repeated at each call site.
    pub fn text(value: &str) -> Self {
        Self {
            lines: Some(vec![Line {
                align: String::new(),
                text: vec![TextRun {
                    value: value.to_string(),
                    style: String::new(),
                    custom_type: None,
                    source_dynamic_key: None,
                }],
                chords: None,
            }]),
            item_type: Some(ItemType::Text),
            ..Default::default()
        }
    }

    /// Mirrors the exact fallback FreeShow itself uses at every call site (e.g.
    /// `showActions.ts`: `item.timer?.id || item.timerId || ""`): `timer.id` is the
    /// current field, `timerId` is a pre-1.5.0 field that may still exist in old shows.
    /// There's no single "migrate this show" pass upstream - compatibility is handled
    /// ad-hoc like this at each point of use, so that's what gets ported here too.
    pub fn timer_id(&self) -> Option<&str> {
        self.extra
            .get("timer")
            .and_then(|t| t.get("id"))
            .and_then(|v| v.as_str())
            .or_else(|| self.extra.get("timerId").and_then(|v| v.as_str()))
    }
}

//! Task #15: `Overlay`/`Template`, the data behind two of the four "drawer basics" tabs.
//! Confirmed against the real `overlays.json`/`templates.json` on this machine: both files
//! are a `{ id: entry }` map where every entry has the identical shape - `name`, `color`,
//! `category`, and `items: Vec<Item>` (literally the same `Item` struct a Show's slides
//! use, e.g. the real "Watermark" overlay is just a styled text `Item`). Since the real
//! app treats them as two conceptually distinct collections despite the identical JSON
//! shape, `Overlay`/`Template` stay separate type aliases rather than one shared name -
//! but there's genuinely only one struct to maintain.

use crate::{Extra, Item};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DrawerCollectionEntry {
    pub name: String,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub items: Vec<Item>,
    #[serde(flatten)]
    pub extra: Extra,
}

pub type Overlay = DrawerCollectionEntry;
pub type Template = DrawerCollectionEntry;
pub type Overlays = HashMap<String, Overlay>;
pub type Templates = HashMap<String, Template>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_real_watermark_overlay_shape() {
        let raw = serde_json::json!({
            "name": "Watermark",
            "color": "#F0008C",
            "category": "notice",
            "items": [{
                "style": "top:870px;left:1248px;height:170px;width:630px;",
                "align": "align-items:flex-end;",
                "lines": [{
                    "align": "text-align: right;",
                    "text": [{ "value": "FreeShow", "style": "font-size:50px;font-weight:bold;color:#F0008C;" }]
                }]
            }]
        });
        let overlay: Overlay = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(overlay.name, "Watermark");
        assert_eq!(overlay.items.len(), 1);
        assert_eq!(
            overlay.items[0].lines.as_ref().unwrap()[0].text[0].value,
            "FreeShow"
        );
        assert_eq!(serde_json::to_value(&overlay).unwrap(), raw);
    }

    #[test]
    fn null_color_and_category_round_trip() {
        let raw =
            serde_json::json!({ "name": "Metadata", "color": null, "category": null, "items": [] });
        let template: Template = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(template.color, None);
        assert_eq!(serde_json::to_value(&template).unwrap(), raw);
    }

    #[test]
    fn unmodeled_entry_fields_round_trip_through_extra() {
        let raw = serde_json::json!({ "name": "Clock", "color": "dodgerblue", "category": "visuals", "items": [], "someFutureField": true });
        let overlay: Overlay = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(
            overlay.extra.get("someFutureField"),
            Some(&serde_json::json!(true))
        );
        assert_eq!(serde_json::to_value(&overlay).unwrap(), raw);
    }
}

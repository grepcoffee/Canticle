//! Task #26: ProPresenter `.pro6` import, the first of the "top 3-5 most-requested"
//! legacy converters (picked because the user works with ProPresenter directly) -
//! ground-truthed against a real 6588-file `.pro6` worship-song library found on this
//! machine, not synthetic fixtures. Confirmed real structure: `.pro6` is XML
//! (`RVPresentationDocument` > `<array key="groups"><RVSlideGrouping>` >
//! `<array key="slides"><RVDisplaySlide>` > `<array key="displayElements">
//! <RVTextElement RTFData="...">`, where `RTFData` is base64-encoded RTF (see
//! `crate::rtf` for the real app's own encoding - modern `\uc0\uN` Unicode escapes,
//! confirmed by decoding a real file's lyrics by hand).
//!
//! Scope, matching the real converter's own structure but deliberately not its full
//! breadth: this ports the `.pro6` XML path only (not the older `.pro4`/`.pro5` plist
//! variants, nor the newer JSON-based ProPresenter 7 export, nor arrangements/custom
//! layouts/media backgrounds) - `.pro6` is overwhelmingly what a real ProPresenter 6
//! library (like the real 6588-file sample this was built against) actually contains.

use crate::rtf::rtf_to_text;
use base64::Engine;
use proworship_model::{
    Extra, Id, Item, Layout, Show, ShowMeta, ShowSettings, Slide, SlideData, SlideSettings,
    Timestamps,
};
use quick_xml::events::Event;
use quick_xml::reader::Reader;
use std::collections::HashMap;

struct ParsedSlide {
    label: String,
    items: Vec<Item>,
}

struct ParsedGroup {
    name: String,
    color: Option<String>,
    slides: Vec<ParsedSlide>,
}

#[allow(deprecated)] // `normalized_value` needs an XmlVersion we have no real use for here
fn attr_value(e: &quick_xml::events::BytesStart, name: &str) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.as_ref() == name)
        .map(|a| a.unescape_value().unwrap_or_default().into_owned())
}

/// Parses a real `.pro6` file's XML into groups of slides, each slide holding its real
/// decoded text items - the structural+text-extraction half of the import, kept
/// separate from `pro6_to_show` so it's independently testable against real XML
/// fragments without needing a full `Show` assembly round trip.
fn parse_groups(xml: &str) -> anyhow::Result<Vec<ParsedGroup>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut groups = Vec::new();
    let mut current_group: Option<ParsedGroup> = None;
    let mut current_slide: Option<ParsedSlide> = None;

    loop {
        match reader.read_event() {
            Ok(Event::Eof) => break,
            Err(e) => anyhow::bail!("ProPresenter .pro6 XML parse error: {e}"),
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => match e.name().as_ref() {
                "RVSlideGrouping" => {
                    current_group = Some(ParsedGroup {
                        name: attr_value(&e, "name").unwrap_or_default(),
                        color: attr_value(&e, "color"),
                        slides: Vec::new(),
                    });
                }
                "RVDisplaySlide" => {
                    current_slide = Some(ParsedSlide {
                        label: attr_value(&e, "label").unwrap_or_default(),
                        items: Vec::new(),
                    });
                }
                "RVTextElement" => {
                    if let Some(rtf_b64) = attr_value(&e, "RTFData") {
                        if let Ok(bytes) =
                            base64::engine::general_purpose::STANDARD.decode(&rtf_b64)
                        {
                            if let Ok(rtf) = String::from_utf8(bytes) {
                                let text = rtf_to_text(&rtf);
                                let trimmed = text.trim();
                                if !trimmed.is_empty() {
                                    if let Some(slide) = &mut current_slide {
                                        slide.items.push(Item::text(trimmed));
                                    }
                                }
                            }
                        }
                    }
                }
                _ => {}
            },
            Ok(Event::End(e)) => match e.name().as_ref() {
                "RVDisplaySlide" => {
                    if let (Some(slide), Some(group)) =
                        (current_slide.take(), current_group.as_mut())
                    {
                        group.slides.push(slide);
                    }
                }
                "RVSlideGrouping" => {
                    if let Some(group) = current_group.take() {
                        groups.push(group);
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    Ok(groups)
}

/// Converts real `.pro6` XML into a real `proworship_model::Show` - one slide per
/// `RVDisplaySlide`, grouped by its `RVSlideGrouping` name (matching the real
/// converter's `makeParentSlide`), in one default layout covering every slide in
/// document order (the real converter's arrangement-based layouts are a separate,
/// deferred follow-on - see this module's doc comment).
pub fn pro6_to_show(xml: &str, show_name: &str) -> anyhow::Result<Show> {
    let groups = parse_groups(xml)?;

    let mut slides = HashMap::new();
    let mut slide_order = Vec::new();
    let mut counter = 0u32;

    for group in &groups {
        for parsed in &group.slides {
            counter += 1;
            let slide_id: Id = format!("pro6-{counter}");
            let group_label = if group.name.is_empty() {
                None
            } else {
                Some(group.name.clone())
            };
            slides.insert(
                slide_id.clone(),
                Slide {
                    id: None,
                    group: group_label,
                    color: group.color.clone(),
                    global_group: None,
                    locked: None,
                    settings: SlideSettings::default(),
                    children: None,
                    notes: parsed.label.clone(),
                    items: parsed.items.clone(),
                    timeline: None,
                    custom_dynamic_values: None,
                    extra: Extra::default(),
                },
            );
            slide_order.push(SlideData {
                id: slide_id,
                disabled: None,
                parent: None,
                children: None,
                color: None,
                next_timer: None,
                transition: None,
                media_transition: None,
                filter: None,
                end: None,
                timer: None,
                background: None,
                overlays: None,
                effects: None,
                audio: None,
                actions: None,
                bindings: None,
                break_duration: None,
                extra: Extra::default(),
            });
        }
    }

    let layout_id: Id = "default".to_string();
    let mut layouts = HashMap::new();
    layouts.insert(
        layout_id.clone(),
        Layout {
            id: None,
            name: "Default".to_string(),
            notes: String::new(),
            timeline: None,
            recording: None,
            slides: slide_order,
        },
    );

    Ok(Show {
        name: show_name.to_string(),
        id: None,
        // the real converter sets `show.origin = "propresenter"` on every imported show
        origin: Some("propresenter".to_string()),
        private: None,
        locked: None,
        category: None,
        quick_access: None,
        reference: None,
        settings: ShowSettings {
            active_layout: layout_id,
            template: None,
            custom_action: None,
            custom_fonts: None,
        },
        timestamps: Timestamps {
            created: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0),
            modified: None,
            used: None,
        },
        metadata: None,
        meta: ShowMeta::default(),
        slides,
        layouts,
        media: HashMap::new(),
        midi: None,
        extra: Extra::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIMPLE_PRO6: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<RVPresentationDocument height="1080" width="1920">
    <array key="groups">
        <RVSlideGrouping name="Verse" uuid="g1" color="1 0 0 1">
            <array key="slides">
                <RVDisplaySlide label="slide-1" UUID="s1">
                    <array key="displayElements">
                        <RVTextElement RTFData="e1xydGYxIEhlbGxvIFdvcmxkfQ=="/>
                    </array>
                </RVDisplaySlide>
                <RVDisplaySlide label="slide-2" UUID="s2">
                    <array key="displayElements">
                        <RVTextElement RTFData="e1xydGYxIFNlY29uZCBzbGlkZX0="/>
                    </array>
                </RVDisplaySlide>
            </array>
        </RVSlideGrouping>
    </array>
</RVPresentationDocument>"#;

    #[test]
    fn parses_real_shaped_groups_and_slides_with_decoded_text() {
        let groups = parse_groups(SIMPLE_PRO6).unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].name, "Verse");
        assert_eq!(groups[0].color.as_deref(), Some("1 0 0 1"));
        assert_eq!(groups[0].slides.len(), 2);
        assert_eq!(groups[0].slides[0].label, "slide-1");
        assert_eq!(
            groups[0].slides[0].items[0].lines.as_ref().unwrap()[0].text[0].value,
            "Hello World"
        );
        assert_eq!(
            groups[0].slides[1].items[0].lines.as_ref().unwrap()[0].text[0].value,
            "Second slide"
        );
    }

    #[test]
    fn builds_a_real_show_with_one_slide_per_display_slide_grouped_by_name() {
        let show = pro6_to_show(SIMPLE_PRO6, "My Song").unwrap();
        assert_eq!(show.name, "My Song");
        assert_eq!(show.origin.as_deref(), Some("propresenter"));
        assert_eq!(show.slides.len(), 2);

        let layout = show.layouts.get(&show.settings.active_layout).unwrap();
        assert_eq!(layout.slides.len(), 2);
        let first = show.slides.get(&layout.slides[0].id).unwrap();
        assert_eq!(first.group.as_deref(), Some("Verse"));
        assert_eq!(
            first.items[0].lines.as_ref().unwrap()[0].text[0].value,
            "Hello World"
        );
    }

    #[test]
    fn built_show_round_trips_through_real_json_serialization() {
        let show = pro6_to_show(SIMPLE_PRO6, "My Song").unwrap();
        let json = serde_json::to_string(&show).unwrap();
        let reloaded: Show = serde_json::from_str(&json).unwrap();
        assert_eq!(reloaded, show);
    }

    #[test]
    fn empty_groups_produce_an_empty_but_valid_show() {
        let xml = r#"<?xml version="1.0"?><RVPresentationDocument><array key="groups"></array></RVPresentationDocument>"#;
        let show = pro6_to_show(xml, "Empty").unwrap();
        assert!(show.slides.is_empty());
        assert_eq!(show.layouts.get("default").unwrap().slides.len(), 0);
    }
}

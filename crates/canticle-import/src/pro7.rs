//! ProPresenter 7 `.pro` song import.
//!
//! A `.pro` file is a Protocol Buffer `Presentation` message. Field numbers below
//! follow the public MIT-licensed reverse-engineered schema
//! (greyshirtguy/ProPresenter7-Proto) and the structure of a real PP7 song:
//! name at 3, arrangements at 11, cue groups at 12, cues at 13. Lyric RTF lives
//! on slide text elements. No ProPresenter code or assets are included.

use std::collections::{HashMap, HashSet};

use anyhow::{bail, ensure, Context, Result};
use canticle_model::{
    Extra, Id, Item, Layout, Show, ShowMeta, ShowSettings, Slide, SlideData, Timestamps,
};

use crate::protobuf::{as_bytes, as_f32, as_f64, as_str, as_u32, Reader, WireValue};
use crate::rtf::{rtf_to_text, windows_1252_to_char};
use crate::show_builder::TEXT_BOX;

const CANVAS_WIDTH: f64 = 1920.0;
const CANVAS_HEIGHT: f64 = 1080.0;
const BOX_LEFT: f64 = 50.0;
const BOX_TOP: f64 = 120.0;
const BOX_WIDTH: f64 = 1820.0;
const BOX_HEIGHT: f64 = 840.0;
const MAX_LAYOUT_ENTRIES: usize = 10_000;
/// Group references followed across all arrangements, empty groups included.
const MAX_ARRANGEMENT_GROUP_VISITS: usize = 10_000;
/// Group names and slide notes longer than this are truncated.
const MAX_LABEL_CHARS: usize = 1_024;

#[derive(Clone, Copy)]
struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

struct ParsedText {
    text: String,
    bounds: Option<Rect>,
}

struct ParsedCue {
    uuid: String,
    texts: Vec<ParsedText>,
    notes: String,
    slide_size: Option<(f64, f64)>,
}

struct ParsedGroup {
    uuid: String,
    name: String,
    color: Option<String>,
    cue_ids: Vec<String>,
}

struct ParsedArrangement {
    uuid: String,
    name: String,
    group_ids: Vec<String>,
}

struct ParsedPresentation {
    name: String,
    selected_arrangement: Option<String>,
    arrangements: Vec<ParsedArrangement>,
    groups: Vec<ParsedGroup>,
    cues: Vec<ParsedCue>,
    meta: ShowMeta,
}

/// Converts a ProPresenter 7 `.pro` file into a `Show`.
pub fn pro_to_show(bytes: &[u8], show_name: &str) -> Result<Show> {
    let parsed = parse_presentation(bytes)?;
    build_show(parsed, show_name)
}

/// True when `bytes` look like a protobuf payload rather than ChordPro or XML text.
///
/// Only the top-level structure is checked. Import limits and nested problems are
/// left to [`pro_to_show`], so a real presentation that breaks one reports why.
pub fn looks_like_pro7(bytes: &[u8]) -> bool {
    if std::str::from_utf8(bytes).is_ok_and(|text| {
        !text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    }) {
        return false;
    }
    let mut reader = Reader::for_detection(bytes);
    let mut saw_presentation_field = false;
    loop {
        match reader.next_field() {
            Ok(Some((3 | 11 | 12 | 13, value))) => {
                saw_presentation_field |= as_bytes(value).is_some();
            }
            Ok(Some(_)) => {}
            Ok(None) => return saw_presentation_field,
            Err(_) => return false,
        }
    }
}

fn parse_presentation(bytes: &[u8]) -> Result<ParsedPresentation> {
    let mut reader = Reader::new(bytes)?;
    let mut parsed = ParsedPresentation {
        name: String::new(),
        selected_arrangement: None,
        arrangements: Vec::new(),
        groups: Vec::new(),
        cues: Vec::new(),
        meta: ShowMeta::default(),
    };
    let mut saw_presentation_field = false;
    while let Some((field, value)) = reader.next_field()? {
        match (field, value) {
            (3, value) => {
                if let Some(name) = as_str(value)? {
                    parsed.name = name.to_owned();
                    saw_presentation_field = true;
                }
            }
            (10, value) => {
                parsed.selected_arrangement = uuid_string(&reader, value)?;
            }
            (11, value) => {
                if let Some(bytes) = as_bytes(value) {
                    parsed.arrangements.push(parse_arrangement(&reader, bytes)?);
                    saw_presentation_field = true;
                }
            }
            (12, value) => {
                if let Some(bytes) = as_bytes(value) {
                    parsed.groups.push(parse_cue_group(&reader, bytes)?);
                    saw_presentation_field = true;
                }
            }
            (13, value) => {
                if let Some(bytes) = as_bytes(value) {
                    parsed.cues.push(parse_cue(&reader, bytes)?);
                    saw_presentation_field = true;
                }
            }
            (14, value) => {
                if let Some(bytes) = as_bytes(value) {
                    parsed.meta = parse_ccli(&reader, bytes)?;
                }
            }
            (22, value) => {
                if let Some(key) = as_str(value)? {
                    let key = key.trim();
                    if !key.is_empty() {
                        parsed.meta.key = Some(key.to_owned());
                    }
                }
            }
            _ => {}
        }
    }
    if !saw_presentation_field {
        bail!("This file is not a readable ProPresenter 7 presentation");
    }
    Ok(parsed)
}

fn parse_arrangement(parent: &Reader<'_>, bytes: &[u8]) -> Result<ParsedArrangement> {
    let mut reader = parent.nested(bytes)?;
    let mut arrangement = ParsedArrangement {
        uuid: String::new(),
        name: String::new(),
        group_ids: Vec::new(),
    };
    while let Some((field, value)) = reader.next_field()? {
        match field {
            1 => arrangement.uuid = uuid_string(&reader, value)?.unwrap_or_default(),
            2 => {
                if let Some(name) = as_str(value)? {
                    arrangement.name = name.to_owned();
                }
            }
            3 => {
                if let Some(uuid) = uuid_string(&reader, value)? {
                    arrangement.group_ids.push(uuid);
                }
            }
            _ => {}
        }
    }
    Ok(arrangement)
}

fn parse_cue_group(parent: &Reader<'_>, bytes: &[u8]) -> Result<ParsedGroup> {
    let mut reader = parent.nested(bytes)?;
    let mut group = ParsedGroup {
        uuid: String::new(),
        name: String::new(),
        color: None,
        cue_ids: Vec::new(),
    };
    while let Some((field, value)) = reader.next_field()? {
        match field {
            1 => {
                if let Some(bytes) = as_bytes(value) {
                    let (uuid, name, color) = parse_group(&reader, bytes)?;
                    group.uuid = uuid;
                    group.name = name;
                    group.color = color;
                }
            }
            2 => {
                if let Some(uuid) = uuid_string(&reader, value)? {
                    group.cue_ids.push(uuid);
                }
            }
            _ => {}
        }
    }
    Ok(group)
}

fn parse_group(parent: &Reader<'_>, bytes: &[u8]) -> Result<(String, String, Option<String>)> {
    let mut reader = parent.nested(bytes)?;
    let mut uuid = String::new();
    let mut name = String::new();
    let mut color = None;
    while let Some((field, value)) = reader.next_field()? {
        match field {
            1 => uuid = uuid_string(&reader, value)?.unwrap_or_default(),
            2 => {
                if let Some(text) = as_str(value)? {
                    name = capped_label(text);
                }
            }
            3 => {
                if let Some(bytes) = as_bytes(value) {
                    color = parse_color(&reader, bytes)?;
                }
            }
            _ => {}
        }
    }
    Ok((uuid, name, color))
}

fn parse_color(parent: &Reader<'_>, bytes: &[u8]) -> Result<Option<String>> {
    let mut reader = parent.nested(bytes)?;
    let mut red = 0.0f32;
    let mut green = 0.0f32;
    let mut blue = 0.0f32;
    let mut saw = false;
    while let Some((field, value)) = reader.next_field()? {
        if let Some(component) = as_f32(value) {
            saw = true;
            match field {
                1 => red = component,
                2 => green = component,
                3 => blue = component,
                _ => {}
            }
        }
    }
    Ok(saw.then(|| rgb_hex(red, green, blue)))
}

fn rgb_hex(red: f32, green: f32, blue: f32) -> String {
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        channel(red),
        channel(green),
        channel(blue)
    )
}

fn parse_cue(parent: &Reader<'_>, bytes: &[u8]) -> Result<ParsedCue> {
    let mut reader = parent.nested(bytes)?;
    let mut cue = ParsedCue {
        uuid: String::new(),
        texts: Vec::new(),
        notes: String::new(),
        slide_size: None,
    };
    while let Some((field, value)) = reader.next_field()? {
        match field {
            1 => cue.uuid = uuid_string(&reader, value)?.unwrap_or_default(),
            10 => {
                if let Some(bytes) = as_bytes(value) {
                    parse_action(&reader, bytes, &mut cue)?;
                }
            }
            _ => {}
        }
    }
    Ok(cue)
}

fn parse_action(parent: &Reader<'_>, bytes: &[u8], cue: &mut ParsedCue) -> Result<()> {
    let mut reader = parent.nested(bytes)?;
    while let Some((field, value)) = reader.next_field()? {
        if field == 23 {
            if let Some(bytes) = as_bytes(value) {
                parse_slide_action(&reader, bytes, cue)?;
            }
        }
    }
    Ok(())
}

fn parse_slide_action(parent: &Reader<'_>, bytes: &[u8], cue: &mut ParsedCue) -> Result<()> {
    let mut reader = parent.nested(bytes)?;
    while let Some((field, value)) = reader.next_field()? {
        if field == 2 {
            if let Some(bytes) = as_bytes(value) {
                parse_presentation_slide(&reader, bytes, cue)?;
            }
        }
    }
    Ok(())
}

fn parse_presentation_slide(parent: &Reader<'_>, bytes: &[u8], cue: &mut ParsedCue) -> Result<()> {
    let mut reader = parent.nested(bytes)?;
    while let Some((field, value)) = reader.next_field()? {
        match field {
            1 => {
                if let Some(bytes) = as_bytes(value) {
                    parse_base_slide(&reader, bytes, cue)?;
                }
            }
            // Field 2 is notes in the published schema. Field 4 was also present
            // on the observed sample; keep either when it carries RTF.
            2 | 4 => {
                if let Some(bytes) = as_bytes(value) {
                    if let Some(notes) = notes_from_message(&reader, bytes)? {
                        if cue.notes.is_empty() {
                            cue.notes = capped_label(&notes);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn notes_from_message(parent: &Reader<'_>, bytes: &[u8]) -> Result<Option<String>> {
    if let Some(text) = rtf_bytes_to_text(bytes) {
        return Ok(Some(text));
    }
    let mut reader = parent.nested(bytes)?;
    while let Some((field, value)) = reader.next_field()? {
        if field == 1 {
            if let Some(payload) = as_bytes(value) {
                if let Some(text) = rtf_bytes_to_text(payload) {
                    return Ok(Some(text));
                }
            }
        }
    }
    Ok(None)
}

fn parse_base_slide(parent: &Reader<'_>, bytes: &[u8], cue: &mut ParsedCue) -> Result<()> {
    let mut reader = parent.nested(bytes)?;
    while let Some((field, value)) = reader.next_field()? {
        match field {
            1 => {
                if let Some(bytes) = as_bytes(value) {
                    parse_slide_element(&reader, bytes, cue)?;
                }
            }
            6 => {
                if let Some(bytes) = as_bytes(value) {
                    cue.slide_size = parse_size(&reader, bytes)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn parse_slide_element(parent: &Reader<'_>, bytes: &[u8], cue: &mut ParsedCue) -> Result<()> {
    let mut reader = parent.nested(bytes)?;
    while let Some((field, value)) = reader.next_field()? {
        if field == 1 {
            if let Some(bytes) = as_bytes(value) {
                parse_graphics_element(&reader, bytes, cue)?;
            }
        }
    }
    Ok(())
}

fn parse_graphics_element(parent: &Reader<'_>, bytes: &[u8], cue: &mut ParsedCue) -> Result<()> {
    let mut reader = parent.nested(bytes)?;
    let mut hidden = false;
    let mut bounds = None;
    let mut texts = Vec::new();
    while let Some((field, value)) = reader.next_field()? {
        match field {
            3 => {
                if let Some(bytes) = as_bytes(value) {
                    bounds = parse_rect(&reader, bytes)?;
                }
            }
            13 => {
                if let Some(bytes) = as_bytes(value) {
                    if let Some(text) = parse_text_element(&reader, bytes)? {
                        texts.push(text);
                    }
                }
            }
            16 => hidden = as_u32(value) == Some(1),
            _ => {}
        }
    }
    if !hidden {
        for text in texts {
            cue.texts.push(ParsedText { text, bounds });
        }
    }
    Ok(())
}

fn parse_rect(parent: &Reader<'_>, bytes: &[u8]) -> Result<Option<Rect>> {
    let mut reader = parent.nested(bytes)?;
    let mut x = 0.0;
    let mut y = 0.0;
    let mut width = 0.0;
    let mut height = 0.0;
    let mut saw_size = false;
    while let Some((field, value)) = reader.next_field()? {
        match field {
            1 => {
                if let Some(bytes) = as_bytes(value) {
                    if let Some((px, py)) = parse_point(&reader, bytes)? {
                        x = px;
                        y = py;
                    }
                }
            }
            2 => {
                if let Some(bytes) = as_bytes(value) {
                    if let Some((w, h)) = parse_size(&reader, bytes)? {
                        width = w;
                        height = h;
                        saw_size = true;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(reliable_rect(x, y, width, height).filter(|_| saw_size))
}

fn parse_point(parent: &Reader<'_>, bytes: &[u8]) -> Result<Option<(f64, f64)>> {
    let mut reader = parent.nested(bytes)?;
    let mut x = 0.0;
    let mut y = 0.0;
    while let Some((field, value)) = reader.next_field()? {
        // Non-finite values are kept so `reliable_rect` rejects the whole box.
        if let Some(component) = as_f64(value) {
            match field {
                1 => x = component,
                2 => y = component,
                _ => {}
            }
        }
    }
    Ok(Some((x, y)))
}

fn parse_size(parent: &Reader<'_>, bytes: &[u8]) -> Result<Option<(f64, f64)>> {
    let mut reader = parent.nested(bytes)?;
    let mut width = 0.0;
    let mut height = 0.0;
    let mut saw = false;
    while let Some((field, value)) = reader.next_field()? {
        if let Some(component) = as_f64(value).filter(|value| value.is_finite()) {
            saw = true;
            match field {
                1 => width = component,
                2 => height = component,
                _ => {}
            }
        }
    }
    Ok((saw && width > 0.0 && height > 0.0).then_some((width, height)))
}

fn reliable_rect(x: f64, y: f64, width: f64, height: f64) -> Option<Rect> {
    [x, y, width, height]
        .iter()
        .all(|value| value.is_finite())
        .then_some(())
        .filter(|_| width > 0.0 && height > 0.0)
        .map(|_| Rect {
            x,
            y,
            width,
            height,
        })
}

fn parse_text_element(parent: &Reader<'_>, bytes: &[u8]) -> Result<Option<String>> {
    let mut reader = parent.nested(bytes)?;
    while let Some((field, value)) = reader.next_field()? {
        if field == 5 {
            if let Some(bytes) = as_bytes(value) {
                return Ok(rtf_bytes_to_text(bytes));
            }
        }
    }
    Ok(None)
}

fn parse_ccli(parent: &Reader<'_>, bytes: &[u8]) -> Result<ShowMeta> {
    let mut reader = parent.nested(bytes)?;
    let mut meta = ShowMeta::default();
    while let Some((field, value)) = reader.next_field()? {
        match field {
            1 => meta.author = nonempty_str(value)?,
            3 => meta.title = nonempty_str(value)?,
            4 => meta.publisher = nonempty_str(value)?,
            5 => {
                if let Some(year) = as_u32(value).filter(|year| *year != 0) {
                    meta.year = Some(year.to_string());
                }
            }
            6 => {
                if let Some(number) = as_u32(value).filter(|number| *number != 0) {
                    meta.ccli = Some(number.to_string());
                }
            }
            _ => {}
        }
    }
    Ok(meta)
}

fn nonempty_str(value: WireValue<'_>) -> Result<Option<String>> {
    Ok(as_str(value)?
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(ToOwned::to_owned))
}

fn uuid_string(parent: &Reader<'_>, value: WireValue<'_>) -> Result<Option<String>> {
    let Some(bytes) = as_bytes(value) else {
        return Ok(None);
    };
    if let Ok(text) = std::str::from_utf8(bytes) {
        if text.len() == 36 && text.as_bytes().iter().filter(|b| **b == b'-').count() == 4 {
            return Ok(Some(text.to_owned()));
        }
    }
    let mut reader = parent.nested(bytes)?;
    while let Some((field, value)) = reader.next_field()? {
        if field == 1 {
            if let Some(text) = as_str(value)? {
                return Ok(Some(text.to_owned()));
            }
        }
    }
    Ok(None)
}

fn capped_label(text: &str) -> String {
    text.chars().take(MAX_LABEL_CHARS).collect()
}

fn rtf_bytes_to_text(bytes: &[u8]) -> Option<String> {
    let rtf = match std::str::from_utf8(bytes) {
        Ok(text) => std::borrow::Cow::Borrowed(text),
        Err(_) => {
            std::borrow::Cow::Owned(bytes.iter().copied().map(windows_1252_to_char).collect())
        }
    };
    let trimmed = rtf.trim_start_matches('\u{feff}').trim_start();
    if !trimmed.starts_with("{\\rtf") {
        return None;
    }
    let text = rtf_to_text(trimmed);
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn build_show(parsed: ParsedPresentation, fallback_name: &str) -> Result<Show> {
    let mut cues: HashMap<String, ParsedCue> = HashMap::new();
    let mut cue_order = Vec::new();
    for cue in parsed.cues {
        if cue.uuid.is_empty() {
            let synthetic = format!("anon-{}", cue_order.len() + 1);
            cue_order.push(synthetic.clone());
            cues.insert(synthetic, cue);
        } else if !cues.contains_key(&cue.uuid) {
            cue_order.push(cue.uuid.clone());
            cues.insert(cue.uuid.clone(), cue);
        }
    }

    let mut grouped = HashSet::new();
    for group in &parsed.groups {
        grouped.extend(group.cue_ids.iter().cloned());
    }

    let groups_by_id: HashMap<&str, &ParsedGroup> = parsed
        .groups
        .iter()
        .filter(|group| !group.uuid.is_empty())
        .map(|group| (group.uuid.as_str(), group))
        .collect();

    let (slides, cue_slides, master_order) =
        slides_in_group_order(&parsed.groups, &cues, &cue_order, &grouped)?;
    let mut layout_entries = master_order.len();
    ensure_layout_cap(layout_entries)?;
    let mut layouts = HashMap::new();
    layouts.insert(
        "default".to_string(),
        layout_from_ids("Default", &master_order),
    );

    // Resolve each group's cue ids once, dropping missing ones, so repeated
    // references in arrangements cost only the slides they actually add.
    let group_slides: HashMap<&str, Vec<&Id>> = groups_by_id
        .iter()
        .map(|(uuid, group)| {
            let ids = group.cue_ids.iter().filter_map(|id| cue_slides.get(id));
            (*uuid, ids.collect())
        })
        .collect();

    let mut group_visits = 0usize;
    // Next suffix to try for each arrangement ID that is already taken.
    let mut suffixes: HashMap<String, usize> = HashMap::new();
    let mut active = "default".to_string();
    for (index, arrangement) in parsed.arrangements.iter().enumerate() {
        let mut order = Vec::new();
        let mut known_group = false;
        for id in &arrangement.group_ids {
            let Some(ids) = group_slides.get(id.as_str()) else {
                continue;
            };
            known_group = true;
            group_visits += 1;
            ensure!(
                group_visits <= MAX_ARRANGEMENT_GROUP_VISITS,
                "ProPresenter 7 file has more than {MAX_ARRANGEMENT_GROUP_VISITS} arrangement groups"
            );
            order.extend(ids.iter().map(|id| (*id).clone()));
            ensure_layout_cap(layout_entries.saturating_add(order.len()))?;
        }
        if !known_group {
            continue;
        }
        let base_id = if arrangement.uuid.is_empty() {
            format!("arrangement-{}", index + 1)
        } else {
            arrangement.uuid.clone()
        };
        // IDs come from the file and may repeat or claim the master "default" layout.
        let mut layout_id = base_id.clone();
        while layouts.contains_key(&layout_id) {
            let suffix = suffixes.entry(base_id.clone()).or_insert(2);
            layout_id = format!("{base_id}-{suffix}");
            *suffix += 1;
        }
        let name = if arrangement.name.trim().is_empty() {
            format!("Arrangement {}", index + 1)
        } else {
            arrangement.name.clone()
        };
        layout_entries = layout_entries.saturating_add(order.len());
        // The first arrangement with the selected ID wins.
        if active == "default"
            && parsed.selected_arrangement.as_deref() == Some(arrangement.uuid.as_str())
        {
            active = layout_id.clone();
        }
        layouts.insert(layout_id, layout_from_ids(&name, &order));
    }

    let name = if parsed.name.trim().is_empty() {
        fallback_name.to_string()
    } else {
        parsed.name
    };
    let mut meta = parsed.meta;
    if meta.title.is_none() {
        meta.title = Some(name.clone());
    }

    Ok(Show {
        name,
        id: None,
        origin: Some("propresenter".to_string()),
        private: None,
        locked: None,
        category: None,
        quick_access: None,
        reference: None,
        settings: ShowSettings {
            active_layout: active,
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
        meta,
        slides,
        layouts,
        media: HashMap::new(),
        midi: None,
        extra: Extra::default(),
    })
}

fn ensure_layout_cap(entries: usize) -> Result<()> {
    ensure!(
        entries <= MAX_LAYOUT_ENTRIES,
        "ProPresenter 7 file has more than {MAX_LAYOUT_ENTRIES} layout entries"
    );
    Ok(())
}

type OrderedSlides = (HashMap<Id, Slide>, HashMap<String, Id>, Vec<Id>);

fn slides_in_group_order(
    groups: &[ParsedGroup],
    cues: &HashMap<String, ParsedCue>,
    cue_order: &[String],
    grouped: &HashSet<String>,
) -> Result<OrderedSlides> {
    let mut slides = HashMap::new();
    let mut cue_slides: HashMap<String, Id> = HashMap::new();
    let mut order = Vec::new();
    let mut counter = 0u32;

    let mut emit = |cue_id: &str, group: Option<&ParsedGroup>| -> Result<()> {
        if cue_slides.contains_key(cue_id) {
            if let Some(id) = cue_slides.get(cue_id) {
                order.push(id.clone());
            }
            ensure_layout_cap(order.len())?;
            return Ok(());
        }
        let Some(cue) = cues.get(cue_id) else {
            return Ok(());
        };
        counter += 1;
        let slide_id: Id = format!("pro7-{counter}");
        slides.insert(slide_id.clone(), slide_from_cue(cue, group));
        cue_slides.insert(cue_id.to_owned(), slide_id.clone());
        order.push(slide_id);
        ensure_layout_cap(order.len())?;
        Ok(())
    };

    for group in groups {
        for cue_id in &group.cue_ids {
            emit(cue_id, Some(group))?;
        }
    }
    for cue_id in cue_order {
        if !grouped.contains(cue_id) {
            emit(cue_id, None)?;
        }
    }
    Ok((slides, cue_slides, order))
}

fn slide_from_cue(cue: &ParsedCue, group: Option<&ParsedGroup>) -> Slide {
    Slide {
        id: None,
        group: group.and_then(|group| {
            let name = group.name.trim();
            (!name.is_empty()).then(|| name.to_owned())
        }),
        color: group.and_then(|group| group.color.clone()),
        global_group: None,
        locked: None,
        settings: Default::default(),
        children: None,
        notes: cue.notes.clone(),
        items: items_from_cue(cue),
        timeline: None,
        custom_dynamic_values: None,
        extra: Extra::default(),
    }
}

fn items_from_cue(cue: &ParsedCue) -> Vec<Item> {
    // Element order is ProPresenter's stacking order, not reading order. Themes, output
    // languages and plain text all follow item order, so order placed boxes as seen.
    let mut texts: Vec<&ParsedText> = cue.texts.iter().collect();
    if texts.iter().all(|text| text.bounds.is_some()) {
        let slide_height = cue.slide_size.map_or(CANVAS_HEIGHT, |(_, height)| height);
        sort_in_reading_order(&mut texts, slide_height * SAME_ROW);
    }
    let boxes = layout_boxes(&texts, cue.slide_size);
    texts
        .iter()
        .zip(boxes)
        .map(|(text, style)| {
            let mut item = Item::text(&text.text);
            item.style = style;
            item
        })
        .collect()
}

/// Boxes whose tops differ by no more than this share of the slide height are one row.
const SAME_ROW: f64 = 0.02;

/// Top to bottom, and left to right within a row, so side-by-side boxes placed a few
/// pixels apart vertically still read in order. Every box must have bounds.
fn sort_in_reading_order(texts: &mut [&ParsedText], tolerance: f64) {
    let at = |text: &ParsedText| text.bounds.map_or((0.0, 0.0), |r| (r.x, r.y));
    texts.sort_by(|a, b| at(a).1.total_cmp(&at(b).1));
    let mut start = 0;
    while start < texts.len() {
        let top = at(texts[start]).1;
        let row = texts[start..]
            .iter()
            .take_while(|text| at(text).1 - top <= tolerance)
            .count()
            .max(1);
        texts[start..start + row].sort_by(|a, b| at(a).0.total_cmp(&at(b).0));
        start += row;
    }
}

fn layout_boxes(texts: &[&ParsedText], slide_size: Option<(f64, f64)>) -> Vec<String> {
    if texts.len() <= 1 {
        return vec![TEXT_BOX.to_string(); texts.len()];
    }
    if texts.iter().all(|text| text.bounds.is_some()) {
        let (slide_w, slide_h) = slide_size.unwrap_or((CANVAS_WIDTH, CANVAS_HEIGHT));
        if slide_w > 0.0 && slide_h > 0.0 {
            let scaled: Vec<Rect> = texts
                .iter()
                .filter_map(|text| text.bounds)
                .map(|bounds| Rect {
                    x: bounds.x * CANVAS_WIDTH / slide_w,
                    y: bounds.y * CANVAS_HEIGHT / slide_h,
                    width: bounds.width * CANVAS_WIDTH / slide_w,
                    height: bounds.height * CANVAS_HEIGHT / slide_h,
                })
                .collect();
            if scaled.len() == texts.len() && scaled.iter().all(on_canvas) {
                return scaled
                    .into_iter()
                    .map(|bounds| css_box(bounds.x, bounds.y, bounds.width, bounds.height))
                    .collect();
            }
        }
    }
    let count = texts.len() as f64;
    let height = BOX_HEIGHT / count;
    (0..texts.len())
        .map(|index| css_box(BOX_LEFT, BOX_TOP + index as f64 * height, BOX_WIDTH, height))
        .collect()
}

fn on_canvas(bounds: &Rect) -> bool {
    [bounds.x, bounds.y, bounds.width, bounds.height]
        .iter()
        .all(|value| value.is_finite())
        && bounds.width > 0.0
        && bounds.height > 0.0
        && bounds.x >= 0.0
        && bounds.y >= 0.0
        && bounds.x + bounds.width <= CANVAS_WIDTH
        && bounds.y + bounds.height <= CANVAS_HEIGHT
}

fn css_box(left: f64, top: f64, width: f64, height: f64) -> String {
    format!("left:{left}px;top:{top}px;width:{width}px;height:{height}px;")
}

fn layout_from_ids(name: &str, ids: &[Id]) -> Layout {
    Layout {
        id: None,
        name: name.to_string(),
        notes: String::new(),
        timeline: None,
        recording: None,
        slides: ids
            .iter()
            .map(|id| SlideData {
                id: id.clone(),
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
            })
            .collect(),
    }
}

/// Reads a `.pro` file from disk without modifying it.
pub fn read_pro_file(path: &std::path::Path, show_name: &str) -> Result<Show> {
    let bytes = std::fs::read(path)
        .with_context(|| format!("Could not read ProPresenter 7 file {}", path.display()))?;
    pro_to_show(&bytes, show_name)
}

#[cfg(test)]
pub(crate) mod fixtures {
    use crate::protobuf::{
        encode_bytes, encode_double, encode_float, encode_message, encode_string,
    };

    pub(crate) fn uuid(value: &str) -> Vec<u8> {
        let mut out = Vec::new();
        encode_string(1, value, &mut out);
        out
    }

    pub fn rtf(text: &str) -> Vec<u8> {
        format!("{{\\rtf1\\ansi\\uc0 {text}}}").into_bytes()
    }

    pub fn cocoa_rtf_malayalam() -> Vec<u8> {
        // Public-domain Malayalam: "God is love" as Cocoa \\uN escapes.
        br"{\rtf1\ansi\ansicpg1252\cocoartf2761\uc0 \u3366 \u3400 \u3381 \u3330  \u3384 \u3405 \u3368 \u3399 \u3385 \u3374 \u3390 \u3349 \u3393 \u3368 \u3405 \u3368 \u3393 }".to_vec()
    }

    fn color(red: f32, green: f32, blue: f32, alpha: f32) -> Vec<u8> {
        let mut out = Vec::new();
        if red != 0.0 {
            encode_float(1, red, &mut out);
        }
        encode_float(2, green, &mut out);
        encode_float(3, blue, &mut out);
        encode_float(4, alpha, &mut out);
        out
    }

    fn size(width: f64, height: f64) -> Vec<u8> {
        let mut out = Vec::new();
        encode_double(1, width, &mut out);
        encode_double(2, height, &mut out);
        out
    }

    fn rect(x: f64, y: f64, width: f64, height: f64) -> Vec<u8> {
        let mut origin = Vec::new();
        encode_double(1, x, &mut origin);
        encode_double(2, y, &mut origin);
        let mut out = Vec::new();
        encode_message(1, &origin, &mut out);
        encode_message(2, &size(width, height), &mut out);
        out
    }

    fn text_element(rtf: &[u8], bounds: Option<(f64, f64, f64, f64)>) -> Vec<u8> {
        let mut text = Vec::new();
        encode_bytes(5, rtf, &mut text);
        let mut element = Vec::new();
        if let Some((x, y, width, height)) = bounds {
            encode_message(3, &rect(x, y, width, height), &mut element);
        }
        encode_message(13, &text, &mut element);
        let mut slide_element = Vec::new();
        encode_message(1, &element, &mut slide_element);
        slide_element
    }

    pub(crate) fn cue(
        uuid_text: &str,
        name: &str,
        rtf_parts: &[&[u8]],
        notes: Option<&[u8]>,
        bounds: &[Option<(f64, f64, f64, f64)>],
        slide_size: Option<(f64, f64)>,
    ) -> Vec<u8> {
        let mut base = Vec::new();
        for (index, part) in rtf_parts.iter().enumerate() {
            encode_message(
                1,
                &text_element(part, bounds.get(index).copied().flatten()),
                &mut base,
            );
        }
        if let Some((width, height)) = slide_size {
            encode_message(6, &size(width, height), &mut base);
        }
        let mut presentation = Vec::new();
        encode_message(1, &base, &mut presentation);
        if let Some(notes) = notes {
            let mut notes_msg = Vec::new();
            encode_bytes(1, notes, &mut notes_msg);
            encode_message(2, &notes_msg, &mut presentation);
        }
        let mut slide = Vec::new();
        encode_message(2, &presentation, &mut slide);
        let mut action = Vec::new();
        encode_message(23, &slide, &mut action);
        let mut cue = Vec::new();
        encode_message(1, &uuid(uuid_text), &mut cue);
        encode_string(2, name, &mut cue);
        encode_message(10, &action, &mut cue);
        cue
    }

    pub(crate) fn group(
        uuid_text: &str,
        name: &str,
        cue_ids: &[&str],
        color_rgb: (f32, f32, f32),
    ) -> Vec<u8> {
        let mut group = Vec::new();
        encode_message(1, &uuid(uuid_text), &mut group);
        encode_string(2, name, &mut group);
        encode_message(
            3,
            &color(color_rgb.0, color_rgb.1, color_rgb.2, 1.0),
            &mut group,
        );
        let mut cue_group = Vec::new();
        encode_message(1, &group, &mut cue_group);
        for cue_id in cue_ids {
            encode_message(2, &uuid(cue_id), &mut cue_group);
        }
        cue_group
    }

    pub fn sample_song() -> Vec<u8> {
        let verse_rtf = rtf("Amazing grace, how sweet the sound");
        let chorus_a = rtf("Praise God from whom all blessings flow");
        let chorus_b = rtf("All creatures here below");
        let orphan_rtf = cocoa_rtf_malayalam();
        let notes = rtf("Public domain notes");

        let mut out = Vec::new();
        encode_string(3, "Amazing Grace", &mut out);
        encode_message(
            12,
            &group(
                "11111111-1111-1111-1111-111111111111",
                "Verse 1",
                &["aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"],
                (0.0, 0.5, 0.8),
            ),
            &mut out,
        );
        encode_message(
            12,
            &group(
                "22222222-2222-2222-2222-222222222222",
                "Chorus",
                &["bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb"],
                (0.2, 0.0, 0.0),
            ),
            &mut out,
        );
        // Cue field order is deliberately the reverse of group order.
        encode_message(
            13,
            &cue(
                "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb",
                "Slide 8",
                &[&chorus_a, &chorus_b],
                Some(&notes),
                &[
                    Some((100.0, 140.0, 1720.0, 380.0)),
                    Some((100.0, 540.0, 1720.0, 380.0)),
                ],
                Some((1920.0, 1080.0)),
            ),
            &mut out,
        );
        encode_message(
            13,
            &cue(
                "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
                "Slide 1",
                &[&verse_rtf],
                None,
                &[],
                None,
            ),
            &mut out,
        );
        encode_message(
            13,
            &cue(
                "cccccccc-cccc-cccc-cccc-cccccccccccc",
                "Slide 28",
                &[&orphan_rtf],
                None,
                &[],
                None,
            ),
            &mut out,
        );
        out
    }

    pub fn arranged_song() -> Vec<u8> {
        let mut out = sample_song();
        encode_message(10, &uuid("dddddddd-dddd-dddd-dddd-dddddddddddd"), &mut out);
        let mut arrangement = Vec::new();
        encode_message(
            1,
            &uuid("dddddddd-dddd-dddd-dddd-dddddddddddd"),
            &mut arrangement,
        );
        encode_string(2, "Sunday", &mut arrangement);
        encode_message(
            3,
            &uuid("22222222-2222-2222-2222-222222222222"),
            &mut arrangement,
        );
        encode_message(
            3,
            &uuid("11111111-1111-1111-1111-111111111111"),
            &mut arrangement,
        );
        encode_message(
            3,
            &uuid("22222222-2222-2222-2222-222222222222"),
            &mut arrangement,
        );
        encode_message(11, &arrangement, &mut out);
        out
    }

    pub fn stacked_song() -> Vec<u8> {
        let first = rtf("Praise God from whom all blessings flow");
        let second = rtf("All creatures here below");
        let mut out = Vec::new();
        encode_string(3, "Old Hundredth", &mut out);
        encode_message(
            13,
            &cue(
                "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb",
                "Slide 2",
                &[&first, &second],
                None,
                &[],
                None,
            ),
            &mut out,
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::TestDir;

    fn slide_text(show: &Show, layout_id: &str, index: usize) -> String {
        let layout = show.layouts.get(layout_id).unwrap();
        let slide = show.slides.get(&layout.slides[index].id).unwrap();
        slide.items[0].lines.as_ref().unwrap()[0].text[0]
            .value
            .clone()
    }

    #[test]
    fn orders_slides_by_group_then_cue_uuid_and_keeps_ungrouped_cues() {
        let show = pro_to_show(&fixtures::sample_song(), "fallback").unwrap();
        assert_eq!(show.name, "Amazing Grace");
        assert_eq!(show.origin.as_deref(), Some("propresenter"));
        let layout = show.layouts.get("default").unwrap();
        assert_eq!(layout.slides.len(), 3);
        assert_eq!(
            slide_text(&show, "default", 0),
            "Amazing grace, how sweet the sound"
        );
        assert_eq!(
            show.slides[&layout.slides[0].id].group.as_deref(),
            Some("Verse 1")
        );
        assert_eq!(
            slide_text(&show, "default", 1),
            "Praise God from whom all blessings flow"
        );
        let chorus = &show.slides[&layout.slides[1].id];
        assert_eq!(chorus.items.len(), 2);
        assert_eq!(
            chorus.items[1].lines.as_ref().unwrap()[0].text[0].value,
            "All creatures here below"
        );
        assert_eq!(chorus.notes, "Public domain notes");
        let verse = &show.slides[&layout.slides[0].id];
        assert!(verse.notes.is_empty());
        assert_eq!(verse.items[0].style, crate::show_builder::TEXT_BOX);
        let last = &show.slides[&layout.slides[2].id];
        assert!(last.group.is_none());
        assert!(last.notes.is_empty());
        assert_eq!(
            last.items[0].lines.as_ref().unwrap()[0].text[0].value,
            "ദൈവം സ്നേഹമാകുന്നു"
        );
    }

    fn parse_box(style: &str) -> (f64, f64, f64, f64) {
        let value = |name: &str| {
            style
                .split(';')
                .find_map(|part| part.strip_prefix(&format!("{name}:")))
                .and_then(|part| part.strip_suffix("px"))
                .unwrap()
                .parse::<f64>()
                .unwrap()
        };
        (value("left"), value("top"), value("width"), value("height"))
    }

    fn overlaps(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> bool {
        a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
    }

    #[test]
    fn two_text_elements_keep_scaled_non_overlapping_bounds() {
        let show = pro_to_show(&fixtures::sample_song(), "fallback").unwrap();
        let layout = show.layouts.get("default").unwrap();
        let chorus = &show.slides[&layout.slides[1].id];
        assert_eq!(chorus.items.len(), 2);
        let first = parse_box(&chorus.items[0].style);
        let second = parse_box(&chorus.items[1].style);
        assert_eq!(first, (100.0, 140.0, 1720.0, 380.0));
        assert_eq!(second, (100.0, 540.0, 1720.0, 380.0));
        assert!(!overlaps(first, second));
    }

    #[test]
    fn two_text_elements_without_bounds_stack_in_the_usual_text_box() {
        let show = pro_to_show(&fixtures::stacked_song(), "fallback").unwrap();
        let slide = show.slides.values().next().unwrap();
        assert_eq!(slide.items.len(), 2);
        let first = parse_box(&slide.items[0].style);
        let second = parse_box(&slide.items[1].style);
        assert_eq!(first, (50.0, 120.0, 1820.0, 420.0));
        assert_eq!(second, (50.0, 540.0, 1820.0, 420.0));
        assert!(!overlaps(first, second));
        assert!(slide.notes.is_empty());
    }

    #[test]
    fn text_boxes_are_ordered_top_to_bottom_not_by_element_order() {
        let latin = fixtures::rtf("God is love");
        let cue = fixtures::cue(
            "c1",
            "Slide",
            &[&fixtures::cocoa_rtf_malayalam(), &latin],
            None,
            &[
                Some((100.0, 540.0, 1720.0, 380.0)),
                Some((100.0, 140.0, 1720.0, 380.0)),
            ],
            Some((1920.0, 1080.0)),
        );
        let show = pro_to_show(
            &{
                let mut out = Vec::new();
                crate::protobuf::encode_string(3, "Two boxes", &mut out);
                crate::protobuf::encode_message(13, &cue, &mut out);
                out
            },
            "fallback",
        )
        .unwrap();
        let slide = show.slides.values().next().unwrap();
        assert_eq!(
            slide.items[0].lines.as_ref().unwrap()[0].text[0].value,
            "God is love"
        );
        assert_eq!(parse_box(&slide.items[0].style).1, 140.0);
        assert_eq!(parse_box(&slide.items[1].style).1, 540.0);
    }

    #[test]
    fn side_by_side_boxes_with_uneven_tops_are_ordered_left_to_right() {
        let (left, right) = (fixtures::rtf("Left"), fixtures::rtf("Right"));
        let cue = fixtures::cue(
            "c1",
            "Slide",
            &[&right, &left],
            None,
            &[
                Some((980.0, 140.0, 840.0, 800.0)),
                Some((100.0, 146.0, 840.0, 800.0)),
            ],
            Some((1920.0, 1080.0)),
        );
        let mut data = Vec::new();
        crate::protobuf::encode_string(3, "Side by side", &mut data);
        crate::protobuf::encode_message(13, &cue, &mut data);
        let show = pro_to_show(&data, "fallback").unwrap();
        let slide = show.slides.values().next().unwrap();
        assert_eq!(
            slide.items[0].lines.as_ref().unwrap()[0].text[0].value,
            "Left"
        );
        assert_eq!(parse_box(&slide.items[0].style).0, 100.0);
    }

    #[test]
    fn group_colors_are_stored_as_hex() {
        let show = pro_to_show(&fixtures::sample_song(), "fallback").unwrap();
        let layout = show.layouts.get("default").unwrap();
        assert_eq!(
            show.slides[&layout.slides[0].id].color.as_deref(),
            Some("#0080cc")
        );
        assert_eq!(
            show.slides[&layout.slides[1].id].color.as_deref(),
            Some("#330000")
        );
    }

    #[test]
    fn uses_the_selected_arrangement_when_present() {
        let show = pro_to_show(&fixtures::arranged_song(), "fallback").unwrap();
        let active = show.layouts.get(&show.settings.active_layout).unwrap();
        assert_eq!(active.name, "Sunday");
        assert_eq!(active.slides.len(), 3);
        assert_eq!(
            slide_text(&show, &show.settings.active_layout, 0),
            "Praise God from whom all blessings flow"
        );
        assert_eq!(
            slide_text(&show, &show.settings.active_layout, 1),
            "Amazing grace, how sweet the sound"
        );
        assert_eq!(
            slide_text(&show, &show.settings.active_layout, 2),
            "Praise God from whom all blessings flow"
        );
        assert_eq!(show.layouts.get("default").unwrap().slides.len(), 3);
    }

    #[test]
    fn malformed_and_truncated_files_return_a_clear_error() {
        assert!(pro_to_show(b"", "x")
            .unwrap_err()
            .to_string()
            .contains("not a readable ProPresenter 7"));
        assert!(pro_to_show(&[0x1a, 0x05, b'h'], "x").is_err());
        let mut huge = vec![0u8; crate::protobuf::MAX_INPUT + 1];
        huge[0] = 0x1a;
        assert!(pro_to_show(&huge, "x")
            .unwrap_err()
            .to_string()
            .contains("import limit"));
    }

    #[test]
    fn reading_a_pro_file_does_not_modify_the_source() {
        let dir = TestDir::new();
        let path = dir.0.join("Amazing Grace.pro");
        let bytes = fixtures::sample_song();
        std::fs::write(&path, &bytes).unwrap();
        let show = read_pro_file(&path, "Amazing Grace").unwrap();
        assert_eq!(show.name, "Amazing Grace");
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn repeated_arrangement_groups_over_the_layout_cap_are_rejected() {
        let cue_id = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
        let group_id = "11111111-1111-1111-1111-111111111111";
        let lyric = fixtures::rtf("Amazing grace, how sweet the sound");
        let repeats = vec![cue_id; 120];
        let mut out = Vec::new();
        crate::protobuf::encode_string(3, "Cap", &mut out);
        crate::protobuf::encode_message(
            12,
            &fixtures::group(group_id, "Verse 1", &repeats, (0.0, 0.5, 0.8)),
            &mut out,
        );
        crate::protobuf::encode_message(
            13,
            &fixtures::cue(cue_id, "Slide 1", &[&lyric], None, &[], None),
            &mut out,
        );
        let mut arrangement = Vec::new();
        crate::protobuf::encode_message(
            1,
            &fixtures::uuid("dddddddd-dddd-dddd-dddd-dddddddddddd"),
            &mut arrangement,
        );
        for _ in 0..120 {
            crate::protobuf::encode_message(3, &fixtures::uuid(group_id), &mut arrangement);
        }
        crate::protobuf::encode_message(11, &arrangement, &mut out);
        assert!(pro_to_show(&out, "Cap")
            .unwrap_err()
            .to_string()
            .contains("layout entries"));
    }

    const CUE_ID: &str = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
    const GROUP_ID: &str = "11111111-1111-1111-1111-111111111111";

    fn one_group_song(name: &str, cue_ids: &[&str], notes: Option<&[u8]>) -> Vec<u8> {
        let lyric = fixtures::rtf("Amazing grace, how sweet the sound");
        let mut out = Vec::new();
        crate::protobuf::encode_string(3, "Cap", &mut out);
        crate::protobuf::encode_message(
            12,
            &fixtures::group(GROUP_ID, name, cue_ids, (0.0, 0.0, 0.0)),
            &mut out,
        );
        crate::protobuf::encode_message(
            13,
            &fixtures::cue(CUE_ID, "Slide 1", &[&lyric], notes, &[], None),
            &mut out,
        );
        out
    }

    fn push_arrangement(group_visits: usize, out: &mut Vec<u8>) {
        let mut arrangement = Vec::new();
        crate::protobuf::encode_message(
            1,
            &fixtures::uuid("dddddddd-dddd-dddd-dddd-dddddddddddd"),
            &mut arrangement,
        );
        for _ in 0..group_visits {
            crate::protobuf::encode_message(3, &fixtures::uuid(GROUP_ID), &mut arrangement);
        }
        crate::protobuf::encode_message(11, &arrangement, out);
    }

    #[test]
    fn dangling_cue_ids_are_resolved_once_not_per_arrangement_visit() {
        let missing = "eeeeeeee-eeee-eeee-eeee-eeeeeeeeeeee";
        let mut cue_ids = vec![missing; 200_000];
        cue_ids.push(CUE_ID);
        let mut out = one_group_song("Verse 1", &cue_ids, None);
        push_arrangement(9_000, &mut out);

        let started = std::time::Instant::now();
        let show = pro_to_show(&out, "Cap").unwrap();
        // Quadratic walking does 1.8 billion lookups here.
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        assert_eq!(show.layouts["default"].slides.len(), 1);
        assert_eq!(
            show.layouts["dddddddd-dddd-dddd-dddd-dddddddddddd"]
                .slides
                .len(),
            9_000
        );
    }

    #[test]
    fn arrangement_visits_to_empty_groups_are_capped() {
        let mut allowed = one_group_song("Empty", &[], None);
        push_arrangement(MAX_ARRANGEMENT_GROUP_VISITS, &mut allowed);
        assert!(pro_to_show(&allowed, "Cap").is_ok());

        // The cap is shared by all arrangements.
        push_arrangement(1, &mut allowed);
        assert!(pro_to_show(&allowed, "Cap")
            .unwrap_err()
            .to_string()
            .contains("arrangement groups"));
    }

    #[test]
    fn long_group_names_and_notes_are_truncated_on_char_boundaries() {
        // Public-domain Malayalam letter and vowel sign, three UTF-8 bytes each.
        let name = "ദൈ".repeat(MAX_LABEL_CHARS);
        let notes = fixtures::rtf(&"\\u3366 \\u3400 ".repeat(MAX_LABEL_CHARS));
        let out = one_group_song(&name, &[CUE_ID], Some(&notes));

        assert!(looks_like_pro7(&out));
        let show = pro_to_show(&out, "Cap").unwrap();
        let slide = show.slides.values().next().unwrap();
        let expected = "ദൈ".repeat(MAX_LABEL_CHARS / 2);
        assert_eq!(slide.group.as_deref(), Some(expected.as_str()));
        assert_eq!(slide.notes, expected);
    }

    #[test]
    fn detection_ignores_import_limits() {
        let mut nested = vec![0x08, 0x01];
        for _ in 0..crate::protobuf::MAX_DEPTH + 2 {
            let mut outer = Vec::new();
            crate::protobuf::encode_message(1, &nested, &mut outer);
            nested = outer;
        }
        let mut out = Vec::new();
        crate::protobuf::encode_string(3, "Deep", &mut out);
        // An arrangement uuid wrapped far too deeply is only seen by the full parse.
        crate::protobuf::encode_message(10, &nested, &mut out);
        assert!(looks_like_pro7(&out));

        // An oversized file is still recognised, so the size limit is what gets reported.
        let mut huge = Vec::with_capacity(crate::protobuf::MAX_INPUT + 64);
        crate::protobuf::encode_string(3, "Huge", &mut huge);
        crate::protobuf::encode_bytes(99, &vec![0u8; crate::protobuf::MAX_INPUT], &mut huge);
        assert!(looks_like_pro7(&huge));
        assert!(pro_to_show(&huge, "x")
            .unwrap_err()
            .to_string()
            .contains("import limit"));
    }

    #[test]
    fn detects_a_presentation_whose_first_field_is_35_bytes() {
        let name = "A".repeat(35);
        let mut out = Vec::new();
        crate::protobuf::encode_string(3, &name, &mut out);
        assert_eq!(out[1], b'#');
        assert!(looks_like_pro7(&out));
        assert_eq!(pro_to_show(&out, "fallback").unwrap().name, name);
    }

    #[test]
    fn arrangements_keep_only_their_listed_groups() {
        let show = pro_to_show(&fixtures::arranged_song(), "fallback").unwrap();
        let active = show.layouts.get(&show.settings.active_layout).unwrap();
        assert_eq!(active.slides.len(), 3);
        assert!(active.slides.iter().all(|entry| {
            show.slides[&entry.id]
                .group
                .as_deref()
                .is_some_and(|group| group == "Chorus" || group == "Verse 1")
        }));
        assert_eq!(show.layouts["default"].slides.len(), 3);
    }

    #[test]
    fn repeated_and_reserved_arrangement_ids_keep_every_layout() {
        let shared = "33333333-3333-4333-8333-333333333333";
        let mut bytes = one_group_song("Amazing Grace", &[CUE_ID], None);
        crate::protobuf::encode_message(10, &fixtures::uuid(shared), &mut bytes);
        for (id, name) in [("default", "Mine"), (shared, "First"), (shared, "Second")] {
            let mut arrangement = Vec::new();
            crate::protobuf::encode_message(1, &fixtures::uuid(id), &mut arrangement);
            crate::protobuf::encode_string(2, name, &mut arrangement);
            crate::protobuf::encode_message(3, &fixtures::uuid(GROUP_ID), &mut arrangement);
            crate::protobuf::encode_message(11, &arrangement, &mut bytes);
        }
        let show = pro_to_show(&bytes, "x").unwrap();
        assert_eq!(show.layouts.len(), 4);
        assert_eq!(show.layouts["default"].name, "Default");
        assert_eq!(show.layouts["default-2"].name, "Mine");
        assert_eq!(show.layouts[shared].name, "First");
        assert_eq!(show.layouts[&format!("{shared}-2")].name, "Second");
        assert_eq!(show.settings.active_layout, shared);
    }

    #[test]
    fn arrangements_without_a_selection_keep_the_default_layout_active() {
        // `sample_song` has no selected-arrangement field.
        let mut out = fixtures::sample_song();
        let mut arrangement = Vec::new();
        crate::protobuf::encode_message(
            1,
            &fixtures::uuid("dddddddd-dddd-dddd-dddd-dddddddddddd"),
            &mut arrangement,
        );
        crate::protobuf::encode_string(2, "Sunday", &mut arrangement);
        crate::protobuf::encode_message(
            3,
            &fixtures::uuid("22222222-2222-2222-2222-222222222222"),
            &mut arrangement,
        );
        crate::protobuf::encode_message(11, &arrangement, &mut out);
        let show = pro_to_show(&out, "fallback").unwrap();
        assert_eq!(show.settings.active_layout, "default");
        assert!(show
            .layouts
            .contains_key("dddddddd-dddd-dddd-dddd-dddddddddddd"));
    }

    #[test]
    fn off_canvas_scaled_boxes_fall_back_to_stacked_layout() {
        let first = fixtures::rtf("Praise God from whom all blessings flow");
        let second = fixtures::rtf("All creatures here below");
        let mut out = Vec::new();
        crate::protobuf::encode_string(3, "Old Hundredth", &mut out);
        crate::protobuf::encode_message(
            13,
            &fixtures::cue(
                "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb",
                "Slide 2",
                &[&first, &second],
                None,
                &[
                    Some((-20.0, 140.0, 1720.0, 380.0)),
                    Some((100.0, 540.0, 1720.0, 380.0)),
                ],
                Some((1920.0, 1080.0)),
            ),
            &mut out,
        );
        let show = pro_to_show(&out, "fallback").unwrap();
        let slide = show.slides.values().next().unwrap();
        assert_eq!(
            parse_box(&slide.items[0].style),
            (50.0, 120.0, 1820.0, 420.0)
        );
        assert_eq!(
            parse_box(&slide.items[1].style),
            (50.0, 540.0, 1820.0, 420.0)
        );
    }

    #[test]
    fn non_finite_boxes_fall_back_to_stacked_layout() {
        let first = fixtures::rtf("Praise God from whom all blessings flow");
        let second = fixtures::rtf("All creatures here below");
        let good = (100.0, 540.0, 1720.0, 380.0);
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            for broken in [
                (bad, 140.0, 1720.0, 380.0),
                (100.0, bad, 1720.0, 380.0),
                (100.0, 140.0, bad, 380.0),
                (100.0, 140.0, 1720.0, bad),
            ] {
                let mut out = Vec::new();
                crate::protobuf::encode_string(3, "Old Hundredth", &mut out);
                crate::protobuf::encode_message(
                    13,
                    &fixtures::cue(
                        CUE_ID,
                        "Slide 2",
                        &[&first, &second],
                        None,
                        &[Some(broken), Some(good)],
                        Some((1920.0, 1080.0)),
                    ),
                    &mut out,
                );
                let show = pro_to_show(&out, "fallback").unwrap();
                let slide = show.slides.values().next().unwrap();
                assert_eq!(
                    parse_box(&slide.items[0].style),
                    (50.0, 120.0, 1820.0, 420.0),
                    "{broken:?}"
                );
                assert_eq!(
                    parse_box(&slide.items[1].style),
                    (50.0, 540.0, 1820.0, 420.0),
                    "{broken:?}"
                );
            }
        }
    }
}

//! Task #26: OpenSong XML song import, ported field-for-field from the real
//! `convertOpenSong`/`createSlides`/`XMLtoObject` in
//! `src/frontend/converters/opensong.ts`. No real OpenSong sample file was found on
//! this machine (unlike ProPresenter's real 6588-file corpus), so this is grounded in
//! the real converter's source and OpenSong's own public, simple XML format rather than
//! a live sample - the format itself (plain top-level XML text fields, `[V1]`/`[C1]`-
//! style bracketed group markers in a `<lyrics>` text blob) has no proprietary
//! binary/RTF ambiguity the way ProPresenter's `.pro6` did, so porting directly from the
//! real algorithm carries much less risk of a silent mismatch.
//!
//! Deliberately not ported: the legacy HTML-export variant (`HTMLtoObject`, for
//! OpenSong exports predating its XML format) and OpenSong Bible import
//! (`convertOpenSongBible`/`XMLtoBible`) - both separate code paths in the real
//! converter, out of this task's "song import" scope.

use proworship_model::{
    Chords, Extra, Id, Item, Layout, Line, Show, ShowMeta, ShowSettings, Slide, SlideData,
    SlideSettings, TextRun, Timestamps,
};
use quick_xml::events::Event;
use quick_xml::reader::Reader;
use std::collections::HashMap;

#[derive(Debug, Default, PartialEq)]
struct OpenSongFields {
    title: String,
    author: String,
    copyright: String,
    presentation: String,
    ccli: String,
    lyrics: String,
    hymn_number: String,
    key: String,
    aka: String,
}

/// Port of `XMLtoObject`: pulls the handful of simple top-level text fields the real
/// converter reads out of a `<song>` document (everything else in a real OpenSong file -
/// `capo`/`tempo`/`theme`/`user1-3`/`key_line`/`linked_songs` - is explicitly commented
/// out in the real source too, not just skipped here).
fn parse_fields(xml: &str) -> anyhow::Result<OpenSongFields> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);

    let mut fields = OpenSongFields::default();
    let mut current_tag: Option<String> = None;

    loop {
        match reader.read_event() {
            Ok(Event::Eof) => break,
            Err(e) => anyhow::bail!("OpenSong XML parse error: {e}"),
            Ok(Event::Start(e)) => current_tag = Some(e.name().as_ref().to_string()),
            Ok(Event::End(_)) => current_tag = None,
            Ok(Event::Text(t)) => {
                let Some(tag) = &current_tag else { continue };
                let text = t.as_ref().to_string();
                match tag.as_str() {
                    "title" => fields.title = text,
                    "author" => fields.author = text,
                    "copyright" => fields.copyright = text,
                    "presentation" => fields.presentation = text,
                    "ccli" => fields.ccli = text,
                    "lyrics" => fields.lyrics.push_str(&text),
                    "hymn_number" => fields.hymn_number = text,
                    "key" => fields.key = text,
                    "aka" => fields.aka = text,
                    _ => {}
                }
            }
            _ => {}
        }
    }

    Ok(fields)
}

/// `V`/`C`/`B`/`T`/`O`/`I`/`P` -> verse/chorus/bridge/tag/outro/intro/pre_chorus, the
/// real `OSgroups` map.
fn global_group_for(tag: &str) -> Option<&'static str> {
    match tag {
        "V" => Some("verse"),
        "C" => Some("chorus"),
        "B" => Some("bridge"),
        "T" => Some("tag"),
        "O" => Some("outro"),
        "I" => Some("intro"),
        "P" => Some("pre_chorus"),
        _ => None,
    }
}

struct BuiltSlide {
    group: Option<String>,
    global_group: Option<String>,
    notes: String,
    lines: Vec<Line>,
    children: Vec<Id>,
}

/// Port of `createSlides`, as close to line-for-line as the language difference allows.
fn create_slides(lyrics: &str, presentation: &str) -> (HashMap<Id, BuiltSlide>, Vec<Id>) {
    let mut slides: HashMap<Id, BuiltSlide> = HashMap::new();
    if lyrics.is_empty() {
        return (slides, Vec::new());
    }

    let lyrics = lyrics
        .replace("\n \n", "\n\n")
        .trim()
        .replace("\n\n\n\n", "\n\n")
        .replace("||", "__CHILD_SLIDE__");

    // split into groups at each '[' (lookahead split: '[' stays with the text that follows it)
    let mut splitgroups: Vec<String> = if lyrics.contains('[') {
        split_before_bracket(&lyrics)
    } else {
        vec![lyrics.clone()]
    };

    // merge groups sharing the same [tag] into the first occurrence
    if splitgroups.len() > 1 {
        let mut seen: HashMap<String, usize> = HashMap::new();
        let mut appended: Vec<Option<String>> = vec![None; splitgroups.len()];
        for i in 0..splitgroups.len() {
            let grp = &splitgroups[i];
            if grp.is_empty() {
                continue;
            }
            let first_line = grp.split('\n').next().unwrap_or_default();
            let tag = bracket_tag(first_line)
                .unwrap_or_default()
                .trim()
                .to_string();
            if tag.is_empty() {
                continue;
            }
            if let Some(&first_idx) = seen.get(&tag) {
                let new_content = strip_leading_tag(grp, &tag);
                let base = appended[first_idx]
                    .clone()
                    .unwrap_or_else(|| splitgroups[first_idx].trim().to_string());
                appended[first_idx] = Some(
                    format!("{}\n\n{}", base.trim(), new_content.trim())
                        .trim()
                        .to_string(),
                );
                splitgroups[i] = String::new();
            } else {
                seen.insert(tag, i);
            }
        }
        for (i, extra) in appended.into_iter().enumerate() {
            if let Some(extra) = extra {
                splitgroups[i] = extra;
            }
        }
        splitgroups.retain(|g| !g.is_empty());
    }

    let mut slide_order: Vec<String> = Vec::new();
    let mut slide_ref: HashMap<String, Id> = HashMap::new();

    for slide in &splitgroups {
        let group_text = slide
            .split('\n')
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
            .replace('|', "\n");
        if group_text.is_empty() {
            continue;
        }

        let first_line = group_text.split('\n').next().unwrap_or_default();
        let mut group = bracket_tag(first_line).unwrap_or_else(|| "V".to_string());
        group = group.trim().to_string();
        if group.starts_with('.') {
            group = "V".to_string();
        }

        slide_order.push(group.clone());
        let parent_id: Id = uid();
        let mut children: Vec<Id> = Vec::new();

        for (i, slide_text) in group_text.split("__CHILD_SLIDE__").enumerate() {
            let mut lines: Vec<&str> = slide_text.trim().split('\n').collect();
            if i == 0 && lines.first().is_some_and(|l| l.contains('[')) {
                lines.remove(0);
            }

            let comment_data: Vec<String> = lines
                .iter()
                .filter(|l| l.trim().starts_with(';'))
                .map(|l| l.trim().trim_start_matches(';').trim().to_string())
                .collect();
            let content_lines: Vec<&str> = lines
                .iter()
                .filter(|l| !l.trim().starts_with(';'))
                .copied()
                .collect();

            let mut new_lines: Vec<Line> = Vec::new();
            let mut pending_chords: Option<Vec<Chords>> = None;

            for line in content_lines {
                if let Some(chord_line) = line.strip_prefix('.') {
                    let mut chords = Vec::new();
                    let mut pos: i64 = -1;
                    for token in chord_line.split(' ') {
                        pos += 1;
                        if token.is_empty() {
                            continue;
                        }
                        chords.push(Chords {
                            id: uid(),
                            pos,
                            key: token.to_string(),
                        });
                        pos += 1;
                    }
                    pending_chords = Some(chords);
                } else if !line.trim().is_empty() {
                    let value = line.replace('_', "").trim().to_string();
                    new_lines.push(Line {
                        align: String::new(),
                        text: vec![TextRun {
                            value,
                            style: String::new(),
                            custom_type: None,
                            source_dynamic_key: None,
                        }],
                        chords: pending_chords.take(),
                    });
                }
            }

            let id: Id = if i == 0 { parent_id.clone() } else { uid() };
            if i == 0 {
                slide_ref.insert(group.clone(), id.clone());
            } else {
                children.push(id.clone());
            }

            let (group_field, global_group_field) = if i == 0 {
                let bare_tag: String = group.chars().filter(|c| !c.is_ascii_digit()).collect();
                match global_group_for(bare_tag.trim().to_uppercase().as_str()) {
                    Some(gg) => (None, Some(gg.to_string())),
                    None => (Some(group.clone()), None),
                }
            } else {
                (None, None)
            };

            slides.insert(
                id,
                BuiltSlide {
                    group: group_field,
                    global_group: global_group_field,
                    notes: comment_data.join("\n"),
                    lines: new_lines,
                    children: Vec::new(),
                },
            );

            if i > 0 {
                continue;
            }
        }

        if !children.is_empty() {
            if let Some(parent) = slides.get_mut(&parent_id) {
                parent.children = children;
            }
        }
    }

    let mut layout: Vec<Id> = Vec::new();
    if !presentation.is_empty() {
        for tag in presentation.split_whitespace() {
            if let Some(id) = slide_ref.get(tag) {
                layout.push(id.clone());
            } else if let Some((_, id)) =
                slide_ref.iter().find(|(k, _)| k.eq_ignore_ascii_case(tag))
            {
                layout.push(id.clone());
            }
        }
    } else {
        for tag in &slide_order {
            if let Some(id) = slide_ref.get(tag) {
                layout.push(id.clone());
            }
        }
    }
    if layout.is_empty() {
        layout = slides.keys().cloned().collect();
    }

    (slides, layout)
}

fn split_before_bracket(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    for (i, c) in text.char_indices() {
        if c == '[' && i != 0 {
            parts.push(std::mem::take(&mut current));
        }
        current.push(c);
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
}

fn bracket_tag(first_line: &str) -> Option<String> {
    let open = first_line.find('[')?;
    match first_line[open + 1..].find(']') {
        Some(close_rel) => Some(first_line[open + 1..open + 1 + close_rel].to_string()),
        None => Some(first_line[open + 1..].to_string()),
    }
}

fn strip_leading_tag(group: &str, tag: &str) -> String {
    let prefix = format!("[{tag}]");
    group
        .trim()
        .strip_prefix(&prefix)
        .unwrap_or(group.trim())
        .trim()
        .to_string()
}

static UID_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
fn uid() -> String {
    let n = UID_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("os-{n:x}")
}

/// Converts real OpenSong XML into a real `proworship_model::Show`.
pub fn opensong_to_show(xml: &str) -> anyhow::Result<Show> {
    let fields = parse_fields(xml)?;
    let (built_slides, layout_order) = create_slides(&fields.lyrics, &fields.presentation);

    let mut slides = HashMap::new();
    let mut layout_slides = Vec::new();
    for id in &layout_order {
        if let Some(built) = built_slides.get(id) {
            layout_slides.push(SlideData {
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
            });
            let _ = built;
        }
    }
    for (id, built) in built_slides {
        let items = if built.lines.is_empty() {
            Vec::new()
        } else {
            vec![Item {
                lines: Some(built.lines),
                item_type: Some(proworship_model::ItemType::Text),
                ..Default::default()
            }]
        };
        slides.insert(
            id,
            Slide {
                id: None,
                group: built.group,
                color: None,
                global_group: built.global_group,
                locked: None,
                settings: SlideSettings::default(),
                children: if built.children.is_empty() {
                    None
                } else {
                    Some(built.children)
                },
                notes: built.notes,
                items,
                timeline: None,
                custom_dynamic_values: None,
                extra: Extra::default(),
            },
        );
    }

    let layout_id: Id = "default".to_string();
    let mut layouts = HashMap::new();
    layouts.insert(
        layout_id.clone(),
        Layout {
            id: None,
            name: "Default".to_string(),
            notes: fields.aka.clone(),
            timeline: None,
            recording: None,
            slides: layout_slides,
        },
    );

    let mut meta = ShowMeta::default();
    if !fields.hymn_number.is_empty() {
        meta.number = Some(fields.hymn_number);
    }
    if !fields.title.is_empty() {
        meta.title = Some(fields.title.clone());
    }
    if !fields.author.is_empty() {
        meta.author = Some(fields.author);
    }
    if !fields.copyright.is_empty() {
        meta.copyright = Some(fields.copyright);
    }
    if !fields.key.is_empty() {
        meta.key = Some(fields.key);
    }
    if !fields.ccli.is_empty() {
        meta.ccli = Some(fields.ccli);
    }

    Ok(Show {
        name: fields.title,
        id: None,
        origin: Some("opensong".to_string()),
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
        meta,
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

    const SIMPLE_SONG: &str = r#"<?xml version="1.0"?>
<song>
<title>Amazing Grace</title>
<author>John Newton</author>
<ccli>12345</ccli>
<key>G</key>
<lyrics>[V1]
Amazing grace how sweet the sound
That saved a wretch like me

[C]
I once was lost but now am found
Was blind but now I see
</lyrics>
</song>"#;

    #[test]
    fn parses_the_simple_top_level_fields() {
        let fields = parse_fields(SIMPLE_SONG).unwrap();
        assert_eq!(fields.title, "Amazing Grace");
        assert_eq!(fields.author, "John Newton");
        assert_eq!(fields.ccli, "12345");
        assert_eq!(fields.key, "G");
        assert!(fields.lyrics.contains("Amazing grace"));
    }

    #[test]
    fn builds_a_real_show_with_verse_and_chorus_as_separate_global_groups() {
        let show = opensong_to_show(SIMPLE_SONG).unwrap();
        assert_eq!(show.name, "Amazing Grace");
        assert_eq!(show.origin.as_deref(), Some("opensong"));
        assert_eq!(show.meta.author.as_deref(), Some("John Newton"));
        assert_eq!(show.slides.len(), 2);

        let layout = show.layouts.get("default").unwrap();
        assert_eq!(layout.slides.len(), 2);

        let verse = show.slides.get(&layout.slides[0].id).unwrap();
        assert_eq!(verse.global_group.as_deref(), Some("verse"));
        assert_eq!(
            verse.items[0].lines.as_ref().unwrap()[0].text[0].value,
            "Amazing grace how sweet the sound"
        );
        assert_eq!(
            verse.items[0].lines.as_ref().unwrap()[1].text[0].value,
            "That saved a wretch like me"
        );

        let chorus = show.slides.get(&layout.slides[1].id).unwrap();
        assert_eq!(chorus.global_group.as_deref(), Some("chorus"));
    }

    #[test]
    fn chord_lines_attach_to_the_following_lyric_line_at_the_right_positions() {
        let xml = r#"<song><title>Chords Test</title><lyrics>[V]
.G       D       Em
Amazing grace
</lyrics></song>"#;
        let show = opensong_to_show(xml).unwrap();
        let layout = show.layouts.get("default").unwrap();
        let slide = show.slides.get(&layout.slides[0].id).unwrap();
        let line = &slide.items[0].lines.as_ref().unwrap()[0];
        assert_eq!(line.text[0].value, "Amazing grace");
        let chords = line.chords.as_ref().unwrap();
        assert_eq!(chords.len(), 3);
        assert_eq!(chords[0].key, "G");
        assert_eq!(chords[0].pos, 0);
        assert_eq!(chords[1].key, "D");
        assert_eq!(chords[2].key, "Em");
    }

    #[test]
    fn duplicate_group_tags_merge_into_the_first_occurrence() {
        let xml = r#"<song><title>Repeat Chorus</title><lyrics>[V1]
Verse one line

[C]
Chorus line

[V2]
Verse two line

[C]
Chorus line again
</lyrics></song>"#;
        let show = opensong_to_show(xml).unwrap();
        // V1, C (merged with the second C), V2 = 3 parent slides
        assert_eq!(show.slides.len(), 3);
        let chorus_slide = show
            .slides
            .values()
            .find(|s| s.global_group.as_deref() == Some("chorus"))
            .unwrap();
        let lines = chorus_slide.items[0].lines.as_ref().unwrap();
        assert_eq!(
            lines.len(),
            2,
            "the merged chorus should contain both repetitions' lines"
        );
    }

    #[test]
    fn custom_presentation_order_is_respected() {
        let xml = r#"<song><title>Custom Order</title><presentation>C V1</presentation><lyrics>[V1]
Verse line

[C]
Chorus line
</lyrics></song>"#;
        let show = opensong_to_show(xml).unwrap();
        let layout = show.layouts.get("default").unwrap();
        assert_eq!(layout.slides.len(), 2);
        let first = show.slides.get(&layout.slides[0].id).unwrap();
        assert_eq!(
            first.global_group.as_deref(),
            Some("chorus"),
            "presentation order puts chorus first"
        );
    }

    #[test]
    fn child_slides_from_double_pipe_become_real_children() {
        let xml = r#"<song><title>Child Slides</title><lyrics>[V1]
First part||Second part
</lyrics></song>"#;
        let show = opensong_to_show(xml).unwrap();
        let layout = show.layouts.get("default").unwrap();
        assert_eq!(
            layout.slides.len(),
            1,
            "only the parent appears in the layout"
        );
        let parent = show.slides.get(&layout.slides[0].id).unwrap();
        assert_eq!(parent.children.as_ref().unwrap().len(), 1);
        let child_id = &parent.children.as_ref().unwrap()[0];
        let child = show.slides.get(child_id).unwrap();
        assert_eq!(
            child.items[0].lines.as_ref().unwrap()[0].text[0].value,
            "Second part"
        );
    }

    #[test]
    fn comment_lines_become_slide_notes_not_lyrics() {
        let xml = r#"<song><title>Comment Test</title><lyrics>[V1]
;this is a comment
Real lyric line
</lyrics></song>"#;
        let show = opensong_to_show(xml).unwrap();
        let layout = show.layouts.get("default").unwrap();
        let slide = show.slides.get(&layout.slides[0].id).unwrap();
        assert_eq!(slide.notes, "this is a comment");
        assert_eq!(slide.items[0].lines.as_ref().unwrap().len(), 1);
        assert_eq!(
            slide.items[0].lines.as_ref().unwrap()[0].text[0].value,
            "Real lyric line"
        );
    }

    #[test]
    fn built_show_round_trips_through_real_json_serialization() {
        let show = opensong_to_show(SIMPLE_SONG).unwrap();
        let json = serde_json::to_string(&show).unwrap();
        let reloaded: Show = serde_json::from_str(&json).unwrap();
        assert_eq!(reloaded, show);
    }

    #[test]
    fn missing_lyrics_produces_an_empty_but_valid_show() {
        let xml = r#"<song><title>No Lyrics</title></song>"#;
        let show = opensong_to_show(xml).unwrap();
        assert!(show.slides.is_empty());
    }
}

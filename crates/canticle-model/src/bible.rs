//! Task #17 (Scripture drawer tab): the real `.fsb` Bible file format, confirmed against
//! a real sample ("King James (Authorised) Version.fsb") on this machine - a `[id, Bible]`
//! tuple, same shape as `.show` files, where `Bible.books[].chapters[].verses[]` holds the
//! actual text. `build_scripture_show` is a deliberately simplified port of the real app's
//! `getScriptureSlides`/`createScriptureShow` (which also does smart-splitting across
//! multiple translations, custom templates, and reference-line formatting) - one slide
//! per verse, a plain text item, no smart-split - since that full system is a project of
//! its own; this covers the task's literal acceptance criterion ("inserting a scripture
//! reference as a show") without pretending to replicate the whole real feature.

use crate::{
    Extra, Item, Layout, Line, Show, ShowMeta, Slide, SlideData, SlideSettings, TextRun, Timestamps,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct BibleMetadata {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub identifier: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub publisher: String,
    #[serde(default)]
    pub contributors: Vec<String>,
    #[serde(default)]
    pub date: i64,
    #[serde(default)]
    pub copyright: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Verse {
    pub number: i64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Chapter {
    pub number: i64,
    pub verses: Vec<Verse>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Book {
    pub number: i64,
    pub name: String,
    pub id: String,
    pub chapters: Vec<Chapter>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Bible {
    pub name: String,
    #[serde(default)]
    pub metadata: BibleMetadata,
    pub books: Vec<Book>,
}

impl Bible {
    pub fn book_by_id(&self, id: &str) -> Option<&Book> {
        self.books.iter().find(|b| b.id == id)
    }
}

impl Book {
    pub fn chapter(&self, number: i64) -> Option<&Chapter> {
        self.chapters.iter().find(|c| c.number == number)
    }
}

impl Chapter {
    pub fn verses_in(&self, range: std::ops::RangeInclusive<i64>) -> Vec<&Verse> {
        self.verses
            .iter()
            .filter(|v| range.contains(&v.number))
            .collect()
    }
}

fn text_item(text: &str) -> Item {
    Item {
        id: None,
        link_id: None,
        lines: Some(vec![Line {
            align: String::new(),
            text: vec![TextRun {
                value: text.to_string(),
                style: String::new(),
                custom_type: None,
                source_dynamic_key: None,
            }],
            chords: None,
        }]),
        list: None,
        text_fit: None,
        auto_font_size: None,
        style: "top:200px;left:100px;width:1720px;height:680px;".to_string(),
        align: None,
        special_style: None,
        media: None,
        cropping: None,
        item_type: Some(crate::ItemType::Text),
        decoration: None,
        src: None,
        fit: None,
        filter: None,
        flipped: None,
        flipped_y: None,
        blend: None,
        muted: None,
        media_loop: None,
        volume: None,
        speed: None,
        from_time: None,
        to_time: None,
        bindings: None,
        actions: None,
        click_reveal: None,
        line_reveal: None,
        from_template: None,
        conditions: None,
        extra: Extra::default(),
    }
}

/// Carries the reference on the verse item so an alternate output theme can place it.
pub const SCRIPTURE_REFERENCE_KEY: &str = "proworshipScriptureReference";

/// Builds a real `Show` (one slide per verse, a plain text item holding the verse text,
/// grouped/labeled `"<Book> <chapter>:<verse>"`) from a verse range - the task's literal
/// "inserting a scripture reference as a show" action. The returned show is ready to pass
/// straight to `canticle_store::save_show`.
pub fn build_scripture_show(
    bible: &Bible,
    book_id: &str,
    chapter_number: i64,
    verse_range: std::ops::RangeInclusive<i64>,
) -> Option<Show> {
    let (start, end) = verse_range.into_inner();
    build_passage_show(
        bible,
        book_id,
        (chapter_number, start),
        (chapter_number, end),
    )
}

/// Like [`build_scripture_show`], from `(chapter, verse)` to `(chapter, verse)`, which may
/// be in a later chapter. `None` if a chapter in between is missing from the Bible.
pub fn build_passage_show(
    bible: &Bible,
    book_id: &str,
    from: (i64, i64),
    to: (i64, i64),
) -> Option<Show> {
    let book = bible.book_by_id(book_id)?;
    let mut verses: Vec<(i64, &Verse)> = Vec::new();
    for number in from.0..=to.0 {
        let chapter = book.chapter(number)?;
        let first = if number == from.0 { from.1 } else { i64::MIN };
        let last = if number == to.0 { to.1 } else { i64::MAX };
        verses.extend(
            chapter
                .verses_in(first..=last)
                .into_iter()
                .map(|v| (number, v)),
        );
    }
    let (&(first_chapter, first), &(last_chapter, last)) = (verses.first()?, verses.last()?);

    let mut slides = HashMap::new();
    let mut slide_order = Vec::new();
    for &(chapter_number, verse) in &verses {
        let slide_id = format!("{book_id}-{chapter_number}-{}", verse.number);
        let group_label = format!("{} {}:{}", book.name, chapter_number, verse.number);
        let mut item = text_item(&verse.text);
        item.extra
            .insert(SCRIPTURE_REFERENCE_KEY.into(), group_label.clone().into());
        slides.insert(
            slide_id.clone(),
            Slide {
                id: None,
                group: Some(group_label),
                color: None,
                global_group: None,
                locked: None,
                settings: SlideSettings::default(),
                children: None,
                notes: String::new(),
                items: vec![item],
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

    let layout_id = "default".to_string();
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

    let mut reference = format!("{} {first_chapter}:{}", book.name, first.number);
    if last_chapter != first_chapter {
        reference.push_str(&format!("-{last_chapter}:{}", last.number));
    } else if verses.len() > 1 {
        reference.push_str(&format!("-{}", last.number));
    }

    let settings = crate::ShowSettings {
        active_layout: layout_id,
        template: None,
        custom_action: None,
        custom_fonts: None,
    };

    Some(Show {
        name: reference,
        id: None,
        origin: None,
        private: None,
        locked: None,
        category: Some("scripture".to_string()),
        quick_access: None,
        reference: None,
        settings,
        timestamps: Timestamps {
            created: 0,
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

    fn sample_bible() -> Bible {
        Bible {
            name: "Test Version".to_string(),
            metadata: BibleMetadata::default(),
            books: vec![Book {
                number: 1,
                name: "Genesis".to_string(),
                id: "GEN".to_string(),
                chapters: vec![Chapter {
                    number: 1,
                    verses: vec![
                        Verse {
                            number: 1,
                            text: "In the beginning God created the heaven and the earth."
                                .to_string(),
                        },
                        Verse {
                            number: 2,
                            text: "And the earth was without form, and void.".to_string(),
                        },
                        Verse {
                            number: 3,
                            text: "And God said, Let there be light.".to_string(),
                        },
                    ],
                }],
            }],
        }
    }

    #[test]
    fn parses_a_real_fsb_shape() {
        let raw = serde_json::json!({
            "name": "King James (Authorised) Version",
            "metadata": { "title": "", "identifier": "", "description": "", "language": "", "publisher": "", "contributors": [], "date": 0, "copyright": "" },
            "books": [{
                "number": 1, "name": "Genesis", "id": "GEN",
                "chapters": [{ "number": 1, "verses": [{ "number": 1, "text": "In the beginning God created the heaven and the earth." }] }]
            }]
        });
        let bible: Bible = serde_json::from_value(raw).unwrap();
        assert_eq!(
            bible.book_by_id("GEN").unwrap().chapter(1).unwrap().verses[0].text,
            "In the beginning God created the heaven and the earth."
        );
    }

    #[test]
    fn builds_a_show_with_one_slide_per_verse_in_range() {
        let bible = sample_bible();
        let show = build_scripture_show(&bible, "GEN", 1, 1..=2).unwrap();
        assert_eq!(show.name, "Genesis 1:1-2");
        assert_eq!(show.category.as_deref(), Some("scripture"));
        assert_eq!(show.slides.len(), 2);

        let layout = show.layouts.get(&show.settings.active_layout).unwrap();
        assert_eq!(layout.slides.len(), 2);
        let first_slide = show.slides.get(&layout.slides[0].id).unwrap();
        assert_eq!(first_slide.group.as_deref(), Some("Genesis 1:1"));
        assert_eq!(
            first_slide.items[0].lines.as_ref().unwrap()[0].text[0].value,
            "In the beginning God created the heaven and the earth."
        );
    }

    #[test]
    fn a_passage_over_chapters_has_every_verse() {
        let mut bible = sample_bible();
        let mut second = bible.books[0].chapters[0].clone();
        second.number = 2;
        bible.books[0].chapters.push(second);

        let show = build_passage_show(&bible, "GEN", (1, 2), (2, 1)).unwrap();
        assert_eq!(show.name, "Genesis 1:2-2:1");
        let order: Vec<&str> = show.layouts["default"]
            .slides
            .iter()
            .map(|s| s.id.as_str())
            .collect();
        assert_eq!(order, ["GEN-1-2", "GEN-1-3", "GEN-2-1"]);
        assert!(
            build_passage_show(&bible, "GEN", (1, 1), (3, 1)).is_none(),
            "a missing chapter is not a shorter passage"
        );
    }

    #[test]
    fn single_verse_reference_has_no_dash_range() {
        let bible = sample_bible();
        let show = build_scripture_show(&bible, "GEN", 1, 3..=3).unwrap();
        assert_eq!(show.name, "Genesis 1:3");
        assert_eq!(show.slides.len(), 1);
    }

    #[test]
    fn unknown_book_or_chapter_returns_none() {
        let bible = sample_bible();
        assert!(build_scripture_show(&bible, "EXO", 1, 1..=1).is_none());
        assert!(build_scripture_show(&bible, "GEN", 99, 1..=1).is_none());
    }

    #[test]
    fn built_show_round_trips_through_real_json_serialization() {
        let bible = sample_bible();
        let show = build_scripture_show(&bible, "GEN", 1, 1..=3).unwrap();
        let json = serde_json::to_string(&show).unwrap();
        let reloaded: Show = serde_json::from_str(&json).unwrap();
        assert_eq!(reloaded, show);
    }
}

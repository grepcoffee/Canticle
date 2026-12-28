//! Multi-language songs (VerseSync, built in): one song carries its lyrics in several
//! languages, lined up section by section, and each output picks which languages it shows.
//!
//! Storage stays FreeShow-compatible:
//! - Each language is its own text box on the slide, tagged with
//!   `"language": "<code>"` and `"languageRole": "primary|transliteration|translation"`
//!   in the item's `extra` ([`LANGUAGE_KEY`], [`LANGUAGE_ROLE_KEY`]). Untagged text boxes
//!   are ordinary single-language text and are always shown.
//! - The song's language list (code, name, role, draft) is stored in the show's
//!   `extra` under [`SHOW_LANGUAGES_KEY`], in display order (primary first).
//! - Boxes are created already stacked (primary on top, transliteration, then
//!   translation), so the editor, thumbnails and FreeShow show something sensible.
//!
//! Outputs: a Look lists the language codes it shows (empty = all). The output applies its
//! theme first, then [`compose_for_output`] keeps the matching boxes and, when more than
//! one remains, re-stacks them inside the first tagged box's rectangle (so a theme's text
//! area and font are honoured). When none match, the primary is shown.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::lyric_style::{LYRIC_ITEM_STYLE, LYRIC_LINE_ALIGN, LYRIC_RUN_STYLE, LYRIC_THEME_ID};
use crate::resplit::{proportional_range, LyricSplit};
mod existing;

pub use existing::{
    align_to_rows, section_fingerprint, set_language_draft, set_language_lines,
    set_language_review, song_lineup, DraftReview, SongLineUp,
};

use crate::{
    add_style_string, Item, ItemType, Layout, Line, Show, ShowMeta, ShowSettings, Slide, SlideData,
    TextRun, Timestamps,
};

/// `Item.extra` key holding a text box's language code.
pub const LANGUAGE_KEY: &str = "language";
/// `Item.extra` key holding the box's [`LanguageRole`] (lowercase).
pub const LANGUAGE_ROLE_KEY: &str = "languageRole";
/// `Show.extra` key holding the song's `Vec<SongLanguage>`.
pub const SHOW_LANGUAGES_KEY: &str = "languages";

/// Languages offered in pickers: (code, English name). Port of VerseSync's list plus the
/// common languages of multilingual churches. "other" is any unlisted language.
pub const LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("es", "Spanish"),
    ("pt", "Portuguese"),
    ("fr", "French"),
    ("de", "German"),
    ("zh", "Chinese (Simplified)"),
    ("zh-Hant", "Chinese (Traditional)"),
    ("ko", "Korean"),
    ("ja", "Japanese"),
    ("tl", "Tagalog"),
    ("id", "Indonesian"),
    ("vi", "Vietnamese"),
    ("ru", "Russian"),
    ("uk", "Ukrainian"),
    ("ar", "Arabic"),
    ("fa", "Persian"),
    ("sw", "Swahili"),
    ("hi", "Hindi"),
    ("ml", "Malayalam"),
    ("te", "Telugu"),
    ("ta", "Tamil"),
    ("kn", "Kannada"),
    ("mr", "Marathi"),
    ("bn", "Bengali"),
    ("gu", "Gujarati"),
    ("th", "Thai"),
    ("pa", "Punjabi"),
    ("ur", "Urdu"),
    ("other", "Other"),
];

/// English name for a code from [`LANGUAGES`]; the code itself when unknown.
pub fn language_name(code: &str) -> &str {
    LANGUAGES
        .iter()
        .find_map(|&(id, name)| (code == id).then_some(name))
        .unwrap_or(code)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LanguageRole {
    /// The language the song is sung in. Largest text, on top.
    #[default]
    Primary,
    /// The primary lyrics written in another script (e.g. Hindi in Latin letters).
    Transliteration,
    /// The meaning in another language.
    Translation,
}

impl LanguageRole {
    pub fn label(self) -> &'static str {
        match self {
            LanguageRole::Primary => "Main language",
            LanguageRole::Transliteration => "Transliteration",
            LanguageRole::Translation => "Translation",
        }
    }

    pub(crate) fn display_order(self) -> u8 {
        match self {
            Self::Primary => 0,
            Self::Transliteration => 1,
            Self::Translation => 2,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SongLanguage {
    /// Code from [`LANGUAGES`]. A transliteration uses its own code with a suffix,
    /// e.g. "hi-Latn", so it can be picked separately on outputs.
    pub code: String,
    /// Shown in pickers, e.g. "Hindi (transliteration)".
    pub name: String,
    pub role: LanguageRole,
    /// Drafted by Smart and not yet checked by a person.
    #[serde(default)]
    pub draft: bool,
    /// While [`Self::draft`]: the sections a person has already accepted, as
    /// [`section_fingerprint`]s, so a partly reviewed draft picks up where it left off
    /// after a restart. Optional: absent in older files (nothing reviewed yet), and
    /// older builds ignore it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reviewed: Vec<String>,
}

/// The song's languages, primary first. Empty for an ordinary song.
pub fn song_languages(show: &Show) -> Vec<SongLanguage> {
    show.extra
        .get(SHOW_LANGUAGES_KEY)
        .and_then(|value| Vec::deserialize(value).ok())
        .unwrap_or_default()
}

pub fn set_song_languages(show: &mut Show, languages: &[SongLanguage]) {
    if languages.is_empty() {
        show.extra.remove(SHOW_LANGUAGES_KEY);
    } else {
        show.extra.insert(
            SHOW_LANGUAGES_KEY.into(),
            serde_json::to_value(languages).expect("song languages serialize"),
        );
    }
}

/// A text box's language code, if tagged.
pub fn item_language(item: &Item) -> Option<&str> {
    item.extra.get(LANGUAGE_KEY).and_then(|v| v.as_str())
}

pub(crate) fn text_language(item: &Item) -> Option<&str> {
    match item.item_type {
        None | Some(ItemType::Text) => item_language(item),
        _ => None,
    }
}

/// A tagged box's role; `Primary` when the tag is missing or unknown.
pub fn item_role(item: &Item) -> LanguageRole {
    item.extra
        .get(LANGUAGE_ROLE_KEY)
        .and_then(|v| LanguageRole::deserialize(v).ok())
        .unwrap_or_default()
}

pub fn set_item_language(item: &mut Item, code: &str, role: LanguageRole) {
    item.extra.insert(LANGUAGE_KEY.into(), code.into());
    item.extra.insert(
        LANGUAGE_ROLE_KEY.into(),
        serde_json::to_value(role).expect("role serializes"),
    );
}

/// One section of lyrics as pasted: a label (from `[Verse 1]`, `Chorus:`, `VERSE 2`…, or
/// "Section n") and its non-empty lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastedSection {
    pub label: String,
    pub lines: Vec<String>,
}

/// VerseSync's `parseLyrics`: blocks separated by blank lines; a first line that is a
/// section label (`[Chorus]`, `Verse 2:`, `PRE-CHORUS`, `Bridge`, `Tag`, `Intro`,
/// `Outro`, `Refrain`, `Coro`…) becomes the label, otherwise "Section n" (1-based).
pub fn parse_sections(text: &str) -> Vec<PastedSection> {
    let lines: Vec<_> = text.lines().map(str::trim).collect();
    lines
        .split(|line| line.is_empty())
        .filter(|block| !block.is_empty())
        .enumerate()
        .filter_map(|(index, block)| {
            let first = block[0].trim_end_matches(':').trim_end();
            let label = first
                .strip_prefix('[')
                .and_then(|label| label.strip_suffix(']'))
                .map(str::trim)
                .filter(|label| !label.is_empty())
                .or_else(|| section_group(first).map(|_| first));
            let (label, lyrics) = match label {
                Some(label) => (label.to_owned(), &block[1..]),
                None => (format!("Section {}", index + 1), block),
            };
            (!lyrics.is_empty()).then(|| PastedSection {
                label,
                lines: lyrics.iter().map(|line| (*line).into()).collect(),
            })
        })
        .collect()
}

/// Whether a pasted line is a section label (`[Chorus]`, `Verse 2:`, `Bridge`…) rather
/// than lyrics. An unclosed `[` counts, so a label still being typed is left alone.
pub fn is_section_label(line: &str) -> bool {
    let line = line.trim().trim_end_matches(':').trim_end();
    line.starts_with('[') || section_group(line).is_some()
}

pub(crate) fn section_group(label: &str) -> Option<&'static str> {
    let base = label
        .trim_end_matches(|ch: char| ch.is_ascii_digit())
        .trim_end();
    match base.to_lowercase().as_str() {
        "verse" | "verso" | "estrofa" => Some("verse"),
        "chorus" | "refrain" | "coro" | "estribillo" => Some("chorus"),
        "bridge" | "puente" => Some("bridge"),
        "pre-chorus" | "pre chorus" | "pre_chorus" | "prechorus" | "pre-coro" => Some("pre_chorus"),
        "intro" => Some("intro"),
        "outro" | "ending" => Some("outro"),
        "tag" => Some("tag"),
        _ => None,
    }
}

/// One row of the line-up table: a label and, per language (same order as the song's
/// languages), that language's lines for this section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlignedRow {
    pub label: String,
    pub lines: Vec<Vec<String>>,
}

/// Pair sections by position, like VerseSync's `goToAlign`: row count is the longest
/// column; a missing section is an empty line list; the label comes from the first
/// language that has the section.
pub fn align(columns: &[Vec<PastedSection>]) -> Vec<AlignedRow> {
    let count = columns.iter().map(Vec::len).max().unwrap_or_default();
    (0..count)
        .filter_map(|index| {
            let sections = columns.iter().map(|column| column.get(index));
            let label = sections.clone().flatten().next()?.label.clone();
            let lines = sections
                .map(|section| section.map_or_else(Vec::new, |section| section.lines.clone()))
                .collect();
            Some(AlignedRow { label, lines })
        })
        .collect()
}

/// Split a row in two at the middle of each language (ceil of half stays in the first),
/// like VerseSync's split. The second row's label gets " (2)". `None` when every
/// language has at most one line.
pub fn split_row(row: &AlignedRow) -> Option<(AlignedRow, AlignedRow)> {
    if row.lines.iter().all(|lines| lines.len() <= 1) {
        return None;
    }
    let (first, second) = row
        .lines
        .iter()
        .map(|lines| {
            let (first, second) = lines.split_at(lines.len().div_ceil(2));
            (first.to_vec(), second.to_vec())
        })
        .unzip();
    Some((
        AlignedRow {
            label: row.label.clone(),
            lines: first,
        },
        AlignedRow {
            label: format!("{} (2)", row.label),
            lines: second,
        },
    ))
}

/// Join two rows: each language's lines are concatenated (no blank spacer); the first
/// row's label is kept.
pub fn merge_rows(first: &AlignedRow, second: &AlignedRow) -> AlignedRow {
    AlignedRow {
        label: first.label.clone(),
        lines: (0..first.lines.len().max(second.lines.len()))
            .map(|index| {
                first
                    .lines
                    .get(index)
                    .into_iter()
                    .chain(second.lines.get(index))
                    .flatten()
                    .cloned()
                    .collect()
            })
            .collect(),
    }
}

/// Build a song from lined-up rows. One group per row (label → `group`, a matching
/// `globalGroup` like VerseSync: chorus/bridge/pre_chorus/intro/outro/tag/verse, the
/// app's group colours), split into slides by `split` using the PRIMARY language's line
/// count; the other languages are cut at the proportional positions so each slide
/// carries the matching part. Every slide gets one tagged text box per language that
/// has lines on that slide, stacked with [`stack_rects`]. The default Canticle lyric
/// style is used for the primary; secondaries get [`secondary_style`]. Show languages are
/// saved with [`set_song_languages`].
pub fn build_song(
    name: &str,
    languages: &[SongLanguage],
    rows: &[AlignedRow],
    split: LyricSplit,
) -> Show {
    let mut columns: Vec<_> = languages.iter().enumerate().collect();
    columns.sort_by_key(|(_, language)| language.role.display_order());
    let mut slides = HashMap::new();
    let mut entries = Vec::new();
    let area = item_rect(LYRIC_ITEM_STYLE).expect("default lyric box has pixel geometry");
    for row in rows {
        let columns: Vec<_> = columns
            .iter()
            .map(|&(index, language)| {
                (
                    language,
                    row.lines.get(index).map_or(&[][..], Vec::as_slice),
                )
            })
            .collect();
        // A row can extend past the end of the primary column in the line-up table.
        let line_count = columns
            .first()
            .filter(|(language, lines)| language.role == LanguageRole::Primary && !lines.is_empty())
            .map_or_else(
                || {
                    columns
                        .iter()
                        .map(|(_, lines)| lines.len())
                        .max()
                        .unwrap_or(0)
                },
                |(_, lines)| lines.len(),
            );
        let start = entries.len();
        let label = row.label.trim_end();
        let base = label.trim_end_matches(" (2)");
        let global_group = section_group(base).unwrap_or("verse");
        let color = match global_group {
            "verse" => Some("#5825f5"),
            "chorus" => Some("#f525d2"),
            "bridge" => Some("#f52598"),
            _ => None,
        };
        for range in split.chunk_ranges(line_count) {
            let id = format!("slide-{}", entries.len() + 1);
            let mut items = Vec::new();
            let mut roles = Vec::new();
            for (language, lines) in &columns {
                let slice = proportional_range(&range, line_count, lines.len());
                if !slice.is_empty() {
                    items.push(lyric_box(language, &lines[slice]));
                    roles.push(language.role);
                }
            }
            // Three languages need more height than the usual lyric box to breathe.
            let area = if roles.len() >= 3 {
                TALL_STACK_AREA
            } else {
                area
            };
            for (item, rect) in items.iter_mut().zip(stack_rects(area, &roles)) {
                set_rect(item, rect);
            }
            slides.insert(
                id.clone(),
                Slide {
                    id: None,
                    group: Some(row.label.clone()),
                    color: color.map(str::to_owned),
                    global_group: Some(global_group.into()),
                    locked: None,
                    settings: Default::default(),
                    children: None,
                    notes: String::new(),
                    items,
                    timeline: None,
                    custom_dynamic_values: None,
                    extra: Default::default(),
                },
            );
            entries.push(SlideData {
                id,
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
                extra: Default::default(),
            });
        }
        // Mark even one-slide rows so adjacent rows with the same label stay separate.
        if let Some((parent, children)) = entries[start..].split_first() {
            slides.get_mut(&parent.id).unwrap().children =
                Some(children.iter().map(|entry| entry.id.clone()).collect());
        }
    }

    let mut show = Show {
        name: name.into(),
        id: None,
        origin: None,
        private: None,
        locked: None,
        category: None,
        quick_access: None,
        reference: None,
        settings: ShowSettings {
            active_layout: "default".into(),
            template: (!slides.is_empty()).then(|| LYRIC_THEME_ID.into()),
            ..Default::default()
        },
        timestamps: Timestamps {
            created: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |time| time.as_millis() as i64),
            ..Default::default()
        },
        metadata: None,
        meta: ShowMeta {
            title: Some(name.into()),
            ..Default::default()
        },
        slides,
        layouts: HashMap::from([(
            "default".into(),
            Layout {
                id: None,
                name: "Default".into(),
                notes: String::new(),
                timeline: None,
                recording: None,
                slides: entries,
            },
        )]),
        media: HashMap::new(),
        midi: None,
        extra: Default::default(),
    };
    let ordered: Vec<_> = columns
        .into_iter()
        .map(|(_, language)| language.clone())
        .collect();
    set_song_languages(&mut show, &ordered);
    show
}

pub(crate) fn lyric_box(language: &SongLanguage, lines: &[String]) -> Item {
    let style = secondary_style(LYRIC_RUN_STYLE, language.role);
    let mut item = Item {
        style: LYRIC_ITEM_STYLE.into(),
        lines: Some(
            lines
                .iter()
                .map(|value| Line {
                    align: LYRIC_LINE_ALIGN.into(),
                    text: vec![TextRun {
                        value: value.clone(),
                        style: style.clone(),
                        custom_type: None,
                        source_dynamic_key: None,
                    }],
                    chords: None,
                })
                .collect(),
        ),
        item_type: Some(ItemType::Text),
        ..Default::default()
    };
    set_item_language(&mut item, &language.code, language.role);
    item
}

/// Stacked boxes for `roles` (in display order) inside `area` (x, y, w, h in px).
/// Heights follow the text sizes: the primary gets 1 share and each secondary
/// [`SECONDARY_SCALE`]; a lone language gets the whole area. Small gaps between.
pub fn stack_rects(
    area: (f32, f32, f32, f32),
    roles: &[LanguageRole],
) -> Vec<(f32, f32, f32, f32)> {
    if roles.len() <= 1 {
        return roles.iter().map(|_| area).collect();
    }
    let (x, mut y, width, height) = area;
    let count = roles.len() as f32;
    let gap = STACK_GAP.min(height / (4.0 * count)).max(0.0);
    let content_height = height - gap * (count - 1.0);
    // In step with the text sizes: secondaries are `SECONDARY_SCALE` of the main size.
    let has_primary = roles.contains(&LanguageRole::Primary);
    let weight = |role: &LanguageRole| match (has_primary, role) {
        (true, LanguageRole::Primary) | (false, _) => 1.0,
        (true, _) => SECONDARY_SCALE as f32,
    };
    let total: f32 = roles.iter().map(weight).sum();
    roles
        .iter()
        .map(|role| {
            let height = content_height * weight(role) / total;
            let rect = (x, y, width, height);
            y += height + gap;
            rect
        })
        .collect()
}

const RECT_KEYS: [&str; 4] = ["left", "top", "width", "height"];

fn style_value<'a>(style: &'a str, key: &str) -> Option<&'a str> {
    style
        .rsplit(';')
        .filter_map(|decl| decl.split_once(':'))
        .find_map(|(name, value)| (name.trim() == key).then(|| value.trim()))
}

fn pixels(value: &str) -> Option<f32> {
    let number: f32 = value.strip_suffix("px")?.trim().parse().ok()?;
    number.is_finite().then_some(number)
}

pub(crate) fn item_rect(style: &str) -> Option<(f32, f32, f32, f32)> {
    let [Some(x), Some(y), Some(w), Some(h)] =
        RECT_KEYS.map(|key| style_value(style, key).and_then(pixels))
    else {
        return None;
    };
    Some((x, y, w, h))
}

pub fn set_rect(item: &mut Item, (x, y, w, h): (f32, f32, f32, f32)) {
    for (key, value) in RECT_KEYS.into_iter().zip([x, y, w, h]) {
        item.style = add_style_string(&item.style, key, Some(&format!("{value}px")));
    }
}

/// Run style for a secondary language derived from the primary's run style: font size
/// scaled to [`SECONDARY_SCALE`] (about the same size as the main language) and a colour (transliteration
/// `#C8B8FF` lavender, translation `#FFD966` gold). Other properties kept.
pub const SECONDARY_SCALE: f64 = 0.9;

/// Space between stacked languages, in slide pixels (1920×1080).
pub const STACK_GAP: f32 = 40.0;

/// Where three or more languages are stacked: the lyric box's width, 60 px from the top
/// and bottom of a 1920×1080 slide.
pub(crate) const TALL_STACK_AREA: (f32, f32, f32, f32) = (100.0, 60.0, 1720.0, 960.0);

pub fn secondary_style(primary_run_style: &str, role: LanguageRole) -> String {
    let color = match role {
        LanguageRole::Primary => return primary_run_style.into(),
        LanguageRole::Transliteration => "#C8B8FF",
        LanguageRole::Translation => "#FFD966",
    };
    let mut style = add_style_string(primary_run_style, "color", Some(color));
    if let Some(size) = style_value(primary_run_style, "font-size").and_then(pixels) {
        let scaled = (f64::from(size) * SECONDARY_SCALE) as f32;
        style = add_style_string(&style, "font-size", Some(&format!("{scaled}px")));
    }
    style
}

/// Which script a run of text is mostly written in, as the code of its usual language
/// (`"latin"` for Latin letters). `None` when there are no letters.
pub fn dominant_script(text: &str) -> Option<&'static str> {
    let mut counts: Vec<(&'static str, usize)> = Vec::new();
    for c in text.chars().filter(|c| c.is_alphabetic()) {
        let script = match c as u32 {
            0x0041..=0x024F | 0x1E00..=0x1EFF => "latin",
            0x0370..=0x03FF => "el",
            0x0400..=0x04FF => "ru",
            0x0590..=0x05FF => "he",
            0x0600..=0x06FF | 0x0750..=0x077F => "ar",
            0x0900..=0x097F => "hi",
            0x0980..=0x09FF => "bn",
            0x0A00..=0x0A7F => "pa",
            0x0A80..=0x0AFF => "gu",
            0x0B80..=0x0BFF => "ta",
            0x0C00..=0x0C7F => "te",
            0x0C80..=0x0CFF => "kn",
            0x0D00..=0x0D7F => "ml",
            0x0E00..=0x0E7F => "th",
            0x1100..=0x11FF | 0xAC00..=0xD7AF => "ko",
            0x3040..=0x30FF => "ja",
            0x4E00..=0x9FFF => "zh",
            _ => continue,
        };
        match counts.iter_mut().find(|(s, _)| *s == script) {
            Some((_, n)) => *n += 1,
            None => counts.push((script, 1)),
        }
    }
    counts.into_iter().max_by_key(|&(_, n)| n).map(|(s, _)| s)
}

pub(crate) fn item_text(item: &Item) -> String {
    item.lines
        .iter()
        .flatten()
        .flat_map(|line| &line.text)
        .map(|run| run.value.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Latin text that reads as English rather than a transliteration.
pub fn looks_english(text: &str) -> bool {
    const WORDS: [&str; 16] = [
        "the", "and", "of", "to", "is", "you", "your", "my", "me", "in", "for", "with", "that",
        "his", "our", "lord",
    ];
    let lower = text.to_lowercase();
    let words: std::collections::HashSet<&str> =
        lower.split(|c: char| !c.is_alphabetic()).collect();
    WORDS.iter().filter(|w| words.contains(*w)).count() >= 2
}

/// Each item's language and role: its tag when the slide has any tagged boxes; otherwise
/// inferred for the common bilingual layout of a non-Latin script plus Latin text (e.g.
/// Malayalam with its transliteration): the non-Latin boxes are the main language and the
/// Latin ones its transliteration (`<code>-Latn`), or English when they read as English.
/// Anything else stays `None` (ordinary text).
pub fn infer_languages(items: &[Item]) -> Vec<Option<(String, LanguageRole)>> {
    let is_text = |item: &Item| matches!(item.item_type, None | Some(ItemType::Text));
    if items.iter().any(|item| text_language(item).is_some()) {
        return items
            .iter()
            .map(|item| text_language(item).map(|code| (code.to_owned(), item_role(item))))
            .collect();
    }
    let scripts: Vec<Option<&str>> = items
        .iter()
        .map(|item| {
            if is_text(item) {
                dominant_script(&item_text(item))
            } else {
                None
            }
        })
        .collect();
    let mut others = scripts.iter().flatten().filter(|s| **s != "latin").copied();
    let Some(main) = others.next() else {
        return vec![None; items.len()];
    };
    if others.any(|s| s != main) || !scripts.contains(&Some("latin")) {
        return vec![None; items.len()];
    }
    items
        .iter()
        .zip(&scripts)
        .map(|(item, script)| match script {
            Some("latin") if looks_english(&item_text(item)) => {
                Some(("en".to_owned(), LanguageRole::Translation))
            }
            Some("latin") => Some((format!("{main}-Latn"), LanguageRole::Transliteration)),
            Some(code) => Some(((*code).to_owned(), LanguageRole::Primary)),
            None => None,
        })
        .collect()
}

pub(crate) fn union(
    rects: impl Iterator<Item = (f32, f32, f32, f32)>,
) -> Option<(f32, f32, f32, f32)> {
    rects.fold(None, |acc, (x, y, w, h)| {
        Some(match acc {
            None => (x, y, w, h),
            Some((ax, ay, aw, ah)) => {
                let (left, top) = (ax.min(x), ay.min(y));
                let (right, bottom) = ((ax + aw).max(x + w), (ay + ah).max(y + h));
                (left, top, right - left, bottom - top)
            }
        })
    })
}

fn overlap(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> bool {
    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
}

/// Fit several text boxes into one theme text area, keeping their arrangement: the area
/// they cover together is mapped onto `area_style`'s rectangle. Returns the new
/// rectangle of each box as (x, y, w, h). `None`, leaving the theme's usual
/// box-for-box merge, when there are fewer than two boxes, any is tagged with a
/// language (the output lays those out in the configured order), any lacks pixel
/// geometry, or two share a position, so there is no arrangement to keep. The boxes must
/// also be peers, with the same run styles and no box under half the height of another: a
/// footer or caption beside the lyrics keeps its own place and style.
pub fn fit_boxes(boxes: &[&Item], area_style: &str) -> Option<Vec<(f32, f32, f32, f32)>> {
    if boxes.len() < 2 || boxes.iter().any(|item| item_language(item).is_some()) {
        return None;
    }
    let rects = boxes
        .iter()
        .map(|item| item_rect(&item.style))
        .collect::<Option<Vec<_>>>()?;
    let run_styles = |item: &Item| -> std::collections::BTreeSet<String> {
        let runs = item.lines.iter().flatten().flat_map(|line| &line.text);
        runs.map(|run| run.style.clone()).collect()
    };
    let first_styles = run_styles(boxes[0]);
    let tallest = rects.iter().map(|r| r.3).fold(0.0, f32::max);
    if boxes[1..].iter().any(|b| run_styles(b) != first_styles)
        || rects.iter().any(|r| r.3 * 2.0 < tallest)
    {
        return None;
    }
    let centre = |&(x, y, w, h): &(f32, f32, f32, f32)| (x + w / 2.0, y + h / 2.0);
    if rects
        .iter()
        .enumerate()
        .any(|(i, a)| rects[i + 1..].iter().any(|b| centre(a) == centre(b)))
    {
        return None;
    }
    let (x, y, w, h) = item_rect(area_style)?;
    let (left, top, width, height) = union(rects.iter().copied())?;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let (sx, sy) = (w / width, h / height);
    // Edges land on whole pixels, so applying the theme again moves nothing.
    Some(
        rects
            .iter()
            .map(|r| {
                let l = (x + (r.0 - left) * sx).round();
                let t = (y + (r.1 - top) * sy).round();
                let right = (x + (r.0 + r.2 - left) * sx).round();
                let bottom = (y + (r.1 + r.3 - top) * sy).round();
                (l, t, right - l, bottom - t)
            })
            .collect(),
    )
}

/// What an output shows, applied after the output's theme merge. `shown`: language codes
/// the Look shows, in the order the Look lists them; empty = all, as authored. Languages
/// come from [`infer_languages`] (tags, or the script of untagged bilingual slides).
/// - Untagged ordinary items always pass through unchanged, in place.
/// - Language boxes not in `shown` are dropped; when that would drop all of them, the
///   main language is kept.
/// - Nothing dropped and nothing reordered: the slide is shown as authored, unless a theme
///   moved a box on top of another, in which case the boxes are re-stacked
///   ([`stack_rects`]) in the area they cover together, keeping their own styles.
/// - One left: it fills the area all the language boxes covered together; a secondary
///   language also takes the main language's run styles, so it shows full size.
/// - Several left: re-stacked in that area in the Look's order. The first one leads: it
///   is full size, taking the main language's run styles when it is not the main
///   language. The rest follow smaller ([`follower_style`] of the main language's first
///   run style), so "Spanish, English" shows Spanish large with English beneath it.
pub fn compose_for_output(items: &[Item], shown: &[String]) -> Vec<Item> {
    let languages = infer_languages(items);
    let tagged: Vec<usize> = (0..items.len())
        .filter(|&i| languages[i].is_some())
        .collect();
    if tagged.is_empty() {
        return items.to_vec();
    }
    let role = |i: usize| {
        languages[i]
            .as_ref()
            .map_or(LanguageRole::Primary, |(_, role)| *role)
    };
    let code = |i: usize| languages[i].as_ref().map(|(code, _)| code.as_str());
    let main = tagged
        .iter()
        .copied()
        .find(|&i| role(i) == LanguageRole::Primary)
        .unwrap_or(tagged[0]);
    let mut kept: Vec<usize> = tagged
        .iter()
        .copied()
        .filter(|&i| {
            shown.is_empty() || code(i).is_some_and(|code| shown.iter().any(|s| s == code))
        })
        .collect();
    // The Look's order; boxes of the same language keep their authored order.
    kept.sort_by_key(|&i| shown.iter().position(|s| Some(s.as_str()) == code(i)));
    if kept.is_empty() {
        kept.push(main);
    }
    let rects: Vec<Option<(f32, f32, f32, f32)>> =
        tagged.iter().map(|&i| item_rect(&items[i].style)).collect();
    let area = if rects.iter().all(Option::is_some) {
        union(rects.iter().flatten().copied())
    } else {
        None
    };
    let as_authored = kept == tagged;
    if as_authored {
        let known: Vec<_> = rects.iter().flatten().collect();
        let overlapping = known
            .iter()
            .enumerate()
            .any(|(a, ra)| known[a + 1..].iter().any(|rb| overlap(**ra, **rb)));
        if !overlapping || area.is_none() {
            return items.to_vec();
        }
    }
    let roles: Vec<LanguageRole> = kept.iter().map(|&i| role(i)).collect();
    // Stacking shares: as authored, by role; otherwise the lead takes the main share.
    let stack_roles: Vec<LanguageRole> = if as_authored {
        roles.clone()
    } else {
        roles
            .iter()
            .enumerate()
            .map(|(offset, &role)| match (offset, role) {
                (0, _) => LanguageRole::Primary,
                (_, LanguageRole::Primary) => LanguageRole::Translation,
                (_, role) => role,
            })
            .collect()
    };
    let stacked = area.map(|area| stack_rects(area, &stack_roles));
    let main_lines = items[main].lines.clone().unwrap_or_default();
    let main_style = main_lines
        .iter()
        .flat_map(|line| &line.text)
        .next()
        .map(|run| run.style.clone());
    let mut visible = Vec::new();
    for (index, item) in items.iter().enumerate() {
        if languages[index].is_none() {
            visible.push(item.clone());
            continue;
        }
        let Some(offset) = kept.iter().position(|&k| k == index) else {
            continue;
        };
        let mut item = item.clone();
        if let Some(stacked) = &stacked {
            set_rect(&mut item, stacked[offset]);
        }
        if as_authored {
            // Only re-stacked to undo an overlap; styles stay as authored.
        } else if offset == 0 {
            // The lead shows full size, in the main language's styles.
            if index != main {
                take_main_styles(&mut item, &main_lines, main_style.as_deref());
            }
        } else if roles[offset] != LanguageRole::Primary || index == main {
            if let Some(main_style) = &main_style {
                let style = follower_style(main_style, roles[offset]);
                for run in item
                    .lines
                    .iter_mut()
                    .flatten()
                    .flat_map(|line| &mut line.text)
                {
                    run.style.clone_from(&style);
                }
            }
        }
        visible.push(item);
    }
    visible
}

/// Give a box the main language's run styles, line by line and run by run.
fn take_main_styles(item: &mut Item, main_lines: &[Line], main_style: Option<&str>) {
    for (line_index, line) in item.lines.iter_mut().flatten().enumerate() {
        let template = main_lines.get(line_index).or_else(|| main_lines.last());
        for (run_index, run) in line.text.iter_mut().enumerate() {
            let style = template
                .and_then(|line| line.text.get(run_index).or_else(|| line.text.last()))
                .map(|run| run.style.as_str())
                .or(main_style);
            if let Some(style) = style {
                run.style = style.to_owned();
            }
        }
    }
}

/// Colour of the main language when a Look stacks it under another language.
pub const FOLLOWER_MAIN_COLOR: &str = "#D1D1D6";

/// Run style for a language stacked under the lead on an output: [`secondary_style`] for
/// a transliteration or translation; the main language itself is scaled the same way and
/// dimmed to [`FOLLOWER_MAIN_COLOR`].
pub fn follower_style(main_run_style: &str, role: LanguageRole) -> String {
    if role != LanguageRole::Primary {
        return secondary_style(main_run_style, role);
    }
    let mut style = add_style_string(main_run_style, "color", Some(FOLLOWER_MAIN_COLOR));
    if let Some(size) = style_value(main_run_style, "font-size").and_then(pixels) {
        let scaled = (f64::from(size) * SECONDARY_SCALE) as f32;
        style = add_style_string(&style, "font-size", Some(&format!("{scaled}px")));
    }
    style
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resplit::resplit_song;

    fn language(code: &str, role: LanguageRole) -> SongLanguage {
        SongLanguage {
            code: code.into(),
            name: language_name(code).into(),
            role,
            draft: role == LanguageRole::Translation,
            reviewed: Vec::new(),
        }
    }

    fn run_style(item: &Item) -> &str {
        &item.lines.as_ref().unwrap()[0].text[0].style
    }

    #[test]
    fn parses_labeled_and_plain_lyric_blocks() {
        let sections = parse_sections(
            "\r\n [Verse 1] \r\n  Amazing grace! How sweet the sound \r\nThat saved a wretch like me!\r\n \r\n\r\nChorus:\r\nI once was lost, but now am found\r\n\r\nWas blind, but now I see.\r\n",
        );
        assert_eq!(
            sections,
            [
                PastedSection {
                    label: "Verse 1".into(),
                    lines: [
                        "Amazing grace! How sweet the sound".into(),
                        "That saved a wretch like me!".into(),
                    ]
                    .to_vec(),
                },
                PastedSection {
                    label: "Chorus".into(),
                    lines: vec!["I once was lost, but now am found".into()],
                },
                PastedSection {
                    label: "Section 3".into(),
                    lines: vec!["Was blind, but now I see.".into()],
                },
            ]
        );
        for label in [
            "VERSE 2",
            "PRE-CHORUS",
            "Bridge",
            "Tag",
            "Intro",
            "Outro",
            "Refrain",
            "Coro",
        ] {
            assert_eq!(
                parse_sections(&format!("{label}\nWas blind, but now I see."))[0].label,
                label
            );
        }
        assert!(parse_sections("\n\t \n[Tag]").is_empty());
    }

    #[test]
    fn aligns_unequal_columns_and_uses_the_first_available_label() {
        let rows = align(&[
            parse_sections("[Verse 1]\nAmazing grace!"),
            parse_sections("Verso 1:\n¡Gracia asombrosa!\n\nCoro:\nAhora puedo ver."),
            vec![],
        ]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].label, "Verse 1");
        assert_eq!(
            rows[0].lines,
            [vec!["Amazing grace!"], vec!["¡Gracia asombrosa!"], vec![]]
        );
        assert_eq!(rows[1].label, "Coro");
        assert_eq!(rows[1].lines, [vec![], vec!["Ahora puedo ver."], vec![]]);
    }

    #[test]
    fn splits_each_column_in_half_and_merges_without_spacers() {
        let rows = align(&[
            parse_sections(
                "[Verse 1]\nAmazing grace!\nHow sweet the sound\nThat saved a wretch like me!",
            ),
            parse_sections("¡Gracia asombrosa!"),
            vec![],
        ]);
        let (first, second) = split_row(&rows[0]).unwrap();
        assert_eq!(first.label, "Verse 1");
        assert_eq!(second.label, "Verse 1 (2)");
        assert_eq!(
            first.lines,
            [
                vec!["Amazing grace!", "How sweet the sound"],
                vec!["¡Gracia asombrosa!"],
                vec![],
            ]
        );
        assert_eq!(
            second.lines,
            [vec!["That saved a wretch like me!"], vec![], vec![]]
        );
        assert!(split_row(&second).is_none());
        assert_eq!(merge_rows(&first, &second), rows[0]);
    }

    #[test]
    fn builds_tagged_stacked_song_with_group_membership_and_persisted_languages() {
        // Pass the columns out of role order and confirm the lyrics follow their codes.
        let languages = [
            language("en", LanguageRole::Translation),
            language("hi", LanguageRole::Primary),
            language("hi-Latn", LanguageRole::Transliteration),
        ];
        let rows = align(&[
            parse_sections("Coro:\nHoly, holy, holy!\nLord God Almighty!\nMerciful and mighty!"),
            parse_sections("Coro:\nपवित्र, पवित्र, पवित्र!\nहे सर्वशक्तिमान प्रभु!"),
            parse_sections("Pavitra, pavitra, pavitra!\nHe sarvashaktiman prabhu!"),
        ]);
        let show = build_song("Holy, Holy, Holy", &languages, &rows, LyricSplit::Fixed(1));
        assert_eq!(show.settings.active_layout, "default");
        assert_eq!(show.settings.template.as_deref(), Some(LYRIC_THEME_ID));
        let entries = &show.layouts["default"].slides;
        assert_eq!(entries.len(), 2);
        let slide = &show.slides[&entries[0].id];
        assert_eq!(slide.group.as_deref(), Some("Coro"));
        assert_eq!(slide.global_group.as_deref(), Some("chorus"));
        assert_eq!(slide.color.as_deref(), Some("#f525d2"));
        assert_eq!(slide.children.as_ref().unwrap(), &[entries[1].id.clone()]);
        for (item, language) in
            slide
                .items
                .iter()
                .zip([&languages[1], &languages[2], &languages[0]])
        {
            assert_eq!(item_language(item), Some(language.code.as_str()));
            assert_eq!(item_role(item), language.role);
        }
        assert_eq!(
            slide
                .items
                .iter()
                .map(|item| item.lines.as_ref().unwrap()[0].text[0].value.as_str())
                .collect::<Vec<_>>(),
            [
                "पवित्र, पवित्र, पवित्र!",
                "Pavitra, pavitra, pavitra!",
                "Holy, holy, holy!"
            ]
        );
        let rects: Vec<_> = slide
            .items
            .iter()
            .map(|item| item_rect(&item.style).unwrap())
            .collect();
        assert_eq!(rects[0].0, 100.0);
        assert_eq!(rects[0].1, 60.0);
        assert!(rects[0].1 + rects[0].3 < rects[1].1);
        assert!(rects[1].1 + rects[1].3 < rects[2].1);
        assert!((rects[2].1 + rects[2].3 - 1020.0).abs() < 0.001);
        let content_height: f32 = rects.iter().map(|rect| rect.3).sum();
        for (rect, share) in rects.iter().zip([1.0 / 2.8, 0.9 / 2.8, 0.9 / 2.8]) {
            assert!((rect.3 / content_height - share).abs() < 0.001);
        }
        let first_translation = slide.items[2].lines.as_ref().unwrap();
        assert_eq!(first_translation.len(), 2);
        assert_eq!(first_translation[1].text[0].value, "Lord God Almighty!");
        let continuation = &show.slides[&entries[1].id].items[2];
        assert_eq!(
            continuation.lines.as_ref().unwrap()[0].text[0].value,
            "Merciful and mighty!"
        );
        assert_eq!(run_style(&slide.items[0]), LYRIC_RUN_STYLE);
        assert_eq!(
            style_value(run_style(&slide.items[1]), "color"),
            Some("#C8B8FF")
        );
        assert_eq!(
            style_value(run_style(&slide.items[2]), "color"),
            Some("#FFD966")
        );
        let json = serde_json::to_value(show).unwrap();
        assert_eq!(json[SHOW_LANGUAGES_KEY][2]["draft"], true);
        let mut restored: Show = serde_json::from_value(json).unwrap();
        assert_eq!(
            song_languages(&restored),
            [
                languages[1].clone(),
                languages[2].clone(),
                languages[0].clone()
            ]
        );
        set_song_languages(&mut restored, &[]);
        assert!(song_languages(&restored).is_empty());
        assert_eq!(language_name("zh-Hant"), "Chinese (Traditional)");
        assert_eq!(language_name("hi-Latn"), "hi-Latn");
    }

    #[test]
    fn preserves_repeated_row_labels_and_rows_with_only_a_translation() {
        let rows = align(&[
            parse_sections("PRE-CHORUS 1:\nWas blind, but now I see.\n\nPRE-CHORUS 1:\nWas blind, but now I see."),
            parse_sections("Ahora puedo ver.\n\nAhora puedo ver.\n\nOutro:\nAhora puedo ver."),
        ]);
        let show = build_song(
            "Amazing Grace",
            &[
                language("en", LanguageRole::Primary),
                language("es", LanguageRole::Translation),
            ],
            &rows,
            LyricSplit::WholeSection,
        );
        let resplit = resplit_song(&show, LyricSplit::WholeSection);
        assert!(!resplit.custom_order);
        let entries = &resplit.show.layouts["default"].slides;
        assert_eq!(entries.len(), 3);
        assert_eq!(
            resplit.show.slides[&entries[0].id].global_group.as_deref(),
            Some("pre_chorus")
        );
        let last = &resplit.show.slides[&entries[2].id];
        assert_eq!(last.global_group.as_deref(), Some("outro"));
        assert_eq!(last.items.len(), 1);
        assert_eq!(item_language(&last.items[0]), Some("es"));
    }

    fn output_items() -> Vec<Item> {
        let mut primary = lyric_box(
            &language("en", LanguageRole::Primary),
            &["Amazing grace!".into()],
        );
        primary.style = "left:200px;top:300px;width:1000px;height:600px;".into();
        primary.lines.as_mut().unwrap()[0].text[0].style =
            "font-size:100px;font-family:Arial;color:#FFFFFF;text-shadow:1px 1px #000;".into();
        let mut translation = lyric_box(
            &language("es", LanguageRole::Translation),
            &["¡Gracia asombrosa!".into()],
        );
        translation.style.push_str("background:#000;");
        let transliteration = lyric_box(
            &language("en-Latn", LanguageRole::Transliteration),
            &["Amazing grace!".into()],
        );
        vec![
            primary,
            Item::text("Amazing Grace"),
            transliteration,
            translation,
        ]
    }

    /// The area every language box covers together.
    fn tagged_area(items: &[Item]) -> (f32, f32, f32, f32) {
        union(
            [0, 2, 3]
                .into_iter()
                .map(|i| item_rect(&items[i].style).unwrap()),
        )
        .unwrap()
    }

    #[test]
    fn infers_malayalam_with_transliteration_and_keeps_authored_layout() {
        let mut latin = Item::text("KALVARI KALVARI KARTHAN");
        latin.style = "left:26px;top:14px;width:1870px;height:500px;".into();
        let mut malayalam = Item::text("കാൽവറി കാൽവറി കർത്തൻ");
        malayalam.style = "left:26px;top:555px;width:1860px;height:487px;".into();
        let items = vec![latin, malayalam];
        let inferred = infer_languages(&items);
        assert_eq!(
            inferred[0],
            Some(("ml-Latn".into(), LanguageRole::Transliteration))
        );
        assert_eq!(inferred[1], Some(("ml".into(), LanguageRole::Primary)));
        // All languages: exactly as authored.
        assert_eq!(compose_for_output(&items, &[]), items);
        // Malayalam only: the script box fills the area both covered.
        let only = compose_for_output(&items, &["ml".into()]);
        assert_eq!(only.len(), 1);
        assert_eq!(
            item_rect(&only[0].style),
            Some((26.0, 14.0, 1870.0, 1028.0))
        );
        // English beside Hindi reads as a translation.
        let english = Item::text("Amazing grace, how sweet the sound that saved a wretch like me");
        let hindi = Item::text("अद्भुत अनुग्रह, कितना मधुर");
        let inferred = infer_languages(&[hindi, english]);
        assert_eq!(inferred[1], Some(("en".into(), LanguageRole::Translation)));
        // Two Latin languages, or a single script, stay ordinary text.
        assert_eq!(
            infer_languages(&[
                Item::text("Holy, holy, holy"),
                Item::text("Santo, santo, santo")
            ]),
            vec![None, None]
        );
    }

    #[test]
    fn composes_filtered_output_and_reflows_inside_the_themed_box() {
        let items = output_items();
        let output = compose_for_output(&items, &["en".into(), "es".into()]);
        assert_eq!(output.len(), 3);
        assert_eq!(output[1], items[1]);
        assert_eq!(item_language(&output[2]), Some("es"));
        let area = tagged_area(&items);
        let primary = item_rect(&output[0].style).unwrap();
        let translation = item_rect(&output[2].style).unwrap();
        assert_eq!((primary.0, primary.1, primary.2), (area.0, area.1, area.2));
        let usable_height = primary.3 + translation.3;
        assert!((primary.3 / usable_height - 1.0 / 1.9).abs() < 0.001);
        assert!(primary.1 + primary.3 < translation.1);
        assert!((translation.1 + translation.3 - (area.1 + area.3)).abs() < 0.001);
        assert_eq!(run_style(&output[0]), run_style(&items[0]));
        let secondary = run_style(&output[2]);
        assert_eq!(style_value(secondary, "font-size"), Some("90px"));
        assert_eq!(style_value(secondary, "color"), Some("#FFD966"));
        assert_eq!(style_value(secondary, "font-family"), Some("Arial"));
        assert_eq!(style_value(secondary, "text-shadow"), Some("1px 1px #000"));
        let all = compose_for_output(&items, &[]);
        assert_eq!(all.len(), items.len());
        assert_eq!(item_language(&all[2]), Some("en-Latn"));
    }

    #[test]
    fn promotes_a_single_language_and_falls_back_to_the_first_tagged_box() {
        let items = output_items();
        let output = compose_for_output(&items, &["es".into()]);
        assert_eq!(output.len(), 2);
        assert_eq!(output[0], items[1]);
        assert_eq!(item_language(&output[1]), Some("es"));
        assert_eq!(item_rect(&output[1].style), Some(tagged_area(&items)));
        assert_eq!(style_value(&output[1].style, "background"), Some("#000"));
        assert_eq!(run_style(&output[1]), run_style(&items[0]));
        assert_eq!(
            output[1].lines.as_ref().unwrap()[0].text[0].value,
            "¡Gracia asombrosa!"
        );
        let fallback = compose_for_output(&items, &["fr".into()]);
        assert_eq!(fallback.len(), 2);
        assert_eq!(item_language(&fallback[0]), Some("en"));
        assert_eq!(item_rect(&fallback[0].style), Some(tagged_area(&items)));
        assert_eq!(fallback[1], items[1]);
        assert_eq!(
            compose_for_output(&items[1..2], &["es".into()]),
            items[1..2]
        );
    }

    #[test]
    fn stacks_several_languages_in_the_looks_order_with_the_first_leading() {
        let items = output_items();
        let area = tagged_area(&items);
        // Spanish screen: Spanish leads at full size, English follows smaller and dimmer.
        let output = compose_for_output(&items, &["es".into(), "en".into()]);
        assert_eq!(output.len(), 3, "transliteration dropped, title kept");
        assert_eq!(output[1], items[1]);
        let english = item_rect(&output[0].style).unwrap();
        let spanish = item_rect(&output[2].style).unwrap();
        assert_eq!(spanish.1, area.1, "the lead is on top");
        assert!(spanish.1 + spanish.3 < english.1);
        assert!(spanish.3 > english.3, "the lead gets the larger share");
        assert_eq!(run_style(&output[2]), run_style(&items[0]));
        let follower = run_style(&output[0]);
        assert_eq!(style_value(follower, "font-size"), Some("90px"));
        assert_eq!(style_value(follower, "color"), Some(FOLLOWER_MAIN_COLOR));
        assert_eq!(style_value(follower, "font-family"), Some("Arial"));
        assert_eq!(style_value(&output[2].style, "background"), Some("#000"));

        // Two secondaries without the main language: the first leads at full size.
        let output = compose_for_output(&items, &["es".into(), "en-Latn".into()]);
        assert_eq!(output.len(), 3);
        assert_eq!(item_language(&output[1]), Some("en-Latn"));
        assert_eq!(run_style(&output[2]), run_style(&items[0]));
        let transliteration = run_style(&output[1]);
        assert_eq!(style_value(transliteration, "color"), Some("#C8B8FF"));
        assert_eq!(style_value(transliteration, "font-size"), Some("90px"));
        assert!(item_rect(&output[2].style).unwrap().1 < item_rect(&output[1].style).unwrap().1);

        // Every language in the authored order is the same as showing all languages.
        let listed: Vec<String> = ["en", "en-Latn", "es"].map(Into::into).to_vec();
        assert_eq!(
            compose_for_output(&items, &listed),
            compose_for_output(&items, &[])
        );
        // The same languages in another order are re-stacked with the new lead on top.
        let reordered: Vec<String> = ["es", "en", "en-Latn"].map(Into::into).to_vec();
        let output = compose_for_output(&items, &reordered);
        assert_eq!(output.len(), 4);
        let tops: Vec<f32> = [3, 0, 2]
            .map(|i| item_rect(&output[i].style).unwrap().1)
            .to_vec();
        assert!(
            tops[0] < tops[1] && tops[1] < tops[2],
            "Spanish, English, transliteration"
        );
        // Codes the song doesn't have are skipped.
        let output = compose_for_output(&items, &["fr".into(), "es".into(), "en".into()]);
        assert_eq!(run_style(&output[2]), run_style(&items[0]));
    }
}

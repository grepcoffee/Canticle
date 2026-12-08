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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

fn section_group(label: &str) -> Option<&'static str> {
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
/// has lines on that slide, stacked with [`stack_rects`]. The default ProWorship lyric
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

fn lyric_box(language: &SongLanguage, lines: &[String]) -> Item {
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
/// Primary gets most of the height; VerseSync's proportions: primary+translit+trans
/// 55/20/25, primary+one 62/38, a lone language the whole area. Small gaps between.
pub fn stack_rects(
    area: (f32, f32, f32, f32),
    roles: &[LanguageRole],
) -> Vec<(f32, f32, f32, f32)> {
    if roles.len() <= 1 {
        return roles.iter().map(|_| area).collect();
    }
    let (x, mut y, width, height) = area;
    let count = roles.len() as f32;
    let gap = 16.0_f32.min(height / (4.0 * count)).max(0.0);
    let content_height = height - gap * (count - 1.0);
    let has_primary = roles.contains(&LanguageRole::Primary);
    let weight = |role: &LanguageRole| match (has_primary, roles.len(), role) {
        (false, _, _) => 1.0,
        (true, 2, LanguageRole::Primary) => 62.0,
        (true, 2, _) => 38.0,
        (true, _, LanguageRole::Primary) => 55.0,
        (true, _, LanguageRole::Transliteration) => 20.0,
        (true, _, LanguageRole::Translation) => 25.0,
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

fn item_rect(style: &str) -> Option<(f32, f32, f32, f32)> {
    let [Some(x), Some(y), Some(w), Some(h)] =
        RECT_KEYS.map(|key| style_value(style, key).and_then(pixels))
    else {
        return None;
    };
    Some((x, y, w, h))
}

fn set_rect(item: &mut Item, (x, y, w, h): (f32, f32, f32, f32)) {
    for (key, value) in RECT_KEYS.into_iter().zip([x, y, w, h]) {
        item.style = add_style_string(&item.style, key, Some(&format!("{value}px")));
    }
}

/// Run style for a secondary language derived from the primary's run style: font size
/// scaled (transliteration 0.6, translation 0.6) and a colour (transliteration
/// `#C8B8FF` lavender, translation `#FFD966` gold). Other properties kept.
pub fn secondary_style(primary_run_style: &str, role: LanguageRole) -> String {
    let color = match role {
        LanguageRole::Primary => return primary_run_style.into(),
        LanguageRole::Transliteration => "#C8B8FF",
        LanguageRole::Translation => "#FFD966",
    };
    let mut style = add_style_string(primary_run_style, "color", Some(color));
    if let Some(size) = style_value(primary_run_style, "font-size").and_then(pixels) {
        let scaled = (f64::from(size) * 0.6) as f32;
        style = add_style_string(&style, "font-size", Some(&format!("{scaled}px")));
    }
    style
}

/// What an output shows, applied after the output's theme merge. `shown`: language codes
/// the Look shows; empty = all.
/// - Untagged items always pass through unchanged, in place.
/// - Tagged text boxes not in `shown` are dropped; when that would drop every tagged
///   box, the first tagged box is kept.
/// - One tagged box left: it takes the rectangle (`left/top/width/height` in `style`) of
///   the slide's first tagged box and that box's run styles, so a translation-only screen
///   shows it full size with the main styling.
/// - Several left: re-stacked with [`stack_rects`] inside the first tagged box's
///   rectangle, in their original order, by their [`item_role`]s; each secondary's runs
///   get [`secondary_style`] of the first tagged box's first run style.
///
/// The surviving items keep their relative order. No tagged items: returned unchanged.
pub fn compose_for_output(items: &[Item], shown: &[String]) -> Vec<Item> {
    let mut tagged = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| text_language(item).map(|code| (index, code)));
    let Some((first, _)) = tagged.clone().next() else {
        return items.to_vec();
    };
    let mut kept: Vec<_> = tagged
        .by_ref()
        .filter_map(|(index, code)| {
            (shown.is_empty() || shown.iter().any(|shown| shown == code)).then_some(index)
        })
        .collect();
    if kept.is_empty() {
        kept.push(first);
    }
    let main = &items[first];
    let roles: Vec<_> = kept.iter().map(|&index| item_role(&items[index])).collect();
    let rects = item_rect(&main.style).map(|area| stack_rects(area, &roles));
    let main_lines = main.lines.as_deref().unwrap_or_default();
    let main_style = main_lines
        .iter()
        .flat_map(|line| &line.text)
        .next()
        .map(|run| run.style.as_str());
    let mut visible = Vec::new();
    let mut selection = kept.iter().copied().enumerate().peekable();
    for (index, item) in items.iter().enumerate() {
        if text_language(item).is_none() {
            visible.push(item.clone());
            continue;
        }
        let Some((offset, _)) = selection.next_if(|&(_, selected)| selected == index) else {
            continue;
        };
        let mut item = item.clone();
        if kept.len() == 1 {
            if index != first {
                for key in RECT_KEYS {
                    item.style = add_style_string(&item.style, key, style_value(&main.style, key));
                }
                for (line_index, line) in item.lines.iter_mut().flatten().enumerate() {
                    let template = main_lines.get(line_index).or_else(|| main_lines.last());
                    for (run_index, run) in line.text.iter_mut().enumerate() {
                        let style = template
                            .and_then(|line| line.text.get(run_index).or_else(|| line.text.last()))
                            .map(|run| run.style.as_str())
                            .or(main_style);
                        if let Some(style) = style {
                            run.style = style.into();
                        }
                    }
                }
            }
        } else {
            if let Some(rects) = &rects {
                set_rect(&mut item, rects[offset]);
            }
            if roles[offset] != LanguageRole::Primary {
                if let Some(main_style) = main_style {
                    let style = secondary_style(main_style, roles[offset]);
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
        }
        visible.push(item);
    }
    visible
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
        assert_eq!(rects[0].1, 140.0);
        assert!(rects[0].1 + rects[0].3 < rects[1].1);
        assert!(rects[1].1 + rects[1].3 < rects[2].1);
        assert!((rects[2].1 + rects[2].3 - 940.0).abs() < 0.001);
        let content_height: f32 = rects.iter().map(|rect| rect.3).sum();
        for (rect, share) in rects.iter().zip([0.55, 0.20, 0.25]) {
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

    #[test]
    fn composes_filtered_output_and_reflows_inside_the_themed_box() {
        let items = output_items();
        let output = compose_for_output(&items, &["en".into(), "es".into()]);
        assert_eq!(output.len(), 3);
        assert_eq!(output[1], items[1]);
        assert_eq!(item_language(&output[2]), Some("es"));
        let area = item_rect(&items[0].style).unwrap();
        let primary = item_rect(&output[0].style).unwrap();
        let translation = item_rect(&output[2].style).unwrap();
        assert_eq!((primary.0, primary.1, primary.2), (area.0, area.1, area.2));
        let usable_height = primary.3 + translation.3;
        assert!((primary.3 / usable_height - 0.62).abs() < 0.001);
        assert!(primary.1 + primary.3 < translation.1);
        assert!((translation.1 + translation.3 - (area.1 + area.3)).abs() < 0.001);
        assert_eq!(run_style(&output[0]), run_style(&items[0]));
        let secondary = run_style(&output[2]);
        assert_eq!(style_value(secondary, "font-size"), Some("60px"));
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
        assert_eq!(item_rect(&output[1].style), item_rect(&items[0].style));
        assert_eq!(style_value(&output[1].style, "background"), Some("#000"));
        assert_eq!(run_style(&output[1]), run_style(&items[0]));
        assert_eq!(
            output[1].lines.as_ref().unwrap()[0].text[0].value,
            "¡Gracia asombrosa!"
        );
        assert_eq!(compose_for_output(&items, &["fr".into()]), items[..2]);
        assert_eq!(
            compose_for_output(&items[1..2], &["es".into()]),
            items[1..2]
        );
    }
}

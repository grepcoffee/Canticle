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

use serde::{Deserialize, Serialize};

use crate::{resplit::LyricSplit, Item, Show};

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
    todo!("language_name({code})")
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
    todo!("song_languages({})", show.name)
}

pub fn set_song_languages(show: &mut Show, languages: &[SongLanguage]) {
    todo!("set_song_languages({}, {})", show.name, languages.len())
}

/// A text box's language code, if tagged.
pub fn item_language(item: &Item) -> Option<&str> {
    item.extra.get(LANGUAGE_KEY).and_then(|v| v.as_str())
}

/// A tagged box's role; `Primary` when the tag is missing or unknown.
pub fn item_role(item: &Item) -> LanguageRole {
    item.extra
        .get(LANGUAGE_ROLE_KEY)
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}

pub fn set_item_language(item: &mut Item, code: &str, role: LanguageRole) {
    item.extra.insert(LANGUAGE_KEY.into(), code.into());
    item.extra.insert(LANGUAGE_ROLE_KEY.into(), serde_json::to_value(role).expect("role serializes"));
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
    todo!("parse_sections({} bytes)", text.len())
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
    todo!("align({} columns)", columns.len())
}

/// Split a row in two at the middle of each language (ceil of half stays in the first),
/// like VerseSync's split. The second row's label gets " (2)". `None` when every
/// language has at most one line.
pub fn split_row(row: &AlignedRow) -> Option<(AlignedRow, AlignedRow)> {
    todo!("split_row({})", row.label)
}

/// Join two rows: each language's lines are concatenated (no blank spacer); the first
/// row's label is kept.
pub fn merge_rows(first: &AlignedRow, second: &AlignedRow) -> AlignedRow {
    todo!("merge_rows({}, {})", first.label, second.label)
}

/// Build a song from lined-up rows. One group per row (label → `group`, a matching
/// `globalGroup` like VerseSync: chorus/bridge/pre_chorus/intro/outro/tag/verse, the
/// app's group colours), split into slides by `split` using the PRIMARY language's line
/// count; the other languages are cut at the proportional positions so each slide
/// carries the matching part. Every slide gets one tagged text box per language that
/// has lines on that slide, stacked with [`stack_rects`]. The default ProWorship lyric
/// style is used for the primary; secondaries get [`secondary_style`]. Show languages are
/// saved with [`set_song_languages`].
pub fn build_song(name: &str, languages: &[SongLanguage], rows: &[AlignedRow], split: LyricSplit) -> Show {
    todo!("build_song({name}, {}, {}, {split:?})", languages.len(), rows.len())
}

/// Stacked boxes for `roles` (in display order) inside `area` (x, y, w, h in px).
/// Primary gets most of the height; VerseSync's proportions: primary+translit+trans
/// 55/20/25, primary+one 62/38, a lone language the whole area. Small gaps between.
pub fn stack_rects(area: (f32, f32, f32, f32), roles: &[LanguageRole]) -> Vec<(f32, f32, f32, f32)> {
    todo!("stack_rects({area:?}, {roles:?})")
}

/// Run style for a secondary language derived from the primary's run style: font size
/// scaled (transliteration 0.6, translation 0.6) and a colour (transliteration
/// `#C8B8FF` lavender, translation `#FFD966` gold). Other properties kept.
pub fn secondary_style(primary_run_style: &str, role: LanguageRole) -> String {
    todo!("secondary_style({primary_run_style}, {role:?})")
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
/// The surviving items keep their relative order. No tagged items: returned unchanged.
pub fn compose_for_output(items: &[Item], shown: &[String]) -> Vec<Item> {
    todo!("compose_for_output({}, {:?})", items.len(), shown)
}

#[cfg(test)]
mod tests {}

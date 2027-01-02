//! Lyrics in English letters: Malayalam and Tamil slide text romanised on the way to the
//! screen, for people who speak the language but can't read the script. Nothing is written
//! to the song.
//!
//! Lyric or verse text is never taken off the screen on a guess. A line of script gives way
//! to a tagged transliteration (`ml-Latn`, `ta-Latn`) only when that replaces it, as
//! [`replaced_lines`] decides; untagged Latin text might be anything, so it stays. Where a
//! box of it may already be the transliteration, no letters are generated.
//!
//! [`compose_for_look`] is [`compose_for_output`] plus that. The spelling is a singing aid,
//! not a scholarly romanisation.
//!
//! The display spellings and the Tamil table are ported from TransliterationKit
//! (<https://github.com/kevinissac/TransliterationKit>, MIT, Copyright (c) 2026 Kevin
//! Issac; licence text in THIRD_PARTY_NOTICES.md), with Tamil changes noted at
//! [`tamil_cluster`] and [`tamil_consonant`].
//!
//! Reading an old-style chillu (consonant, virama, joiner) as a chillu, and "nta" typed
//! with a chillu n as "nt", are adapted from `src/js/columns.js` of WorshipBeam Desktop
//! (<https://github.com/WorshipBeam/worshipbeam-desktop>, GPL-3.0, Copyright (C) 2026
//! WorshipBeam; see THIRD_PARTY_NOTICES.md).

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::chords::{strip_inline_chords, strip_items_inline_chords};
use crate::languages::{
    compose_for_output, dominant_script, infer_languages, item_language, item_rect, item_text,
    looks_english, secondary_style, set_item_language, set_rect, stack_rects, text_language,
    LanguageRole,
};
use crate::lyric_style::LYRIC_ITEM_STYLE;
use crate::malayalam::{consonant_latin, other_latin, sign_latin};
use crate::{
    add_style_string, declaration, padding, text_area, text_metrics, Item, ItemType, Line,
    TextMetrics, TextRun, DEFAULT_TEXT_METRICS,
};

/// A Look's choice for Malayalam and Tamil text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EnglishLetters {
    #[default]
    Off,
    /// English letters under the script.
    Under,
    /// English letters in place of the script.
    Instead,
}

impl EnglishLetters {
    pub const ALL: [Self; 3] = [Self::Off, Self::Under, Self::Instead];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Under => "Under the script",
            Self::Instead => "Instead of the script",
        }
    }
}

/// What an output does to a slide's text after composing it: which lines are left is
/// what the transliteration is judged against.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LineRules {
    /// At most this many lines in each box; 0 for no limit.
    pub max_lines: usize,
    /// Take inline chords out of the text, as audience screens do for songs.
    pub strip_chords: bool,
}

impl LineRules {
    /// How many of `lines` the limit keeps. Empty lines are spacing, not content, so
    /// they are skipped past before counting.
    fn kept(self, lines: &[Line]) -> usize {
        if self.max_lines == 0 {
            return lines.len();
        }
        let mut counted = 0;
        lines
            .iter()
            .position(|line| {
                counted += usize::from(line.text.iter().any(|run| {
                    if self.strip_chords {
                        !strip_inline_chords(&run.value).trim().is_empty()
                    } else {
                        !run.value.trim().is_empty()
                    }
                }));
                counted > self.max_lines
            })
            .unwrap_or(lines.len())
    }

    pub fn apply(self, items: &mut [Item]) {
        if self.strip_chords {
            strip_items_inline_chords(items);
        }
        for lines in items.iter_mut().filter_map(|item| item.lines.as_mut()) {
            lines.truncate(self.kept(lines));
        }
    }
}

/// A script's spelling rules.
struct Script {
    virama: char,
    /// Written for a virama that ends a word.
    final_virama: &'static str,
    /// Clusters that don't sound like the sum of their letters, longest first.
    clusters: fn(&[char]) -> Option<(&'static str, usize)>,
    consonant: fn(char) -> Option<&'static str>,
    sign: fn(char) -> Option<&'static str>,
    other: fn(char) -> Option<&'static str>,
}

const MALAYALAM: Script = Script {
    virama: '\u{0D4D}',
    final_virama: "u",
    clusters: malayalam_cluster,
    consonant: malayalam_consonant,
    sign: sign_latin,
    other: other_latin,
};

const TAMIL: Script = Script {
    virama: '\u{0BCD}',
    final_virama: "",
    clusters: tamil_cluster,
    consonant: tamil_consonant,
    sign: tamil_sign,
    other: tamil_other,
};

fn longest(table: &[(&str, &'static str)], chars: &[char]) -> Option<(&'static str, usize)> {
    table.iter().find_map(|&(cluster, latin)| {
        let length = cluster.chars().count();
        (chars.len() >= length && cluster.chars().eq(chars[..length].iter().copied()))
            .then_some((latin, length))
    })
}

fn malayalam_cluster(chars: &[char]) -> Option<(&'static str, usize)> {
    longest(
        &[
            ("ന്ത്യ", "nthy"),
            ("ക്ക", "kk"),
            ("ഗ്ഗ", "gg"),
            ("ങ്ങ", "ng"),
            ("ച്ച", "cch"),
            ("ജ്ജ", "jj"),
            ("ഞ്ഞ", "nj"),
            ("ട്ട", "tt"),
            ("ണ്ണ", "nn"),
            ("ത്ത", "th"),
            ("ദ്ദ", "ddh"),
            ("ദ്ധ", "ddh"),
            ("ന്ന", "nn"),
            ("ന്ത", "nth"),
            ("ങ്ക", "nk"),
            ("ണ്ട", "nd"),
            ("ബ്ബ", "bb"),
            ("പ്പ", "pp"),
            ("മ്മ", "mm"),
            ("യ്യ", "yy"),
            ("ല്ല", "ll"),
            ("വ്വ", "vv"),
            ("ശ്ശ", "sh"),
            ("സ്സ", "s"),
            ("ക്സ", "ks"),
            ("ഞ്ച", "nch"),
            ("ക്ഷ", "ksh"),
            ("മ്പ", "mp"),
            ("റ്റ", "tt"),
            ("ന്റ", "nt"),
            // The newer encoding of ന്റ, with a chillu n.
            ("ൻ്റ", "nt"),
        ],
        chars,
    )
}

fn malayalam_consonant(c: char) -> Option<&'static str> {
    // Sung spellings that differ from the search spellings.
    match c {
        'ട' => Some("d"),
        'ഠ' => Some("dt"),
        'ഢ' => Some("dd"),
        _ => consonant_latin(c),
    }
}

/// Tamil clusters. Changed from the ported table to match how churches write the words:
/// ச்ச is "ch", ன்ப "nb", and ஸ்ரீ "sri".
fn tamil_cluster(chars: &[char]) -> Option<(&'static str, usize)> {
    longest(
        &[
            ("ஸ்ரீ", "sri"),
            ("க்க", "kk"),
            ("ங்க", "ng"),
            ("ச்ச", "ch"),
            ("ஞ்ச", "nj"),
            ("ட்ட", "tt"),
            ("ண்ட", "nd"),
            ("த்த", "th"),
            ("ந்த", "nth"),
            ("ப்ப", "pp"),
            ("ம்ப", "mp"),
            ("ன்ப", "nb"),
            ("ய்ய", "yy"),
            ("ல்ல", "ll"),
            ("வ்வ", "vv"),
            ("ள்ள", "ll"),
            ("ற்ற", "tr"),
            ("ன்ற", "ndr"),
            ("க்ஷ", "ksh"),
        ],
        chars,
    )
}

/// Changed from the ported table: a lone ச is "s" (யேசு is "Yesu").
fn tamil_consonant(c: char) -> Option<&'static str> {
    Some(match c {
        'க' => "k",
        'ங' => "ng",
        'ச' => "s",
        'ஜ' => "j",
        'ஞ' => "nj",
        'ட' => "t",
        'ண' | 'ந' | 'ன' => "n",
        'த' => "th",
        'ப' => "p",
        'ம' => "m",
        'ய' => "y",
        'ர' | 'ற' => "r",
        'ல' | 'ள' => "l",
        'வ' => "v",
        'ழ' => "zh",
        'ஶ' | 'ஷ' => "sh",
        'ஸ' => "s",
        'ஹ' => "h",
        _ => return None,
    })
}

fn tamil_sign(c: char) -> Option<&'static str> {
    Some(match c {
        'ா' => "aa",
        'ி' => "i",
        'ீ' => "ee",
        'ு' => "u",
        'ூ' => "oo",
        'ெ' | 'ே' => "e",
        'ை' => "ai",
        'ொ' | 'ோ' => "o",
        'ௌ' | '\u{0BD7}' => "au",
        _ => return None,
    })
}

fn tamil_other(c: char) -> Option<&'static str> {
    Some(match c {
        'அ' => "a",
        'ஆ' => "aa",
        'இ' => "i",
        'ஈ' => "ee",
        'உ' => "u",
        'ஊ' => "oo",
        'எ' | 'ஏ' => "e",
        'ஐ' => "ai",
        'ஒ' | 'ஓ' => "o",
        'ஔ' => "au",
        'ஃ' => "h",
        _ => return None,
    })
}

fn script_of(c: char) -> Option<&'static Script> {
    match c {
        '\u{0D00}'..='\u{0D7F}' => Some(&MALAYALAM),
        '\u{0B80}'..='\u{0BFF}' => Some(&TAMIL),
        _ => None,
    }
}

/// One line of text with its Malayalam and Tamil written in English letters. Everything
/// else (punctuation, Latin words, inline chords) is kept.
pub fn romanize(line: &str) -> String {
    if !line.chars().any(|c| script_of(c).is_some()) {
        return line.to_owned();
    }
    let mut line = line.replace('\u{200C}', "");
    // Vowel signs some keyboards type in two halves.
    for (halves, whole) in [
        ("\u{0D46}\u{0D3E}", "\u{0D4A}"),
        ("\u{0D47}\u{0D3E}", "\u{0D4B}"),
        ("\u{0BC6}\u{0BBE}", "\u{0BCA}"),
        ("\u{0BC7}\u{0BBE}", "\u{0BCB}"),
        ("\u{0BC6}\u{0BD7}", "\u{0BCC}"),
    ] {
        line = line.replace(halves, whole);
    }
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    // The line's first letter is capitalised when it came from the script.
    let mut started = false;
    let mut chord = false;
    let mut push = |out: &mut String, text: &str, converted: bool| {
        let mut rest = text.chars();
        match rest.next() {
            Some(first) if !started && first.is_alphabetic() => {
                if converted {
                    out.extend(first.to_uppercase());
                } else {
                    out.push(first);
                }
                out.push_str(rest.as_str());
                started = true;
            }
            _ => out.push_str(text),
        }
    };
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        let Some(script) = script_of(c) else {
            // Inline chords ([G]) don't count as the line's first letter.
            chord = (chord || c == '[') && c != ']';
            if chord {
                out.push(c);
            } else if c != '\u{200D}' {
                push(&mut out, c.encode_utf8(&mut [0; 4]), false);
            }
            at += 1;
            continue;
        };
        let sound = (script.clusters)(&chars[at..])
            .or_else(|| (script.consonant)(c).map(|latin| (latin, 1)));
        let Some((latin, length)) = sound else {
            match (script.other)(c).or_else(|| (script.sign)(c)) {
                Some(latin) => push(&mut out, latin, true),
                None if c == script.virama => {}
                None => push(&mut out, c.encode_utf8(&mut [0; 4]), false),
            }
            at += 1;
            continue;
        };
        push(&mut out, latin, true);
        at += length;
        // A cluster that ends in its own vowel (ஸ்ரீ) takes nothing more.
        if (script.sign)(chars[at - 1]).is_some() {
            continue;
        }
        match chars.get(at) {
            Some(&next) if next == script.virama => {
                at += 1;
                match chars.get(at) {
                    // An old-style chillu: consonant, virama, joiner.
                    Some('\u{200D}') => at += 1,
                    Some(&after) if script_of(after).is_some() => {}
                    _ => push(&mut out, script.final_virama, true),
                }
            }
            Some(&next) => match (script.sign)(next) {
                Some(vowel) => {
                    push(&mut out, vowel, true);
                    at += 1;
                    // "u" and virama together are one half-u.
                    if chars.get(at) == Some(&script.virama) {
                        at += 1;
                    }
                }
                None => push(&mut out, "a", true),
            },
            None => push(&mut out, "a", true),
        }
    }
    out
}

/// Average glyph width as a share of the font size, as the pre-service check assumes.
const ADVANCE: f32 = 0.52;
const SMALLEST_FIT: f32 = 0.4;

/// `style` with the text size it resolves to, over `base`, multiplied by `scale`.
fn scaled_style(style: &str, base: TextMetrics, scale: f32) -> String {
    if scale >= 1.0 {
        return style.to_owned();
    }
    let size = (text_metrics(style, base).size * scale).floor();
    add_style_string(style, "font-size", Some(&format!("{size}px")))
}

/// Whether `item`'s lines fit where the renderer draws them, so that none is clipped.
/// An estimate: glyphs are taken to be of average width.
pub fn text_fits(item: &Item) -> bool {
    fits(item, 1.0)
}

/// Whether `item`'s lines, wrapped at `scale` times their size, fit its text area. Sizes are
/// resolved as the renderer resolves them: the run's, else the box's, else the default.
fn fits(item: &Item, scale: f32) -> bool {
    let Some((x, y, width, height)) = item_rect(&item.style) else {
        return true;
    };
    let [_, _, width, height] = text_area([x, y, width, height], &item.style);
    let base = text_metrics(&item.style, DEFAULT_TEXT_METRICS);
    let needed: f32 = item
        .lines
        .iter()
        .flatten()
        .map(|line| {
            let metrics = line
                .text
                .iter()
                .map(|run| text_metrics(&scaled_style(&run.style, base, scale), base))
                .reduce(|a, b| TextMetrics {
                    size: a.size.max(b.size),
                    line_height: a.line_height.max(b.line_height),
                })
                .unwrap_or(base);
            let text: usize = line.text.iter().map(|run| run.value.chars().count()).sum();
            let rows = (text as f32 * metrics.size * ADVANCE / width.max(1.0))
                .ceil()
                .max(1.0);
            rows * metrics.line_height
        })
        .sum();
    needed <= height
}

/// The renderer draws text at its stored size, so shrink the resized boxes together until
/// all fit. False when they would not even at the smallest size.
fn shrink_to_fit(mut boxes: Vec<&mut Item>) -> bool {
    let mut scale = 1.0_f32;
    while scale > SMALLEST_FIT && !boxes.iter().all(|item| fits(item, scale)) {
        scale -= 0.05;
    }
    if scale >= 1.0 {
        return true;
    }
    for item in &mut boxes {
        let base = text_metrics(&item.style, DEFAULT_TEXT_METRICS);
        for run in item
            .lines
            .iter_mut()
            .flatten()
            .flat_map(|line| &mut line.text)
        {
            run.style = scaled_style(&run.style, base, scale);
        }
    }
    boxes.iter().all(|item| fits(item, 1.0))
}

/// Composing splits a box into one per language, each with the whole box's padding and
/// backplate. Pad the area once instead: the top box keeps the backplate over all of it,
/// and the padded area inside is shared between the boxes as their heights were.
fn pad_once(mut stack: Vec<&mut Item>) {
    let rect = |item: &Item| item_rect(&item.style);
    let backplate = |item: &Item| {
        ["background", "background-color"]
            .iter()
            .any(|key| declaration(&item.style, key).is_some())
    };
    stack.retain(|item| rect(item).is_some());
    stack.sort_by(|a, b| rect(a).unwrap().1.total_cmp(&rect(b).unwrap().1));
    while let Some(first) = stack.first() {
        let (x, _, width, _) = rect(first).unwrap();
        let (mut column, rest): (Vec<_>, Vec<_>) = stack.into_iter().partition(|item| {
            let (left, _, other, _) = rect(item).unwrap();
            left == x && other == width
        });
        stack = rest;
        let [top, right, _, left] = padding(&column[0].style);
        let [_, _, bottom, _] = padding(&column[column.len() - 1].style);
        let plain = !backplate(column[0]) && [top, right, bottom, left] == [0.0; 4];
        if column.len() < 2 || plain {
            continue;
        }
        let parts: Vec<_> = column.iter().map(|item| rect(item).unwrap()).collect();
        let (y, last) = (parts[0].1, parts[parts.len() - 1]);
        let height = last.1 + last.3 - y;
        let heights: f32 = parts.iter().map(|part| part.3).sum();
        let gap = (height - heights).max(0.0) / (parts.len() - 1) as f32;
        let content = height - top - bottom - gap * (parts.len() - 1) as f32;
        let mut at = y + top;
        for (index, (item, part)) in column.iter_mut().zip(&parts).enumerate() {
            let share = content.max(0.0) * part.3 / heights;
            let padded = if index == 0 {
                set_rect(item, (x, y, width, height));
                format!("{top}px {right}px {}px {left}px", height - top - share)
            } else {
                set_rect(item, (x, at, width, share));
                for key in ["background", "background-color"] {
                    item.style = add_style_string(&item.style, key, None);
                }
                format!("0px {right}px 0px {left}px")
            };
            item.style = add_style_string(&item.style, "padding", Some(&padded));
            at += share + gap;
        }
    }
}

/// A line with its script written in English letters, styled for `role`.
fn romanize_line(line: &Line, role: LanguageRole) -> Line {
    let style = line.text.first().map_or("", |run| run.style.as_str());
    Line {
        align: line.align.clone(),
        text: vec![TextRun {
            value: romanize(&line_text(line)),
            style: secondary_style(style, role),
            custom_type: None,
            source_dynamic_key: None,
        }],
        chords: None,
    }
}

fn line_text(line: &Line) -> String {
    line.text.iter().map(|run| run.value.as_str()).collect()
}

fn has_script(text: &str) -> bool {
    text.chars().any(|c| script_of(c).is_some())
}

/// Whether every word of `line` is in `code`'s script. Inline chords are not words;
/// anything else in brackets is.
fn wholly_in(line: &str, code: &str) -> bool {
    let mut letters = false;
    for c in strip_inline_chords(line).chars() {
        if c.is_alphabetic() {
            if dominant_script(c.encode_utf8(&mut [0; 4])) != Some(code) {
                return false;
            }
            letters = true;
        }
    }
    letters
}

/// The lines, as (box, line) positions, that a tagged transliteration on the screen
/// replaces, each with the letters that stand for it. This is the only way text comes off
/// a slide.
///
/// A language's lines wholly in its script are replaced when its tagged `-Latn` boxes
/// carry exactly one line for each of them, and the screen's line limit keeps the letters
/// of every script line it keeps. Otherwise there is no telling that the letters shown
/// stand for the lines shown, so all of them stay. A line the letters repeat word for
/// word is replaced by its copy there, and is not counted as the letters of a script line.
fn replaced_lines(items: &[Item], targets: &[Target], rules: LineRules) -> Replaced {
    let mut replaced = Replaced::new();
    let mut codes: Vec<&str> = targets
        .iter()
        .filter(|target| target.stored)
        .map(|target| target.code.as_str())
        .collect();
    codes.sort_unstable();
    codes.dedup();
    for code in codes {
        let letters_code = format!("{code}-Latn");
        // Each line of letters, and whether the screen shows it.
        let mut letters: Vec<(String, bool)> = items
            .iter()
            .filter(|item| text_language(item) == Some(letters_code.as_str()))
            .flat_map(|item| {
                let lines = item.lines.as_deref().unwrap_or_default();
                let kept = rules.kept(lines);
                lines
                    .iter()
                    .enumerate()
                    .map(move |(at, line)| (line_text(line).trim().to_owned(), at < kept))
            })
            .filter(|(line, _)| line.chars().any(char::is_alphabetic))
            .collect();
        // Untagged boxes of the script count too: the letters may be theirs.
        let boxes = items.iter().enumerate().filter(|(index, item)| {
            item_language(item) == Some(code)
                || targets.iter().any(|t| t.index == *index && t.code == code)
        });
        let mut script = Vec::new();
        for (index, item) in boxes {
            let lines = item.lines.as_deref().unwrap_or_default();
            let kept = rules.kept(lines);
            for (at, line) in lines.iter().enumerate() {
                let text = line_text(line);
                if wholly_in(&text, code) {
                    script.push(((index, at), at < kept));
                } else if let Some(copy) = letters.iter().position(|(l, _)| l == text.trim()) {
                    let (copy, shown) = letters.remove(copy);
                    if shown && item_language(item) == Some(code) {
                        replaced.insert((index, at), copy);
                    }
                }
            }
        }
        let covered = script.len() == letters.len()
            && script
                .iter()
                .zip(&letters)
                .all(|((_, line_shown), (_, letters_shown))| !line_shown || *letters_shown);
        if covered {
            replaced.extend(
                script
                    .into_iter()
                    .zip(letters)
                    .map(|((at, _), (letters, _))| (at, letters)),
            );
        }
    }
    replaced
}

type Replaced = HashMap<(usize, usize), String>;

/// The Malayalam or Tamil code of the box's first line mostly in that script. Judged line
/// by line, so Latin lines beside it don't matter.
fn script_code(item: &Item) -> Option<&'static str> {
    if !matches!(item.item_type, None | Some(ItemType::Text)) {
        return None;
    }
    item.lines
        .iter()
        .flatten()
        .filter_map(|line| dominant_script(&line_text(line)))
        .find(|script| ["ml", "ta"].contains(script))
}

/// How many recently composed slides are kept: the outputs, their feeds and previews
/// ask for the same few on every repaint.
const CACHED: usize = 16;

struct Composed {
    items: Vec<Item>,
    shown: Vec<String>,
    mode: EnglishLetters,
    rules: LineRules,
    output: Vec<Item>,
}

thread_local! {
    static CACHE: std::cell::RefCell<std::collections::VecDeque<Composed>> =
        std::cell::RefCell::default();
}

#[cfg(test)]
thread_local! {
    /// How many slides this thread has composed, so a test can see the cache work.
    static COMPOSED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// [`compose_for_output`], adding English letters for Malayalam and Tamil as `mode` asks.
/// A transliteration stored or typed by someone is used in place of a generated one.
///
/// Nothing is added for a screen whose chosen languages include another of the slide's
/// languages but not this one. The result is kept until the slide or the Look changes.
pub fn compose_for_look(
    items: &[Item],
    shown: &[String],
    mode: EnglishLetters,
    rules: LineRules,
) -> Vec<Item> {
    if mode == EnglishLetters::Off {
        let mut output = compose_for_output(items, shown);
        rules.apply(&mut output);
        return output;
    }
    CACHE.with_borrow_mut(|cache| {
        let hit = cache
            .iter()
            .position(|c| {
                c.mode == mode && c.rules == rules && c.shown == shown && c.items == items
            })
            .and_then(|at| cache.remove(at));
        let composed = hit.unwrap_or_else(|| Composed {
            items: items.to_vec(),
            shown: shown.to_vec(),
            mode,
            rules,
            output: compose_letters(items, shown, mode, rules),
        });
        let output = composed.output.clone();
        cache.push_front(composed);
        cache.truncate(CACHED);
        output
    })
}

/// Whether an untagged box of Latin text may be someone's transliteration of the slide's
/// script, so that generating letters could show the words twice. Text that reads as
/// English, and citations ("John 3:16"), are not.
fn may_be_letters(item: &Item) -> bool {
    if !matches!(item.item_type, None | Some(ItemType::Text))
        || text_language(item).is_some()
        || script_code(item).is_some()
    {
        return false;
    }
    let text = strip_inline_chords(&item_text(item)).into_owned();
    dominant_script(&text) == Some("latin") && !looks_english(&text) && !is_reference(item)
}

/// Whether every lettered line of the box has a chapter and verse.
fn is_reference(item: &Item) -> bool {
    item.lines
        .iter()
        .flatten()
        .map(line_text)
        .filter(|line| line.chars().any(char::is_alphabetic))
        .all(|line| is_citation(&line))
}

/// Whether `line` has a chapter and verse in it, as "3:16" or "3 : 16".
fn is_citation(line: &str) -> bool {
    line.match_indices(':').any(|(at, _)| {
        line[..at]
            .trim_end()
            .ends_with(|c: char| c.is_ascii_digit())
            && line[at + 1..]
                .trim_start()
                .starts_with(|c: char| c.is_ascii_digit())
    })
}

/// A box of Malayalam or Tamil that the screen shows.
struct Target {
    index: usize,
    code: String,
    /// Someone tagged a transliteration for this language, which is used instead of
    /// generating one.
    stored: bool,
    /// Whether the box takes a language tag. An untagged box beside tagged ones stays
    /// untagged, so no Look starts hiding it.
    tag: bool,
}

/// A language no screen lists, for a box with nothing left to show. It stays among the
/// slide's boxes so the text area and the main language's styles are unchanged.
const REPLACED: &str = "englishLettersReplaced";

/// Marks the boxes to shrink, from composing until they are drawn.
const FIT_KEY: &str = "englishLettersFit";

/// The lines of text a screen shows.
fn words(items: &[Item]) -> impl Iterator<Item = String> + '_ {
    items
        .iter()
        .flat_map(|item| item.lines.iter().flatten())
        .map(|line| line_text(line).trim().to_owned())
        .filter(|line| !line.is_empty())
}

/// The last word on composing: every line `before` shows is still in `after`, or the
/// letters that stand for it (`claims`) are. A `stand_in` line is one in another language,
/// shown only because the slide had none of the screen's languages until the letters
/// were written.
fn keeps_every_line(
    before: &[Item],
    after: &[Item],
    claims: &[(String, String)],
    stand_in: bool,
) -> bool {
    let after: HashSet<String> = words(after).collect();
    words(before).all(|line| {
        after.contains(&line)
            || claims
                .iter()
                .any(|(of, letters)| *of == line && after.contains(letters))
            || stand_in && !has_script(&line)
    })
}

/// [`compose_for_look`] with the setting on. Anything it cannot vouch for, it leaves as
/// it is with the setting off.
fn compose_letters(
    items: &[Item],
    shown: &[String],
    mode: EnglishLetters,
    rules: LineRules,
) -> Vec<Item> {
    #[cfg(test)]
    COMPOSED.with(|count| count.set(count.get() + 1));
    let as_before = || {
        let mut output = compose_for_output(items, shown);
        rules.apply(&mut output);
        output
    };
    let instead = mode == EnglishLetters::Instead;
    let languages = infer_languages(items);
    let any_tagged = items.iter().any(|item| text_language(item).is_some());
    let scripted: Vec<(usize, String)> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let script = script_code(item)?;
            // A reference ("23:1") is not sung, and its box has no room for a second one.
            if !instead && is_reference(item) {
                return None;
            }
            let code = match &languages[index] {
                Some((code, _)) if code.ends_with("-Latn") => return None,
                Some((code, _)) => code.clone(),
                None => script.to_owned(),
            };
            Some((index, code))
        })
        .collect();

    // Which boxes the screen shows, as `compose_for_output` decides it. Untagged boxes
    // always show.
    let on_screen = |code: &str| shown.iter().any(|s| s == code);
    let wanted = |code: &str| on_screen(code) || on_screen(&format!("{code}-Latn"));
    let asked = languages.iter().flatten().any(|(code, _)| on_screen(code))
        || scripted.iter().any(|(_, code)| wanted(code));
    let main = languages
        .iter()
        .position(|l| matches!(l, Some((_, LanguageRole::Primary))))
        .or_else(|| languages.iter().position(Option::is_some));
    let shows = |index: usize| match &languages[index] {
        None => true,
        Some(_) if shown.is_empty() => true,
        Some((code, _)) if asked => wanted(code),
        Some(_) => main == Some(index),
    };
    let targets: Vec<Target> = scripted
        .into_iter()
        .filter(|(index, _)| shows(*index))
        .map(|(index, code)| Target {
            index,
            stored: items.iter().any(|item| {
                text_language(item) == Some(format!("{code}-Latn").as_str())
                    && item
                        .lines
                        .iter()
                        .flatten()
                        .any(|line| !line_text(line).trim().is_empty())
            }),
            // Tagging a reference would stack it with the verse it sits on.
            tag: languages[index].is_some() || !any_tagged && !is_reference(&items[index]),
            code,
        })
        .collect();
    // Nothing is removed on a guess, but on one the letters can be left unwritten.
    if targets.is_empty()
        || targets.iter().any(|target| !target.stored) && items.iter().any(may_be_letters)
    {
        return as_before();
    }

    let mut out: Vec<Item> = items.to_vec();
    // Tagging one box makes tags the only source, so write the inferred ones too.
    for (item, language) in out.iter_mut().zip(&languages) {
        if let Some((code, role)) = language {
            set_item_language(item, code, *role);
        }
    }
    for target in &targets {
        if target.tag && languages[target.index].is_none() {
            set_item_language(&mut out[target.index], &target.code, LanguageRole::Primary);
        }
    }

    // The codes to show, in the screen's order, each letters code following its script.
    let mut want: Vec<String> = if shown.is_empty() {
        let codes = out.iter().filter_map(item_language);
        codes.filter(|_| instead).map(str::to_owned).collect()
    } else if asked {
        shown.to_vec()
    } else {
        main.and_then(|at| item_language(&out[at]))
            .map(str::to_owned)
            .into_iter()
            .collect()
    };
    if instead || !shown.is_empty() {
        // An untagged box shows everywhere, and its stored letters go with it.
        for target in targets.iter().filter(|t| !t.tag && t.stored) {
            let letters = format!("{}-Latn", target.code);
            if !shown.is_empty() && !want.contains(&letters) {
                want.push(letters);
            }
        }
        for target in targets.iter().filter(|target| target.tag) {
            let code = target.code.as_str();
            let letters = format!("{code}-Latn");
            let code_at = |want: &[String]| want.iter().position(|c| c == code);
            let letters_at = |want: &[String]| want.iter().position(|c| *c == letters);
            // A box that was untagged shows on every screen, so its language must too.
            let always = languages[target.index].is_none();
            if (always || instead && !target.stored) && code_at(&want).is_none() {
                let at = letters_at(&want).unwrap_or(want.len());
                want.insert(at, code.to_owned());
            }
            let Some(at) = code_at(&want) else { continue };
            // An untagged slide's Latin box stays beside the script, even in Instead.
            if letters_at(&want).is_none() && (!instead || target.stored || !any_tagged) {
                want.insert(at + 1, letters);
            }
        }
    }

    let replaced = if instead {
        replaced_lines(&out, &targets, rules)
    } else {
        Replaced::new()
    };
    // What stands for each line that the letters take the place of.
    let mut claims: Vec<(String, String)> = replaced
        .iter()
        .filter_map(|(&(index, at), letters)| {
            let line = out[index].lines.as_ref()?.get(at)?;
            Some((line_text(line), letters.clone()))
        })
        .collect();

    // Write the letters: in the script's own box, or in a new one under it.
    let mut boxes: Vec<Item> = Vec::with_capacity(out.len() + targets.len());
    for (index, mut item) in out.into_iter().enumerate() {
        let target = targets.iter().find(|target| target.index == index);
        let language = item_language(&item).map(|c| c.strip_suffix("-Latn").unwrap_or(c));
        let ours = target.is_some()
            || language.is_some_and(|c| targets.iter().any(|target| target.code == c));
        // The box as authored, to tell whether composing resizes it.
        let authored = vec![ours.into(), item.style.clone().into()];
        item.extra
            .insert(FIT_KEY.into(), serde_json::Value::Array(authored));
        if let Some(lines) = &mut item.lines {
            // Only the lines the screen shows, so that new letters are of those.
            lines.truncate(rules.kept(lines));
            let kept: Vec<Line> = lines
                .iter()
                .enumerate()
                .filter(|(at, _)| !replaced.contains_key(&(index, *at)))
                .map(|(_, line)| line.clone())
                .collect();
            if kept.len() < lines.len() {
                if kept.iter().all(|line| line_text(line).trim().is_empty()) {
                    set_item_language(&mut item, REPLACED, LanguageRole::Primary);
                } else {
                    *lines = kept;
                }
            }
        }
        let Some(target) = target.filter(|target| !target.stored) else {
            boxes.push(item);
            continue;
        };
        if instead {
            for line in item.lines.iter_mut().flatten() {
                if has_script(&line_text(line)) {
                    let letters = romanize_line(line, LanguageRole::Primary);
                    claims.push((line_text(line), line_text(&letters)));
                    *line = letters;
                }
            }
            boxes.push(item);
            continue;
        }
        let mut letters = item.clone();
        letters.id = None;
        // Latin lines are not repeated while the script's box is there to show them.
        let script_shown = !target.tag || want.is_empty() || want.contains(&target.code);
        if let Some(lines) = &mut letters.lines {
            lines.retain(|line| !script_shown || has_script(&line_text(line)));
            for line in lines {
                let letters = romanize_line(line, LanguageRole::Transliteration);
                claims.push((line_text(line), line_text(&letters)));
                *line = letters;
            }
        }
        if target.tag {
            set_item_language(
                &mut letters,
                &format!("{}-Latn", target.code),
                LanguageRole::Transliteration,
            );
        }
        let rect = item_rect(&item.style)
            .or_else(|| item_rect(LYRIC_ITEM_STYLE))
            .expect("default lyric box has pixel geometry");
        let parts = stack_rects(
            rect,
            &[LanguageRole::Primary, LanguageRole::Transliteration],
        );
        set_rect(&mut item, parts[0]);
        set_rect(&mut letters, parts[1]);
        boxes.push(item);
        boxes.push(letters);
    }

    // As authored, unless a stored transliteration sits above its script.
    if !instead && shown.is_empty() {
        let at = |wanted: &str| {
            boxes
                .iter()
                .position(|item| item_language(item) == Some(wanted))
        };
        let above = targets
            .iter()
            .any(|t| t.stored && at(&format!("{}-Latn", t.code)) < at(&t.code));
        if above {
            want = boxes
                .iter()
                .filter_map(item_language)
                .map(str::to_owned)
                .collect();
            for target in &targets {
                let letters = format!("{}-Latn", target.code);
                want.retain(|c| *c != letters);
                if let Some(at) = want.iter().rposition(|c| *c == target.code) {
                    want.insert(at + 1, letters);
                }
            }
        }
    }
    let mut seen = Vec::new();
    want.retain(|code| {
        let new = !seen.contains(code);
        seen.push(code.clone());
        new
    });

    let mut composed = compose_for_output(&boxes, &want);
    rules.apply(&mut composed);
    let before = as_before();
    let unchanged = composed.len() == before.len()
        && composed
            .iter()
            .zip(&before)
            .all(|(a, b)| a.style == b.style && a.lines == b.lines);
    // Only now are the sizes the ones drawn: composing can restore the main language's.
    let mut moved = Vec::new();
    let mut unmoved = Vec::new();
    for item in &mut composed {
        let Some(authored) = item.extra.remove(FIT_KEY) else {
            continue;
        };
        // The script and its letters are fitted whether they move or not.
        let ours = authored[0].as_bool() == Some(true);
        let authored = authored[1].as_str().unwrap_or_default();
        if item_rect(authored) != item_rect(&item.style) {
            moved.push(item);
        } else if ours {
            unmoved.push(item);
        }
    }
    pad_once(moved.iter_mut().map(|item| &mut **item).collect());
    moved.append(&mut unmoved);
    if unchanged || !shrink_to_fit(moved) {
        return before;
    }
    if rules.strip_chords {
        for line in claims.iter_mut().flat_map(|(a, b)| [a, b]) {
            *line = strip_inline_chords(line).into_owned();
        }
    }
    for line in claims.iter_mut().flat_map(|(a, b)| [a, b]) {
        *line = line.trim().to_owned();
    }
    // A screen set to letters the song has none of was showing another language.
    let stand_in = shown.iter().any(|code| code.ends_with("-Latn"))
        && !languages.iter().flatten().any(|(code, _)| on_screen(code));
    if keeps_every_line(&before, &composed, &claims, stand_in) {
        composed
    } else {
        before
    }
}

#[cfg(test)]
mod tests;

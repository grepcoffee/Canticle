//! Lyrics in English letters: Malayalam and Tamil slide text romanised on the way to the
//! screen, for people who speak the language but can't read the script. Nothing is written
//! to the song.
//!
//! Lyric or verse text is never taken off the screen on a guess. A line of script gives way
//! to a tagged transliteration (`ml-Latn`, `ta-Latn`) only when that replaces it, as
//! [`replaced_lines`] decides; untagged Latin text might be anything, so it stays and the
//! script is converted beside it.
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

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::languages::{
    compose_for_output, dominant_script, infer_languages, item_language, item_rect,
    secondary_style, set_item_language, set_rect, stack_rects, text_language, LanguageRole,
};
use crate::lyric_style::LYRIC_ITEM_STYLE;
use crate::malayalam::{consonant_latin, other_latin, sign_latin};
use crate::{add_style_string, Item, ItemType, Line, TextRun};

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

const LINE_HEIGHT: f32 = 1.2;
/// Average glyph width as a share of the font size, as the pre-service check assumes.
const ADVANCE: f32 = 0.52;
const SMALLEST_FIT: f32 = 0.4;

fn font_size(run: &TextRun) -> Option<f32> {
    let value = run.style.rsplit(';').find_map(|decl| {
        let (name, value) = decl.split_once(':')?;
        (name.trim() == "font-size").then_some(value.trim())
    })?;
    value.strip_suffix("px")?.trim().parse().ok()
}

/// Whether `item`'s lines, wrapped at `scale` times their size, fit its box.
fn fits(item: &Item, scale: f32) -> bool {
    let Some((_, _, width, height)) = item_rect(&item.style) else {
        return true;
    };
    let needed: f32 = item
        .lines
        .iter()
        .flatten()
        .map(|line| {
            let size = line
                .text
                .iter()
                .filter_map(font_size)
                .fold(0.0_f32, f32::max)
                * scale;
            let text: usize = line.text.iter().map(|run| run.value.chars().count()).sum();
            let rows = (text as f32 * size * ADVANCE / width.max(1.0))
                .ceil()
                .max(1.0);
            rows * size * LINE_HEIGHT
        })
        .sum();
    needed <= height
}

/// The renderer draws text at its stored size, so shrink the script and its letters
/// together until both fit their (smaller) boxes.
fn shrink_to_fit(mut boxes: Vec<&mut Item>) {
    let mut scale = 1.0_f32;
    while scale > SMALLEST_FIT && !boxes.iter().all(|item| fits(item, scale)) {
        scale -= 0.05;
    }
    if scale >= 1.0 {
        return;
    }
    for item in &mut boxes {
        for run in item
            .lines
            .iter_mut()
            .flatten()
            .flat_map(|line| &mut line.text)
        {
            if let Some(size) = font_size(run) {
                let size = (size * scale).floor();
                run.style = add_style_string(&run.style, "font-size", Some(&format!("{size}px")));
            }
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

/// Whether every word of `line` is in `code`'s script. Inline chords are not words.
fn wholly_in(line: &str, code: &str) -> bool {
    let mut chord = false;
    let mut letters = false;
    for c in line.chars() {
        match c {
            '[' => chord = true,
            ']' => chord = false,
            _ if !chord && c.is_alphabetic() => {
                if dominant_script(c.encode_utf8(&mut [0; 4])) != Some(code) {
                    return false;
                }
                letters = true;
            }
            _ => {}
        }
    }
    letters
}

/// The lines, as (box, line) positions, that a tagged transliteration on the screen
/// replaces. This is the only way text comes off a slide.
///
/// A language's lines wholly in its script are replaced when its tagged `-Latn` boxes
/// carry exactly one line for each of them. Any other count leaves no telling which lines
/// the letters stand for, so all of them stay. A line the letters repeat word for word is
/// replaced by its copy there, and is not counted as the letters of a script line.
fn replaced_lines(items: &[Item], targets: &[Target]) -> HashSet<(usize, usize)> {
    let mut replaced = HashSet::new();
    let mut codes: Vec<&str> = targets
        .iter()
        .filter(|target| target.stored)
        .map(|target| target.code.as_str())
        .collect();
    codes.sort_unstable();
    codes.dedup();
    for code in codes {
        let letters_code = format!("{code}-Latn");
        let mut letters: Vec<String> = items
            .iter()
            .filter(|item| text_language(item) == Some(letters_code.as_str()))
            .flat_map(|item| item.lines.iter().flatten())
            .map(|line| line_text(line).trim().to_owned())
            .filter(|line| line.chars().any(char::is_alphabetic))
            .collect();
        // Untagged boxes of the script count too: the letters may be theirs.
        let boxes = items.iter().enumerate().filter(|(index, item)| {
            item_language(item) == Some(code)
                || targets.iter().any(|t| t.index == *index && t.code == code)
        });
        let mut script = Vec::new();
        for (index, item) in boxes {
            let tagged = item_language(item) == Some(code);
            for (at, line) in item.lines.iter().flatten().enumerate() {
                let text = line_text(line);
                if wholly_in(&text, code) {
                    script.push((tagged, (index, at)));
                } else if let Some(copy) = letters.iter().position(|l| l == text.trim()) {
                    letters.remove(copy);
                    if tagged {
                        replaced.insert((index, at));
                    }
                }
            }
        }
        if script.len() == letters.len() {
            replaced.extend(
                script
                    .iter()
                    .filter(|(tagged, _)| *tagged)
                    .map(|(_, at)| *at),
            );
        }
    }
    replaced
}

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
pub fn compose_for_look(items: &[Item], shown: &[String], mode: EnglishLetters) -> Vec<Item> {
    if mode == EnglishLetters::Off {
        return compose_for_output(items, shown);
    }
    CACHE.with_borrow_mut(|cache| {
        let hit = cache
            .iter()
            .position(|c| c.mode == mode && c.shown == shown && c.items == items)
            .and_then(|at| cache.remove(at));
        let composed = hit.unwrap_or_else(|| Composed {
            items: items.to_vec(),
            shown: shown.to_vec(),
            mode,
            output: compose_letters(items, shown, mode),
        });
        let output = composed.output.clone();
        cache.push_front(composed);
        cache.truncate(CACHED);
        output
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

fn compose_letters(items: &[Item], shown: &[String], mode: EnglishLetters) -> Vec<Item> {
    #[cfg(test)]
    COMPOSED.with(|count| count.set(count.get() + 1));
    let as_before = || compose_for_output(items, shown);
    let instead = mode == EnglishLetters::Instead;
    let languages = infer_languages(items);
    let any_tagged = items.iter().any(|item| text_language(item).is_some());
    let scripted: Vec<(usize, String)> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let script = script_code(item)?;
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
            stored: languages[index].is_some()
                && items.iter().any(|item| {
                    text_language(item) == Some(format!("{code}-Latn").as_str())
                        && item
                            .lines
                            .iter()
                            .flatten()
                            .any(|line| !line_text(line).trim().is_empty())
                }),
            tag: languages[index].is_some() || !any_tagged,
            code,
        })
        .collect();
    if targets.is_empty() {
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
        replaced_lines(&out, &targets)
    } else {
        HashSet::new()
    };

    // Write the letters: in the script's own box, or in a new one under it.
    let mut boxes: Vec<Item> = Vec::with_capacity(out.len() + targets.len());
    for (index, mut item) in out.into_iter().enumerate() {
        let target = targets.iter().find(|target| target.index == index);
        let language = item_language(&item).map(|c| c.strip_suffix("-Latn").unwrap_or(c));
        let ours = target.is_some()
            || language.is_some_and(|c| targets.iter().any(|target| target.code == c));
        if ours {
            item.extra.insert(FIT_KEY.into(), true.into());
        }
        if let Some(lines) = &mut item.lines {
            let kept: Vec<Line> = lines
                .iter()
                .enumerate()
                .filter(|(at, _)| !replaced.contains(&(index, *at)))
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
                    *line = romanize_line(line, LanguageRole::Primary);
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
                *line = romanize_line(line, LanguageRole::Transliteration);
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
    let before = as_before();
    let unchanged = composed.len() == before.len()
        && composed
            .iter()
            .zip(&before)
            .all(|(a, b)| a.style == b.style && a.lines == b.lines);
    if unchanged {
        return before;
    }
    // Only now are the sizes the ones drawn: composing can restore the main language's.
    let ours: Vec<&mut Item> = composed
        .iter_mut()
        .filter_map(|item| item.extra.remove(FIT_KEY).map(|_| item))
        .collect();
    shrink_to_fit(ours);
    composed
}

#[cfg(test)]
mod tests;

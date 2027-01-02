//! Lyrics in English letters: Malayalam and Tamil slide text romanised on the way to the
//! screen, for people who speak the language but can't read the script. Nothing is written
//! to the song, and a transliteration someone typed or stored always wins.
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

use serde::{Deserialize, Serialize};

use crate::languages::{
    compose_for_output, dominant_script, infer_languages, item_language, item_rect, item_text,
    looks_english, secondary_style, set_item_language, set_rect, stack_rects, text_language,
    LanguageRole,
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

/// The box of English letters that goes with a box of script.
fn letters_box(item: &Item, code: &str) -> Item {
    let mut letters = item.clone();
    letters.id = None;
    for line in letters.lines.iter_mut().flatten() {
        let text: String = line.text.iter().map(|run| run.value.as_str()).collect();
        let style = line.text.first().map_or("", |run| run.style.as_str());
        *line = Line {
            align: line.align.clone(),
            text: vec![TextRun {
                value: romanize(&text),
                style: secondary_style(style, LanguageRole::Transliteration),
                custom_type: None,
                source_dynamic_key: None,
            }],
            chords: None,
        };
    }
    set_item_language(
        &mut letters,
        &format!("{code}-Latn"),
        LanguageRole::Transliteration,
    );
    letters
}

const BOOKS: &str = "genesis exodus leviticus numbers deuteronomy joshua judges ruth samuel \
    kings chronicles ezra nehemiah esther job psalm psalms proverbs ecclesiastes isaiah \
    jeremiah lamentations ezekiel daniel hosea joel amos obadiah jonah micah nahum habakkuk \
    zephaniah haggai zechariah malachi matthew mark luke john acts romans corinthians \
    galatians ephesians philippians colossians thessalonians timothy titus philemon hebrews \
    james peter jude revelation";

/// Whether a line is a Bible reference ("John 3:16", "1 Corinthians 13:4-7 (KJV)",
/// "Psalm 23"), which is not anyone's transliteration of the words beside it.
fn is_reference(line: &str) -> bool {
    let words: Vec<&str> = line
        .split_whitespace()
        .map(|word| word.trim_matches(|c: char| "()[]{}.,;|~•-–—".contains(c)))
        .filter(|word| !word.is_empty())
        .collect();
    let numeric = |word: &str| {
        word.starts_with(|c: char| c.is_ascii_digit())
            && word
                .chars()
                .all(|c| c.is_ascii_digit() || ":.,-–".contains(c))
    };
    // "1 Corinthians", "II Kings".
    let ordinal = words
        .first()
        .is_some_and(|w| ["1", "2", "3", "I", "II", "III"].contains(w));
    let words = &words[usize::from(ordinal)..];
    let Some(at) = words.iter().position(|word| numeric(word)) else {
        return false;
    };
    let (book, rest) = words.split_at(at);
    // After the numbers only more of them, or a version's initials.
    let tail = rest.iter().all(|word| {
        numeric(word)
            || (word.len() <= 6
                && word
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()))
    });
    if !(1..=4).contains(&book.len()) || !tail {
        return false;
    }
    // Chapter and verse is a reference in any spelling; a chapter alone needs a known book.
    let known = || {
        let name = book[0].to_lowercase();
        BOOKS.split_whitespace().any(|b| b == name) || name == "song"
    };
    rest[0].contains(':') || known()
}

fn line_text(line: &Line) -> String {
    line.text.iter().map(|run| run.value.as_str()).collect()
}

fn has_script(text: &str) -> bool {
    text.chars().any(|c| script_of(c).is_some())
}

/// A Latin line that references nothing: words someone typed in English letters.
fn is_latin_words(line: &Line) -> bool {
    let text = line_text(line);
    !has_script(&text) && !is_reference(&text) && dominant_script(&text) == Some("latin")
}

/// The Malayalam or Tamil code for the box's words, references aside.
fn script_code(item: &Item) -> Option<&'static str> {
    let words: Vec<String> = item
        .lines
        .iter()
        .flatten()
        .map(line_text)
        .filter(|text| !is_reference(text))
        .collect();
    let scripted: Vec<&str> = words
        .iter()
        .map(String::as_str)
        .filter(|text| has_script(text))
        .collect();
    // Judged on the script's own lines when a transliteration sits beside them.
    dominant_script(&scripted.join(" ")).filter(|s| ["ml", "ta"].contains(s))
}

/// Where a box of script gets its English letters from.
#[derive(Clone, Copy, PartialEq)]
enum Letters {
    Generated,
    /// A `-Latn` box, stored or typed beside the script.
    OwnBox,
    /// Latin lines typed inside the box itself.
    SameBox,
}

/// Whether the box holds its own transliteration: about a Latin line for each line of
/// script. A stray "Hallelujah", or lines that read as English, are not one.
fn has_typed_lines(item: &Item) -> bool {
    let latin: Vec<String> = item
        .lines
        .iter()
        .flatten()
        .filter(|line| is_latin_words(line))
        .map(line_text)
        .collect();
    let scripted = item
        .lines
        .iter()
        .flatten()
        .map(line_text)
        .filter(|text| has_script(text) && !is_reference(text))
        .count();
    let text = latin.join(" ");
    latin.len() >= scripted
        && text.chars().filter(|c| c.is_alphabetic()).count() >= 4
        && !looks_english(&text)
}

/// [`infer_languages`], less the untagged Latin boxes that are no transliteration: Bible
/// references and stray marks such as "2x".
fn languages_of(items: &[Item]) -> Vec<Option<(String, LanguageRole)>> {
    let mut languages = infer_languages(items);
    if items.iter().any(|item| text_language(item).is_some()) {
        return languages;
    }
    for (item, language) in items.iter().zip(&mut languages) {
        let text = item_text(item);
        let mut lines = item.lines.iter().flatten().map(line_text);
        let reference =
            !has_script(&text) && lines.all(|line| line.trim().is_empty() || is_reference(&line));
        let stray = language
            .as_ref()
            .is_some_and(|(_, role)| *role == LanguageRole::Transliteration)
            && text.chars().filter(|c| c.is_alphabetic()).count() < 4;
        if reference || stray {
            *language = None;
        }
    }
    languages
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

fn compose_letters(items: &[Item], shown: &[String], mode: EnglishLetters) -> Vec<Item> {
    #[cfg(test)]
    COMPOSED.with(|count| count.set(count.get() + 1));
    let as_before = || compose_for_output(items, shown);
    let languages = languages_of(items);
    let any_tagged = items.iter().any(|item| text_language(item).is_some());
    let stored = |code: &str| {
        let letters = format!("{code}-Latn");
        items.iter().zip(&languages).any(|(item, language)| {
            matches!(language, Some((c, LanguageRole::Transliteration)) if *c == letters)
                && !item_text(item).trim().is_empty()
        })
    };
    // Boxes of Malayalam or Tamil: (index, language code, where the letters come from).
    let targets: Vec<(usize, String, Letters)> = items
        .iter()
        .zip(&languages)
        .enumerate()
        .filter(|(_, (item, _))| matches!(item.item_type, None | Some(ItemType::Text)))
        .filter_map(|(index, (item, language))| {
            let script = script_code(item)?;
            let code = match language {
                Some((code, LanguageRole::Primary)) => code.clone(),
                None if !any_tagged => script.to_owned(),
                _ => return None,
            };
            let from = if stored(&code) {
                Letters::OwnBox
            } else if has_typed_lines(item) {
                Letters::SameBox
            } else {
                Letters::Generated
            };
            Some((index, code, from))
        })
        .collect();
    let on_screen = |code: &str| shown.iter().any(|s| s == code);
    let wanted = |code: &str| on_screen(code) || on_screen(&format!("{code}-Latn"));
    // Whether the screen asks for any language this slide has; if not, it shows the main one.
    let asked = targets.iter().any(|(_, code, _)| wanted(code))
        || languages.iter().flatten().any(|(code, _)| on_screen(code));
    let targets: Vec<(usize, String, Letters)> = targets
        .into_iter()
        .filter(|(_, code, _)| !asked || wanted(code))
        .collect();
    if targets.is_empty() {
        return as_before();
    }

    let mut out: Vec<Item> = Vec::with_capacity(items.len() + targets.len());
    let mut codes: Vec<String> = Vec::new();
    for (index, (item, language)) in items.iter().zip(&languages).enumerate() {
        let mut item = item.clone();
        let target = targets.iter().find(|(i, ..)| *i == index);
        // Tagging one box makes tags the only source, so write the inferred ones too.
        if let Some((_, code, _)) = target {
            set_item_language(&mut item, code, LanguageRole::Primary);
        } else if let Some((code, role)) = language {
            set_item_language(&mut item, code, *role);
        }
        let Some((_, code, from)) = target else {
            codes.extend(language.iter().map(|(code, _)| code.clone()));
            out.push(item);
            continue;
        };
        codes.push(code.clone());
        match from {
            Letters::OwnBox => out.push(item),
            Letters::SameBox => {
                if mode == EnglishLetters::Instead {
                    if let Some(lines) = &mut item.lines {
                        lines.retain(|line| !has_script(&line_text(line)));
                    }
                }
                out.push(item);
            }
            Letters::Generated => {
                let mut source = item.clone();
                if mode == EnglishLetters::Under {
                    // The reference is already on the screen, above.
                    if let Some(lines) = &mut source.lines {
                        lines.retain(|line| {
                            let text = line_text(line);
                            has_script(&text) || !is_reference(&text)
                        });
                    }
                }
                let mut letters = letters_box(&source, code);
                if mode == EnglishLetters::Under {
                    let rect = item_rect(&item.style)
                        .or_else(|| item_rect(LYRIC_ITEM_STYLE))
                        .expect("default lyric box has pixel geometry");
                    let parts = stack_rects(
                        rect,
                        &[LanguageRole::Primary, LanguageRole::Transliteration],
                    );
                    set_rect(&mut item, parts[0]);
                    set_rect(&mut letters, parts[1]);
                }
                codes.push(format!("{code}-Latn"));
                out.push(item);
                out.push(letters);
            }
        }
    }

    // The codes to show, in the screen's order, each letters code following its script.
    let mut want: Vec<String> = if asked { shown.to_vec() } else { Vec::new() };
    for (_, code, from) in &targets {
        let letters = format!("{code}-Latn");
        match want.iter().position(|c| c == code) {
            _ if *from == Letters::SameBox => {
                // The letters are in the script's own box.
                if let Some(at) = want.iter().position(|c| *c == letters) {
                    want[at] = code.clone();
                }
            }
            Some(at) if !want.contains(&letters) => want.insert(at + 1, letters),
            None if !asked => want.extend([code.clone(), letters]),
            _ => {}
        }
    }
    if mode == EnglishLetters::Instead {
        if shown.is_empty() {
            want = codes;
        }
        for (_, code, from) in &targets {
            let letters = format!("{code}-Latn");
            if *from != Letters::SameBox {
                if let Some(at) = want.iter().position(|c| c == code) {
                    want[at] = letters;
                }
            }
        }
    } else if shown.is_empty() {
        // As authored, unless someone typed their letters above the script.
        want.clear();
        let at = |wanted: &str| {
            out.iter()
                .position(|item| item_language(item) == Some(wanted))
        };
        let above = targets.iter().any(|(_, code, from)| {
            *from == Letters::OwnBox && at(&format!("{code}-Latn")) < at(code)
        });
        if above {
            want = codes;
            for (_, code, _) in &targets {
                let letters = format!("{code}-Latn");
                want.retain(|c| *c != letters);
                if let Some(at) = want.iter().rposition(|c| c == code) {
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

    let mut composed = compose_for_output(&out, &want);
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
        .filter(|item| {
            item_language(item).is_some_and(|language| {
                let script = language.strip_suffix("-Latn").unwrap_or(language);
                targets.iter().any(|(_, code, _)| code == script)
            })
        })
        .collect();
    shrink_to_fit(ours);
    composed
}

#[cfg(test)]
mod tests;

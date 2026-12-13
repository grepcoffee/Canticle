//! Chord symbols for band charts.
//!
//! Chords are stored the way FreeShow stores them: on each [`Line`] as `chords`, each with
//! a char position into the line's plain text and the chord name (`key`). Audience output
//! never draws them. This module adds what the band needs on top of that format:
//!
//! - ChordPro-style inline chords (`[G]Amazing [C]grace`) read into and written out of a
//!   line, so pasted or imported chord charts keep their chords.
//! - Parsing and transposing chord names (slash chords, minors, sus, add9 and so on), with
//!   a sharps or flats preference and capo shapes.
//! - Laying chords out above lyrics in a fixed-width font, for the stage and for print.

use std::borrow::Cow;

use crate::{Chords, Line};

/// How transposed chords spell black-key notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Spelling {
    /// Follow the key: flats in flat keys (F, B♭, E♭ … and their minors), sharps otherwise.
    #[default]
    Auto,
    Sharps,
    Flats,
}

impl Spelling {
    pub const ALL: [Spelling; 3] = [Spelling::Auto, Spelling::Sharps, Spelling::Flats];

    pub fn label(self) -> &'static str {
        match self {
            Spelling::Auto => "Match key",
            Spelling::Sharps => "Sharps (#)",
            Spelling::Flats => "Flats (b)",
        }
    }

    /// Stored form, for settings JSON.
    pub fn as_str(self) -> &'static str {
        match self {
            Spelling::Auto => "auto",
            Spelling::Sharps => "sharps",
            Spelling::Flats => "flats",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "sharps" => Spelling::Sharps,
            "flats" => Spelling::Flats,
            _ => Spelling::Auto,
        }
    }
}

const SHARP_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];
const FLAT_NAMES: [&str; 12] = [
    "C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B",
];
/// Key names under `Auto`: the usual way each key is written.
const MAJOR_KEYS: [&str; 12] = [
    "C", "Db", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B",
];
const MINOR_KEYS: [&str; 12] = [
    "C", "C#", "D", "Eb", "E", "F", "F#", "G", "G#", "A", "Bb", "B",
];

/// A parsed note name: its pitch class (C = 0) and how it was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub pitch: u8,
    pub name: String,
}

/// A parsed chord symbol such as `Gmaj7/B`, `F#m7b5`, `Csus4` or `Dadd9`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chord {
    pub root: Note,
    /// Everything after the root and before any slash: `m7`, `sus4`, `add9`, ``.
    pub quality: String,
    pub bass: Option<Note>,
}

impl Chord {
    /// True for minor chords (`m`, `min`, `-`), not `maj`.
    pub fn is_minor(&self) -> bool {
        let q = self.quality.as_str();
        (q.starts_with('m') && !q.starts_with("maj")) || q.starts_with('-')
    }
}

/// Read a note name at the start of `text`: a letter A-G plus an optional `#`/`b`/`♯`/`♭`.
/// With `lowercase`, a-g are read as roots too (and the name is written in capitals).
fn parse_note(text: &str, lowercase: bool) -> Option<(Note, &str)> {
    let mut chars = text.chars();
    let first = chars.next()?;
    let letter = if lowercase {
        first.to_ascii_uppercase()
    } else {
        first
    };
    let base: i8 = match letter {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let rest = chars.as_str();
    let (shift, rest) = match rest.chars().next() {
        Some('#' | '♯') => (1, &rest[rest.chars().next().unwrap().len_utf8()..]),
        // "b" is only a flat when the root is followed by something that can't start a
        // quality, which is always true: no chord quality starts with "b".
        Some('b' | '♭') => (-1, &rest[rest.chars().next().unwrap().len_utf8()..]),
        _ => (0, rest),
    };
    let name = &text[first.len_utf8()..text.len() - rest.len()];
    Some((
        Note {
            pitch: (base + shift).rem_euclid(12) as u8,
            name: format!("{letter}{name}"),
        },
        rest,
    ))
}

/// Words and symbols a chord quality can be built from.
const QUALITY_TOKENS: [&str; 17] = [
    "maj", "min", "dim", "aug", "sus", "add", "alt", "omit", "no", "m", "M", "Δ", "°", "ø", "o",
    "+", "-",
];

fn valid_quality(mut quality: &str) -> bool {
    while !quality.is_empty() {
        let next = quality.chars().next().unwrap();
        if next.is_ascii_digit() || matches!(next, '#' | 'b' | '♯' | '♭' | '(' | ')' | ',' | ' ')
        {
            quality = &quality[next.len_utf8()..];
            continue;
        }
        // "6/9": a slash between extensions, not a bass note.
        if next == '/' && quality[1..].starts_with(|c: char| c.is_ascii_digit()) {
            quality = &quality[1..];
            continue;
        }
        match QUALITY_TOKENS
            .iter()
            .find(|token| quality.starts_with(**token))
        {
            Some(token) => quality = &quality[token.len()..],
            None => return false,
        }
    }
    true
}

/// Parse a chord symbol. Returns `None` for anything that isn't one (`Chorus`, `x2`).
/// Roots must be capitals here, so lyrics in brackets (`[a]`) aren't taken for chords.
pub fn parse_chord(text: &str) -> Option<Chord> {
    parse_chord_with(text, false)
}

/// Like [`parse_chord`], but also reads lowercase roots (`am`, `g/b`), for text known
/// to be a chord, such as every `[...]` in a ChordPro file.
pub fn parse_chord_relaxed(text: &str) -> Option<Chord> {
    parse_chord_with(text, false).or_else(|| parse_chord_with(text, true))
}

fn parse_chord_with(text: &str, lowercase: bool) -> Option<Chord> {
    let text = text.trim();
    if text.is_empty() || text.contains(char::is_whitespace) {
        return None;
    }
    let (root, rest) = parse_note(text, lowercase)?;
    let slash = rest
        .rsplit_once('/')
        // `C6/9` has no bass note.
        .filter(|(_, bass)| !bass.starts_with(|c: char| c.is_ascii_digit()));
    let (quality, bass) = match slash {
        Some((quality, bass)) => {
            let (bass, tail) = parse_note(bass, lowercase)?;
            if !tail.is_empty() {
                return None;
            }
            (quality, Some(bass))
        }
        None => (rest, None),
    };
    valid_quality(quality).then(|| Chord {
        root,
        quality: quality.to_owned(),
        bass,
    })
}

/// True for "no chord" markers bands write in a chord position.
fn is_no_chord(text: &str) -> bool {
    matches!(
        text.trim(),
        "N.C." | "NC" | "N.C" | "n.c." | "/" | "%" | "|"
    )
}

/// True when the text inside `[...]` is a chord (or a no-chord marker), so it is pulled
/// out of the lyric. Section labels like `[Chorus]` are left alone.
pub fn is_chord_symbol(text: &str) -> bool {
    is_no_chord(text) || parse_chord(text).is_some()
}

fn note_name(pitch: u8, flats: bool) -> &'static str {
    let names = if flats { &FLAT_NAMES } else { &SHARP_NAMES };
    names[pitch as usize % 12]
}

/// Whether a key (`Bb`, `Dm`, `F#`) is written with flats.
pub fn key_uses_flats(key: &str) -> bool {
    let Some(chord) = parse_chord(key) else {
        return false;
    };
    if chord.root.name.contains(['b', '♭']) {
        return true;
    }
    if chord.root.name.contains(['#', '♯']) {
        return false;
    }
    // Natural roots: F major, and D/G/C/F minor, have flat key signatures.
    matches!(
        (chord.root.pitch, chord.is_minor()),
        (5, false) | (2 | 7 | 0 | 5, true)
    )
}

fn shift(pitch: u8, semitones: i32) -> u8 {
    (i32::from(pitch) + semitones).rem_euclid(12) as u8
}

/// Transpose a key name. `Auto` writes the key the usual way (`Bb`, not `A#`; `F#`, not
/// `Gb`); `Sharps`/`Flats` force the spelling. Unrecognised keys come back unchanged.
pub fn transpose_key(key: &str, semitones: i32, spelling: Spelling) -> String {
    let Some(chord) = parse_chord(key) else {
        return key.to_owned();
    };
    if semitones.rem_euclid(12) == 0 && spelling == Spelling::Auto {
        return key.trim().to_owned();
    }
    let pitch = shift(chord.root.pitch, semitones);
    let root = match spelling {
        Spelling::Auto if chord.is_minor() => MINOR_KEYS[pitch as usize],
        Spelling::Auto => MAJOR_KEYS[pitch as usize],
        Spelling::Sharps => note_name(pitch, false),
        Spelling::Flats => note_name(pitch, true),
    };
    let bass = chord
        .bass
        .map(|bass| {
            format!(
                "/{}",
                note_name(shift(bass.pitch, semitones), key_uses_flats(root))
            )
        })
        .unwrap_or_default();
    format!("{root}{}{bass}", chord.quality)
}

/// Transpose one chord symbol. `flats` picks the spelling for black-key notes; use
/// [`ChordView::uses_flats`] to get it from a song's key. Text that isn't a chord (and
/// no-chord markers) comes back unchanged, as does every chord when `semitones` is 0.
pub fn transpose_chord(chord: &str, semitones: i32, flats: bool) -> String {
    if semitones.rem_euclid(12) == 0 {
        return chord.to_owned();
    }
    respell_chord(chord, semitones, flats)
}

/// Like [`transpose_chord`], but always rewrites the note names, so `A#` becomes `Bb`
/// with `flats` even when `semitones` is 0.
pub fn respell_chord(chord: &str, semitones: i32, flats: bool) -> String {
    let Some(parsed) = parse_chord_relaxed(chord) else {
        return chord.to_owned();
    };
    let root = note_name(shift(parsed.root.pitch, semitones), flats);
    let bass = parsed
        .bass
        .map(|bass| format!("/{}", note_name(shift(bass.pitch, semitones), flats)))
        .unwrap_or_default();
    format!("{root}{}{bass}", parsed.quality)
}

/// How a song's chords should be shown: transposed, with a capo, and spelled how.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ChordView {
    /// Semitones up (positive) or down (negative) from the written chords.
    pub transpose: i32,
    /// Capo fret. Chords are shown as the shapes to play with the capo on.
    pub capo: u8,
    pub spelling: Spelling,
}

impl ChordView {
    /// Total shift applied to the written chords.
    pub fn shift(&self) -> i32 {
        self.transpose - i32::from(self.capo)
    }

    /// The key the band sounds in, if the song has a key.
    pub fn sounding_key(&self, key: Option<&str>) -> Option<String> {
        let key = key.map(str::trim).filter(|key| !key.is_empty())?;
        Some(transpose_key(key, self.transpose, self.spelling))
    }

    /// The key of the shapes played with the capo on.
    pub fn shape_key(&self, key: Option<&str>) -> Option<String> {
        let key = key.map(str::trim).filter(|key| !key.is_empty())?;
        Some(transpose_key(key, self.shift(), self.spelling))
    }

    /// Whether transposed chords use flats, from the spelling and the shape key.
    pub fn uses_flats(&self, key: Option<&str>) -> bool {
        match self.spelling {
            Spelling::Sharps => false,
            Spelling::Flats => true,
            Spelling::Auto => self.shape_key(key).is_some_and(|key| key_uses_flats(&key)),
        }
    }

    /// One line for chart headers: "Key: G", "Key: A (Capo 2, play G)".
    pub fn key_label(&self, key: Option<&str>) -> Option<String> {
        let sounding = self.sounding_key(key)?;
        Some(if self.capo > 0 {
            format!(
                "Key: {sounding} (Capo {}, play {})",
                self.capo,
                self.shape_key(key).unwrap_or_default()
            )
        } else {
            format!("Key: {sounding}")
        })
    }

    /// The chord names shown for `line`, shifted and spelled for this view.
    pub fn apply(&self, line: &Line, key: Option<&str>) -> Line {
        let flats = self.uses_flats(key);
        let shift = self.shift();
        // A forced spelling rewrites the chords even when nothing moves.
        let respell = self.spelling != Spelling::Auto;
        let mut line = line.clone();
        if let Some(chords) = &mut line.chords {
            for chord in chords {
                chord.key = if respell {
                    respell_chord(&chord.key, shift, flats)
                } else {
                    transpose_chord(&chord.key, shift, flats)
                };
            }
        }
        line
    }
}

/// Plain text of a line (all runs joined).
pub fn line_text(line: &Line) -> String {
    line.text.iter().map(|run| run.value.as_str()).collect()
}

/// Split ChordPro inline text into its lyric and `(char position, chord)` pairs.
/// Bracketed text that isn't a chord (`[Chorus]`) stays in the lyric.
pub fn parse_inline(text: &str) -> (String, Vec<(usize, String)>) {
    let mut lyric = String::new();
    let mut chars = 0;
    let mut chords = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let (before, after) = rest.split_at(open);
        lyric.push_str(before);
        chars += before.chars().count();
        match after[1..].find(']') {
            Some(close) if is_chord_symbol(&after[1..1 + close]) => {
                chords.push((chars, after[1..1 + close].trim().to_owned()));
                rest = &after[close + 2..];
            }
            _ => {
                lyric.push('[');
                chars += 1;
                rest = &after[1..];
            }
        }
    }
    lyric.push_str(rest);
    (lyric, chords)
}

/// Split a ChordPro line into its lyric and `(char position, chord)` pairs. In ChordPro
/// every `[...]` is a chord, whatever it says: names we can't read are kept as written
/// (and never transposed). `[*Riff]` annotations and empty `[]` are dropped.
pub fn parse_chordpro_inline(text: &str) -> (String, Vec<(usize, String)>) {
    let mut lyric = String::new();
    let mut chars = 0;
    let mut chords = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let (before, after) = rest.split_at(open);
        lyric.push_str(before);
        chars += before.chars().count();
        match after[1..].find(']') {
            Some(close) => {
                let name = after[1..1 + close].trim();
                rest = &after[close + 2..];
                if !name.is_empty() && !name.starts_with('*') {
                    chords.push((chars, name.to_owned()));
                } else if (lyric.is_empty() || lyric.ends_with(' ')) && rest.starts_with(' ') {
                    // "grace [*Riff] how": no double space where the note was.
                    rest = &rest[1..];
                }
            }
            None => {
                lyric.push('[');
                chars += 1;
                rest = &after[1..];
            }
        }
    }
    lyric.push_str(rest);
    (lyric, chords)
}

/// Remove inline `[G]` chords from text, leaving any other bracketed text.
pub fn strip_inline_chords(text: &str) -> Cow<'_, str> {
    if !text.contains('[') {
        return Cow::Borrowed(text);
    }
    let (lyric, chords) = parse_inline(text);
    if chords.is_empty() {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(lyric)
    }
}

fn chord_records(id_prefix: &str, chords: Vec<(usize, String)>) -> Vec<Chords> {
    chords
        .into_iter()
        .enumerate()
        .map(|(index, (pos, key))| Chords {
            id: format!("{id_prefix}{}", index + 1),
            pos: pos as i64,
            key,
        })
        .collect()
}

/// Move inline `[G]` chords out of a line's text into its `chords`, keeping existing
/// chords on the same syllables. Returns true when anything moved.
pub fn extract_inline_chords(line: &mut Line) -> bool {
    let mut found = Vec::new();
    // (original char position, chars removed) for each chord taken out of the text.
    let mut removed = Vec::new();
    let mut offset = 0;
    let mut original_offset = 0;
    for run in &mut line.text {
        let original_len = run.value.chars().count();
        let (lyric, chords) = parse_inline(&run.value);
        if !chords.is_empty() {
            // Recover where each chord sat in the original run text.
            let mut taken = 0;
            for (pos, key) in &chords {
                removed.push((original_offset + pos + taken, key.chars().count() + 2));
                taken += key.chars().count() + 2;
            }
            found.extend(chords.into_iter().map(|(pos, key)| (pos + offset, key)));
            run.value = lyric;
        }
        offset += run.value.chars().count();
        original_offset += original_len;
    }
    if found.is_empty() {
        return false;
    }
    let mut chords = line.chords.take().unwrap_or_default();
    for chord in &mut chords {
        let before: usize = removed
            .iter()
            .filter(|(at, _)| (*at as i64) < chord.pos)
            .map(|(_, len)| len)
            .sum();
        chord.pos = (chord.pos - before as i64).max(0);
    }
    let start = chords.len();
    chords.extend(chord_records("chord-", found).into_iter().enumerate().map(
        |(index, mut chord)| {
            chord.id = format!("chord-{}", start + index + 1);
            chord
        },
    ));
    chords.sort_by_key(|chord| chord.pos);
    line.chords = Some(chords);
    true
}

/// Remove inline `[G]` chords from every text run of `items`, for audience output: the
/// band's chords typed into lyrics never reach the screen.
pub fn strip_items_inline_chords(items: &mut [crate::Item]) {
    for item in items {
        for line in item.lines.iter_mut().flatten() {
            for run in &mut line.text {
                if let Cow::Owned(stripped) = strip_inline_chords(&run.value) {
                    run.value = stripped;
                }
            }
        }
    }
}

/// Move inline `[G]` chords out of the text on every slide of a show (pasted or typed
/// chord charts). Returns true when anything moved.
pub fn extract_show_inline_chords(show: &mut crate::Show) -> bool {
    let mut changed = false;
    for slide in show.slides.values_mut() {
        for item in &mut slide.items {
            for line in item.lines.iter_mut().flatten() {
                changed |= extract_inline_chords(line);
            }
        }
    }
    changed
}

/// Build a line from ChordPro inline text, with `style` on its one text run. Every
/// `[...]` is a chord (see [`parse_chordpro_inline`]).
pub fn line_from_chordpro(text: &str, style: &str) -> Line {
    let (lyric, chords) = parse_chordpro_inline(text);
    Line {
        align: String::new(),
        text: vec![crate::TextRun {
            value: lyric,
            style: style.to_owned(),
            custom_type: None,
            source_dynamic_key: None,
        }],
        chords: (!chords.is_empty()).then(|| chord_records("chord-", chords)),
    }
}

fn sorted_chords(line: &Line, len: usize) -> Vec<(usize, &str)> {
    let mut chords: Vec<_> = line
        .chords
        .iter()
        .flatten()
        .filter(|chord| !chord.key.trim().is_empty())
        .map(|chord| (chord.pos.clamp(0, len as i64) as usize, chord.key.trim()))
        .collect();
    chords.sort_by_key(|(pos, _)| *pos);
    chords
}

/// Write a line as ChordPro inline text: `[G]Amazing [C]grace`.
pub fn line_to_chordpro(line: &Line) -> String {
    let text: Vec<char> = line_text(line).chars().collect();
    let mut out = String::new();
    let mut at = 0;
    for (pos, key) in sorted_chords(line, text.len()) {
        out.extend(&text[at..pos]);
        at = pos;
        out.push('[');
        out.push_str(key);
        out.push(']');
    }
    out.extend(&text[at..]);
    out
}

/// A line laid out for a fixed-width font: the chord row above its lyric.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChordedLine {
    /// `None` when the line has no chords.
    pub chords: Option<String>,
    pub lyric: String,
}

/// Lay chords above the lyric so each chord starts over its syllable. When chords would
/// touch, the lyric is stretched: with spaces between words, with a dash inside a word.
pub fn chords_over_lyric(line: &Line) -> ChordedLine {
    let text: Vec<char> = line_text(line).chars().collect();
    let chords = sorted_chords(line, text.len());
    if chords.is_empty() {
        return ChordedLine {
            chords: None,
            lyric: text.iter().collect::<String>().trim_end().to_owned(),
        };
    }
    let mut top = String::new();
    let mut top_len = 0;
    let mut lyric = String::new();
    let mut lyric_len = 0;
    let mut at = 0;
    for (pos, key) in chords {
        for &c in &text[at..pos] {
            lyric.push(c);
            lyric_len += 1;
        }
        at = pos;
        // Leave one space after the previous chord.
        let needed = if top_len == 0 { 0 } else { top_len + 1 };
        if lyric_len < needed {
            let inside_word = at > 0
                && at < text.len()
                && !text[at - 1].is_whitespace()
                && !text[at].is_whitespace();
            let fill = if inside_word { '-' } else { ' ' };
            while lyric_len < needed {
                lyric.push(fill);
                lyric_len += 1;
            }
        }
        while top_len < lyric_len {
            top.push(' ');
            top_len += 1;
        }
        top.push_str(key);
        top_len += key.chars().count();
    }
    lyric.extend(&text[at..]);
    ChordedLine {
        chords: Some(top),
        lyric: lyric.trim_end().to_owned(),
    }
}

/// Lines as text with chord rows above lyric rows, for a fixed-width font.
pub fn chord_chart_text<'a>(lines: impl IntoIterator<Item = &'a Line>) -> String {
    let mut out = Vec::new();
    for line in lines {
        let laid = chords_over_lyric(line);
        if let Some(chords) = laid.chords {
            out.push(chords);
        }
        out.push(laid.lyric);
    }
    out.join("\n")
}

#[cfg(test)]
#[path = "chords/tests.rs"]
mod tests;

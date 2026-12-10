//! Lyrics in more than one language, for the line-up window: VerseSync exports (plain
//! text, OpenLyrics XML and FreeShow `.show`) and plain text where each section stacks or
//! alternates two scripts (e.g. Korean with English, Hindi with its transliteration).
//!
//! Nothing here builds a show; the app opens the result in the line-up window so the
//! operator confirms the languages and alignment first.

use std::path::Path;

use anyhow::{Context, Result};
use proworship_model::languages::{
    dominant_script, looks_english, parse_sections, LanguageRole, PastedSection, LANGUAGES,
};
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use serde_json::Value;

use crate::{songselect, text_lyrics};

/// One language's lyrics, section by section (sections line up by position across
/// columns).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BilingualColumn {
    /// A code from [`LANGUAGES`]; a transliteration is `<code>-Latn`.
    pub code: String,
    pub role: LanguageRole,
    pub sections: Vec<PastedSection>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BilingualSong {
    pub title: String,
    /// Primary first.
    pub columns: Vec<BilingualColumn>,
}

/// Read a file as a multi-language song. `Ok(None)` when it's an ordinary
/// single-language file (or not a lyrics format), to be imported the usual way.
pub fn read_bilingual(path: &Path) -> Result<Option<BilingualSong>> {
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let title = path.file_stem().map_or_else(
        || "Imported".into(),
        |stem| stem.to_string_lossy().into_owned(),
    );
    let read = || {
        std::fs::read(path)
            .with_context(|| format!("Could not read {}", path.display()))
            .and_then(|bytes| text_lyrics::decode_text(&bytes))
    };
    Ok(match ext.as_str() {
        "txt" if !songselect::is_download(path) => {
            let text = read()?;
            parse_versesync_text(&text).or_else(|| parse_stacked(&text, &title))
        }
        // Anything that isn't a readable VerseSync export imports the usual way.
        "xml" => parse_versesync_openlyrics(&read()?, &title).unwrap_or(None),
        "show" => parse_versesync_show(&read()?, &title),
        _ => None,
    })
}

/// A language code for a name VerseSync shows (its picker list) or a code it exports.
fn code_for(name_or_code: &str) -> String {
    let wanted = name_or_code.trim();
    match wanted {
        "zh-TW" => return "zh-Hant".into(),
        "pt-BR" | "Portuguese (Brazil)" => return "pt".into(),
        "Italian" => return "it".into(),
        _ => {}
    }
    LANGUAGES
        .iter()
        .find(|(code, name)| code.eq_ignore_ascii_case(wanted) || name.eq_ignore_ascii_case(wanted))
        .map_or_else(
            || {
                if wanted.len() <= 3 && wanted.chars().all(|c| c.is_ascii_alphabetic()) {
                    wanted.to_ascii_lowercase()
                } else {
                    "other".into()
                }
            },
            |(code, _)| (*code).into(),
        )
}

fn transliteration_code(primary: &str) -> String {
    format!("{primary}-Latn")
}

/// Build columns from rows of (label, [primary, transliteration, translation] lines),
/// keeping only the languages that have lyrics.
fn columns_from_rows(
    codes: [String; 3],
    rows: Vec<(String, [Vec<String>; 3])>,
) -> Vec<BilingualColumn> {
    let roles = [
        LanguageRole::Primary,
        LanguageRole::Transliteration,
        LanguageRole::Translation,
    ];
    (0..3)
        .filter(|&slot| slot == 0 || rows.iter().any(|(_, lines)| !lines[slot].is_empty()))
        .map(|slot| BilingualColumn {
            code: codes[slot].clone(),
            role: roles[slot],
            sections: rows
                .iter()
                .map(|(label, lines)| PastedSection {
                    label: label.clone(),
                    lines: lines[slot].clone(),
                })
                .collect(),
        })
        .collect()
}

fn song(title: String, columns: Vec<BilingualColumn>) -> Option<BilingualSong> {
    (columns.len() > 1 && columns[0].sections.iter().any(|s| !s.lines.is_empty()))
        .then_some(BilingualSong { title, columns })
}

/// VerseSync's "Plain Text" export: title, optional artist, `Languages: A | B`, then
/// `=== Label ===` sections each holding `[A]`, `[B]` and `[Transliteration]` blocks.
pub fn parse_versesync_text(text: &str) -> Option<BilingualSong> {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let header = lines
        .iter()
        .take(4)
        .position(|line| line.starts_with("Languages:"))?;
    let (primary, translation) = lines[header]["Languages:".len()..].split_once('|')?;
    let (primary, translation) = (primary.trim(), translation.trim());
    let title = lines
        .first()
        .filter(|_| header > 0)
        .map_or_else(String::new, |line| (*line).to_owned());
    let mut rows: Vec<(String, [Vec<String>; 3])> = Vec::new();
    let mut slot = None;
    for line in &lines[header + 1..] {
        if let Some(label) = line
            .strip_prefix("===")
            .and_then(|rest| rest.strip_suffix("==="))
        {
            rows.push((label.trim().to_owned(), Default::default()));
            slot = None;
        } else if let Some(name) = line
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            let Some((_, blocks)) = rows.last() else {
                continue;
            };
            slot = if name == "Transliteration" {
                Some(1)
            } else if name == primary && blocks[0].is_empty() {
                Some(0)
            } else if name == translation {
                Some(2)
            } else {
                None
            };
        } else if !line.is_empty() {
            if let (Some(slot), Some((_, blocks))) = (slot, rows.last_mut()) {
                blocks[slot].push((*line).to_owned());
            }
        }
    }
    let primary = code_for(primary);
    let codes = [
        primary.clone(),
        transliteration_code(&primary),
        code_for(translation),
    ];
    song(title, columns_from_rows(codes, rows))
}

fn attribute(tag: &BytesStart<'_>, name: &str) -> Option<String> {
    tag.try_get_attribute(name)
        .ok()
        .flatten()
        .and_then(|value| {
            value
                .normalized_value(XmlVersion::Implicit1_0)
                .ok()
                .map(|value| value.into_owned())
        })
}

/// VerseSync's OpenLyrics export: `<verse name=… lang=…>` (and `translit="true"`) for
/// each language of each section. Other OpenLyrics or OpenSong files with a single
/// language give `Ok(None)`.
pub fn parse_versesync_openlyrics(
    xml: &str,
    fallback_title: &str,
) -> Result<Option<BilingualSong>> {
    if !xml.contains("<verse") {
        return Ok(None);
    }
    let mut reader = Reader::from_str(xml);
    let mut title = String::new();
    let mut verses: Vec<(String, String, bool, Vec<String>)> = Vec::new();
    let mut in_title = false;
    let mut line: Option<String> = None;
    loop {
        match reader.read_event()? {
            Event::Start(tag) => match tag.local_name().as_ref() {
                "title" => in_title = true,
                "verse" => verses.push((
                    attribute(&tag, "name").unwrap_or_default(),
                    attribute(&tag, "lang").unwrap_or_default(),
                    attribute(&tag, "translit").is_some_and(|value| value == "true"),
                    Vec::new(),
                )),
                "line" => line = Some(String::new()),
                _ => {}
            },
            Event::End(tag) => match tag.local_name().as_ref() {
                "title" => in_title = false,
                "line" => {
                    if let (Some(text), Some(verse)) = (line.take(), verses.last_mut()) {
                        let text = text.trim();
                        if !text.is_empty() {
                            verse.3.push(text.to_owned());
                        }
                    }
                }
                _ => {}
            },
            Event::Text(text) => {
                let text: &str = text.as_ref();
                if let Some(line) = &mut line {
                    line.push_str(text);
                } else if in_title {
                    title.push_str(text.trim());
                }
            }
            Event::GeneralRef(reference) => {
                let value = match reference.resolve_char_ref()? {
                    Some(character) => character.to_string(),
                    None => quick_xml::escape::resolve_predefined_entity(reference.as_ref())
                        .unwrap_or_default()
                        .to_owned(),
                };
                if let Some(line) = &mut line {
                    line.push_str(&value);
                } else if in_title {
                    title.push_str(&value);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let Some(primary) = verses
        .iter()
        .find(|(_, lang, translit, _)| !translit && !lang.is_empty())
        .map(|(_, lang, ..)| lang.clone())
    else {
        return Ok(None);
    };
    let translation = verses
        .iter()
        .find(|(_, lang, translit, _)| !translit && *lang != primary)
        .map(|(_, lang, ..)| lang.clone());
    let mut rows: Vec<(String, [Vec<String>; 3])> = Vec::new();
    for (name, lang, translit, lines) in verses {
        let slot = if translit {
            1
        } else if lang == primary {
            0
        } else if Some(&lang) == translation.as_ref() {
            2
        } else {
            continue;
        };
        let index = match rows.iter().position(|(label, _)| *label == name) {
            Some(index) => index,
            None => {
                rows.push((name, Default::default()));
                rows.len() - 1
            }
        };
        rows[index].1[slot].extend(lines);
    }
    let primary = code_for(&primary);
    let codes = [
        primary.clone(),
        transliteration_code(&primary),
        translation.map_or_else(|| "other".into(), |code| code_for(&code)),
    ];
    let title = if title.is_empty() {
        fallback_title.to_owned()
    } else {
        title
    };
    Ok(song(title, columns_from_rows(codes, rows)))
}

fn fs_item_lines(item: &Value) -> Vec<String> {
    let lines = item["lines"].as_array().map_or(&[][..], Vec::as_slice);
    // VerseSync wraps the lines in an extra array.
    let lines: Vec<&Value> = if lines.first().is_some_and(Value::is_array) {
        lines
            .iter()
            .flat_map(|page| page.as_array().into_iter().flatten())
            .collect()
    } else {
        lines.iter().collect()
    };
    lines
        .into_iter()
        .map(|line| {
            line["text"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|run| run["value"].as_str())
                .collect::<String>()
        })
        .filter(|line| !line.trim().is_empty())
        .collect()
}

/// VerseSync's FreeShow export: untagged text boxes on each slide, told apart by the
/// colours VerseSync gives them (translation gold, transliteration lavender), and the
/// language names in `meta.notes` ("Primary: English | Translation: Spanish").
pub fn parse_versesync_show(json: &str, fallback_title: &str) -> Option<BilingualSong> {
    let show: Value = serde_json::from_str(json).ok()?;
    let notes = show["meta"]["notes"].as_str()?;
    let (primary, translation) = notes
        .strip_prefix("Primary:")?
        .split_once("| Translation:")?;
    let layout = show["settings"]["activeLayout"].as_str()?;
    let mut rows: Vec<(String, [Vec<String>; 3])> = Vec::new();
    for entry in show["layouts"][layout]["slides"].as_array()? {
        let slide = &show["slides"][entry["id"].as_str()?];
        let mut blocks: [Vec<String>; 3] = Default::default();
        for item in slide["items"].as_array().into_iter().flatten() {
            let style = item["customStyle"].as_str().unwrap_or_default();
            let slot = if style.contains("#FFD700") {
                2
            } else if style.contains("#C0AAFF") {
                1
            } else {
                0
            };
            blocks[slot].extend(fs_item_lines(item));
        }
        let label = slide["group"].as_str().unwrap_or_default().to_owned();
        rows.push((label, blocks));
    }
    let primary = code_for(primary);
    let codes = [
        primary.clone(),
        transliteration_code(&primary),
        code_for(translation),
    ];
    let title = show["name"]
        .as_str()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(fallback_title)
        .to_owned();
    song(title, columns_from_rows(codes, rows))
}

/// A chord: a root A–G, an optional accidental, a quality and extensions, and an
/// optional bass note (`G`, `Em7`, `F#m`, `Cmaj7`, `Dsus4`, `G/B`).
fn is_chord(token: &str) -> bool {
    let token = token.trim_matches(|c| matches!(c, '(' | ')' | '[' | ']'));
    let (chord, bass) = token.split_once('/').unwrap_or((token, ""));
    let root = |text: &str| -> Option<usize> {
        let mut chars = text.chars();
        if !matches!(chars.next(), Some('A'..='G')) {
            return None;
        }
        Some(if matches!(chars.next(), Some('#' | 'b' | '♯' | '♭')) {
            1 + text[1..].chars().next().map_or(0, char::len_utf8)
        } else {
            1
        })
    };
    let Some(at) = root(chord) else {
        return false;
    };
    if !bass.is_empty() && root(bass) != Some(bass.len()) {
        return false;
    }
    let mut rest = &chord[at..];
    for quality in [
        "maj", "min", "dim", "aug", "sus", "add", "m", "M", "+", "°", "ø",
    ] {
        while let Some(after) = rest.strip_prefix(quality) {
            rest = after.trim_start_matches(|c: char| c.is_ascii_digit());
        }
        rest = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    rest.is_empty()
}

/// A line of chords only (`G  D/F#  Em  C`), with bar lines or repeat marks allowed.
fn is_chord_line(line: &str) -> bool {
    let mut tokens = line
        .split_whitespace()
        .filter(|token| !matches!(*token, "|" | "||" | "-" | "/" | "%"))
        .peekable();
    tokens.peek().is_some()
        && tokens.all(|token| {
            is_chord(token) || {
                let lower = token.to_ascii_lowercase();
                lower
                    .strip_prefix('x')
                    .or_else(|| lower.strip_suffix('x'))
                    .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
            }
        })
}

/// Plain text where each section holds two (or three) scripts, stacked or alternating
/// line by line. Lines are told apart by script (the same detection as
/// [`proworship_model::languages::infer_languages`]): the first lyric line's script is
/// the main language; Latin text beside a non-Latin main language is English when it
/// reads as English, otherwise its transliteration. A section with two Latin lines for
/// each main-language line (stacked or interleaved) holds both: transliteration and
/// English. Chord lines and CCLI/copyright footers are ignored. Every script must appear
/// in at least two sections (and a third of them), so a stray foreign word or a footer
/// doesn't split a song. `None` for single-script text.
pub fn parse_stacked(text: &str, title: &str) -> Option<BilingualSong> {
    let text: String = text
        .lines()
        .filter(|line| !is_chord_line(line) && !songselect::is_footer_line(line))
        .collect::<Vec<_>>()
        .join("\n");
    let sections: Vec<PastedSection> = parse_sections(&text)
        .into_iter()
        .filter(|section| !section.lines.is_empty())
        .collect();
    let mut scripts: Vec<&'static str> = Vec::new();
    let mut tagged: Vec<Vec<(&'static str, &str)>> = Vec::new();
    for section in &sections {
        let mut previous = None;
        let mut lines = Vec::new();
        for line in &section.lines {
            let Some(script) = dominant_script(line).or(previous) else {
                continue;
            };
            previous = Some(script);
            if !scripts.contains(&script) {
                scripts.push(script);
            }
            lines.push((script, line.as_str()));
        }
        tagged.push(lines);
    }
    if !(2..=3).contains(&scripts.len()) {
        return None;
    }
    let enough = |script: &str| {
        let count = tagged
            .iter()
            .filter(|lines| lines.iter().any(|(found, _)| *found == script))
            .count();
        count >= 2 && count * 3 >= sections.len()
    };
    if !scripts.iter().all(|script| enough(script)) {
        return None;
    }
    let main = scripts[0];
    if main != "latin" && scripts.len() == 2 {
        if let Some(split) = split_transliteration_and_english(&tagged, main) {
            tagged = split;
            scripts.extend([TRANSLITERATION, ENGLISH]);
            scripts.retain(|script| *script != "latin");
        }
    }
    let latin_text = || {
        tagged
            .iter()
            .flatten()
            .filter(|(script, _)| *script == "latin")
            .map(|(_, line)| *line)
            .collect::<Vec<_>>()
            .join(" ")
    };
    let main_code = if main == "latin" {
        if looks_english(&latin_text()) {
            "en"
        } else {
            "other"
        }
        .to_owned()
    } else {
        main.to_owned()
    };
    let mut columns = vec![(main, main_code.clone(), LanguageRole::Primary)];
    for &script in &scripts[1..] {
        let (code, role) =
            if script == TRANSLITERATION || (script == "latin" && !looks_english(&latin_text())) {
                (
                    transliteration_code(&main_code),
                    LanguageRole::Transliteration,
                )
            } else if script == "latin" || script == ENGLISH {
                ("en".to_owned(), LanguageRole::Translation)
            } else {
                (script.to_owned(), LanguageRole::Translation)
            };
        if columns.iter().any(|(_, _, known)| *known == role) {
            return None;
        }
        columns.push((script, code, role));
    }
    columns.sort_by_key(|(_, _, role)| *role as u8);
    let columns = columns
        .into_iter()
        .map(|(script, code, role)| BilingualColumn {
            code,
            role,
            sections: sections
                .iter()
                .zip(&tagged)
                .map(|(section, lines)| PastedSection {
                    label: section.label.clone(),
                    lines: lines
                        .iter()
                        .filter(|(found, _)| *found == script)
                        .map(|(_, line)| (*line).to_owned())
                        .collect(),
                })
                .collect(),
        })
        .collect();
    song(title.to_owned(), columns)
}

/// Stand-in scripts for Latin lines split into a transliteration and English.
const TRANSLITERATION: &str = "latin-transliteration";
const ENGLISH: &str = "latin-english";

/// Three languages in two scripts (e.g. Hindi, its transliteration and English): every
/// section with Latin lines has two for each main-language line, either interleaved
/// (main, Latin, Latin) or stacked (main block, then two Latin blocks). The first Latin
/// line of each pair (or block) must read as a transliteration and the second as
/// English, over the whole song. `None` otherwise.
fn split_transliteration_and_english<'a>(
    tagged: &[Vec<(&'static str, &'a str)>],
    main: &str,
) -> Option<Vec<Vec<(&'static str, &'a str)>>> {
    let mut split = Vec::new();
    for lines in tagged {
        let mains = lines.iter().filter(|(script, _)| *script == main).count();
        let latins = lines.len() - mains;
        if latins == 0 {
            split.push(lines.clone());
            continue;
        }
        if latins != mains * 2 {
            return None;
        }
        // Each run of Latin lines splits into a first and second half.
        let mut out = Vec::new();
        let mut at = 0;
        while at < lines.len() {
            if lines[at].0 == main {
                out.push(lines[at]);
                at += 1;
                continue;
            }
            let end = (at..lines.len())
                .find(|&index| lines[index].0 == main)
                .unwrap_or(lines.len());
            if (end - at) % 2 != 0 {
                return None;
            }
            let half = at + (end - at) / 2;
            out.extend(
                lines[at..half]
                    .iter()
                    .map(|(_, line)| (TRANSLITERATION, *line)),
            );
            out.extend(lines[half..end].iter().map(|(_, line)| (ENGLISH, *line)));
            at = end;
        }
        split.push(out);
    }
    let text = |wanted: &str| {
        split
            .iter()
            .flatten()
            .filter(|(script, _)| *script == wanted)
            .map(|(_, line)| *line)
            .collect::<Vec<_>>()
            .join(" ")
    };
    (!looks_english(&text(TRANSLITERATION)) && looks_english(&text(ENGLISH))).then_some(split)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(column: &BilingualColumn, section: usize) -> Vec<&str> {
        column.sections[section]
            .lines
            .iter()
            .map(String::as_str)
            .collect()
    }

    #[test]
    fn splits_stacked_korean_and_english_by_script() {
        let text = "[Verse 1]\n나 같은 죄인 살리신\n주 은혜 놀라워\nAmazing grace! How sweet the sound\nThat saved a wretch like me!\n\n[Chorus]\n잃었던 생명 찾았고\nI once was lost, but now am found\n광명을 얻었네\nWas blind, but now I see.";
        let song = parse_stacked(text, "Amazing Grace").unwrap();
        assert_eq!(song.title, "Amazing Grace");
        assert_eq!(song.columns.len(), 2);
        let (korean, english) = (&song.columns[0], &song.columns[1]);
        assert_eq!(
            (korean.code.as_str(), korean.role),
            ("ko", LanguageRole::Primary)
        );
        assert_eq!(
            (english.code.as_str(), english.role),
            ("en", LanguageRole::Translation)
        );
        assert_eq!(lines(korean, 0), ["나 같은 죄인 살리신", "주 은혜 놀라워"]);
        assert_eq!(english.sections[1].label, "Chorus");
        // Alternating lines keep their order within each language.
        assert_eq!(lines(korean, 1), ["잃었던 생명 찾았고", "광명을 얻었네"]);
        assert_eq!(
            lines(english, 1),
            [
                "I once was lost, but now am found",
                "Was blind, but now I see."
            ]
        );
    }

    #[test]
    fn latin_beside_hindi_that_is_not_english_is_a_transliteration() {
        let text = "पवित्र, पवित्र, पवित्र!\nPavitra, pavitra, pavitra!\n\nहे सर्वशक्तिमान प्रभु!\nHe sarvashaktiman prabhu!";
        let song = parse_stacked(text, "Holy, Holy, Holy").unwrap();
        assert_eq!(song.columns[1].code, "hi-Latn");
        assert_eq!(song.columns[1].role, LanguageRole::Transliteration);
        assert_eq!(lines(&song.columns[1], 1), ["He sarvashaktiman prabhu!"]);
    }

    #[test]
    fn single_script_text_and_stray_words_stay_ordinary_lyrics() {
        assert!(parse_stacked("Holy, holy, holy!\nLord God Almighty!", "Holy").is_none());
        let stray = "Holy, holy, holy!\n\nLord God Almighty!\n\nEarly in the morning\n\nHoly, holy, holy! 성";
        assert!(parse_stacked(stray, "Holy").is_none());
    }

    const VERSESYNC_TEXT: &str = "Holy, Holy, Holy\nReginald Heber\nLanguages: English | Spanish\n\n\n=== Verse 1 ===\n\n[English]\nHoly, holy, holy! Lord God Almighty!\nEarly in the morning our song shall rise to Thee\n\n[Spanish]\n¡Santo, santo, santo! Señor omnipotente,\nSiempre el labio mío loores te dará\n\n\n=== Chorus ===\n\n[English]\nHoly, holy, holy! Merciful and Mighty!\n\n[Spanish]\n¡Santo, santo, santo! te adoro mi alma,\n\n[Transliteration]\nHoli, holi, holi\n\n";

    #[test]
    fn reads_versesync_plain_text_export() {
        let song = parse_versesync_text(VERSESYNC_TEXT).unwrap();
        assert_eq!(song.title, "Holy, Holy, Holy");
        let codes: Vec<_> = song
            .columns
            .iter()
            .map(|c| (c.code.as_str(), c.role))
            .collect();
        assert_eq!(
            codes,
            [
                ("en", LanguageRole::Primary),
                ("en-Latn", LanguageRole::Transliteration),
                ("es", LanguageRole::Translation)
            ]
        );
        assert_eq!(song.columns[0].sections[1].label, "Chorus");
        assert_eq!(
            lines(&song.columns[2], 0)[1],
            "Siempre el labio mío loores te dará"
        );
        assert!(song.columns[1].sections[0].lines.is_empty());
        assert_eq!(lines(&song.columns[1], 1), ["Holi, holi, holi"]);
        assert!(parse_versesync_text("Holy, holy, holy!\nLord God Almighty!").is_none());
    }

    #[test]
    fn reads_versesync_openlyrics_export() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<song xmlns="http://openlyrics.info/namespace/2009/song" version="0.9"
      createdIn="VerseSync" modifiedDate="2026-01-01">
  <properties>
    <titles><title>Amazing Grace</title></titles>
    <authors><author>John Newton</author></authors>
  </properties>
  <lyrics>
    <verse name="Verse 1" lang="en">
      <lines>
        <line>Amazing grace! How sweet the sound</line>
        <line>That saved a wretch like me!</line>
      </lines>
    </verse>
    <verse name="Verse 1" lang="zh-TW">
      <lines>
        <line>奇異恩典 何等甘甜</line>
      </lines>
    </verse>
    <verse name="Verse 1" lang="en" translit="true">
      <lines>
        <line>Amazing grace &amp; more</line>
      </lines>
    </verse>
  </lyrics>
</song>"#;
        let song = parse_versesync_openlyrics(xml, "fallback")
            .unwrap()
            .unwrap();
        assert_eq!(song.title, "Amazing Grace");
        assert_eq!(song.columns[0].code, "en");
        assert_eq!(lines(&song.columns[0], 0).len(), 2);
        assert_eq!(lines(&song.columns[1], 0), ["Amazing grace & more"]);
        assert_eq!(song.columns[2].code, "zh-Hant");
        assert_eq!(lines(&song.columns[2], 0), ["奇異恩典 何等甘甜"]);
        let single = r#"<song><lyrics><verse name="v1" lang="en"><lines><line>Amazing grace!</line></lines></verse></lyrics></song>"#;
        assert!(parse_versesync_openlyrics(single, "x").unwrap().is_none());
        assert!(
            parse_versesync_openlyrics("<song><lyrics>Holy</lyrics></song>", "x")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn reads_versesync_freeshow_export() {
        let json = r##"{
  "name": "Holy, Holy, Holy",
  "meta": {"title": "Holy, Holy, Holy", "notes": "Primary: English | Translation: Spanish"},
  "slides": {
    "a1": {"group": "Verse 1", "items": [
      {"type": "text", "customStyle": "{\"size\":72,\"color\":\"#FFFFFF\"}", "lines": [[{"align": "", "text": [{"value": "Holy, holy, holy!", "style": ""}]}]]},
      {"type": "text", "customStyle": "{\"size\":44,\"color\":\"#FFD700\"}", "lines": [[{"align": "", "text": [{"value": "¡Santo, santo, santo!", "style": ""}]}]]}
    ]},
    "b2": {"group": "Chorus", "items": [
      {"type": "text", "customStyle": "{\"size\":72,\"color\":\"#FFFFFF\"}", "lines": [[{"align": "", "text": [{"value": "Lord God Almighty!", "style": ""}]}]]},
      {"type": "text", "customStyle": "{\"size\":44,\"color\":\"#FFD700\"}", "lines": [[{"align": "", "text": [{"value": "", "style": ""}]}]]}
    ]}
  },
  "layouts": {"x9": {"name": "Default", "slides": [{"id": "b2"}, {"id": "a1"}]}},
  "settings": {"activeLayout": "x9"}
}"##;
        let song = parse_versesync_show(json, "fallback").unwrap();
        assert_eq!(song.title, "Holy, Holy, Holy");
        assert_eq!(song.columns.len(), 2);
        assert_eq!(song.columns[0].sections[0].label, "Chorus");
        assert_eq!(lines(&song.columns[0], 1), ["Holy, holy, holy!"]);
        assert_eq!(song.columns[1].code, "es");
        assert!(song.columns[1].sections[0].lines.is_empty());
        assert_eq!(lines(&song.columns[1], 1), ["¡Santo, santo, santo!"]);
        assert!(parse_versesync_show(r#"{"meta": {}}"#, "x").is_none());
    }

    #[test]
    fn reads_files_by_extension() {
        let dir = std::env::temp_dir().join(format!("pw-bilingual-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let text = dir.join("Holy Holy Holy.txt");
        std::fs::write(&text, VERSESYNC_TEXT).unwrap();
        assert!(read_bilingual(&text).unwrap().is_some());
        let plain = dir.join("Amazing Grace.txt");
        std::fs::write(&plain, "Amazing grace! How sweet the sound").unwrap();
        assert!(read_bilingual(&plain).unwrap().is_none());
        assert!(read_bilingual(&dir.join("song.pdf")).unwrap().is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn footers_and_chord_lines_do_not_make_a_song_bilingual() {
        let footer = "[Verse 1]\n나 같은 죄인 살리신\n주 은혜 놀라워\n\n[Verse 2]\n잃었던 생명 찾았고\n광명을 얻었네\n\nCCLI Song # 1234567\n© Public Domain\nCCLI License # 7654321";
        assert!(parse_stacked(footer, "Amazing Grace").is_none());
        let chart = "[Verse 1]\nG       D       Em\n나 같은 죄인 살리신\nC   G/B   D\n주 은혜 놀라워\n\n[Verse 2]\nG  D  Em7  x2\n잃었던 생명 찾았고\nCmaj7 | Dsus4 | G\n광명을 얻었네";
        assert!(parse_stacked(chart, "Amazing Grace").is_none());
        assert!(is_chord_line("F#m  Bb  E/G#"));
        assert!(!is_chord_line("A mighty fortress is our God"));
        assert!(!is_chord_line("Be Thou my vision"));
    }

    #[test]
    fn a_second_script_in_one_section_only_stays_ordinary_lyrics() {
        let text = "[Verse 1]\n나 같은 죄인 살리신\nAmazing grace! How sweet the sound\n\n[Verse 2]\n잃었던 생명 찾았고\n\n[Verse 3]\n광명을 얻었네";
        assert!(parse_stacked(text, "Amazing Grace").is_none());
    }

    #[test]
    fn hindi_with_transliteration_and_english_makes_three_columns() {
        let interleaved = "[Verse 1]\nपवित्र, पवित्र, पवित्र!\nPavitra, pavitra, pavitra!\nHoly, holy, holy! Lord God Almighty!\nहे सर्वशक्तिमान प्रभु!\nHe sarvashaktiman prabhu!\nEarly in the morning our song shall rise to Thee\n\n[Verse 2]\nपवित्र, पवित्र, पवित्र!\nPavitra, pavitra, pavitra!\nHoly, holy, holy! All the saints adore Thee";
        let song = parse_stacked(interleaved, "Holy, Holy, Holy").unwrap();
        let codes: Vec<_> = song.columns.iter().map(|c| c.code.as_str()).collect();
        assert_eq!(codes, ["hi", "hi-Latn", "en"]);
        assert_eq!(
            lines(&song.columns[1], 0),
            ["Pavitra, pavitra, pavitra!", "He sarvashaktiman prabhu!"]
        );
        assert_eq!(
            lines(&song.columns[2], 1),
            ["Holy, holy, holy! All the saints adore Thee"]
        );

        let stacked = "पवित्र, पवित्र, पवित्र!\nहे सर्वशक्तिमान प्रभु!\nPavitra, pavitra, pavitra!\nHe sarvashaktiman prabhu!\nHoly, holy, holy! Lord God Almighty!\nEarly in the morning our song shall rise to Thee\n\nपवित्र!\nPavitra!\nHoly is the Lord";
        let song = parse_stacked(stacked, "Holy").unwrap();
        assert_eq!(song.columns.len(), 3);
        assert_eq!(lines(&song.columns[1], 0)[1], "He sarvashaktiman prabhu!");
        assert_eq!(
            lines(&song.columns[2], 0)[0],
            "Holy, holy, holy! Lord God Almighty!"
        );
    }

    #[test]
    fn a_broken_xml_file_falls_back_to_the_usual_import() {
        let dir = std::env::temp_dir().join(format!("pw-bilingual-xml-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Holy.xml");
        let broken = "<song><lyrics><verse name=\"v1\"><lines><line>Holy</line></verse></song>";
        assert!(parse_versesync_openlyrics(broken, "Holy").is_err());
        std::fs::write(&path, broken).unwrap();
        assert!(read_bilingual(&path).unwrap().is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

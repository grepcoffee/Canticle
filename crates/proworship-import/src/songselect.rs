//! SongSelect's local .usr and Lyrics text downloads.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use anyhow::{ensure, Context, Result};
use proworship_model::Show;

use crate::library_scan::{build_song_show, section_name, ImportedSong, SongSection, SourceApp};

pub const LINES_PER_SLIDE: usize = 2;

fn nonempty(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn authors(value: &str) -> Option<String> {
    nonempty(
        &value
            .split('|')
            .filter_map(nonempty)
            .collect::<Vec<_>>()
            .join(", "),
    )
}

fn song_number(value: &str) -> Option<String> {
    value
        .split(|ch: char| !ch.is_ascii_digit())
        .find_map(nonempty)
}

/// Parse the INI-like import format. Title can fall back to the download's filename.
pub fn parse_usr(input: &str, fallback_title: &str) -> Result<ImportedSong> {
    let mut fields = HashMap::new();
    let mut header_number = None;
    for line in input.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if let Some(header) = line
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        {
            if let Some(number) = header.to_ascii_uppercase().strip_prefix("S A") {
                header_number = song_number(number).or(header_number);
            }
        } else if let Some((key, value)) = line.split_once('=') {
            fields.insert(key.trim().to_ascii_lowercase(), value.trim());
        }
    }
    let get = |key: &str| fields.get(key).copied().unwrap_or_default();
    let split_sections = |value: &str| value.replace("/t", "\t");
    let labels = split_sections(get("fields"));
    let labels: Vec<_> = labels.split('\t').collect();
    let sections = split_sections(get("words"))
        .split('\t')
        .enumerate()
        .filter_map(|(index, words)| {
            let lines: Vec<_> = words
                .replace("/n", "\n")
                .lines()
                .filter_map(nonempty)
                .collect();
            (!lines.is_empty()).then(|| SongSection {
                label: labels
                    .get(index)
                    .map_or(String::new(), |label| section_name(label.trim())),
                lines,
            })
        })
        .collect::<Vec<_>>();
    ensure!(
        !sections.is_empty(),
        "No lyrics found in the SongSelect .usr file"
    );
    Ok(ImportedSong {
        title: nonempty(get("title")).unwrap_or_else(|| fallback_title.to_owned()),
        author: authors(get("author")),
        copyright: nonempty(get("copyright")),
        ccli: song_number(get("ccli")).or(header_number),
        key: nonempty(get("keys")).or_else(|| nonempty(get("key"))),
        sections,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Footer {
    SongNumber,
    Copyright,
    Terms,
}

/// A SongSelect-style footer line: song number, copyright or licence terms.
pub(crate) fn is_footer_line(line: &str) -> bool {
    footer_kind(line.trim()).is_some()
}

fn footer_kind(line: &str) -> Option<Footer> {
    let lower = line.to_ascii_lowercase();
    if lower.starts_with("ccli song") {
        Some(Footer::SongNumber)
    } else if lower.starts_with('©')
        || lower.starts_with("(c)")
        || lower.starts_with("copyright")
        || lower == "public domain"
    {
        Some(Footer::Copyright)
    } else if [
        "ccli license",
        "ccli licence",
        "for use solely with",
        "all rights reserved",
        "www.ccli.com",
        "songselect.ccli.com",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
    {
        Some(Footer::Terms)
    } else {
        None
    }
}

/// The Lyrics download is block-separated plain text. Preserve lyrics with no heading,
/// and accept custom headings when they're bracketed or followed by a colon.
pub fn parse_lyrics(input: &str) -> Result<ImportedSong> {
    let mut lines = input.trim_start_matches('\u{feff}').lines().map(str::trim);
    let title = lines
        .find_map(nonempty)
        .context("The SongSelect lyrics file is empty")?;
    let body: Vec<_> = lines.collect();
    let footer_start = body
        .iter()
        .position(|line| footer_kind(line).is_some())
        .unwrap_or(body.len());
    let mut lyrics_end = footer_start;
    let mut writers = Vec::new();
    let mut ccli = None;
    let mut copyright = Vec::new();
    let mut footer = None;
    for &line in &body[footer_start..] {
        let kind = footer_kind(line);
        if let Some(kind) = kind {
            footer = Some(kind);
        }
        if line.is_empty() {
            continue;
        }
        match footer {
            Some(Footer::SongNumber) if kind.is_some() => ccli = song_number(line).or(ccli),
            Some(Footer::SongNumber) => writers.push(line),
            Some(Footer::Copyright) => copyright.push(line),
            _ => (),
        }
    }
    let mut author = authors(&writers.join("|"));
    // Some downloads put the writers at the top of the footer, on a line of
    // their own separated by a blank line from the last stanza.
    if author.is_none() && footer_start < body.len() && footer_start >= 3 {
        let index = footer_start - 1;
        if body[index - 1].is_empty()
            && looks_like_writers(body[index])
            && matches!(
                footer_kind(body[footer_start]),
                Some(Footer::SongNumber | Footer::Copyright)
            )
            && body[..index - 1]
                .iter()
                .any(|line| !line.is_empty() && heading_label(line).is_none())
        {
            author = authors(body[index]);
            lyrics_end = index;
        }
    }

    let mut sections = Vec::new();
    let mut section = SongSection {
        label: String::new(),
        lines: Vec::new(),
    };
    for &line in &body[..lyrics_end] {
        let heading = heading_label(line);
        if line.is_empty() || heading.is_some() {
            if !section.lines.is_empty() {
                sections.push(section);
                section = SongSection {
                    label: String::new(),
                    lines: Vec::new(),
                };
            }
            if let Some(label) = heading {
                section.label = label;
            }
        } else {
            section.lines.push(line.to_owned());
        }
    }
    if !section.lines.is_empty() {
        sections.push(section);
    }
    ensure!(
        !sections.is_empty(),
        "No lyrics found in the SongSelect text file"
    );
    Ok(ImportedSong {
        title,
        author,
        copyright: nonempty(&copyright.join("\n")),
        ccli,
        key: None,
        sections,
    })
}

fn looks_like_writers(line: &str) -> bool {
    if matches!(line, "Traditional" | "Anonymous") {
        return true;
    }
    let mut words = line.split_whitespace();
    let starts_with_name = words
        .next()
        .is_some_and(|word| word.starts_with(char::is_uppercase));
    starts_with_name
        && words.clone().next().is_some()
        && words.all(|word| {
            word.starts_with(char::is_uppercase)
                || matches!(word, "and" | "&" | "|" | "de" | "van" | "von" | "der")
        })
        && heading_label(line).is_none()
}

fn heading_label(line: &str) -> Option<String> {
    if line.is_empty() {
        return None;
    }
    if let Some(label) = line
        .strip_prefix('[')
        .and_then(|line| line.strip_suffix(']'))
    {
        return nonempty(&section_name(label.trim()));
    }
    if let Some(label) = line.strip_suffix(':') {
        return nonempty(&section_name(label.trim()));
    }
    // A bare label may have a numeric index, but an ordinary lyric can start with a
    // section name too. Leave unmarked, unfamiliar text in the lyrics.
    let label = section_name(line);
    group_style(section_base(&label)).is_some().then_some(label)
}

fn section_base(label: &str) -> &str {
    if let Some((base, index)) = label.rsplit_once(' ') {
        if index.starts_with(|ch: char| ch.is_ascii_digit())
            && index.chars().all(|ch| ch.is_ascii_alphanumeric())
        {
            return base;
        }
    }
    label
}

fn group_style(label: &str) -> Option<(&'static str, Option<&'static str>)> {
    Some(match label.to_ascii_lowercase().as_str() {
        "verse" => ("verse", Some("#5825f5")),
        "chorus" | "refrain" => ("chorus", Some("#f525d2")),
        "bridge" => ("bridge", Some("#f52598")),
        "pre-chorus" => ("pre_chorus", None),
        "post-chorus" | "post chorus" => ("post_chorus", None),
        "tag" => ("tag", None),
        "intro" => ("intro", None),
        "outro" | "ending" => ("outro", None),
        "instrumental" => ("instrumental", None),
        "interlude" => ("interlude", None),
        _ => return None,
    })
}

/// Builds slides with the same ordered layout and text boxes as other library imports.
/// Zero keeps a whole section on one slide.
pub fn song_to_show(song: &ImportedSong, lines_per_slide: usize) -> Show {
    let mut show = build_song_show(song, SourceApp::SongSelect, lines_per_slide);
    for slide in show.slides.values_mut() {
        let Some(label) = slide.group.as_deref() else {
            continue;
        };
        if let Some((group, color)) = group_style(section_base(label)) {
            slide.global_group = Some(group.into());
            slide.color = color.map(str::to_owned);
        }
    }
    show
}

pub fn supports_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("usr") || ext.eq_ignore_ascii_case("txt"))
}

/// Identify downloads for the library scan without importing unrelated text files.
pub(crate) fn is_download(path: &Path) -> bool {
    if !supports_path(path) {
        return false;
    }
    // A downloaded lyric file is small. Bound the scan's reads of unrelated files.
    use std::io::Read;
    const SCAN_BYTES: u64 = 256 * 1024;
    let Ok(file) = fs::File::open(path) else {
        return false;
    };
    let mut data = Vec::new();
    if file.take(SCAN_BYTES + 1).read_to_end(&mut data).is_err() || data.len() as u64 > SCAN_BYTES {
        return false;
    }
    let Ok(text) = decode(&data) else {
        return false;
    };
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("usr"))
    {
        text.lines().any(|line| {
            line.split_once('=').is_some_and(|(key, value)| {
                key.trim().eq_ignore_ascii_case("type")
                    && value.trim().eq_ignore_ascii_case("SongSelect Import File")
            })
        }) || (text
            .lines()
            .any(|line| line.trim().to_ascii_lowercase().starts_with("words="))
            && text
                .lines()
                .any(|line| line.trim().to_ascii_lowercase().starts_with("[s a")))
    } else {
        text.lines().any(|line| {
            let lower = line.trim().to_ascii_lowercase();
            lower.starts_with("ccli song")
                || lower.starts_with("ccli license")
                || lower.starts_with("ccli licence")
                || lower.contains("songselect® terms of use")
        })
    }
}

fn decode(data: &[u8]) -> Result<String> {
    if data.starts_with(&[0xff, 0xfe]) || data.starts_with(&[0xfe, 0xff]) {
        let little_endian = data[0] == 0xff;
        ensure!(
            data.len().is_multiple_of(2),
            "Invalid UTF-16 SongSelect file"
        );
        let units: Vec<_> = data[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| {
                let bytes = [pair[0], pair[1]];
                if little_endian {
                    u16::from_le_bytes(bytes)
                } else {
                    u16::from_be_bytes(bytes)
                }
            })
            .collect();
        return Ok(String::from_utf16(&units)?);
    }
    Ok(std::str::from_utf8(data)?.to_owned())
}

pub fn read_song(path: &Path) -> Result<ImportedSong> {
    let input =
        decode(&fs::read(path).with_context(|| format!("Could not read {}", path.display()))?)?;
    let input = input.replace("\r\n", "\n").replace('\r', "\n");
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("usr"))
    {
        let fallback = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("Imported Song");
        parse_usr(&input, fallback)
    } else {
        parse_lyrics(&input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_usr_metadata_and_splits_long_sections_in_layout_order() {
        let song = parse_usr(
            "\u{feff}[File]\r\nType=SongSelect Import File\r\nVersion=3.0\r\n[S A1234567]\r\nTitle=Amazing Grace\r\nAuthor=John Newton|Traditional\r\nCopyright=Public Domain\r\nKeys=G\r\nFields=Verse 1/tCustom Close\r\nWords=Amazing grace, how sweet the sound/nThat saved a wretch like me/nI once was lost, but now am found/nWas blind, but now I see/tAmazing grace\r\n",
            "untitled",
        ).unwrap();
        let show = song_to_show(&song, LINES_PER_SLIDE);
        assert_eq!(show.meta.title.as_deref(), Some("Amazing Grace"));
        assert_eq!(
            show.meta.author.as_deref(),
            Some("John Newton, Traditional")
        );
        assert_eq!(show.meta.copyright.as_deref(), Some("Public Domain"));
        assert_eq!(show.meta.ccli.as_deref(), Some("1234567"));
        assert_eq!(show.meta.key.as_deref(), Some("G"));
        assert_eq!(show.layouts["default"].slides.len(), 3);
        assert_eq!(
            show.slides["slide-1"].global_group.as_deref(),
            Some("verse")
        );
        assert_eq!(
            show.slides["slide-2"].items[0].lines.as_ref().unwrap()[0].text[0].value,
            "I once was lost, but now am found"
        );
        assert_eq!(
            show.slides["slide-3"].group.as_deref(),
            Some("Custom Close")
        );
        assert_eq!(song_to_show(&song, 3).slides.len(), 3);
        assert_eq!(song_to_show(&song, 0).slides.len(), 2);
    }

    #[test]
    fn lyrics_footer_is_metadata_only() {
        let song = parse_lyrics(
            "\u{feff}Amazing Grace\r\n\r\nVerse 1\r\nAmazing grace, how sweet the sound\r\nThat saved a wretch like me\r\n\r\n[Closing refrain]\r\nI once was lost, but now am found\r\nWas blind, but now I see\r\n\r\nCCLI Song # 1234567\r\nJohn Newton\r\n© 1779 Example Archive\r\nFor use solely with the SongSelect® Terms of Use. All rights reserved. www.ccli.com\r\nCCLI License # 98765",
        ).unwrap();
        assert_eq!(song.title, "Amazing Grace");
        assert_eq!(song.author.as_deref(), Some("John Newton"));
        assert_eq!(song.ccli.as_deref(), Some("1234567"));
        assert_eq!(song.copyright.as_deref(), Some("© 1779 Example Archive"));
        assert_eq!(song.sections.len(), 2);
        assert_eq!(song.sections[1].label, "Closing refrain");
        assert_eq!(
            song.sections[1].lines,
            [
                "I once was lost, but now am found",
                "Was blind, but now I see"
            ]
        );
    }

    #[test]
    fn optional_fields_and_headings_can_be_missing() {
        let song = parse_usr(
            "Words=Was blind, but now I see\nCCLI=23456",
            "Amazing Grace",
        )
        .unwrap();
        assert_eq!(song.title, "Amazing Grace");
        assert_eq!(song.ccli.as_deref(), Some("23456"));
        assert_eq!(
            song_to_show(&song, LINES_PER_SLIDE).slides["slide-1"]
                .group
                .as_deref(),
            Some("Verse 1")
        );
        let song = parse_lyrics("Amazing Grace\n\nWas blind, but now I see").unwrap();
        assert_eq!(song.sections[0].lines, ["Was blind, but now I see"]);
        assert_eq!(song.ccli, None);
    }

    #[test]
    fn accepts_windows_bom_and_writers_before_the_footer() {
        let text = "Amazing Grace\r\n\r\nVerse 1A\r\nWas blind, but now I see\r\n\r\nJohn Newton\r\nCCLI Song # 1234567\r\nCCLI License # 555";
        let mut data = vec![0xff, 0xfe];
        data.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        let song = parse_lyrics(&decode(&data).unwrap()).unwrap();
        assert_eq!(song.author.as_deref(), Some("John Newton"));
        assert_eq!(song.sections.len(), 1);
        assert_eq!(song.sections[0].label, "Verse 1A");
        assert_eq!(song.sections[0].lines, ["Was blind, but now I see"]);
    }
}

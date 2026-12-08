//! Blank-line-delimited stanzas from plain-text and rich-text lyrics.

use anyhow::{ensure, Result};
use freeshow_model::Show;

use crate::library_scan::SongSection;
use crate::rtf::{rtf_to_text, windows_1252_to_char};
use crate::show_builder::{append_sections, new_show, DEFAULT_LINES_PER_SLIDE};

pub(crate) fn decode_text(bytes: &[u8]) -> Result<String> {
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        ensure!(bytes.len() % 2 == 0, "Incomplete UTF-16 text file");
        let decode = if bytes[0] == 0xff {
            u16::from_le_bytes
        } else {
            u16::from_be_bytes
        };
        let units: Vec<_> = bytes[2..]
            .chunks_exact(2)
            .map(|pair| decode([pair[0], pair[1]]))
            .collect();
        Ok(String::from_utf16(&units)?)
    } else {
        Ok(std::str::from_utf8(bytes)?.to_owned())
    }
}

pub fn plain_text_to_show(text: &str, title: &str) -> Result<Show> {
    lyrics_to_show(text, title, "text")
}

pub fn rtf_to_show(raw: &[u8], title: &str) -> Result<Show> {
    let text = match std::str::from_utf8(raw) {
        Ok(text) => std::borrow::Cow::Borrowed(text),
        Err(_) => std::borrow::Cow::Owned(raw.iter().copied().map(windows_1252_to_char).collect()),
    };
    let text = text.trim_start_matches('\u{feff}').trim_start();
    ensure!(text.starts_with(r"{\rtf"), "The file does not contain RTF");
    lyrics_to_show(&rtf_to_text(text), title, "rtf")
}

fn lyrics_to_show(text: &str, title: &str, origin: &str) -> Result<Show> {
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let mut sections = Vec::new();
    let mut lines = Vec::new();
    for line in text
        .split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .map(str::trim)
    {
        if line.is_empty() {
            if !lines.is_empty() {
                sections.push(SongSection {
                    label: String::new(),
                    lines: std::mem::take(&mut lines),
                });
            }
        } else {
            lines.push(line.to_owned());
        }
    }
    if !lines.is_empty() {
        sections.push(SongSection {
            label: String::new(),
            lines,
        });
    }
    ensure!(!sections.is_empty(), "No lyrics found in the text file");
    let mut show = new_show(title, origin);
    append_sections(&mut show, &sections, DEFAULT_LINES_PER_SLIDE);
    Ok(show)
}

#[cfg(test)]
mod tests {
    use super::*;
    use freeshow_model::LayoutCursor;

    #[test]
    fn plain_text_keeps_stanzas_separate() {
        let show = plain_text_to_show(
            "\u{feff}Amazing grace, how sweet the sound\r\nThat saved a wretch like me\r\nI once was lost\r\n \r\nWas blind, but now I see",
            "Amazing Grace",
        ).unwrap();
        let slides = LayoutCursor::new(&show).unwrap().resolve_all(&show);
        let groups: Vec<_> = slides
            .iter()
            .map(|slide| slide.slide.group.as_deref())
            .collect();
        assert_eq!(groups, [Some("Verse 1"), Some("Verse 1"), Some("Verse 2")]);
    }

    #[test]
    fn rich_text_decodes_unicode_and_hex_and_skips_destination_groups() {
        let rtf = br"{\rtf1\ansi{\fonttbl{\f0 Arial;}}{\colortbl;\red0;}{\*\generator ignore}
Amazing grace\u44? how sweet the sound\line That saved a wretch like me\par\par
I once was lost\'2c but now am found\line Was blind, but now I see}";
        let show = rtf_to_show(rtf, "Amazing Grace").unwrap();
        let slides = LayoutCursor::new(&show).unwrap().resolve_all(&show);
        let first_line = |i: usize| {
            slides[i].slide.items[0].lines.as_ref().unwrap()[0].text[0]
                .value
                .as_str()
        };
        assert_eq!(slides.len(), 2);
        assert_eq!(first_line(0), "Amazing grace, how sweet the sound");
        assert_eq!(first_line(1), "I once was lost, but now am found");
    }
}

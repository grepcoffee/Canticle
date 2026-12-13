//! Blank-line-delimited stanzas from plain-text and rich-text lyrics.

use anyhow::{ensure, Result};
use canticle_model::Show;

use crate::library_scan::SongSection;
use crate::rtf::{rtf_to_text, windows_1252_to_char};
use crate::show_builder::{append_sections, new_show, DEFAULT_LINES_PER_SLIDE};

pub(crate) fn decode_text(bytes: &[u8]) -> Result<String> {
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        ensure!(bytes.len().is_multiple_of(2), "Incomplete UTF-16 text file");
        let decode = if bytes[0] == 0xff {
            u16::from_le_bytes
        } else {
            u16::from_be_bytes
        };
        let units: Vec<_> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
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
            // A line of only chords ("[G] [D] [Em]", an intro) has no lyric to show.
            let (lyric, chords) = canticle_model::chords::parse_inline(line);
            if !chords.is_empty() && lyric.trim().is_empty() {
                continue;
            }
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
    // Lyrics pasted from a chord chart keep their chords for the band, off the screen.
    canticle_model::chords::extract_show_inline_chords(&mut show);
    Ok(show)
}

#[cfg(test)]
mod tests {
    use super::*;
    use canticle_model::LayoutCursor;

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
    fn pasted_inline_chords_move_off_the_lyrics() {
        let show = plain_text_to_show(
            "[G]Holy, holy, [D]holy\n[Chorus] Lord God Al[G]mighty",
            "Holy Holy Holy",
        )
        .unwrap();
        let slides = LayoutCursor::new(&show).unwrap().resolve_all(&show);
        let lines = slides[0].slide.items[0].lines.as_ref().unwrap();
        assert_eq!(lines[0].text[0].value, "Holy, holy, holy");
        let chords = lines[0].chords.as_ref().unwrap();
        assert_eq!((chords[1].pos, chords[1].key.as_str()), (12, "D"));
        assert_eq!(lines[1].text[0].value, "[Chorus] Lord God Almighty");
    }

    #[test]
    fn chord_only_lines_are_dropped() {
        let show = plain_text_to_show("[G] [D] [Em]\nHoly, [D]holy\n[C]  [G]", "Holy").unwrap();
        let slides = LayoutCursor::new(&show).unwrap().resolve_all(&show);
        let lines = slides[0].slide.items[0].lines.as_ref().unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text[0].value, "Holy, holy");
        assert!(plain_text_to_show("[G] [D]", "Intro").is_err());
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

/// Plain text of a notes document: `.txt`/`.md` (any common encoding) or `.rtf`
/// (export Word or Pages documents as RTF).
pub fn document_text(path: &std::path::Path) -> Result<String> {
    let bytes = std::fs::read(path)?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match ext.as_str() {
        "rtf" => Ok(crate::rtf::rtf_to_text(&String::from_utf8_lossy(&bytes))),
        "txt" | "text" | "md" | "" => decode_text(&bytes),
        _ => anyhow::bail!(
            "Open a .txt, .md or .rtf file. Export Word or Pages documents as Rich Text (.rtf)."
        ),
    }
}

#[cfg(test)]
mod document_tests {
    #[test]
    fn reads_text_and_rtf_notes() {
        let dir = std::env::temp_dir().join(format!("canticle-notes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let txt = dir.join("notes.txt");
        std::fs::write(&txt, "Abundant Grace\nPsalm 100:4 KJV").unwrap();
        assert_eq!(
            super::document_text(&txt).unwrap(),
            "Abundant Grace\nPsalm 100:4 KJV"
        );
        let rtf = dir.join("notes.rtf");
        std::fs::write(&rtf, r"{\rtf1\ansi Abundant Grace\par Psalm 100:4 KJV\par}").unwrap();
        let text = super::document_text(&rtf).unwrap();
        assert!(
            text.contains("Abundant Grace") && text.contains("Psalm 100:4 KJV"),
            "{text:?}"
        );
        assert!(super::document_text(&dir.join("notes.docx")).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

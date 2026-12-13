//! ChordPro song files. Inline chords are kept on each line for the band (stage chords
//! view and chord sheets); audience output shows only the lyrics.

use anyhow::{ensure, Result};
use canticle_model::chords::{line_from_chordpro, parse_inline};
use canticle_model::Show;

use crate::library_scan::SongSection;
use crate::show_builder::{append_slide, new_show, text_item};

/// Convert a ChordPro song with at most `max_lines` lyric lines per slide.
pub fn chordpro_to_show(text: &str, fallback_title: &str, max_lines: usize) -> Result<Show> {
    let mut show = new_show(fallback_title, "chordpro");
    let mut sections = Vec::new();
    let mut section = SongSection {
        label: String::new(),
        lines: Vec::new(),
    };
    let mut inside_block = false;
    let mut skip_until = None;

    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        let directive = line
            .strip_prefix('{')
            .and_then(|text| text.strip_suffix('}'));
        if let Some(directive) = directive {
            let (name, value) = directive.split_once(':').unwrap_or((directive, ""));
            let name = name.trim().to_ascii_lowercase();
            let value = value.trim();
            if let Some((long_end, short_end)) = skip_until {
                if name == long_end || name == short_end {
                    skip_until = None;
                }
                continue;
            }
            match name.as_str() {
                "title" | "t" if !value.is_empty() => {
                    show.name = value.into();
                    show.meta.title = Some(value.into());
                }
                "artist" | "a" => {
                    show.meta.artist = Some(value.into());
                    show.meta.author.get_or_insert_with(|| value.into());
                }
                "author" => show.meta.author = Some(value.into()),
                "subtitle" | "st" => {
                    show.meta.extra.insert("subtitle".into(), value.into());
                }
                "key" => show.meta.key = Some(value.into()),
                "capo" => {
                    if let Some(capo) = value
                        .parse::<u8>()
                        .ok()
                        .filter(|capo| (1..12).contains(capo))
                    {
                        show.extra
                            .insert(canticle_model::chord_sheet::CAPO_KEY.into(), capo.into());
                    }
                }
                "ccli" => show.meta.ccli = Some(value.into()),
                "copyright" => show.meta.copyright = Some(value.into()),
                "start_of_tab" | "sot" => skip_until = Some(("end_of_tab", "eot")),
                "start_of_grid" | "sog" => skip_until = Some(("end_of_grid", "eog")),
                "start_of_verse" | "sov" | "start_of_chorus" | "soc" | "start_of_bridge"
                | "sob" => {
                    flush(&mut sections, &mut section);
                    let default = match name.as_str() {
                        "start_of_chorus" | "soc" => "Chorus",
                        "start_of_bridge" | "sob" => "Bridge",
                        _ => "Verse",
                    };
                    section.label = if value.is_empty() { default } else { value }.into();
                    inside_block = true;
                }
                "end_of_verse" | "eov" | "end_of_chorus" | "eoc" | "end_of_bridge" | "eob" => {
                    flush(&mut sections, &mut section);
                    section.label.clear();
                    inside_block = false;
                }
                "comment" | "c" if !value.is_empty() => {
                    flush(&mut sections, &mut section);
                    section.label = value.into();
                }
                _ => {}
            }
        } else if skip_until.is_none() && !line.starts_with('#') {
            if line.is_empty() {
                let had_lyrics = !section.lines.is_empty();
                flush(&mut sections, &mut section);
                if had_lyrics && !inside_block {
                    section.label.clear();
                }
            } else {
                // Keep the inline chords; lines that are only chords (an intro) are skipped.
                if !parse_inline(line).0.trim().is_empty() {
                    section.lines.push(line.to_owned());
                }
            }
        }
    }
    flush(&mut sections, &mut section);
    ensure!(!sections.is_empty(), "No lyrics found in the ChordPro file");
    append_chord_sections(&mut show, &sections, max_lines);
    Ok(show)
}

/// Like `append_sections`, but each line is ChordPro text whose chords are kept.
fn append_chord_sections(show: &mut Show, sections: &[SongSection], max_lines: usize) {
    for (index, section) in sections.iter().enumerate() {
        let label = if section.label.trim().is_empty() {
            format!("Verse {}", index + 1)
        } else {
            section.label.trim().to_owned()
        };
        for lines in section.lines.chunks(max_lines.max(1)) {
            let mut item = text_item(&[], "");
            item.lines = Some(
                lines
                    .iter()
                    .map(|line| {
                        let mut line = line_from_chordpro(line, "");
                        let lyric = line.text[0].value.trim();
                        let lead = line.text[0].value.chars().count()
                            - line.text[0].value.trim_start().chars().count();
                        line.text[0].value = lyric.to_owned();
                        let len = line.text[0].value.chars().count() as i64;
                        if let Some(chords) = &mut line.chords {
                            for chord in chords {
                                chord.pos = (chord.pos - lead as i64).clamp(0, len);
                            }
                        }
                        line
                    })
                    .collect(),
            );
            append_slide(
                show,
                Some(label.clone()),
                Some(label.to_lowercase()),
                vec![item],
                None,
            );
        }
    }
}

fn flush(sections: &mut Vec<SongSection>, section: &mut SongSection) {
    if !section.lines.is_empty() {
        sections.push(SongSection {
            label: section.label.clone(),
            lines: std::mem::take(&mut section.lines),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use canticle_model::LayoutCursor;

    #[test]
    fn imports_metadata_blocks_lyrics_and_chords() {
        let source = "\u{feff}{t: Amazing Grace}
{artist: John Newton}
{st: A hymn}
{key: G}
{capo: 2}
{ccli: 42}
{copyright: Public domain}
{sov: Verse 1}
A[G]mazing grace, how [D/F#]sweet the sound
That saved a wretch like me
I once was lost, but now am found
{end_of_verse}
{start_of_chorus}
Was blind, but now I see
{eoc}
{sot}
e|-----|
{eot}
{start_of_grid}
| G | D |
{end_of_grid}
{sob}
The Lord has promised good to me
{eob}
{c: Ending}

Was blind, but now I see";
        let show = chordpro_to_show(source, "fallback", 2).unwrap();
        let slides = LayoutCursor::new(&show).unwrap().resolve_all(&show);
        assert_eq!(show.name, "Amazing Grace");
        assert_eq!(show.meta.author.as_deref(), Some("John Newton"));
        assert_eq!(show.meta.artist.as_deref(), Some("John Newton"));
        assert_eq!(show.meta.key.as_deref(), Some("G"));
        assert_eq!(show.meta.ccli.as_deref(), Some("42"));
        assert_eq!(show.meta.copyright.as_deref(), Some("Public domain"));
        assert_eq!(show.meta.extra["subtitle"], "A hymn");
        let labels: Vec<_> = slides
            .iter()
            .map(|slide| slide.slide.group.as_deref().unwrap())
            .collect();
        assert_eq!(labels, ["Verse 1", "Verse 1", "Chorus", "Bridge", "Ending"]);
        let first = slides[0].slide.items[0].lines.as_ref().unwrap();
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].text[0].value, "Amazing grace, how sweet the sound");
        let chords = first[0].chords.as_ref().unwrap();
        let placed: Vec<_> = chords.iter().map(|c| (c.pos, c.key.as_str())).collect();
        assert_eq!(placed, [(1, "G"), (19, "D/F#")]);
        assert!(first[1].chords.is_none());
        assert_eq!(show.extra["proworshipChordCapo"], 2);
        assert_eq!(
            chordpro_to_show(source, "fallback", 1)
                .unwrap()
                .slides
                .len(),
            6
        );
    }
}

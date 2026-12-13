//! A song's chord chart: its sections in arrangement order, with chords, ready for the
//! stage chords view, printing and ChordPro export.

use crate::chords::{self, ChordView, Spelling};
use crate::{LayoutCursor, Line, Show, Slide};

/// Show keys for the band's chord settings (in `Show::extra`).
pub const TRANSPOSE_KEY: &str = "proworshipChordTranspose";
pub const CAPO_KEY: &str = "proworshipChordCapo";
pub const SPELLING_KEY: &str = "proworshipChordSpelling";

/// The chord settings saved on a show (all default when unset).
pub fn chord_view(show: &Show) -> ChordView {
    let int = |key: &str| show.extra.get(key).and_then(serde_json::Value::as_i64);
    ChordView {
        transpose: int(TRANSPOSE_KEY).unwrap_or(0).clamp(-11, 11) as i32,
        capo: int(CAPO_KEY).unwrap_or(0).clamp(0, 11) as u8,
        spelling: show
            .extra
            .get(SPELLING_KEY)
            .and_then(serde_json::Value::as_str)
            .map_or(Spelling::Auto, Spelling::parse),
    }
}

/// Save chord settings on a show, removing keys left at their defaults.
pub fn set_chord_view(show: &mut Show, view: ChordView) {
    let mut put = |key: &str, value: Option<serde_json::Value>| match value {
        Some(value) => {
            show.extra.insert(key.to_owned(), value);
        }
        None => {
            show.extra.remove(key);
        }
    };
    put(
        TRANSPOSE_KEY,
        (view.transpose != 0).then(|| view.transpose.into()),
    );
    put(CAPO_KEY, (view.capo != 0).then(|| view.capo.into()));
    put(
        SPELLING_KEY,
        (view.spelling != Spelling::Auto).then(|| view.spelling.as_str().into()),
    );
}

/// One section of a chart ("Verse 1"), its lines with chords as written.
#[derive(Debug, Clone, PartialEq)]
pub struct SheetSection {
    pub label: String,
    pub lines: Vec<Line>,
    /// A later copy of a section already printed in full: printed as its label only.
    pub repeat: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SongSheet {
    pub title: String,
    pub artist: Option<String>,
    /// The key as written on the song (before transposing).
    pub key: Option<String>,
    pub ccli: Option<String>,
    pub copyright: Option<String>,
    pub view: ChordView,
    pub sections: Vec<SheetSection>,
}

/// The lyric lines of a slide: its first text item with any text.
pub fn slide_lines(slide: &Slide) -> &[Line] {
    slide
        .items
        .iter()
        .filter_map(|item| item.lines.as_deref())
        .find(|lines| {
            lines
                .iter()
                .any(|line| !chords::line_text(line).trim().is_empty())
        })
        .unwrap_or_default()
}

fn slide_label(slide: &Slide) -> String {
    slide
        .group
        .as_deref()
        .or(slide.global_group.as_deref())
        .map(str::trim)
        .unwrap_or_default()
        .to_owned()
}

/// Layout positions grouped into sections: a new section starts when the label changes
/// or a slide repeats within the current section.
pub fn section_spans(show: &Show, cursor: &LayoutCursor) -> Vec<(String, Vec<usize>)> {
    let Some(layout) = cursor.layout(show) else {
        return Vec::new();
    };
    let mut spans: Vec<(String, Vec<usize>, Vec<&str>)> = Vec::new();
    for (position, data) in layout.slides.iter().enumerate() {
        if data.disabled == Some(true) {
            continue;
        }
        let Some(slide) = show.slides.get(&data.id) else {
            continue;
        };
        let label = slide_label(slide);
        match spans.last_mut() {
            Some((last, positions, ids)) if *last == label && !ids.contains(&data.id.as_str()) => {
                positions.push(position);
                ids.push(&data.id);
            }
            _ => spans.push((label, vec![position], vec![&data.id])),
        }
    }
    spans
        .into_iter()
        .map(|(label, positions, _)| (label, positions))
        .collect()
}

fn section_lines(show: &Show, cursor: &LayoutCursor, positions: &[usize]) -> Vec<Line> {
    positions
        .iter()
        .filter_map(|&position| cursor.resolve_at(show, position))
        .flat_map(|resolved| slide_lines(resolved.slide).iter().cloned())
        .collect()
}

/// The written key, or the first chord's root when the song has no key.
pub fn effective_key(show: &Show) -> Option<String> {
    show.meta
        .key
        .as_deref()
        .map(str::trim)
        .filter(|key| chords::parse_chord(key).is_some())
        .map(str::to_owned)
        .or_else(|| {
            show.slides.values().find_map(|slide| {
                slide_lines(slide)
                    .iter()
                    .flat_map(|line| line.chords.iter().flatten())
                    .find_map(|chord| {
                        let parsed = chords::parse_chord(&chord.key)?;
                        Some(format!(
                            "{}{}",
                            parsed.root.name,
                            if parsed.is_minor() { "m" } else { "" }
                        ))
                    })
            })
        })
}

/// Build the chart for `show` in the arrangement `layout_id` (or the active one).
pub fn song_sheet(show: &Show, layout_id: Option<&str>, view: ChordView) -> SongSheet {
    let mut sections: Vec<SheetSection> = Vec::new();
    if let Some(cursor) = LayoutCursor::for_layout(show, layout_id) {
        for (label, positions) in section_spans(show, &cursor) {
            let lines = section_lines(show, &cursor, &positions);
            if lines
                .iter()
                .all(|line| chords::line_text(line).trim().is_empty())
            {
                continue;
            }
            let repeat = !label.is_empty()
                && sections
                    .iter()
                    .any(|section| section.label == label && section.lines == lines);
            sections.push(SheetSection {
                label,
                lines,
                repeat,
            });
        }
    }
    let nonempty = |value: &Option<String>| {
        value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    SongSheet {
        title: nonempty(&show.meta.title).unwrap_or_else(|| show.name.trim().to_owned()),
        artist: nonempty(&show.meta.artist).or_else(|| nonempty(&show.meta.author)),
        key: effective_key(show),
        ccli: nonempty(&show.meta.ccli),
        copyright: nonempty(&show.meta.copyright),
        view,
        sections,
    }
}

/// Lines under the title: the artist and "Key: A (Capo 2, play G)".
fn header_lines(sheet: &SongSheet) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(artist) = &sheet.artist {
        lines.push(artist.clone());
    }
    if let Some(key) = sheet.view.key_label(sheet.key.as_deref()) {
        lines.push(key);
    }
    lines
}

fn footer_lines(sheet: &SongSheet) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(copyright) = &sheet.copyright {
        lines.push(format!("© {copyright}"));
    }
    if let Some(ccli) = &sheet.ccli {
        lines.push(format!("CCLI Song # {ccli}"));
    }
    lines
}

/// A block of a laid-out chart, for print and stage rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChartRow {
    Title(String),
    Info(String),
    Label(String),
    Chords(String),
    Lyric(String),
    Gap,
}

impl SongSheet {
    /// Sections with chords transposed for the sheet's view.
    pub fn shown_sections(&self) -> Vec<SheetSection> {
        let key = self.key.as_deref();
        self.sections
            .iter()
            .map(|section| SheetSection {
                lines: section
                    .lines
                    .iter()
                    .map(|line| self.view.apply(line, key))
                    .collect(),
                ..section.clone()
            })
            .collect()
    }

    /// Rows for a chords-over-lyrics chart.
    pub fn rows(&self) -> Vec<ChartRow> {
        let mut rows = vec![ChartRow::Title(self.title.clone())];
        rows.extend(header_lines(self).into_iter().map(ChartRow::Info));
        for section in self.shown_sections() {
            rows.push(ChartRow::Gap);
            if section.repeat {
                rows.push(ChartRow::Label(format!("{} (repeat)", section.label)));
                continue;
            }
            if !section.label.is_empty() {
                rows.push(ChartRow::Label(section.label.clone()));
            }
            rows.extend(section_rows(&section.lines));
        }
        let footer = footer_lines(self);
        if !footer.is_empty() {
            rows.push(ChartRow::Gap);
            rows.extend(footer.into_iter().map(ChartRow::Info));
        }
        rows
    }

    /// Plain-text chart, chords above lyrics, for a fixed-width font.
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for row in self.rows() {
            match row {
                ChartRow::Title(text) => {
                    out.push_str(&text);
                    out.push('\n');
                }
                ChartRow::Label(text) => {
                    out.push_str(&format!("[{text}]\n"));
                }
                ChartRow::Info(text) | ChartRow::Chords(text) | ChartRow::Lyric(text) => {
                    out.push_str(&text);
                    out.push('\n');
                }
                ChartRow::Gap => out.push('\n'),
            }
        }
        out
    }

    /// A ChordPro file with the view's transposition already applied.
    pub fn to_chordpro(&self) -> String {
        let mut out = format!("{{title: {}}}\n", self.title);
        if let Some(artist) = &self.artist {
            out.push_str(&format!("{{artist: {artist}}}\n"));
        }
        let key = self.key.as_deref();
        if let Some(key) = self.view.sounding_key(key) {
            out.push_str(&format!("{{key: {key}}}\n"));
        }
        if self.view.capo > 0 {
            out.push_str(&format!("{{capo: {}}}\n", self.view.capo));
        }
        if let Some(copyright) = &self.copyright {
            out.push_str(&format!("{{copyright: {copyright}}}\n"));
        }
        if let Some(ccli) = &self.ccli {
            out.push_str(&format!("{{ccli: {ccli}}}\n"));
        }
        for section in self.shown_sections() {
            out.push('\n');
            let lower = section.label.to_lowercase();
            if section.repeat {
                if lower.starts_with("chorus") {
                    out.push_str(&format!("{{chorus: {}}}\n", section.label));
                } else {
                    out.push_str(&format!("{{comment: {} (repeat)}}\n", section.label));
                }
                continue;
            }
            let (start, end) = if lower.starts_with("chorus") {
                ("start_of_chorus", "end_of_chorus")
            } else if lower.starts_with("bridge") {
                ("start_of_bridge", "end_of_bridge")
            } else {
                ("start_of_verse", "end_of_verse")
            };
            if section.label.is_empty() {
                out.push_str(&format!("{{{start}}}\n"));
            } else {
                out.push_str(&format!("{{{start}: {}}}\n", section.label));
            }
            for line in &section.lines {
                out.push_str(&chords::line_to_chordpro(line));
                out.push('\n');
            }
            out.push_str(&format!("{{{end}}}\n"));
        }
        out
    }
}

/// Chord and lyric rows for some lines.
pub fn section_rows(lines: &[Line]) -> Vec<ChartRow> {
    let mut rows = Vec::new();
    for line in lines {
        let laid = chords::chords_over_lyric(line);
        if let Some(chords) = laid.chords {
            rows.push(ChartRow::Chords(chords));
        }
        rows.push(ChartRow::Lyric(laid.lyric));
    }
    rows
}

/// The section holding layout `position` and the one after it, as (label, lines) with
/// chords transposed for the show's chord view. For the stage chords view.
pub fn stage_sections(
    show: &Show,
    layout_id: Option<&str>,
    position: usize,
) -> Option<(SheetSection, Option<SheetSection>)> {
    let cursor = LayoutCursor::for_layout(show, layout_id)?;
    let spans = section_spans(show, &cursor);
    let at = spans
        .iter()
        .position(|(_, positions)| positions.contains(&position))?;
    let view = chord_view(show);
    let key = effective_key(show);
    let section = |(label, positions): &(String, Vec<usize>)| SheetSection {
        label: label.clone(),
        lines: section_lines(show, &cursor, positions)
            .iter()
            .map(|line| view.apply(line, key.as_deref()))
            .collect(),
        repeat: false,
    };
    Some((section(&spans[at]), spans.get(at + 1).map(section)))
}

#[cfg(test)]
#[path = "chord_sheet/tests.rs"]
mod tests;

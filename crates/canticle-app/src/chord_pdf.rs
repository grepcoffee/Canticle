//! Printable chord charts as PDF.
//!
//! A small PDF 1.4 writer that uses only the standard Courier and Helvetica fonts every
//! PDF reader has built in, so nothing is embedded and no library is needed. Courier is
//! fixed-width, which is what keeps chords lined up over their syllables.

use std::fmt::Write as _;

use canticle_model::chord_sheet::{ChartRow, SongSheet};

/// US Letter, in points.
const PAGE_W: f32 = 612.0;
const PAGE_H: f32 = 792.0;
const MARGIN: f32 = 50.0;
const BODY_SIZE: f32 = 12.0;
const MIN_BODY_SIZE: f32 = 7.0;
/// Courier's advance width as a fraction of the font size.
const COURIER_ADVANCE: f32 = 0.6;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Font {
    /// Helvetica-Bold.
    Title,
    /// Helvetica.
    Info,
    /// Courier-Bold.
    Chords,
    /// Courier.
    Lyric,
}

impl Font {
    fn resource(self) -> &'static str {
        match self {
            Font::Title => "F1",
            Font::Info => "F2",
            Font::Chords => "F3",
            Font::Lyric => "F4",
        }
    }
}

struct Text {
    font: Font,
    size: f32,
    x: f32,
    y: f32,
    text: String,
    grey: bool,
}

/// A character's byte in the PDF's WinAnsi encoding, if the built-in fonts have it.
fn winansi(c: char) -> Option<u32> {
    Some(match c {
        '♯' => b'#'.into(),
        '♭' => b'b'.into(),
        '‘' => 0x91,
        '’' => 0x92,
        '“' => 0x93,
        '”' => 0x94,
        '–' => 0x96,
        '—' => 0x97,
        '…' => 0x85,
        '•' => 0x95,
        '\u{20}'..='\u{7e}' => c.into(),
        '\u{a0}'..='\u{ff}' => c.into(),
        _ => return None,
    })
}

/// Whether every letter of the sheet can be drawn with the PDF's built-in fonts (Latin
/// only: Malayalam, Hindi and other scripts would print as "?").
pub(crate) fn sheet_fits_pdf(sheet: &SongSheet) -> bool {
    sheet.rows().iter().all(|row| match row {
        ChartRow::Title(text)
        | ChartRow::Info(text)
        | ChartRow::Label(text)
        | ChartRow::Chords(text)
        | ChartRow::Lyric(text) => text.chars().all(|c| winansi(c).is_some()),
        ChartRow::Gap => true,
    })
}

/// Map text to the PDF's WinAnsi encoding, escaped for a PDF string.
fn pdf_string(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let byte = winansi(c).unwrap_or(b'?'.into());
        match byte {
            0x28 | 0x29 | 0x5c => {
                out.push('\\');
                out.push(char::from_u32(byte).unwrap());
            }
            0x20..=0x7e => out.push(char::from_u32(byte).unwrap()),
            _ => {
                let _ = write!(out, "\\{byte:03o}");
            }
        }
    }
    out
}

/// The body size that fits the widest chord or lyric row across the page.
fn body_size(rows: &[ChartRow]) -> f32 {
    let widest = rows
        .iter()
        .filter_map(|row| match row {
            ChartRow::Chords(text) | ChartRow::Lyric(text) => Some(text.chars().count()),
            _ => None,
        })
        .max()
        .unwrap_or(0)
        .max(1) as f32;
    let fit = (PAGE_W - 2.0 * MARGIN) / (widest * COURIER_ADVANCE);
    fit.clamp(MIN_BODY_SIZE, BODY_SIZE)
}

/// Rows from a section label up to the next label or gap, so a section stays together.
fn block_height(rows: &[ChartRow], body: f32) -> f32 {
    rows.iter()
        .take_while(|row| !matches!(row, ChartRow::Gap))
        .map(|row| row_height(row, body))
        .sum()
}

fn row_height(row: &ChartRow, body: f32) -> f32 {
    match row {
        ChartRow::Title(_) => 26.0,
        ChartRow::Info(_) => 14.0,
        ChartRow::Label(_) => body * 1.5,
        ChartRow::Chords(_) => body * 1.1,
        ChartRow::Lyric(_) => body * 1.35,
        ChartRow::Gap => body * 0.8,
    }
}

/// Lay one song's rows onto pages, starting a new page for the song.
fn layout_song(sheet: &SongSheet, pages: &mut Vec<Vec<Text>>) {
    let rows = sheet.rows();
    let body = body_size(&rows);
    pages.push(Vec::new());
    let mut y = PAGE_H - MARGIN;
    let bottom = MARGIN;
    for (index, row) in rows.iter().enumerate() {
        let height = row_height(row, body);
        let keep = match row {
            ChartRow::Label(_) => block_height(&rows[index..], body),
            // A chord row never ends a page without the lyric it sits over.
            ChartRow::Chords(_) => {
                height
                    + rows
                        .get(index + 1)
                        .filter(|next| matches!(next, ChartRow::Lyric(_)))
                        .map_or(0.0, |next| row_height(next, body))
            }
            _ => height,
        };
        // Keep a section on one page when it fits on one.
        if y - keep < bottom && keep <= PAGE_H - 2.0 * MARGIN {
            pages.push(Vec::new());
            y = PAGE_H - MARGIN;
            if matches!(row, ChartRow::Gap) {
                continue;
            }
        } else if y - height < bottom {
            pages.push(Vec::new());
            y = PAGE_H - MARGIN;
        }
        y -= height;
        let (font, size, text, grey) = match row {
            ChartRow::Title(text) => (Font::Title, 18.0, text, false),
            ChartRow::Info(text) => (Font::Info, 10.0, text, true),
            ChartRow::Label(text) => (Font::Title, body, text, false),
            ChartRow::Chords(text) => (Font::Chords, body, text, false),
            ChartRow::Lyric(text) => (Font::Lyric, body, text, false),
            ChartRow::Gap => continue,
        };
        pages.last_mut().unwrap().push(Text {
            font,
            size,
            x: MARGIN,
            y: y + height * 0.2,
            text: text.clone(),
            grey,
        });
    }
}

fn page_stream(texts: &[Text], page: usize, total: usize, title: &str) -> String {
    let mut stream = String::new();
    for text in texts {
        let grey = if text.grey { "0.35 g" } else { "0 g" };
        let _ = writeln!(
            stream,
            "BT {grey} /{} {:.1} Tf {:.1} {:.1} Td ({}) Tj ET",
            text.font.resource(),
            text.size,
            text.x,
            text.y,
            pdf_string(&text.text)
        );
    }
    if total > 1 {
        let _ = writeln!(
            stream,
            "BT 0.45 g /F2 8.0 Tf {:.1} {:.1} Td ({}) Tj ET",
            MARGIN,
            MARGIN * 0.5,
            pdf_string(&format!("{title} · page {} of {total}", page + 1))
        );
    }
    stream
}

/// A PDF with each song starting on a new page.
pub(crate) fn chord_sheets_pdf(sheets: &[SongSheet], title: &str) -> Vec<u8> {
    let mut pages = Vec::new();
    for sheet in sheets {
        layout_song(sheet, &mut pages);
    }
    if pages.is_empty() {
        pages.push(Vec::new());
    }
    // Objects: 1 catalog, 2 pages, 3-6 fonts, then a page and its content per page.
    let mut objects: Vec<String> = Vec::new();
    let page_ids: Vec<usize> = (0..pages.len()).map(|i| 7 + i * 2).collect();
    objects.push("<< /Type /Catalog /Pages 2 0 R >>".into());
    objects.push(format!(
        "<< /Type /Pages /Kids [{}] /Count {} >>",
        page_ids
            .iter()
            .map(|id| format!("{id} 0 R"))
            .collect::<Vec<_>>()
            .join(" "),
        pages.len()
    ));
    for font in ["Helvetica-Bold", "Helvetica", "Courier-Bold", "Courier"] {
        objects.push(format!(
            "<< /Type /Font /Subtype /Type1 /BaseFont /{font} /Encoding /WinAnsiEncoding >>"
        ));
    }
    let total = pages.len();
    for (index, texts) in pages.iter().enumerate() {
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {PAGE_W} {PAGE_H}] \
             /Resources << /Font << /F1 3 0 R /F2 4 0 R /F3 5 0 R /F4 6 0 R >> >> \
             /Contents {} 0 R >>",
            page_ids[index] + 1
        ));
        let stream = page_stream(texts, index, total, title);
        objects.push(format!(
            "<< /Length {} >>\nstream\n{stream}endstream",
            stream.len()
        ));
    }
    let mut out = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        let _ = write!(out, "{} 0 obj\n{object}\nendobj\n", index + 1);
    }
    let xref = out.len();
    let _ = write!(out, "xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for offset in offsets {
        let _ = writeln!(out, "{offset:010} 00000 n ");
    }
    let _ = write!(
        out,
        "trailer\n<< /Size {} /Root 1 0 R /Info << /Title ({}) /Producer (Canticle) >> >>\nstartxref\n{xref}\n%%EOF\n",
        objects.len() + 1,
        pdf_string(title)
    );
    out.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use canticle_model::chord_sheet::SheetSection;
    use canticle_model::chords::{line_from_chordpro, ChordView};

    fn sheet(title: &str, verses: usize) -> SongSheet {
        SongSheet {
            title: title.into(),
            artist: Some("Reginald Heber".into()),
            key: Some("D".into()),
            ccli: None,
            copyright: Some("Public Domain".into()),
            view: ChordView::default(),
            sections: (0..verses)
                .map(|n| SheetSection {
                    label: format!("Verse {}", n + 1),
                    lines: vec![
                        line_from_chordpro("[D]Holy, holy, [Bm]holy! [G]Lord God Al[D]mighty!", ""),
                        line_from_chordpro(
                            "Early in the [A]morning our song shall rise to [D]thee",
                            "",
                        ),
                    ],
                    repeat: false,
                })
                .collect(),
        }
    }

    #[test]
    fn strings_are_escaped_and_mapped_to_winansi() {
        assert_eq!(pdf_string("(F#) back\\slash"), "\\(F#\\) back\\\\slash");
        assert_eq!(pdf_string("B♭ C♯"), "Bb C#");
        assert_eq!(pdf_string("© ’Tis"), "\\251 \\222Tis");
        assert_eq!(pdf_string("主"), "?");
    }

    #[test]
    fn pdf_has_valid_structure_and_cross_reference_offsets() {
        let bytes = chord_sheets_pdf(&[sheet("Holy, Holy, Holy", 2)], "Holy (Song)");
        let pdf = String::from_utf8(bytes).unwrap();
        assert!(pdf.starts_with("%PDF-1.4\n"));
        assert!(pdf.ends_with("%%EOF\n"));
        assert!(pdf.contains("/BaseFont /Courier "));
        assert!(pdf.contains("(Holy, Holy, Holy) Tj"));
        assert!(pdf.contains("(Key: D) Tj"));
        assert!(pdf.contains("(Verse 1) Tj"));
        assert!(pdf.contains("/Title (Holy \\(Song\\))"));
        let xref_at: usize = pdf
            .rsplit("startxref\n")
            .next()
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert!(pdf[xref_at..].starts_with("xref\n"));
        for (index, entry) in pdf[xref_at..]
            .lines()
            .skip(3)
            .take_while(|l| l.ends_with(" n "))
            .enumerate()
        {
            let offset: usize = entry[..10].parse().unwrap();
            assert!(
                pdf[offset..].starts_with(&format!("{} 0 obj", index + 1)),
                "{entry}"
            );
        }
    }

    #[test]
    fn each_song_starts_a_page_and_long_songs_flow_onto_more_pages() {
        let pdf = String::from_utf8(chord_sheets_pdf(
            &[sheet("Short", 1), sheet("Long", 30)],
            "Service",
        ))
        .unwrap();
        let pages = pdf.matches("/Type /Page ").count();
        assert!(pages >= 3, "{pages}");
        assert!(pdf.contains(&format!("/Count {pages}")));
        assert!(pdf.contains("page 1 of"));
    }

    #[test]
    fn chord_rows_stay_on_the_page_with_their_lyric() {
        // One section too long for a page, with plain lines shifting where breaks fall.
        for plain in 0..6 {
            let mut long = sheet("Long", 1);
            let lines = long.sections[0].lines.clone();
            long.sections[0].lines = (0..40).flat_map(|_| lines.iter().cloned()).collect();
            for _ in 0..plain {
                long.sections[0]
                    .lines
                    .insert(0, line_from_chordpro("Plain line", ""));
            }
            let mut pages = Vec::new();
            layout_song(&long, &mut pages);
            assert!(pages.len() > 1);
            for page in &pages {
                let last = page.last().unwrap();
                assert_ne!(last.font, Font::Chords, "a page ends on a chord row");
            }
        }
    }

    #[test]
    fn non_latin_sheets_are_flagged() {
        assert!(sheet_fits_pdf(&sheet("Holy ’Tis © B♭", 1)));
        assert!(!sheet_fits_pdf(&sheet("പരിശുദ്ധൻ", 1)));
    }

    #[test]
    fn wide_lines_shrink_the_body_text_to_fit() {
        let wide = "x".repeat(120);
        let size = body_size(&[ChartRow::Lyric(wide)]);
        assert!((MIN_BODY_SIZE..BODY_SIZE).contains(&size));
        assert_eq!(body_size(&[ChartRow::Lyric("short".into())]), BODY_SIZE);
    }
}

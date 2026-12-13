//! Printable chord charts as PDF.
//!
//! A small PDF 1.4 writer. Latin rows use the standard Courier and Helvetica fonts every
//! PDF reader has built in; Courier is fixed-width, which keeps chords lined up over their
//! syllables. A row with other letters (Malayalam, Hindi, Russian, ...) is shaped and
//! drawn with an embedded Noto font (`pdf_fonts`), and its chords are placed over the
//! shaped syllables instead of by column.

use std::fmt::Write as _;

use canticle_model::chord_sheet::{ChartRow, SongSheet};

use super::pdf_fonts::{self, Fonts, ShapedLine};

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

/// What a text item draws: WinAnsi text in a built-in font, or shaped glyphs.
#[derive(Debug, Clone, PartialEq)]
enum Draw {
    Plain(String),
    Shaped(ShapedLine),
}

struct Text {
    font: Font,
    size: f32,
    x: f32,
    y: f32,
    draw: Draw,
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

fn is_winansi(text: &str) -> bool {
    text.chars().all(|c| winansi(c).is_some())
}

fn row_text(row: &ChartRow) -> Option<&str> {
    match row {
        ChartRow::Title(text)
        | ChartRow::Info(text)
        | ChartRow::Label(text)
        | ChartRow::Chords(text)
        | ChartRow::Lyric(text) => Some(text),
        ChartRow::Gap => None,
    }
}

/// Whether every letter of the sheet can be printed: Latin with the built-in fonts, and
/// Malayalam, Hindi, Tamil, Telugu, Kannada, Bengali, Gujarati, Punjabi, Greek, Cyrillic
/// and Vietnamese with the bundled ones. Arabic, Thai, Chinese, Japanese and Korean
/// are not bundled yet.
pub(crate) fn sheet_fits_pdf(sheet: &SongSheet) -> bool {
    sheet
        .rows()
        .iter()
        .filter_map(row_text)
        .all(|text| is_winansi(text) || pdf_fonts::covers(text))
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

/// A PDF text string: WinAnsi when it fits, else UTF-16 with a byte-order mark.
fn pdf_text_string(text: &str) -> String {
    if is_winansi(text) {
        return format!("({})", pdf_string(text));
    }
    let mut out = String::from("<FEFF");
    for unit in text.encode_utf16() {
        let _ = write!(out, "{unit:04X}");
    }
    out.push('>');
    out
}

/// A row ready to lay out: shaped when it has letters the built-in fonts lack.
struct Prepared {
    row: ChartRow,
    shaped: Option<ShapedLine>,
}

fn prepare(rows: Vec<ChartRow>, fonts: &mut Fonts) -> Vec<Prepared> {
    rows.into_iter()
        .map(|row| {
            let shaped = row_text(&row)
                .filter(|text| !is_winansi(text))
                .map(|text| fonts.shape(text));
            Prepared { row, shaped }
        })
        .collect()
}

/// Chord names and the lyric column each starts over.
fn chord_tokens(chords: &str) -> Vec<(usize, &str)> {
    let mut tokens = Vec::new();
    let mut start = None;
    for (column, (at, c)) in chords.char_indices().enumerate() {
        if c == ' ' {
            if let Some((col, from)) = start.take() {
                tokens.push((col, &chords[from..at]));
            }
        } else if start.is_none() {
            start = Some((column, at));
        }
    }
    if let Some((col, from)) = start {
        tokens.push((col, &chords[from..]));
    }
    tokens
}

/// Chords over a shaped lyric, in ems from the left: each starts over its syllable, and
/// at least one space after the chord before it.
fn place_chords<'a>(chords: &'a str, lyric: &ShapedLine) -> Vec<(f32, &'a str)> {
    let mut placed = Vec::new();
    let mut end: Option<f32> = None;
    for (column, name) in chord_tokens(chords) {
        let over = lyric.x_of_char(column, COURIER_ADVANCE);
        let x = end.map_or(over, |end| over.max(end + COURIER_ADVANCE));
        end = Some(x + name.chars().count() as f32 * COURIER_ADVANCE);
        placed.push((x, name));
    }
    placed
}

/// The shaped lyric right after row `index`, when row `index` is its chord row.
fn shaped_lyric_after(rows: &[Prepared], index: usize) -> Option<&ShapedLine> {
    let next = rows.get(index + 1)?;
    match (&rows[index].row, &next.row) {
        (ChartRow::Chords(_), ChartRow::Lyric(_)) => next.shaped.as_ref(),
        _ => None,
    }
}

/// Width of a chord or lyric row at font size 1.
fn row_width(rows: &[Prepared], index: usize) -> Option<f32> {
    let prepared = &rows[index];
    match &prepared.row {
        ChartRow::Chords(text) => Some(match shaped_lyric_after(rows, index) {
            Some(lyric) => place_chords(text, lyric).last().map_or(0.0, |(x, name)| {
                x + name.chars().count() as f32 * COURIER_ADVANCE
            }),
            None => text.chars().count() as f32 * COURIER_ADVANCE,
        }),
        ChartRow::Lyric(text) => Some(match &prepared.shaped {
            Some(shaped) => shaped.width,
            None => text.chars().count() as f32 * COURIER_ADVANCE,
        }),
        _ => None,
    }
}

/// The body size that fits the widest chord or lyric row across the page.
fn body_size(rows: &[Prepared]) -> f32 {
    let widest = (0..rows.len())
        .filter_map(|index| row_width(rows, index))
        .fold(COURIER_ADVANCE, f32::max);
    let fit = (PAGE_W - 2.0 * MARGIN) / widest;
    fit.clamp(MIN_BODY_SIZE, BODY_SIZE)
}

/// Rows from a section label up to the next label or gap, so a section stays together.
fn block_height(rows: &[Prepared], body: f32) -> f32 {
    rows.iter()
        .take_while(|p| !matches!(p.row, ChartRow::Gap))
        .map(|p| row_height(&p.row, body))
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
fn layout_song(sheet: &SongSheet, pages: &mut Vec<Vec<Text>>, fonts: &mut Fonts) {
    let rows = prepare(sheet.rows(), fonts);
    let body = body_size(&rows);
    pages.push(Vec::new());
    let mut y = PAGE_H - MARGIN;
    let bottom = MARGIN;
    for (index, prepared) in rows.iter().enumerate() {
        let row = &prepared.row;
        let height = row_height(row, body);
        let keep = match row {
            ChartRow::Label(_) => block_height(&rows[index..], body),
            // A chord row never ends a page without the lyric it sits over.
            ChartRow::Chords(_) => {
                height
                    + rows
                        .get(index + 1)
                        .filter(|next| matches!(next.row, ChartRow::Lyric(_)))
                        .map_or(0.0, |next| row_height(&next.row, body))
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
        let page = pages.last_mut().unwrap();
        let baseline = y + height * 0.2;
        if let (ChartRow::Chords(chords), Some(lyric)) = (row, shaped_lyric_after(&rows, index)) {
            for (x, name) in place_chords(chords, lyric) {
                page.push(Text {
                    font,
                    size,
                    x: MARGIN + x * size,
                    y: baseline,
                    draw: Draw::Plain(name.to_owned()),
                    grey,
                });
            }
            continue;
        }
        page.push(Text {
            font,
            size,
            x: MARGIN,
            y: baseline,
            draw: match &prepared.shaped {
                Some(shaped) => Draw::Shaped(shaped.clone()),
                None => Draw::Plain(text.clone()),
            },
            grey,
        });
    }
}

fn write_text(stream: &mut String, text: &Text) {
    let grey = if text.grey { "0.35 g" } else { "0 g" };
    match &text.draw {
        Draw::Plain(plain) => {
            let _ = writeln!(
                stream,
                "BT {grey} /{} {:.1} Tf {:.1} {:.1} Td ({}) Tj ET",
                text.font.resource(),
                text.size,
                text.x,
                text.y,
                pdf_string(plain)
            );
        }
        Draw::Shaped(line) => {
            let _ = write!(stream, "BT {grey}");
            let mut current = None;
            for glyph in &line.glyphs {
                if current != Some(glyph.font) {
                    current = Some(glyph.font);
                    let _ = write!(stream, " /U{} {:.1} Tf", glyph.font, text.size);
                }
                let _ = write!(
                    stream,
                    " 1 0 0 1 {:.2} {:.2} Tm <{:04X}> Tj",
                    text.x + glyph.x * text.size,
                    text.y + glyph.y * text.size,
                    glyph.gid
                );
            }
            stream.push_str(" ET\n");
        }
    }
}

fn page_stream(texts: &[Text], footer: Option<&Text>) -> String {
    let mut stream = String::new();
    for text in texts {
        write_text(&mut stream, text);
    }
    if let Some(footer) = footer {
        write_text(&mut stream, footer);
    }
    stream
}

/// A PDF with each song starting on a new page.
pub(crate) fn chord_sheets_pdf(sheets: &[SongSheet], title: &str) -> Vec<u8> {
    let mut fonts = Fonts::new();
    let mut pages = Vec::new();
    for sheet in sheets {
        layout_song(sheet, &mut pages, &mut fonts);
    }
    if pages.is_empty() {
        pages.push(Vec::new());
    }
    let total = pages.len();
    let footers: Vec<Option<Text>> = (0..total)
        .map(|page| {
            (total > 1).then(|| {
                let text = format!("{title} · page {} of {total}", page + 1);
                Text {
                    font: Font::Info,
                    size: 8.0,
                    x: MARGIN,
                    y: MARGIN * 0.5,
                    draw: if is_winansi(&text) {
                        Draw::Plain(text)
                    } else {
                        Draw::Shaped(fonts.shape(&text))
                    },
                    grey: true,
                }
            })
        })
        .collect();
    // Objects: 1 catalog, 2 pages, 3-6 built-in fonts, a page and its content per page,
    // then five objects per embedded font.
    let page_ids: Vec<usize> = (0..total).map(|i| 7 + i * 2).collect();
    let embedded = fonts.used_fonts();
    let first_font = 7 + total * 2;
    let font_ids: Vec<(usize, usize)> = embedded
        .iter()
        .enumerate()
        .map(|(n, &font)| (font, first_font + n * 5))
        .collect();
    let mut resources = String::from("/F1 3 0 R /F2 4 0 R /F3 5 0 R /F4 6 0 R");
    for (font, id) in &font_ids {
        let _ = write!(resources, " /U{font} {id} 0 R");
    }
    let mut objects: Vec<Vec<u8>> = Vec::new();
    objects.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    objects.push(
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            page_ids
                .iter()
                .map(|id| format!("{id} 0 R"))
                .collect::<Vec<_>>()
                .join(" "),
            total
        )
        .into_bytes(),
    );
    for font in ["Helvetica-Bold", "Helvetica", "Courier-Bold", "Courier"] {
        objects.push(
            format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /{font} /Encoding /WinAnsiEncoding >>"
            )
            .into_bytes(),
        );
    }
    for (index, texts) in pages.iter().enumerate() {
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {PAGE_W} {PAGE_H}] \
                 /Resources << /Font << {resources} >> >> \
                 /Contents {} 0 R >>",
                page_ids[index] + 1
            )
            .into_bytes(),
        );
        let stream = page_stream(texts, footers[index].as_ref());
        objects.push(
            format!("<< /Length {} >>\nstream\n{stream}endstream", stream.len()).into_bytes(),
        );
    }
    for (font, id) in &font_ids {
        objects.extend(fonts.objects(*font, *id));
    }
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
        out.extend_from_slice(object);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    let mut tail = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for offset in offsets {
        let _ = writeln!(tail, "{offset:010} 00000 n ");
    }
    let _ = write!(
        tail,
        "trailer\n<< /Size {} /Root 1 0 R /Info << /Title {} /Producer (Canticle) >> >>\nstartxref\n{xref}\n%%EOF\n",
        objects.len() + 1,
        pdf_text_string(title)
    );
    out.extend_from_slice(tail.as_bytes());
    out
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
            layout_song(&long, &mut pages, &mut Fonts::new());
            assert!(pages.len() > 1);
            for page in &pages {
                let last = page.last().unwrap();
                assert_ne!(last.font, Font::Chords, "a page ends on a chord row");
            }
        }
    }

    #[test]
    fn indic_sheets_print_and_unbundled_scripts_are_flagged() {
        assert!(sheet_fits_pdf(&sheet("Holy ’Tis © B♭", 1)));
        assert!(sheet_fits_pdf(&sheet("പരിശുദ്ധൻ", 1)));
        assert!(sheet_fits_pdf(&sheet("पवित्र", 1)));
        assert!(!sheet_fits_pdf(&sheet("聖哉", 1)));
    }

    fn malayalam_sheet() -> SongSheet {
        // A public-domain hymn line in Malayalam: "Holy, holy, holy, Lord God Almighty".
        SongSheet {
            title: "പരിശുദ്ധൻ".into(),
            artist: None,
            key: Some("D".into()),
            ccli: None,
            copyright: Some("Public Domain".into()),
            view: ChordView::default(),
            sections: vec![SheetSection {
                label: "Verse 1".into(),
                lines: vec![line_from_chordpro(
                    "[D]പരിശുദ്ധൻ, [Bm]പരിശുദ്ധൻ, [G]സർവ്വശക്തനാം [D]ദൈവം",
                    "",
                )],
                repeat: false,
            }],
        }
    }

    #[test]
    fn malayalam_prints_with_an_embedded_font_and_chords_over_their_syllables() {
        let bytes = chord_sheets_pdf(&[malayalam_sheet()], "ആരാധന");
        let pdf = String::from_utf8_lossy(&bytes);
        assert!(pdf.contains("/BaseFont /NotoSansMalayalam-Regular"));
        assert!(pdf.contains("/Subtype /CIDFontType2") && pdf.contains("/FontFile2"));
        assert!(
            pdf.contains("/U1 12.0 Tf"),
            "the lyric is drawn in the Malayalam font"
        );
        assert!(
            !pdf.contains("(?"),
            "no letter falls back to a question mark"
        );
        // The UTF-16 title: ആ is U+0D06.
        assert!(pdf.contains("/Title <FEFF0D06"));
        assert!(pdf.contains("(Bm) Tj") && pdf.contains("(Verse 1) Tj"));

        let mut pages = Vec::new();
        layout_song(&malayalam_sheet(), &mut pages, &mut Fonts::new());
        let chords: Vec<&Text> = pages[0].iter().filter(|t| t.font == Font::Chords).collect();
        let lyric = pages[0]
            .iter()
            .find_map(|t| match &t.draw {
                Draw::Shaped(line) if t.font == Font::Lyric => Some((t, line)),
                _ => None,
            })
            .unwrap();
        assert_eq!(chords.len(), 4);
        assert_eq!(chords[0].x, MARGIN);
        // Each chord sits over the start of its word, left to right, without touching.
        let words: Vec<usize> = vec![0, 11, 22, 35];
        for (chord, column) in chords.iter().zip(words) {
            let over = MARGIN + lyric.1.x_of_char(column, COURIER_ADVANCE) * lyric.0.size;
            assert!(chord.x >= over - 0.01, "{} < {over}", chord.x);
        }
        for pair in chords.windows(2) {
            assert!(pair[1].x > pair[0].x);
        }
    }

    #[test]
    fn latin_charts_embed_no_fonts() {
        let pdf = String::from_utf8(chord_sheets_pdf(&[sheet("Holy", 1)], "Holy")).unwrap();
        assert!(!pdf.contains("/FontFile2") && !pdf.contains("/U0"));
    }

    #[test]
    fn chord_tokens_keep_their_columns() {
        assert_eq!(
            chord_tokens("D    Bm  G/B"),
            vec![(0, "D"), (5, "Bm"), (9, "G/B")]
        );
        assert_eq!(chord_tokens("   A"), vec![(3, "A")]);
    }

    #[test]
    fn crowded_chords_are_pushed_apart() {
        let lyric = ShapedLine {
            glyphs: Vec::new(),
            width: 1.0,
            char_x: vec![0.0, 0.1, 0.2, 1.0],
        };
        let placed = place_chords("A B C", &lyric);
        assert_eq!(placed[0], (0.0, "A"));
        assert!(placed[1].0 >= 2.0 * COURIER_ADVANCE - 1e-6);
        assert!(placed[2].0 >= placed[1].0 + 2.0 * COURIER_ADVANCE - 1e-6);
    }

    #[test]
    fn wide_lines_shrink_the_body_text_to_fit() {
        let mut fonts = Fonts::new();
        let wide = prepare(vec![ChartRow::Lyric("x".repeat(120))], &mut fonts);
        let size = body_size(&wide);
        assert!((MIN_BODY_SIZE..BODY_SIZE).contains(&size));
        let short = prepare(vec![ChartRow::Lyric("short".into())], &mut fonts);
        assert_eq!(body_size(&short), BODY_SIZE);
    }
}

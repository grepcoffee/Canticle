//! Unicode text for the chord-chart PDF.
//!
//! The PDF's built-in Courier and Helvetica only have Latin letters. A row with any other
//! letters (Malayalam, Hindi, Russian, ...) is shaped with HarfRust, so conjuncts, vowel
//! signs and joiners (ZWJ / ZWNJ) come out the way they are read, and drawn with Noto
//! fonts embedded in the PDF. The fonts ship in `assets/fonts` under the SIL Open Font
//! License (`assets/fonts/Noto-OFL.txt`, `THIRD_PARTY_NOTICES.md`).
//!
//! Only fonts a chart actually uses are embedded, whole (they are small, and readers
//! need their shaping tables for search and copy). Positions are kept in em units (font
//! size 1), so a row is shaped once and drawn at any size.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;

/// One bundled font.
struct FontFile {
    /// PostScript name, used as the PDF `BaseFont`.
    name: &'static str,
    data: &'static [u8],
}

macro_rules! font {
    ($name:literal) => {
        FontFile {
            name: $name,
            data: include_bytes!(concat!("../assets/fonts/", $name, ".ttf")),
        }
    };
}

/// In the order they are tried for a letter: Latin, Greek and Cyrillic first, then the
/// Indian scripts Canticle's song languages use.
const FONTS: [FontFile; 9] = [
    font!("NotoSans-Regular"),
    font!("NotoSansMalayalam-Regular"),
    font!("NotoSansDevanagari-Regular"),
    font!("NotoSansTamil-Regular"),
    font!("NotoSansTelugu-Regular"),
    font!("NotoSansKannada-Regular"),
    font!("NotoSansBengali-Regular"),
    font!("NotoSansGujarati-Regular"),
    font!("NotoSansGurmukhi-Regular"),
];

/// Characters that take the font of the letters around them: joiners that Indic
/// spelling needs, the dotted circle, variation selectors and combining marks.
fn joins_neighbours(c: char) -> bool {
    matches!(c,
        '\u{200C}' | '\u{200D}' | '\u{25CC}'
        | '\u{0300}'..='\u{036F}'
        | '\u{1AB0}'..='\u{1AFF}'
        | '\u{1DC0}'..='\u{1DFF}'
        | '\u{20D0}'..='\u{20FF}'
        | '\u{FE00}'..='\u{FE0F}'
        | '\u{FE20}'..='\u{FE2F}')
}

/// Spaces, digits and punctuation: they stay in the font of the run they are in.
fn is_neutral(c: char) -> bool {
    c.is_ascii() && !c.is_ascii_alphabetic()
}

/// The bundled fonts' character maps, parsed once (cheap to ask every frame).
fn faces() -> &'static [ttf_parser::Face<'static>] {
    static FACES: std::sync::OnceLock<Vec<ttf_parser::Face<'static>>> = std::sync::OnceLock::new();
    FACES.get_or_init(|| {
        FONTS
            .iter()
            .filter_map(|file| ttf_parser::Face::parse(file.data, 0).ok())
            .collect()
    })
}

/// Whether every character of `text` can be drawn with the bundled fonts.
pub(crate) fn covers(text: &str) -> bool {
    text.chars().all(|c| {
        c.is_whitespace()
            || joins_neighbours(c)
            || faces().iter().any(|face| face.glyph_index(c).is_some())
    })
}

/// One positioned glyph, in em units from the start of the row's baseline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Glyph {
    pub font: usize,
    pub gid: u16,
    pub x: f32,
    pub y: f32,
}

/// A shaped row of text.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ShapedLine {
    pub glyphs: Vec<Glyph>,
    /// Advance of the whole row, in ems.
    pub width: f32,
    /// Where each character starts, in ems (`len + 1` entries; the last is `width`).
    /// A character drawn inside an earlier one's cluster starts where that cluster does.
    pub char_x: Vec<f32>,
}

impl ShapedLine {
    /// Where character `index` starts, in ems; past the end, `width` plus `space` per
    /// missing character.
    pub fn x_of_char(&self, index: usize, space: f32) -> f32 {
        match self.char_x.get(index) {
            Some(x) => *x,
            None => self.width + (index + 1 - self.char_x.len()) as f32 * space,
        }
    }
}

struct Loaded {
    face: ttf_parser::Face<'static>,
    font: harfrust::FontRef<'static>,
    shaper: harfrust::ShaperData,
    upem: f32,
}

/// The bundled fonts, and the glyphs a document has used from each (glyph id to its
/// advance in font units and the text it stands for, for copy and search).
pub(crate) struct Fonts {
    loaded: Vec<Loaded>,
    used: Vec<BTreeMap<u16, (u16, String)>>,
}

impl Fonts {
    pub fn new() -> Self {
        let loaded = FONTS
            .iter()
            .filter_map(|file| {
                let face = ttf_parser::Face::parse(file.data, 0).ok()?;
                let font = harfrust::FontRef::new(file.data).ok()?;
                let shaper = harfrust::ShaperData::new(&font);
                let upem = f32::from(face.units_per_em().max(1));
                Some(Loaded {
                    face,
                    font,
                    shaper,
                    upem,
                })
            })
            .collect::<Vec<_>>();
        debug_assert_eq!(loaded.len(), FONTS.len(), "a bundled font did not load");
        let used = vec![BTreeMap::new(); loaded.len()];
        Fonts { loaded, used }
    }

    fn has(&self, font: usize, c: char) -> bool {
        self.loaded[font].face.glyph_index(c).is_some()
    }

    fn font_for(&self, c: char) -> Option<usize> {
        (0..self.loaded.len()).find(|&font| self.has(font, c))
    }

    /// Splits `text` into (font, byte range) runs. Neutral characters and joiners stay
    /// with the run they are in; a letter no font has goes to the first font, which draws
    /// it as a blank box.
    fn runs(&self, text: &str) -> Vec<(usize, std::ops::Range<usize>)> {
        let mut runs: Vec<(usize, std::ops::Range<usize>)> = Vec::new();
        for (at, c) in text.char_indices() {
            let end = at + c.len_utf8();
            if let Some((font, range)) = runs.last_mut() {
                let joins = joins_neighbours(c)
                    || c.is_whitespace()
                    || (is_neutral(c) && self.has(*font, c));
                let same_font = !is_neutral(c) && self.font_for(c) == Some(*font);
                if joins || same_font {
                    range.end = end;
                    continue;
                }
            }
            let font = self.font_for(c).unwrap_or(0);
            runs.push((font, at..end));
        }
        runs
    }

    /// Shapes one row (left to right) and records the glyphs it uses.
    pub fn shape(&mut self, text: &str) -> ShapedLine {
        let char_starts: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
        let mut byte_x: BTreeMap<usize, f32> = BTreeMap::new();
        let mut glyphs = Vec::new();
        let mut pen = 0.0_f32;
        for (font, range) in self.runs(text) {
            let loaded = &self.loaded[font];
            let shaper = loaded.shaper.shaper(&loaded.font).build();
            let run = &text[range.clone()];
            let mut buffer = harfrust::UnicodeBuffer::new();
            buffer.push_str(run);
            buffer.guess_segment_properties();
            let shaped = shaper.shape(buffer, &[]);
            let scale = 1.0 / loaded.upem;
            let infos = shaped.glyph_infos();
            let positions = shaped.glyph_positions();
            for (index, (info, pos)) in infos.iter().zip(positions).enumerate() {
                let cluster = range.start + info.cluster as usize;
                byte_x.entry(cluster).or_insert(pen);
                let gid = u16::try_from(info.glyph_id).unwrap_or(0);
                glyphs.push(Glyph {
                    font,
                    gid,
                    x: pen + pos.x_offset as f32 * scale,
                    y: pos.y_offset as f32 * scale,
                });
                let advance = loaded
                    .face
                    .glyph_hor_advance(ttf_parser::GlyphId(gid))
                    .unwrap_or(0);
                // The text a glyph stands for: its cluster, on the cluster's first glyph.
                let first_in_cluster = index == 0 || infos[index - 1].cluster != info.cluster;
                let cluster_end = infos
                    .iter()
                    .map(|i| range.start + i.cluster as usize)
                    .filter(|&c| c > cluster)
                    .min()
                    .unwrap_or(range.end);
                let entry = self.used[font]
                    .entry(gid)
                    .or_insert((advance, String::new()));
                if first_in_cluster && entry.1.is_empty() {
                    entry.1 = text[cluster..cluster_end].to_owned();
                }
                pen += pos.x_advance as f32 * scale;
            }
        }
        // Each character starts at its cluster's pen position; characters inside a
        // cluster share the start of the cluster they belong to.
        let mut char_x = Vec::with_capacity(char_starts.len() + 1);
        let mut last = 0.0;
        for at in &char_starts {
            if let Some(x) = byte_x.get(at) {
                last = *x;
            }
            char_x.push(last);
        }
        char_x.push(pen);
        ShapedLine {
            glyphs,
            width: pen,
            char_x,
        }
    }

    /// Fonts with glyphs in use, as indexes for [`Fonts::objects`].
    pub fn used_fonts(&self) -> Vec<usize> {
        (0..self.used.len())
            .filter(|&font| !self.used[font].is_empty())
            .collect()
    }

    /// The five PDF objects for `font`, numbered from `first` (Type0 font, CID font,
    /// descriptor, font file, ToUnicode map). The Type0 font is object `first`.
    pub fn objects(&self, font: usize, first: usize) -> Vec<Vec<u8>> {
        let loaded = &self.loaded[font];
        let name = FONTS[font].name;
        let em = |units: f32| (units * 1000.0 / loaded.upem).round() as i32;
        let used = &self.used[font];
        let mut widths = String::new();
        for (gid, (advance, _)) in used {
            let _ = write!(widths, "{gid} [{}] ", em(f32::from(*advance)));
        }
        let bbox = loaded.face.global_bounding_box();
        let ascent = em(f32::from(loaded.face.ascender()));
        let descent = em(f32::from(loaded.face.descender()));
        let cap = em(f32::from(
            loaded
                .face
                .capital_height()
                .unwrap_or(loaded.face.ascender()),
        ));
        let type0 = format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /Identity-H \
             /DescendantFonts [{} 0 R] /ToUnicode {} 0 R >>",
            first + 1,
            first + 4
        );
        let cid = format!(
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /{name} \
             /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
             /FontDescriptor {} 0 R /CIDToGIDMap /Identity /DW 1000 /W [{widths}] >>",
            first + 2
        );
        let descriptor = format!(
            "<< /Type /FontDescriptor /FontName /{name} /Flags 4 \
             /FontBBox [{} {} {} {}] /ItalicAngle 0 /Ascent {ascent} /Descent {descent} \
             /CapHeight {cap} /StemV 80 /FontFile2 {} 0 R >>",
            em(f32::from(bbox.x_min)),
            em(f32::from(bbox.y_min)),
            em(f32::from(bbox.x_max)),
            em(f32::from(bbox.y_max)),
            first + 3
        );
        let data = FONTS[font].data;
        let packed = deflate(data);
        let mut file = format!(
            "<< /Length {} /Length1 {} /Filter /FlateDecode >>\nstream\n",
            packed.len(),
            data.len()
        )
        .into_bytes();
        file.extend_from_slice(&packed);
        file.extend_from_slice(b"\nendstream");
        let cmap = to_unicode_cmap(used);
        let to_unicode = format!("<< /Length {} >>\nstream\n{cmap}endstream", cmap.len());
        vec![
            type0.into_bytes(),
            cid.into_bytes(),
            descriptor.into_bytes(),
            file,
            to_unicode.into_bytes(),
        ]
    }
}

fn deflate(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    // Writing to a Vec cannot fail.
    let _ = encoder.write_all(data);
    encoder.finish().unwrap_or_default()
}

/// A ToUnicode CMap so text copied or searched in the PDF reads as the words.
fn to_unicode_cmap(used: &BTreeMap<u16, (u16, String)>) -> String {
    let entries: Vec<(u16, &str)> = used
        .iter()
        .filter(|(_, (_, text))| !text.is_empty())
        .map(|(gid, (_, text))| (*gid, text.as_str()))
        .collect();
    let mut out = String::from(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n\
         1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
    );
    for chunk in entries.chunks(100) {
        let _ = writeln!(out, "{} beginbfchar", chunk.len());
        for (gid, text) in chunk {
            let hex: String = text
                .encode_utf16()
                .map(|unit| format!("{unit:04X}"))
                .collect();
            let _ = writeln!(out, "<{gid:04X}> <{hex}>");
        }
        out.push_str("endbfchar\n");
    }
    out.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bundled_font_loads() {
        assert_eq!(Fonts::new().loaded.len(), FONTS.len());
    }

    #[test]
    fn indic_and_cyrillic_letters_are_covered_and_others_are_not() {
        // "Holy" in Malayalam (with a chillu written with ZWJ), Hindi and Russian.
        assert!(covers("പരിശുദ്ധന്\u{200D} ദൈവം"));
        assert!(covers("पवित्र, पवित्र, पवित्र"));
        assert!(covers("Свят, свят, свят"));
        assert!(covers("Thánh thay"));
        assert!(!covers("聖哉"));
        assert!(!covers("قدوس"));
    }

    #[test]
    fn malayalam_shapes_into_conjuncts_with_a_vowel_sign_before_its_consonant() {
        let mut fonts = Fonts::new();
        let text = "ദൈവം"; // ദ + ൈ (drawn before ദ) + വ + ം
        let line = fonts.shape(text);
        assert!(line.glyphs.iter().all(|g| g.font == 1), "{:?}", line.glyphs);
        assert!(line.width > 0.5 && line.width < 4.0, "{}", line.width);
        assert_eq!(line.char_x.len(), text.chars().count() + 1);
        // The pre-base vowel sign shares its cluster's start with ദ.
        assert_eq!(line.char_x[0], line.char_x[1]);
        // Conjunct: ദ്ധ is fewer glyphs than its three characters.
        let conjunct = fonts.shape("ദ്ധ");
        assert!(conjunct.glyphs.len() < 3, "{:?}", conjunct.glyphs);
    }

    #[test]
    fn spaces_and_punctuation_stay_in_the_script_run() {
        let fonts = Fonts::new();
        let runs = fonts.runs("ദൈവം, ദൈവം");
        assert_eq!(runs.len(), 1, "{runs:?}");
        let mixed = fonts.runs("Amen ആമേൻ");
        assert_eq!(mixed.iter().map(|r| r.0).collect::<Vec<_>>(), vec![0, 1]);
    }

    #[test]
    fn positions_past_the_end_continue_with_spaces() {
        let line = ShapedLine {
            glyphs: Vec::new(),
            width: 2.0,
            char_x: vec![0.0, 1.0, 2.0],
        };
        assert_eq!(line.x_of_char(1, 0.5), 1.0);
        assert_eq!(line.x_of_char(2, 0.5), 2.0);
        assert_eq!(line.x_of_char(4, 0.5), 3.0);
    }

    #[test]
    fn font_objects_carry_widths_the_file_and_a_unicode_map() {
        let mut fonts = Fonts::new();
        fonts.shape("ദൈവം");
        assert_eq!(fonts.used_fonts(), vec![1]);
        let objects = fonts.objects(1, 10);
        assert_eq!(objects.len(), 5);
        let type0 = String::from_utf8_lossy(&objects[0]);
        assert!(type0.contains("/BaseFont /NotoSansMalayalam-Regular"));
        assert!(type0.contains("/Identity-H") && type0.contains("/ToUnicode 14 0 R"));
        let cid = String::from_utf8_lossy(&objects[1]);
        assert!(cid.contains("/CIDToGIDMap /Identity") && cid.contains("/W ["));
        assert!(String::from_utf8_lossy(&objects[3]).contains("/FlateDecode"));
        let cmap = String::from_utf8_lossy(&objects[4]);
        // ദ (U+0D26) maps back from its glyph.
        assert!(cmap.contains("0D26"), "{cmap}");
    }
}

//! Where each word of a slide sits on the 1920×1080 canvas, from the same shaped layout
//! `SceneOutputCallback` draws. Draw's word highlight uses these boxes.

use std::sync::{Mutex, OnceLock};

use canticle_model::Item;
use glyphon::FontSystem;

use super::{prepare_items, CANVAS};

/// One word and its box, as fractions of the canvas: `[x, y, width, height]`.
#[derive(Clone, Debug, PartialEq)]
pub struct WordBox {
    pub text: String,
    pub rect: [f32; 4],
}

/// The boxes of every word on a slide, in reading order. Uses a font system of its own
/// (made on first use, which scans the system fonts), so call it off the UI thread.
pub fn word_boxes(items: &[Item]) -> Vec<WordBox> {
    static FONTS: OnceLock<Mutex<FontSystem>> = OnceLock::new();
    let fonts = FONTS.get_or_init(|| Mutex::new(crate::lyric_fonts::font_system()));
    let mut fonts = fonts.lock().unwrap_or_else(|e| e.into_inner());
    boxes_with(items, &mut fonts)
}

pub(super) fn boxes_with(items: &[Item], fonts: &mut FontSystem) -> Vec<WordBox> {
    let size = [CANVAS[0] as u32, CANVAS[1] as u32];
    let (_, prepared) = prepare_items(items, fonts, size);
    let mut boxes = Vec::new();
    for text in prepared.iter().filter(|text| !text.shadow) {
        for run in text.buffer.layout_runs() {
            let mut word: Option<(usize, usize, f32, f32)> = None;
            let top = (text.top + run.line_top) / CANVAS[1];
            let height = run.line_height / CANVAS[1];
            let mut flush = |word: &mut Option<(usize, usize, f32, f32)>| {
                if let Some((start, end, x0, x1)) = word.take() {
                    let Some(value) = run.text.get(start..end) else {
                        return;
                    };
                    if x1 > x0 {
                        boxes.push(WordBox {
                            text: value.to_owned(),
                            rect: [
                                (text.left + x0) / CANVAS[0],
                                top,
                                (x1 - x0) / CANVAS[0],
                                height,
                            ],
                        });
                    }
                }
            };
            for glyph in run.glyphs {
                let blank = run
                    .text
                    .get(glyph.start..glyph.end)
                    .is_none_or(|s| s.chars().all(char::is_whitespace));
                if blank {
                    flush(&mut word);
                    continue;
                }
                let (x0, x1) = (glyph.x, glyph.x + glyph.w);
                word = Some(match word {
                    Some((start, end, a, b)) => (
                        start.min(glyph.start),
                        end.max(glyph.end),
                        a.min(x0),
                        b.max(x1),
                    ),
                    None => (glyph.start, glyph.end, x0, x1),
                });
            }
            flush(&mut word);
        }
    }
    boxes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(text: &str, geometry: &str) -> Item {
        let mut item = Item::text(text);
        item.style = geometry.into();
        item.align = Some("align-items: flex-start;".into());
        let line = &mut item.lines.as_mut().unwrap()[0];
        line.align = "text-align:left;".into();
        line.text[0].style = "font-size:100px;".into();
        item
    }

    #[test]
    fn each_word_gets_a_box_inside_its_text_box_in_reading_order() {
        let mut fonts = FontSystem::new();
        let slide = item(
            "Amazing grace how sweet",
            "left:192px;top:108px;width:1536px;height:864px;",
        );
        let boxes = boxes_with(&[slide], &mut fonts);
        let words: Vec<_> = boxes.iter().map(|b| b.text.as_str()).collect();
        assert_eq!(words, ["Amazing", "grace", "how", "sweet"]);
        for pair in boxes.windows(2) {
            let [a, b] = [&pair[0].rect, &pair[1].rect];
            assert!(
                a[0] + a[2] <= b[0] + 1e-4 || b[1] > a[1],
                "{a:?} then {b:?}"
            );
        }
        for b in &boxes {
            let [x, y, w, h] = b.rect;
            assert!(x >= 0.1 - 1e-3 && y >= 0.1 - 1e-3, "{b:?}");
            assert!(x + w <= 0.9 + 1e-3 && w > 0.0 && h > 0.0, "{b:?}");
        }
    }

    #[test]
    fn wrapped_lines_put_later_words_lower() {
        let mut fonts = FontSystem::new();
        let slide = item(
            "one two three four five six",
            "left:100px;top:200px;width:300px;height:700px;",
        );
        let boxes = boxes_with(&[slide], &mut fonts);
        assert_eq!(boxes.len(), 6);
        assert!(boxes[5].rect[1] > boxes[0].rect[1]);
    }

    #[test]
    fn a_slide_without_words_has_no_boxes() {
        let mut fonts = FontSystem::new();
        assert!(boxes_with(&[item("   ", "width:500px;height:200px;")], &mut fonts).is_empty());
        assert!(boxes_with(&[], &mut fonts).is_empty());
    }
}

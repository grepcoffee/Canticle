//! Reuse the scene's glyph atlas and draw order for styled item and lyric-line fills.

use egui::{pos2, Rect};
use proworship_styles::declaration;
use glyphon::{
    Color, ContentType, CustomGlyph, RasterizeCustomGlyphRequest, RasterizedCustomGlyph,
};

pub(super) fn pixels(value: &str) -> Option<f32> {
    let number = if value == "0" {
        value
    } else {
        value.strip_suffix("px")?
    };
    number
        .trim()
        .parse::<f32>()
        .ok()
        .filter(|n| (0.0..=10000.0).contains(n))
}

pub(super) fn padding(style: &str) -> [f32; 4] {
    let values: Option<Vec<_>> = declaration(style, "padding")
        .unwrap_or_default()
        .split_whitespace()
        .map(pixels)
        .collect();
    match values.as_deref() {
        Some([all]) => [*all; 4],
        Some([vertical, horizontal]) => [*vertical, *horizontal, *vertical, *horizontal],
        Some([top, horizontal, bottom]) => [*top, *horizontal, *bottom, *horizontal],
        Some([top, right, bottom, left]) => [*top, *right, *bottom, *left],
        _ => [0.0; 4],
    }
}

pub(super) fn background(style: &str) -> Option<Color> {
    let value =
        declaration(style, "background-color").or_else(|| declaration(style, "background"))?;
    if value.eq_ignore_ascii_case("black") {
        return Some(Color::rgb(0, 0, 0));
    }
    let hex = value.strip_prefix('#')?;
    let value = u32::from_str_radix(hex, 16).ok()?;
    let [r, g, b, a] = match hex.len() {
        3 => [
            ((value >> 8) & 15) as u8 * 17,
            ((value >> 4) & 15) as u8 * 17,
            (value & 15) as u8 * 17,
            255,
        ],
        6 => [(value >> 16) as u8, (value >> 8) as u8, value as u8, 255],
        8 => value.to_be_bytes(),
        _ => return None,
    };
    (a != 0).then_some(Color::rgba(r, g, b, a))
}

// Rectangles are split into reusable atlas tiles. A separate quarter-circle mask
// for each corner bounds the atlas cost even when drawing into a large viewport.
pub(super) fn fill(
    glyphs: &mut Vec<CustomGlyph>,
    rect: Rect,
    clip: Rect,
    color: Color,
    radius: f32,
    scale: f32,
) {
    let [left, top, right, bottom] =
        [rect.left(), rect.top(), rect.right(), rect.bottom()].map(|v| v.round() as i32);
    let radius = (radius.round() as i32)
        .min(right.saturating_sub(left) / 2)
        .min(bottom.saturating_sub(top) / 2)
        .clamp(0, 256);
    if left >= right || top >= bottom || !clip.intersects(rect) {
        return;
    }
    let mut tile = |id, x0, y0, x1, y1| {
        let bounds = Rect::from_min_max(pos2(x0 as f32, y0 as f32), pos2(x1 as f32, y1 as f32));
        if x0 < x1 && y0 < y1 && bounds.intersects(clip) {
            glyphs.push(CustomGlyph {
                id,
                left: x0 as f32 / scale,
                top: y0 as f32 / scale,
                width: (x1 - x0) as f32 / scale,
                height: (y1 - y0) as f32 / scale,
                color: Some(color),
                snap_to_physical_pixel: true,
                metadata: 0,
            });
        }
    };
    let mut solid = |left: i32, top: i32, right: i32, bottom: i32| {
        let visible_left = left.max(clip.left() as i32);
        let visible_top = top.max(clip.top() as i32);
        let right = right.min(clip.right() as i32);
        let bottom = bottom.min(clip.bottom() as i32);
        for y in (visible_top..bottom).step_by(128) {
            for x in (visible_left..right).step_by(128) {
                tile(0, x, y, (x + 128).min(right), (y + 128).min(bottom));
            }
        }
    };
    solid(left, top + radius, right, bottom - radius);
    if radius > 0 {
        solid(left + radius, top, right - radius, top + radius);
        solid(left + radius, bottom - radius, right - radius, bottom);
        tile(1, left, top, left + radius, top + radius);
        tile(2, right - radius, top, right, top + radius);
        tile(3, left, bottom - radius, left + radius, bottom);
        tile(4, right - radius, bottom - radius, right, bottom);
    }
}

pub(super) fn rasterize(request: RasterizeCustomGlyphRequest) -> RasterizedCustomGlyph {
    let width = request.width as usize;
    let height = request.height as usize;
    let mut data = vec![255; width * height];
    if request.id != 0 {
        let radius = width as f32;
        for (index, alpha) in data.iter_mut().enumerate() {
            let x = (index % width) as f32 + 0.5;
            let y = (index / width) as f32 + 0.5;
            let dx = if matches!(request.id, 1 | 3) {
                radius - x
            } else {
                x
            };
            let dy = if matches!(request.id, 1 | 2) {
                radius - y
            } else {
                y
            };
            *alpha = ((radius + 0.5 - dx.hypot(dy)).clamp(0.0, 1.0) * 255.0) as u8;
        }
    }
    RasterizedCustomGlyph {
        data,
        content_type: ContentType::Mask,
    }
}

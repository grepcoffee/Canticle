//! Paints Draw marks with the egui painter, above every other output layer.

use std::time::Instant;

use eframe::egui::{self, Color32, Pos2, Rect, Shape, Stroke};

use super::model::{
    Laser, Mark, Point, ShapeKind, HIGHLIGHTER_ALPHA, HIGHLIGHTER_SCALE, SPOT_DIM, WORD_ALPHA,
};

/// Widths are in pixels of a 720-high canvas, so marks keep their weight at any size.
const WIDTH_REFERENCE: f32 = 720.0;
/// Arrow head: each side is this far (radians) from the shaft.
const ARROW_ANGLE: f32 = 0.45;

/// The 16:9 slide canvas inside `rect`, centred like the slide text is.
pub fn canvas_rect(rect: Rect) -> Rect {
    let scale = (rect.width() / 16.0).min(rect.height() / 9.0);
    Rect::from_center_size(rect.center(), egui::vec2(16.0, 9.0) * scale)
}

fn to_screen(canvas: Rect, p: Point) -> Pos2 {
    canvas.min + egui::vec2(p[0] * canvas.width(), p[1] * canvas.height())
}

/// Where a screen position falls on the canvas, clamped to 0–1.
pub fn to_canvas(canvas: Rect, pos: Pos2) -> Point {
    let x = (pos.x - canvas.left()) / canvas.width().max(1.0);
    let y = (pos.y - canvas.top()) / canvas.height().max(1.0);
    [x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)]
}

fn rgba(color: [u8; 3], alpha: f32) -> Color32 {
    let [r, g, b] = color;
    Color32::from_rgba_unmultiplied(r, g, b, (alpha.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// Paints `marks` and `lasers` on the canvas inside `rect`. Returns true while a laser
/// dot is still fading, so the caller keeps repainting.
pub fn paint(
    painter: &egui::Painter,
    rect: Rect,
    marks: &[Mark],
    lasers: &[Laser],
    now: Instant,
) -> bool {
    let canvas = canvas_rect(rect);
    if !canvas.is_positive() || (marks.is_empty() && lasers.is_empty()) {
        return false;
    }
    let painter = painter.with_clip_rect(canvas.intersect(painter.clip_rect()));
    let px = canvas.height() / WIDTH_REFERENCE;
    // The spotlight first, so later marks stay bright on top of the dimmed slide.
    for mark in marks {
        if let Mark::Spot { center, radius } = mark {
            let center = to_screen(canvas, *center);
            let radius = radius * canvas.width();
            // A ring wide enough to cover the canvas from the circle's edge outwards.
            let reach = canvas.size().length() * 2.0;
            painter.circle_stroke(
                center,
                radius + reach / 2.0,
                Stroke::new(reach, rgba([0, 0, 0], SPOT_DIM)),
            );
        }
    }
    for mark in marks {
        match mark {
            Mark::Word { color, rect, .. } => {
                let [x, y, w, h] = *rect;
                let min = to_screen(canvas, [x, y]);
                let max = to_screen(canvas, [x + w, y + h]);
                let pad = egui::vec2(canvas.width() * 0.004, 0.0);
                painter.rect_filled(
                    Rect::from_min_max(min - pad, max + pad),
                    canvas.height() * 0.006,
                    rgba(*color, WORD_ALPHA),
                );
            }
            Mark::Stroke {
                highlighter,
                color,
                width,
                points,
            } => {
                let (width, color) = if *highlighter {
                    (
                        width * HIGHLIGHTER_SCALE * px,
                        rgba(*color, HIGHLIGHTER_ALPHA),
                    )
                } else {
                    (width * px, rgba(*color, 1.0))
                };
                stroke_path(&painter, canvas, points, width, color, !*highlighter);
            }
            Mark::Shape {
                shape,
                color,
                width,
                from,
                to,
            } => {
                let stroke = Stroke::new(width * px, rgba(*color, 1.0));
                let (a, b) = (to_screen(canvas, *from), to_screen(canvas, *to));
                paint_shape(&painter, *shape, a, b, stroke);
            }
            Mark::Spot { .. } => {}
        }
    }
    let mut fading = false;
    for laser in lasers {
        let alpha = laser.alpha(now);
        if alpha <= 0.0 {
            continue;
        }
        fading = true;
        let at = to_screen(canvas, laser.at);
        let r = canvas.height() * 0.012;
        painter.circle_filled(at, r * 2.2, rgba(laser.color, alpha * 0.25));
        painter.circle_filled(at, r, rgba(laser.color, alpha));
        painter.circle_filled(at, r * 0.45, rgba([255, 255, 255], alpha * 0.9));
    }
    fading
}

/// One stroke: the screen points are built once, straight into the shape egui keeps.
fn stroke_path(
    painter: &egui::Painter,
    canvas: Rect,
    points: &[Point],
    width: f32,
    color: Color32,
    caps: bool,
) {
    match points {
        [] => {}
        [dot] => {
            painter.circle_filled(to_screen(canvas, *dot), width / 2.0, color);
        }
        [first, .., last] => {
            let screen: Vec<Pos2> = points.iter().map(|p| to_screen(canvas, *p)).collect();
            painter.add(Shape::line(screen, Stroke::new(width, color)));
            if caps {
                for end in [*first, *last] {
                    painter.circle_filled(to_screen(canvas, end), width / 2.0, color);
                }
            }
        }
    }
}

fn paint_shape(painter: &egui::Painter, shape: ShapeKind, a: Pos2, b: Pos2, stroke: Stroke) {
    match shape {
        ShapeKind::Line => {
            painter.line_segment([a, b], stroke);
        }
        ShapeKind::Arrow => {
            painter.line_segment([a, b], stroke);
            let shaft = b - a;
            if shaft.length() < 1.0 {
                return;
            }
            let back = -shaft.normalized();
            let head = (stroke.width * 4.0).max(12.0).min(shaft.length() * 0.6);
            for angle in [ARROW_ANGLE, -ARROW_ANGLE] {
                let side = egui::emath::Rot2::from_angle(angle) * back;
                painter.line_segment([b, b + side * head], stroke);
            }
        }
        ShapeKind::Box => {
            let r = Rect::from_two_pos(a, b);
            painter.add(Shape::closed_line(
                vec![
                    r.left_top(),
                    r.right_top(),
                    r.right_bottom(),
                    r.left_bottom(),
                ],
                stroke,
            ));
        }
        ShapeKind::Ellipse => {
            let r = Rect::from_two_pos(a, b);
            let points = (0..64)
                .map(|i| {
                    let t = i as f32 / 64.0 * std::f32::consts::TAU;
                    r.center() + egui::vec2(t.cos() * r.width() / 2.0, t.sin() * r.height() / 2.0)
                })
                .collect();
            painter.add(Shape::closed_line(points, stroke));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_canvas_is_16_by_9_and_centred() {
        let wide = canvas_rect(Rect::from_min_size(Pos2::ZERO, egui::vec2(2000.0, 900.0)));
        assert_eq!(wide.size(), egui::vec2(1600.0, 900.0));
        assert_eq!(wide.left(), 200.0);
        let tall = canvas_rect(Rect::from_min_size(Pos2::ZERO, egui::vec2(160.0, 400.0)));
        assert_eq!(tall.size(), egui::vec2(160.0, 90.0));
    }

    #[test]
    fn screen_and_canvas_positions_round_trip_and_clamp() {
        let canvas = Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(160.0, 90.0));
        let p = to_canvas(canvas, to_screen(canvas, [0.25, 0.75]));
        assert!((p[0] - 0.25).abs() < 1e-5 && (p[1] - 0.75).abs() < 1e-5);
        assert_eq!(to_canvas(canvas, egui::pos2(-50.0, 500.0)), [0.0, 1.0]);
    }
}

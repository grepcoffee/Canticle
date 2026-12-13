//! The Draw toggle and toolbar in the free space above and below the preview. Every
//! icon is drawn here with the egui painter.

use eframe::egui::{self, Color32, Painter, Pos2, Rect, Stroke};

use super::model::{Ink, SpotSize, Thickness, Tool};
use super::DrawState;
use crate::theme;

const MAX_BUTTON: f32 = 22.0;
const GAP: f32 = 3.0;
const IDLE: Color32 = Color32::from_gray(0xb0);

fn button(
    ui: &mut egui::Ui,
    rect: Rect,
    salt: impl std::hash::Hash + std::fmt::Debug,
    selected: bool,
    tip: &str,
    glyph: impl FnOnce(&Painter, Rect, Color32),
) -> bool {
    let response = ui
        .interact(
            rect,
            ui.scope_id().with(("draw_toolbar", salt)),
            egui::Sense::click(),
        )
        .on_hover_text(tip);
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 4.0, theme::SELECTION);
        painter.rect_stroke(
            rect,
            4.0,
            Stroke::new(1.0, theme::ACCENT),
            egui::StrokeKind::Inside,
        );
    } else if response.hovered() {
        painter.rect_filled(rect, 4.0, theme::HOVER);
    }
    let color = if selected { Color32::WHITE } else { IDLE };
    glyph(painter, rect.shrink(rect.height() * 0.2), color);
    response.clicked()
}

/// Lays `count` square buttons out left to right from `left`, centred in `row`.
fn cells(row: Rect, left: f32, count: usize, size: f32) -> Vec<Rect> {
    (0..count)
        .map(|i| {
            Rect::from_center_size(
                egui::pos2(left + size / 2.0 + i as f32 * (size + GAP), row.center().y),
                egui::vec2(size, size),
            )
        })
        .collect()
}

fn button_size(row: Rect, count: usize) -> f32 {
    let fit_width = (row.width() - GAP * count as f32) / count.max(1) as f32;
    MAX_BUTTON.min(row.height() - 4.0).min(fit_width).max(10.0)
}

pub(super) fn show(ui: &mut egui::Ui, draw: &mut DrawState, top: Rect, bottom: Rect) {
    // Top row: tools, then the Draw toggle on the right.
    let size = button_size(top, Tool::ALL.len() + 3);
    let toggle = Rect::from_min_size(
        egui::pos2(top.right() - size * 2.6, top.center().y - size / 2.0),
        egui::vec2(size * 2.6, size),
    );
    let label = if draw.on {
        "Stop drawing (D). Clears the marks."
    } else {
        "Draw on the audience screen (D)"
    };
    if button(ui, toggle, "toggle", draw.on, label, |p, r, c| {
        let icon = Rect::from_min_size(r.min, egui::vec2(r.height(), r.height()));
        pen(p, icon, c);
        p.text(
            egui::pos2(icon.right() + r.height() * 0.35, r.center().y),
            egui::Align2::LEFT_CENTER,
            "Draw",
            egui::FontId::proportional((r.height() * 1.05).max(9.0)),
            c,
        );
    }) {
        let on = !draw.on;
        draw.set_on(on);
    }
    if draw.on {
        for (tool, rect) in Tool::ALL
            .into_iter()
            .zip(cells(top, top.left(), Tool::ALL.len(), size))
        {
            if button(
                ui,
                rect,
                ("tool", tool),
                draw.tool == tool,
                tool.label(),
                |p, r, c| tool_glyph(p, r, c, tool),
            ) {
                draw.tool = tool;
                draw.gesture = None;
            }
        }
    }

    // Bottom row: colours and widths (or spotlight sizes), then Undo and Clear.
    if !draw.on && draw.board.is_empty() {
        return;
    }
    let size = button_size(bottom, Ink::ALL.len() + 3 + 3);
    let mut left = bottom.left();
    if draw.on && draw.tool != Tool::Spotlight {
        for (ink, rect) in Ink::ALL
            .into_iter()
            .zip(cells(bottom, left, Ink::ALL.len(), size))
        {
            let [r, g, b] = ink.rgb();
            if button(
                ui,
                rect,
                ("ink", ink),
                draw.ink == ink,
                ink.name(),
                |p, rect, _| {
                    p.circle_filled(
                        rect.center(),
                        rect.height() * 0.62,
                        Color32::from_rgb(r, g, b),
                    );
                },
            ) {
                draw.ink = ink;
            }
        }
        left += Ink::ALL.len() as f32 * (size + GAP) + size * 0.4;
    }
    if draw.on && draw.tool == Tool::Spotlight {
        for (spot, rect) in
            SpotSize::ALL
                .into_iter()
                .zip(cells(bottom, left, SpotSize::ALL.len(), size))
        {
            if button(
                ui,
                rect,
                ("spot", spot),
                draw.spot == spot,
                spot.label(),
                |p, r, c| {
                    let scale = spot.radius() / SpotSize::Large.radius();
                    p.circle_stroke(r.center(), r.height() * 0.62 * scale, Stroke::new(1.5, c));
                },
            ) {
                draw.spot = spot;
            }
        }
    } else if draw.on && !matches!(draw.tool, Tool::Word | Tool::Laser) {
        for (thickness, rect) in
            Thickness::ALL
                .into_iter()
                .zip(cells(bottom, left, Thickness::ALL.len(), size))
        {
            let selected = draw.thickness == thickness;
            if button(
                ui,
                rect,
                ("width", thickness),
                selected,
                thickness.label(),
                |p, r, c| {
                    let w = thickness.width() / Thickness::Thick.width() * r.height() * 0.5;
                    p.line_segment(
                        [r.left_center(), r.right_center()],
                        Stroke::new(w.max(1.0), c),
                    );
                },
            ) {
                draw.thickness = thickness;
            }
        }
    }
    let actions = cells(bottom, bottom.right() - 2.0 * size - GAP, 2, size);
    if button(
        ui,
        actions[0],
        "undo",
        false,
        "Undo the last mark",
        undo_glyph,
    ) {
        draw.undo();
    }
    if button(
        ui,
        actions[1],
        "clear",
        false,
        "Clear every mark",
        |p, r, c| {
            let s = Stroke::new(1.6, c);
            p.line_segment([r.left_top(), r.right_bottom()], s);
            p.line_segment([r.right_top(), r.left_bottom()], s);
        },
    ) {
        draw.clear();
    }
}

fn pen(p: &Painter, r: Rect, c: Color32) {
    let s = Stroke::new(1.6, c);
    let a = r.left_bottom() + egui::vec2(r.width() * 0.12, -r.height() * 0.12);
    let b = r.right_top() + egui::vec2(-r.width() * 0.12, r.height() * 0.12);
    p.line_segment([a, b], s);
    p.circle_filled(a, 1.6, c);
}

fn undo_glyph(p: &Painter, r: Rect, c: Color32) {
    let s = Stroke::new(1.6, c);
    let center = r.center() + egui::vec2(0.0, r.height() * 0.1);
    let radius = r.height() * 0.38;
    let arc: Vec<Pos2> = (0..=12)
        .map(|i| {
            let t = std::f32::consts::PI * (1.0 + i as f32 / 12.0 * 1.25);
            center + egui::vec2(t.cos(), t.sin()) * radius
        })
        .collect();
    let tip = arc[0];
    p.add(egui::Shape::line(arc, s));
    p.line_segment([tip, tip + egui::vec2(-radius * 0.35, -radius * 0.55)], s);
    p.line_segment([tip, tip + egui::vec2(radius * 0.5, -radius * 0.3)], s);
}

fn tool_glyph(p: &Painter, r: Rect, c: Color32, tool: Tool) {
    let s = Stroke::new(1.6, c);
    let diag = [
        r.left_bottom() + egui::vec2(1.0, -1.0),
        r.right_top() + egui::vec2(-1.0, 1.0),
    ];
    match tool {
        Tool::Pen => pen(p, r, c),
        Tool::Highlighter => {
            p.line_segment(diag, Stroke::new(r.height() * 0.42, c.gamma_multiply(0.55)));
        }
        Tool::Word => {
            p.rect_filled(
                r.shrink2(egui::vec2(0.0, r.height() * 0.18)),
                2.0,
                c.gamma_multiply(0.4),
            );
            p.text(
                r.center(),
                egui::Align2::CENTER_CENTER,
                "ab",
                egui::FontId::proportional(r.height() * 0.85),
                c,
            );
        }
        Tool::Spotlight => {
            p.rect_filled(r, 2.0, c.gamma_multiply(0.3));
            p.circle_filled(r.center(), r.height() * 0.3, c);
        }
        Tool::Line => {
            p.line_segment(diag, s);
        }
        Tool::Arrow => {
            p.line_segment(diag, s);
            let [_, tip] = diag;
            let head = r.height() * 0.4;
            p.line_segment([tip, tip + egui::vec2(-head, 0.0)], s);
            p.line_segment([tip, tip + egui::vec2(0.0, head)], s);
        }
        Tool::Box => {
            p.rect_stroke(r.shrink(1.0), 0.0, s, egui::StrokeKind::Inside);
        }
        Tool::Ellipse => {
            p.circle_stroke(r.center(), r.height() * 0.45, s);
        }
        Tool::Laser => {
            p.circle_filled(r.center(), r.height() * 0.42, c.gamma_multiply(0.3));
            p.circle_filled(r.center(), r.height() * 0.2, c);
        }
    }
}

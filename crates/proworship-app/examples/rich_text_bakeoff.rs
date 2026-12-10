//! Phase 0 bake-off prototype: can egui reasonably render FreeShow's inline-style rich
//! text (mixed per-run CSS styling within one line) plus chord-over-lyrics annotations,
//! inside a draggable/resizable "Editbox"-like box?
//!
//! This is throwaway exploration code, not production app code - see
//! the original rewrite plan, Phase 0, for why it exists.
//!
//! The content below is schema-faithful (`proworship_model::Line`/`TextRun`/`Chords`,
//! the real inline-CSS-string convention) but hand-authored rather than pulled from a
//! live file: the only chord data in our real fixtures turned out to be a Genius-scrape
//! artifact (a stray "15 Contributors..." line misparsed as a chord), not a real musical
//! chord placement - not useful for stress-testing this. So this uses the real "Living
//! Hope" chorus lyrics with synthetic (but representative) chord placements and mixed
//! run styling layered on top, matching what a user actually produces by selecting text
//! and changing formatting in the real editor.

use eframe::egui;
use egui::{text::LayoutJob, Color32, FontId, Pos2, Rect, Sense, Stroke, TextFormat, Vec2};
use proworship_model::{Chords, Item, Line, TextRun};

fn demo_item() -> Item {
    // "Hallelujah, " bold + colored / "praise the One " underlined / "who set me free" plain
    let line1 = Line {
        align: String::new(),
        text: vec![
            TextRun {
                value: "Hallelujah, ".to_string(),
                style: "font-size: 48px;font-weight:bold;color:#f525d2;".to_string(),
                custom_type: None,
                source_dynamic_key: None,
            },
            TextRun {
                value: "praise the One ".to_string(),
                style: "font-size: 48px;text-decoration:underline;".to_string(),
                custom_type: None,
                source_dynamic_key: None,
            },
            TextRun {
                value: "who set me free".to_string(),
                style: "font-size: 48px;".to_string(),
                custom_type: None,
                source_dynamic_key: None,
            },
        ],
        chords: Some(vec![
            Chords {
                id: "c1".into(),
                pos: 0,
                key: "G".into(),
            },
            Chords {
                id: "c2".into(),
                pos: 12,
                key: "C".into(),
            },
            Chords {
                id: "c3".into(),
                pos: 28,
                key: "D".into(),
            },
        ]),
    };

    let line2 = Line {
        align: String::new(),
        text: vec![TextRun {
            value: "Hallelujah, death has lost its grip on me".to_string(),
            style: "font-size: 48px;".to_string(),
            custom_type: None,
            source_dynamic_key: None,
        }],
        chords: Some(vec![
            Chords {
                id: "c4".into(),
                pos: 0,
                key: "Em".into(),
            },
            Chords {
                id: "c5".into(),
                pos: 22,
                key: "C".into(),
            },
        ]),
    };

    Item {
        id: Some("demo".into()),
        link_id: None,
        lines: Some(vec![line1, line2]),
        list: None,
        text_fit: None,
        auto_font_size: None,
        style: "top:120px;left:50px;height:300px;width:900px;".to_string(),
        align: None,
        special_style: None,
        media: None,
        cropping: None,
        item_type: Some(proworship_model::ItemType::Text),
        decoration: None,
        src: None,
        fit: None,
        filter: None,
        flipped: None,
        flipped_y: None,
        blend: None,
        muted: None,
        media_loop: None,
        volume: None,
        speed: None,
        from_time: None,
        to_time: None,
        bindings: None,
        actions: None,
        click_reveal: None,
        line_reveal: None,
        from_template: None,
        conditions: None,
        extra: Default::default(),
    }
}

/// Minimal parser for FreeShow's own generated `key: value;` inline style strings -
/// not arbitrary CSS, just the small set of declarations the app itself writes.
fn parse_text_format(style: &str) -> TextFormat {
    let mut size = 24.0_f32;
    let mut color = Color32::WHITE;
    let mut underline = Stroke::NONE;
    let mut bold = false;

    for decl in style.split(';') {
        let mut parts = decl.splitn(2, ':');
        let (Some(key), Some(value)) = (parts.next(), parts.next()) else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "font-size" => {
                if let Some(px) = value.strip_suffix("px") {
                    if let Ok(v) = px.parse::<f32>() {
                        // real slides are authored at ~1920x1080 canvas scale; downscale
                        // for a reasonable on-screen prototype size
                        size = v * 0.3;
                    }
                }
            }
            "color" => {
                if let Some(hex) = value.strip_prefix('#') {
                    if let Ok(rgb) = u32::from_str_radix(hex, 16) {
                        color = Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
                    }
                }
            }
            "font-weight" if value == "bold" => bold = true,
            "text-decoration" if value == "underline" => underline = Stroke::new(1.5, color),
            _ => {}
        }
    }

    TextFormat {
        font_id: FontId::proportional(if bold { size * 1.0 } else { size }), // bold variant would need a loaded font family
        color,
        underline,
        ..Default::default()
    }
}

fn layout_line(line: &Line) -> LayoutJob {
    let mut job = LayoutJob::default();
    for run in &line.text {
        job.append(&run.value, 0.0, parse_text_format(&run.style));
    }
    job
}

/// x-offset (in points, relative to the line's own left edge) of the character at
/// `char_index` within a line's plain concatenated text. Measured by laying out just the
/// prefix up to that character using the same per-run formatting, rather than trusting
/// Galley's cursor-position API - robust against cursor/CCursor API churn across egui
/// versions, which is exactly the kind of risk the plan flagged for this whole bake-off.
fn prefix_job(line: &Line, char_index: usize) -> Option<LayoutJob> {
    let mut job = LayoutJob::default();
    let mut remaining = char_index;
    for run in &line.text {
        if remaining == 0 {
            break;
        }
        let format = parse_text_format(&run.style);
        let take: String = run.value.chars().take(remaining).collect();
        remaining = remaining.saturating_sub(run.value.chars().count());
        if !take.is_empty() {
            job.append(&take, 0.0, format);
        }
    }
    (!job.sections.is_empty()).then_some(job)
}

struct BakeoffApp {
    item: Item,
    box_pos: Pos2,
    box_size: Vec2,
    dragging: bool,
    resizing: bool,
}

impl Default for BakeoffApp {
    fn default() -> Self {
        Self {
            item: demo_item(),
            box_pos: Pos2::new(80.0, 80.0),
            box_size: Vec2::new(620.0, 220.0),
            dragging: false,
            resizing: false,
        }
    }
}

impl eframe::App for BakeoffApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        ui.heading("egui rich-text / Editbox bake-off");
        ui.label("Drag the box by its body; resize from the bottom-right handle.");
        ui.separator();

        let rect = Rect::from_min_size(self.box_pos, self.box_size);
        let painter = ui.painter();
        painter.rect_filled(rect, 4.0, Color32::from_black_alpha(160));
        painter.rect_stroke(
            rect,
            4.0,
            Stroke::new(1.0, Color32::from_gray(120)),
            egui::StrokeKind::Outside,
        );

        // --- draggable body ---
        let body_response = ui.interact(
            rect,
            ui.scope_id().with("editbox_body"),
            Sense::click_and_drag(),
        );
        if body_response.drag_started() {
            self.dragging = true;
        }
        if self.dragging {
            self.box_pos += body_response.drag_delta();
        }
        if body_response.drag_stopped() {
            self.dragging = false;
        }

        // --- resize handle (bottom-right corner) ---
        let handle_size = 14.0;
        let handle_rect = Rect::from_min_size(
            rect.right_bottom() - Vec2::splat(handle_size),
            Vec2::splat(handle_size),
        );
        painter.rect_filled(handle_rect, 2.0, Color32::from_rgb(0xf5, 0x25, 0xd2));
        let handle_response = ui.interact(
            handle_rect,
            ui.scope_id().with("editbox_resize"),
            Sense::click_and_drag(),
        );
        if handle_response.drag_started() {
            self.resizing = true;
        }
        if self.resizing {
            self.box_size += handle_response.drag_delta();
            self.box_size = self.box_size.max(Vec2::splat(80.0));
        }
        if handle_response.drag_stopped() {
            self.resizing = false;
        }

        // --- render each line's mixed-style text + chords-over-lyrics, clipped to the box ---
        let clip = ui.painter_at(rect.shrink(6.0));
        let mut cursor_y = rect.top() + 10.0;
        let lines = self.item.lines.as_ref().unwrap();

        for line in lines {
            let job = layout_line(line);
            let galley = ui.fonts_mut(|f| f.layout_job(job));

            // chords: measure the x offset of the character at `pos` by laying out just
            // that prefix, then paint the chord label in a reserved row just above the lyric line
            if let Some(chords) = &line.chords {
                let chord_row_y = cursor_y;
                cursor_y += 18.0; // reserve a row for chord labels above this line
                for chord in chords {
                    let x_offset = match prefix_job(line, chord.pos.max(0) as usize) {
                        Some(job) => ui.fonts_mut(|f| f.layout_job(job)).rect.width(),
                        None => 0.0,
                    };
                    let chord_pos = Pos2::new(rect.left() + 10.0 + x_offset, chord_row_y);
                    clip.text(
                        chord_pos,
                        egui::Align2::LEFT_TOP,
                        &chord.key,
                        FontId::monospace(14.0),
                        Color32::from_rgb(0x4a, 0xd9, 0xff),
                    );
                }
            }

            clip.galley(
                Pos2::new(rect.left() + 10.0, cursor_y),
                galley.clone(),
                Color32::WHITE,
            );
            cursor_y += galley.rect.height() + 10.0;
        }

        ui.allocate_rect(rect, Sense::hover()); // reserve layout space
    }
}

fn main() -> eframe::Result<()> {
    eframe::run_native(
        "FreeShow rich-text bake-off",
        eframe::NativeOptions::default(),
        Box::new(|_cc| Ok(Box::new(BakeoffApp::default()))),
    )
}

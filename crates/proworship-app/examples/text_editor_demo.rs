//! Task #08 demo: real interactive inline rich-text editing - click to place a cursor,
//! drag/shift-click to select a range, type to insert, Backspace/Delete/Enter, and a
//! toolbar that applies bold/underline/color to the current selection. Exercises
//! `proworship_app::text_editor::TextEditor` (interaction) backed by
//! `proworship_model::text_edit` (the ported, unit-tested TextRun-splitting semantics) on a
//! real `Item`, following the same schema-faithful-but-hand-authored convention as the
//! Phase 0 `rich_text_bakeoff.rs` example.

use eframe::egui;
use proworship_app::text_editor::TextEditor;
use proworship_model::{Item, Line, StyleChange, TextRun};

fn run(value: &str, style: &str) -> TextRun {
    TextRun {
        value: value.to_string(),
        style: style.to_string(),
        custom_type: None,
        source_dynamic_key: None,
    }
}

fn demo_item() -> Item {
    Item {
        id: Some("demo".into()),
        link_id: None,
        lines: Some(vec![
            Line {
                align: String::new(),
                text: vec![
                    run(
                        "Hallelujah, ",
                        "font-size:48px;font-weight:bold;color:#f525d2;",
                    ),
                    run("praise the One who set me free", "font-size:48px;"),
                ],
                chords: None,
            },
            Line {
                align: String::new(),
                text: vec![run(
                    "Hallelujah, death has lost its grip on me",
                    "font-size:48px;",
                )],
                chords: None,
            },
        ]),
        list: None,
        text_fit: None,
        auto_font_size: None,
        style: String::new(),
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

struct App {
    item: Item,
    editor: TextEditor,
}

impl Default for App {
    fn default() -> Self {
        Self {
            item: demo_item(),
            editor: TextEditor::new(),
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        ui.heading("Task #08: inline rich-text editing");
        ui.label("Click to place the cursor, drag to select, type to insert, Backspace/Delete/Enter work. Toolbar applies to the current selection.");
        ui.separator();

        ui.horizontal(|ui| {
            if ui.button("Bold").clicked() {
                self.editor.apply_style(
                    &mut self.item,
                    StyleChange::KeyValue {
                        key: "font-weight",
                        value: Some("bold"),
                    },
                );
            }
            if ui.button("Underline").clicked() {
                self.editor.apply_style(
                    &mut self.item,
                    StyleChange::KeyValue {
                        key: "text-decoration",
                        value: Some("underline"),
                    },
                );
            }
            if ui.button("Red").clicked() {
                self.editor.apply_style(
                    &mut self.item,
                    StyleChange::KeyValue {
                        key: "color",
                        value: Some("#ff3b30"),
                    },
                );
            }
            if ui.button("Clear formatting").clicked() {
                self.editor
                    .apply_style(&mut self.item, StyleChange::Replace("font-size:48px;"));
            }
            ui.label(if self.editor.has_selection() {
                "(selection active)"
            } else {
                "(no selection - toolbar is a no-op)"
            });
        });
        ui.separator();

        let rect = ui.available_rect_before_wrap();
        egui::Frame::new()
            .fill(egui::Color32::from_black_alpha(200))
            .show(ui, |ui| {
                ui.set_min_size(rect.size());
                self.editor.show(ui, rect, &mut self.item);
            });
    }
}

fn main() -> eframe::Result<()> {
    eframe::run_native(
        "FreeShow text editor demo (task #08)",
        eframe::NativeOptions::default(),
        Box::new(|_cc| Ok(Box::new(App::default()))),
    )
}

//! Live slide, text and box controls for the slide editor. Text content is edited on
//! the canvas. The scope switch applies supported styles to matching song text boxes.

use eframe::egui;
use egui::{Color32, DragValue};
use proworship_model::{
    add_style_string, apply_style_to_selection, Item, LineSelection, StyleChange,
};
use proworship_styles::{declaration, parse_font_size_px, parse_hex_color};

use crate::editbox::{item_box, NATIVE_SIZE};
use crate::slide_editor::{
    apply_item_style, apply_line_alignment, apply_run_style, fmt_px, is_media_like,
    is_slide_background, is_text_box, merge_geometry_from, ApplyScope, SongEdit, SongStyleChange,
};

/// What the Inspector did this frame.
#[derive(Debug, Default)]
pub struct InspectorOutcome {
    /// Items changed (record an undo step and mark dirty).
    pub changed: bool,
    /// Changes to repeat on other slides (only when scope is `Song`).
    pub song_changes: Vec<SongStyleChange>,
    /// The user asked to enter crop mode for this item.
    pub crop: Option<usize>,
}

/// Draw the Inspector for `selected` (None = slide settings) in `ui`, editing `items` in
/// place. `text_selection` is a selection in the first line of the selected item.
/// `None` formats the whole box.
pub fn show(
    ui: &mut egui::Ui,
    items: &mut [Item],
    selected: Option<usize>,
    text_selection: Option<LineSelection>,
    scope: &mut ApplyScope,
) -> InspectorOutcome {
    show_with_selection(
        ui,
        items,
        selected,
        text_selection
            .map(|range| [Some(range)])
            .as_ref()
            .map(|ranges| ranges.as_slice()),
        scope,
        false,
    )
    .0
}

/// The canvas editor can supply the separate ranges of a multi-line selection.
pub(crate) fn show_with_selection(
    ui: &mut egui::Ui,
    items: &mut [Item],
    selected: Option<usize>,
    selection: Option<&[Option<LineSelection>]>,
    scope: &mut ApplyScope,
    cropping: bool,
) -> (InspectorOutcome, Option<[u8; 3]>) {
    let mut outcome = InspectorOutcome::default();
    ui.horizontal(|ui| {
        ui.label("Apply to");
        ui.selectable_value(scope, ApplyScope::Slide, "This slide");
        ui.selectable_value(scope, ApplyScope::Song, "Whole song");
    });
    ui.separator();

    let Some(index) =
        selected.filter(|&i| items.get(i).is_some_and(|item| !is_slide_background(item)))
    else {
        let new_background = egui::CollapsingHeader::new("Slide")
            .default_open(true)
            .show(ui, |ui| slide_section(ui, items, &mut outcome))
            .body_returned
            .flatten();
        return (outcome, new_background);
    };

    let item = &mut items[index];
    let text_box = is_text_box(item);
    let mut controls = ItemControls {
        item,
        selection,
        song: *scope == ApplyScope::Song && text_box,
        index,
        outcome: &mut outcome,
    };

    if text_box {
        egui::CollapsingHeader::new("Text")
            .default_open(true)
            .show(ui, |ui| {
                controls.text(ui);
            });
    }
    egui::CollapsingHeader::new("Box")
        .default_open(true)
        .show(ui, |ui| {
            controls.box_controls(ui);
            if is_media_like(controls.item) || controls.item.cropping.is_some() || cropping {
                ui.horizontal(|ui| {
                    let label = if cropping { "Done cropping" } else { "Crop" };
                    if ui.button(label).clicked() {
                        controls.outcome.crop = Some(index);
                    }
                    if controls.item.cropping.is_some() && ui.button("Reset crop").clicked() {
                        controls.item.cropping = None;
                        controls.outcome.changed = true;
                    }
                });
            }
        });
    (outcome, None)
}

fn slide_section(
    ui: &mut egui::Ui,
    items: &mut [Item],
    outcome: &mut InspectorOutcome,
) -> Option<[u8; 3]> {
    let background = items.iter_mut().find(|item| is_slide_background(item));
    let mut rgb = background.as_ref().map_or([0, 0, 0], |item| {
        fill_rgba(&item.style).map_or([0, 0, 0], |[r, g, b, _]| [r, g, b])
    });
    let changed = ui
        .horizontal(|ui| {
            ui.label("Background color");
            ui.color_edit_button_srgb(&mut rgb).changed()
        })
        .inner;
    ui.weak("Set background images and videos in Media.");
    if !changed {
        return None;
    }
    match background {
        Some(item) => {
            item.style = add_style_string(&item.style, "background-color", Some(&hex(rgb)));
            outcome.changed = true;
            None
        }
        None => Some(rgb),
    }
}

struct ItemControls<'a> {
    item: &'a mut Item,
    selection: Option<&'a [Option<LineSelection>]>,
    song: bool,
    index: usize,
    outcome: &'a mut InspectorOutcome,
}

impl ItemControls<'_> {
    fn record(&mut self, changed: bool, edit: SongEdit) {
        if changed {
            self.outcome.changed = true;
            if self.song {
                self.outcome.song_changes.push(SongStyleChange {
                    item_index: self.index,
                    edit,
                });
            }
        }
    }

    fn item_style(&mut self, key: &str, value: Option<&str>) {
        let changed = apply_item_style(self.item, key, value);
        self.record(
            changed,
            SongEdit::ItemStyle {
                key: key.into(),
                value: value.map(str::to_owned),
            },
        );
    }

    fn run_style(&mut self, key: &str, value: &str) {
        let changed = if let Some(selection) = self.selection {
            style_selected_runs(self.item, selection, key, value)
        } else {
            apply_run_style(self.item, key, Some(value))
        };
        self.record(
            changed,
            SongEdit::RunStyle {
                key: key.into(),
                value: Some(value.into()),
            },
        );
    }

    /// Resolve the displayed run's declaration with the same item-level inheritance
    /// as the renderer. With a selection, use the first selected run.
    fn run_value(&self, key: &str) -> Option<&str> {
        let run = self
            .item
            .lines
            .iter()
            .flatten()
            .enumerate()
            .find_map(|(index, line)| {
                let Some(selection) = self.selection else {
                    return line.text.first();
                };
                let range = selection.get(index)?.as_ref()?;
                let mut start = 0;
                line.text.iter().find(|run| {
                    let end = start + run.value.chars().count();
                    let overlaps = start < range.end && end > range.start;
                    start = end;
                    overlaps
                })
            });
        run.and_then(|run| declaration(&run.style, key))
            .or_else(|| declaration(&self.item.style, key))
    }

    fn text(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Font");
            let family = self.run_value("font-family").unwrap_or_default();
            if let Some(value) = crate::slide_fonts::picker(ui, family) {
                self.run_style("font-family", value);
            }
        });
        ui.horizontal(|ui| {
            ui.label("Size");
            let mut size = self
                .run_value("font-size")
                .and_then(|value| parse_font_size_px(&format!("font-size:{value};")))
                .unwrap_or(100.0);
            if ui
                .add(
                    DragValue::new(&mut size)
                        .range(1.0..=10000.0)
                        .clamp_existing_to_range(false)
                        .suffix(" px"),
                )
                .changed()
            {
                self.run_style("font-size", &fmt_px(size));
            }
            ui.label("Color");
            let mut rgb = self
                .run_value("color")
                .and_then(rgb_hex)
                .unwrap_or([255; 3]);
            if ui.color_edit_button_srgb(&mut rgb).changed() {
                self.run_style("color", &hex(rgb));
            }
        });
        ui.horizontal_wrapped(|ui| {
            let bold = self.run_value("font-weight").is_some_and(|weight| {
                matches!(weight, "bold" | "bolder") || weight.parse::<u16>().is_ok_and(|n| n >= 600)
            });
            if ui.selectable_label(bold, "Bold").clicked() {
                self.run_style("font-weight", if bold { "normal" } else { "bold" });
            }
            let italic = matches!(self.run_value("font-style"), Some("italic" | "oblique"));
            if ui.selectable_label(italic, "Italic").clicked() {
                self.run_style("font-style", if italic { "normal" } else { "italic" });
            }
            let underline = self
                .run_value("text-decoration-line")
                .or_else(|| self.run_value("text-decoration"))
                .is_some_and(|s| s.split_whitespace().any(|s| s == "underline"));
            if ui.selectable_label(underline, "Underline").clicked() {
                self.run_style(
                    "text-decoration-line",
                    if underline { "none" } else { "underline" },
                );
            }
        });

        ui.horizontal_wrapped(|ui| {
            ui.label("Align");
            let align = self
                .item
                .lines
                .as_ref()
                .and_then(|lines| lines.first())
                .map_or("", |line| {
                    declaration(&line.align, "text-align").unwrap_or(line.align.trim())
                });
            let active = match align {
                "left" | "start" => "left",
                "right" | "end" => "right",
                "justify" => "justify",
                _ => "center",
            };
            for (label, value) in [("Left", "left"), ("Center", "center"), ("Right", "right")] {
                if ui.selectable_label(active == value, label).clicked() {
                    let style = format!("text-align:{value};");
                    let changed = apply_line_alignment(self.item, &style);
                    self.record(changed, SongEdit::LineAlign(style));
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Vertical");
            let align = self.item.align.as_deref().unwrap_or_default();
            let active = match declaration(align, "align-items").unwrap_or(align.trim()) {
                "start" | "top" | "flex-start" => "flex-start",
                "end" | "bottom" | "flex-end" => "flex-end",
                _ => "center",
            };
            for (label, value) in [
                ("Top", "flex-start"),
                ("Middle", "center"),
                ("Bottom", "flex-end"),
            ] {
                if ui.selectable_label(active == value, label).clicked() && active != value {
                    self.item_style("align-items", Some(value));
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("Line spacing");
            let size = self
                .run_value("font-size")
                .and_then(px)
                .filter(|size| *size > 0.0)
                .unwrap_or(100.0);
            let mut spacing = self
                .run_value("line-height")
                .and_then(|value| {
                    px(value)
                        .map(|height| height / size)
                        .or_else(|| value.parse().ok())
                })
                .unwrap_or(1.2);
            if ui
                .add(
                    DragValue::new(&mut spacing)
                        .speed(0.02)
                        .range(0.1..=10.0)
                        .clamp_existing_to_range(false)
                        .max_decimals(0)
                        .suffix("×"),
                )
                .changed()
            {
                self.run_style("line-height", &spacing.to_string());
            }
        });
        ui.horizontal(|ui| {
            ui.label("Letter spacing");
            let size = self
                .run_value("font-size")
                .and_then(px)
                .filter(|size| *size > 0.0)
                .unwrap_or(100.0);
            let mut spacing = self
                .run_value("letter-spacing")
                .and_then(|value| {
                    px(value)
                        .map(|pixels| pixels / size)
                        .or_else(|| value.strip_suffix("em")?.trim().parse().ok())
                })
                .unwrap_or(0.0);
            if ui
                .add(
                    DragValue::new(&mut spacing)
                        .speed(0.01)
                        .range(-2.0..=2.0)
                        .clamp_existing_to_range(false)
                        .max_decimals(0)
                        .suffix(" em"),
                )
                .changed()
            {
                self.run_style("letter-spacing", &format!("{spacing}em"));
            }
        });
        ui.horizontal(|ui| {
            let shadow = declaration(&self.item.style, "text-shadow").and_then(shadow_parts);
            let mut enabled = shadow.is_some();
            let (x, y, mut color) = shadow.unwrap_or(("4px", "4px", [0, 0, 0]));
            let toggle_changed = ui.checkbox(&mut enabled, "Shadow").changed();
            let color_changed = enabled && ui.color_edit_button_srgb(&mut color).changed();
            if toggle_changed || color_changed {
                let value = enabled.then(|| format!("{x} {y} {}", hex(color)));
                self.item_style("text-shadow", value.as_deref());
            }
        });
    }

    fn box_controls(&mut self, ui: &mut egui::Ui) {
        let before = item_box(self.item);
        let mut geometry = before.clone();
        let (w, h) = (NATIVE_SIZE.x as f64, NATIVE_SIZE.y as f64);
        egui::ComboBox::from_id_salt("box_preset")
            .selected_text("Size preset")
            .show_ui(ui, |ui| {
                for (label, rect) in [
                    ("Full screen", [0.0, 0.0, w, h]),
                    ("Lower third", [0.0, h * 2.0 / 3.0, w, h / 3.0]),
                    ("Centered", [w / 4.0, h / 4.0, w / 2.0, h / 2.0]),
                    ("Top half", [0.0, 0.0, w, h / 2.0]),
                    ("Bottom half", [0.0, h / 2.0, w, h / 2.0]),
                ] {
                    if ui.selectable_label(false, label).clicked() {
                        [geometry.left, geometry.top, geometry.width, geometry.height] = rect;
                    }
                }
            });
        egui::Grid::new("geometry").num_columns(4).show(ui, |ui| {
            ui.label("X");
            ui.add(DragValue::new(&mut geometry.left).max_decimals(0));
            ui.label("Y");
            ui.add(DragValue::new(&mut geometry.top).max_decimals(0));
            ui.end_row();
            ui.label("W");
            ui.add(
                DragValue::new(&mut geometry.width)
                    .range(1.0..=w * 4.0)
                    .clamp_existing_to_range(false)
                    .max_decimals(0),
            );
            ui.label("H");
            ui.add(
                DragValue::new(&mut geometry.height)
                    .range(1.0..=h * 4.0)
                    .clamp_existing_to_range(false)
                    .max_decimals(0),
            );
            ui.end_row();
        });
        let style = merge_geometry_from(&self.item.style, &before, &geometry);
        if style != self.item.style {
            for key in ["left", "top", "width", "height"] {
                let new = declaration(&style, key);
                let changed = new != declaration(&self.item.style, key);
                self.record(
                    changed,
                    SongEdit::ItemStyle {
                        key: key.into(),
                        value: new.map(str::to_owned),
                    },
                );
            }
            self.item.style = style;
        }

        // The text scene paints fills for text and filled rectangles. Media uses its
        // own compositor path and has no CSS fill, corner or padding controls.
        if matches!(
            self.item.item_type,
            None | Some(proworship_model::ItemType::Text)
        ) && !is_media_like(self.item)
        {
            ui.horizontal(|ui| {
                let [r, g, b, alpha] = fill_rgba(&self.item.style).unwrap_or([0; 4]);
                let mut rgb = [r, g, b];
                let mut opacity = f64::from(alpha) * 100.0 / 255.0;
                ui.label("Fill");
                let color_changed = ui.color_edit_button_srgb(&mut rgb).changed();
                ui.label("Opacity");
                let opacity_changed = ui
                    .add(
                        DragValue::new(&mut opacity)
                            .range(0.0..=100.0)
                            .clamp_existing_to_range(false)
                            .max_decimals(0)
                            .suffix("%"),
                    )
                    .changed();
                if color_changed || opacity_changed {
                    if color_changed && !opacity_changed && alpha == 0 {
                        opacity = 100.0;
                    }
                    let value = format!(
                        "{}{:02x}",
                        hex(rgb),
                        (opacity * 255.0 / 100.0).round() as u8
                    );
                    self.item_style("background-color", Some(&value));
                }
            });
            self.box_pixels(ui, "Corner radius", "border-radius");
            if is_text_box(self.item) {
                self.box_pixels(ui, "Padding", "padding");
            }
        }
    }

    fn box_pixels(&mut self, ui: &mut egui::Ui, label: &str, key: &str) {
        ui.horizontal(|ui| {
            ui.label(label);
            let mut value = declaration(&self.item.style, key)
                .and_then(|value| value.split_whitespace().next().and_then(px))
                .unwrap_or(0.0);
            if ui
                .add(
                    DragValue::new(&mut value)
                        .range(0.0..=10000.0)
                        .clamp_existing_to_range(false)
                        .suffix(" px"),
                )
                .changed()
            {
                self.item_style(key, Some(&fmt_px(value)));
            }
        });
    }
}

/// Style each affected run independently. The model split operation preserves run
/// metadata, but its combine pass joins neighboring runs based on style alone.
fn style_selected_runs(
    item: &mut Item,
    ranges: &[Option<LineSelection>],
    key: &str,
    value: &str,
) -> bool {
    let Some(lines) = &mut item.lines else {
        return false;
    };
    let mut scratch = Item::text("");
    let scratch_line = &mut scratch.lines.as_mut().expect("text item")[0];
    scratch_line.text.clear();
    let mut changed = false;
    for (line, range) in lines.iter_mut().zip(ranges) {
        let Some(range) = range else { continue };
        let mut offset = 0;
        let mut runs = Vec::new();
        for run in line.text.drain(..) {
            let len = run.value.chars().count();
            let start = range.start.saturating_sub(offset).min(len);
            let end = range.end.saturating_sub(offset).min(len);
            offset += len;
            if start >= end || declaration(&run.style, key) == Some(value) {
                runs.push(run);
                continue;
            }
            scratch.lines.as_mut().expect("text item")[0].text.push(run);
            apply_style_to_selection(
                &mut scratch,
                &[Some(LineSelection { start, end })],
                &StyleChange::KeyValue {
                    key,
                    value: Some(value),
                },
            );
            runs.append(&mut scratch.lines.as_mut().expect("text item")[0].text);
            changed = true;
        }
        line.text = runs;
    }
    changed
}

fn shadow_parts(value: &str) -> Option<(&str, &str, [u8; 3])> {
    let mut tokens = value.split_whitespace();
    let x = tokens.next()?;
    let y = tokens.next()?;
    px(x).or_else(|| x.parse().ok()).filter(|v| v.is_finite())?;
    px(y).or_else(|| y.parse().ok()).filter(|v| v.is_finite())?;
    let color = rgb_hex(tokens.next()?)?;
    tokens.next().is_none().then_some((x, y, color))
}

fn rgb_hex(value: &str) -> Option<[u8; 3]> {
    if !value.is_ascii() || !value.starts_with('#') {
        return None;
    }
    parse_hex_color(&format!("color:{value}"))
}

pub(crate) fn fill_rgba(style: &str) -> Option<[u8; 4]> {
    let value =
        declaration(style, "background-color").or_else(|| declaration(style, "background"))?;
    if let Some(hex) = value.strip_prefix('#').filter(|hex| hex.len() == 8) {
        return u32::from_str_radix(hex, 16).ok().map(u32::to_be_bytes);
    }
    let [r, g, b] = if value.eq_ignore_ascii_case("black") {
        [0; 3]
    } else {
        rgb_hex(value)?
    };
    Some([r, g, b, 255])
}

pub(crate) fn fill_color(style: &str) -> Option<Color32> {
    let [r, g, b, a] = fill_rgba(style)?;
    Some(Color32::from_rgba_unmultiplied(r, g, b, a))
}

pub(crate) fn px(value: &str) -> Option<f64> {
    if value == "0" {
        return Some(0.0);
    }
    value.strip_suffix("px")?.trim().parse().ok()
}

fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_styles_only_the_requested_ranges_and_keeps_run_metadata() {
        let mut item = Item::text("abcd");
        let lines = item.lines.as_mut().unwrap();
        lines[0].text[0].source_dynamic_key = Some("first".into());
        let mut second = lines[0].clone();
        second.text[0].value = "efgh".into();
        second.text[0].source_dynamic_key = Some("second".into());
        lines.push(second);
        let selection = [
            Some(LineSelection { start: 2, end: 4 }),
            Some(LineSelection { start: 0, end: 2 }),
        ];

        assert!(style_selected_runs(
            &mut item,
            &selection,
            "font-weight",
            "bold"
        ));
        let lines = item.lines.as_ref().unwrap();
        let runs: Vec<_> = lines
            .iter()
            .flat_map(|line| &line.text)
            .map(|run| {
                (
                    run.value.as_str(),
                    run.style.as_str(),
                    run.source_dynamic_key.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            runs,
            [
                ("ab", "", Some("first")),
                ("cd", "font-weight:bold;", Some("first")),
                ("ef", "font-weight:bold;", Some("second")),
                ("gh", "", Some("second")),
            ]
        );
        assert!(!style_selected_runs(
            &mut item,
            &selection,
            "font-weight",
            "bold"
        ));
    }
}

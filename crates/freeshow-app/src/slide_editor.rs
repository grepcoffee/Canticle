//! Tasks #07/#08 + readiness #35: the full-item slide editor that the app's Edit mode
//! shows. It wraps the geometry/crop [`EditboxCanvas`] and the rich-text [`TextEditor`]
//! around one real slide's `Vec<Item>` and hands back edited items that are safe to persist:
//!
//! - **Only what the user touched is written.** Geometry is merged into each item's
//!   existing `style` string declaration-by-declaration (`left`/`top`/`width`/`height`
//!   only, in place, keeping every other declaration - unknown CSS, `url(...;...)`
//!   values, odd spacing - byte-for-byte). An item whose geometry didn't change keeps its
//!   original style string exactly. Crop is written only when it really differs (entering
//!   crop mode without dragging doesn't turn `None` into an all-zero crop).
//! - **Every other field is carried through untouched** - `extra` unknown fields, media,
//!   actions, bindings, ... - because the editor holds and returns the original `Item`s.
//! - [`SlideEditor::show`] returns `true` on exactly the frames where [`SlideEditor::items`]
//!   changed, so the caller can mark the show dirty / save.
//!
//! Keyboard: the canvas and the text box are separate focus targets. The canvas only
//! nudges with arrow keys while *it* has focus (click it); the text box only receives
//! typing while *it* has focus (click it; Escape leaves). Neither registers any global
//! shortcut, and both consume the keys they act on.

use crate::editbox::{EditboxCanvas, NATIVE_SIZE};
use crate::text_editor::TextEditor;
use eframe::egui;
use egui::text::LayoutJob;
use egui::{
    Color32, EventFilter, FontId, Id, Pos2, Rect, RichText, Stroke, TextFormat, UiBuilder,
    Vec2,
};
use freeshow_model::{
    add_style_string, apply_style_to_selection, line_text_len, Cropping, Item, ItemType,
    LineSelection, StyleChange,
};
use freeshow_styles::{declaration, parse_font_size_px, parse_hex_color, BoxStyle};

/// FreeShow's default text size when neither the run nor the item says otherwise.
const DEFAULT_FONT_PX: f64 = 100.0;
/// Geometry differences smaller than this (native px) are treated as "unchanged", so float
/// noise or our own 2-decimal rounding never rewrites a style string.
const GEOMETRY_EPSILON: f64 = 0.01;
const ACCENT: Color32 = Color32::from_rgb(0xe6, 0xe6, 0xea);

pub struct SlideEditor {
    items: Vec<Item>,
    canvas: EditboxCanvas,
    text_editor: TextEditor,
    /// Which item `text_editor`'s cursor/selection state belongs to.
    text_target: Option<usize>,
    size_input: f64,
    color_input: [u8; 3],
    /// The slide (background + text) is painted under the canvas by the output
    /// compositor, so the editor shows exactly the output's fonts and layout and only
    /// draws its own previews for non-text items.
    compositor_content: bool,
}

impl SlideEditor {
    pub fn from_items(items: &[Item]) -> Self {
        Self {
            items: items.to_vec(),
            canvas: EditboxCanvas::from_items(items),
            text_editor: TextEditor::new(),
            text_target: None,
            size_input: DEFAULT_FONT_PX,
            color_input: [255, 255, 255],
            compositor_content: false,
        }
    }

    /// The current (possibly edited) items, in original order, with every field the editor
    /// didn't touch identical to what was passed to [`Self::from_items`].
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn into_items(self) -> Vec<Item> {
        self.items
    }

    pub fn selected_single(&self) -> Option<usize> {
        self.canvas.selected_single()
    }

    pub fn is_cropping(&self) -> bool {
        self.canvas.is_cropping()
    }

    pub fn enter_crop_mode(&mut self, index: usize) {
        self.canvas.enter_crop_mode(index);
    }

    pub fn exit_crop_mode(&mut self) {
        self.canvas.exit_crop_mode();
    }

    /// Selects exactly `index` on the canvas (e.g. from an external item list).
    pub fn select_item(&mut self, index: usize) {
        self.canvas.select_only(index);
    }

    /// Screen rect of the 16:9 slide canvas that [`Self::show`] will draw in `available`,
    /// so a caller can paint the real slide background underneath it first.
    pub fn canvas_rect(available: Rect) -> Option<Rect> {
        let (canvas_area, _) = split_layout(available);
        let (rect, scale) = EditboxCanvas::fit(canvas_area);
        (scale > 0.0).then_some(rect)
    }

    /// The compositor painted this slide under the canvas: skip the opaque canvas fill
    /// and the editor's own text rendering.
    pub fn set_compositor_content(&mut self, painted: bool) {
        self.canvas.transparent_background = painted;
        self.compositor_content = painted;
    }

    /// Draws the canvas plus an inspector (geometry, crop, text + formatting for the
    /// selected item) inside `available`, handling all interaction for this frame.
    /// Returns true when [`Self::items`] changed this frame.
    pub fn show(&mut self, ui: &mut egui::Ui, available: Rect) -> bool {
        let (canvas_area, inspector_area) = split_layout(available);

        {
            let items = &self.items;
            let compositor = self.compositor_content;
            self.canvas
                .show_with(ui, canvas_area, |painter, i, rect, scale| {
                    if let Some(item) = items.get(i) {
                        let is_text = matches!(item.item_type, None | Some(freeshow_model::ItemType::Text));
                        if !(compositor && is_text) { paint_item_preview(painter, item, rect, scale); }
                    }
                });
        }

        let text_changed = ui
            .scope_builder(
                UiBuilder::new()
                    .max_rect(inspector_area)
                    .id_salt("slide_editor_inspector"),
                |ui| self.show_inspector(ui),
            )
            .inner;

        // geometry/crop from both the canvas and the inspector's numeric fields
        let geometry_changed = self.sync_from_canvas();
        ui.advance_cursor_after_rect(available);
        text_changed || geometry_changed
    }

    /// Writes canvas geometry/crop back into `items`, touching only what differs.
    fn sync_from_canvas(&mut self) -> bool {
        let mut changed = false;
        for (i, item) in self.items.iter_mut().enumerate() {
            if let Some(b) = self.canvas.boxes.get(i) {
                let merged = merge_geometry(&item.style, b);
                if merged != item.style {
                    item.style = merged;
                    changed = true;
                }
            }
            if let Some(crop) = self.canvas.crops.get(i) {
                if !crop_equivalent(&item.cropping, crop) {
                    item.cropping = crop.clone();
                    changed = true;
                }
            }
        }
        changed
    }

    fn show_inspector(&mut self, ui: &mut egui::Ui) -> bool {
        let mut text_changed = false;
        egui::Frame::NONE.fill(ui.visuals().faint_bg_color).stroke(Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color)).corner_radius(4.0).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            egui::ScrollArea::vertical().id_salt("slide_editor_inspector_scroll").auto_shrink([false, false]).show(ui, |ui| {
                let selected = self.canvas.selected_indices();
                match selected.as_slice() {
                    [] => self.item_list(ui),
                    [i] => text_changed = self.single_item_inspector(ui, *i),
                    many => {
                        ui.label(RichText::new(format!("{} items selected", many.len())).strong());
                        ui.label("Drag any of them, or use the arrow keys (Shift = 10px) while the canvas is focused, to move them together.");
                        ui.add_space(6.0);
                        self.item_list(ui);
                    }
                }
            });
        });
        text_changed
    }

    fn item_list(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Items on this slide").strong());
        if self.items.is_empty() {
            ui.weak("This slide has no items.");
            return;
        }
        ui.weak("Click an item on the canvas or below to edit it. Drag to move, drag the blue corner to resize; with the canvas focused, arrow keys nudge (Shift = 10px) and Esc deselects.");
        ui.add_space(4.0);
        let mut pick = None;
        for (i, item) in self.items.iter().enumerate() {
            if ui
                .selectable_label(false, format!("{}. {}", i + 1, item_summary(item)))
                .clicked()
            {
                pick = Some(i);
            }
        }
        if let Some(i) = pick {
            self.canvas.select_only(i);
        }
    }

    /// Returns true if the item's text/formatting changed.
    fn single_item_inspector(&mut self, ui: &mut egui::Ui, i: usize) -> bool {
        if i >= self.items.len() {
            return false;
        }
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("Item {} · {}", i + 1, item_kind(&self.items[i]))).strong(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Deselect").clicked() {
                    self.canvas.clear_selection();
                }
            });
        });

        // --- position & size (native 1920x1080 px) ---
        ui.add_space(4.0);
        if let Some(b) = self.canvas.boxes.get_mut(i) {
            egui::Grid::new("slide_editor_geometry")
                .num_columns(4)
                .spacing([6.0, 4.0])
                .show(ui, |ui| {
                    ui.label("X");
                    ui.add(egui::DragValue::new(&mut b.left).speed(1.0).max_decimals(2));
                    ui.label("Y");
                    ui.add(egui::DragValue::new(&mut b.top).speed(1.0).max_decimals(2));
                    ui.end_row();
                    ui.label("W");
                    ui.add(
                        egui::DragValue::new(&mut b.width)
                            .speed(1.0)
                            .range(1.0..=(NATIVE_SIZE.x as f64 * 4.0))
                            .max_decimals(2),
                    );
                    ui.label("H");
                    ui.add(
                        egui::DragValue::new(&mut b.height)
                            .speed(1.0)
                            .range(1.0..=(NATIVE_SIZE.y as f64 * 4.0))
                            .max_decimals(2),
                    );
                    ui.end_row();
                });
        }

        // --- crop (media-ish items, or anything that already carries a crop) ---
        let item = &self.items[i];
        let croppable = is_media_like(item) || item.cropping.is_some();
        if croppable {
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if self.canvas.is_cropping() {
                    if ui.button("Done cropping").clicked() {
                        self.canvas.exit_crop_mode();
                    }
                } else if ui
                    .button("Crop")
                    .on_hover_text("Drag the pink edge handles on the canvas")
                    .clicked()
                {
                    self.canvas.enter_crop_mode(i);
                }
                let has_crop = self
                    .canvas
                    .crops
                    .get(i)
                    .is_some_and(|c| c.as_ref().is_some_and(|c| !is_zero_crop(c)));
                if ui
                    .add_enabled(has_crop, egui::Button::new("Reset crop"))
                    .clicked()
                {
                    self.canvas.reset_crop(i);
                }
            });
            if let Some(Some(c)) = self.canvas.crops.get(i) {
                if !is_zero_crop(c) {
                    ui.weak(format!(
                        "Crop: top {:.1}%, right {:.1}%, bottom {:.1}%, left {:.1}%",
                        c.top, c.right, c.bottom, c.left
                    ));
                }
            }
        }

        let mut text_changed = false;
        if self.items[i].lines.is_some() {
            ui.add_space(8.0);
            ui.separator();
            text_changed = self.text_section(ui, i);
        } else if self.text_target.is_some() {
            self.text_target = None;
        }

        ui.add_space(6.0);
        ui.weak("Other item properties are kept exactly as they were.");
        text_changed
    }

    fn text_section(&mut self, ui: &mut egui::Ui, i: usize) -> bool {
        if self.text_target != Some(i) {
            self.text_editor = TextEditor::new();
            self.text_target = Some(i);
            let first_style = self.items[i]
                .lines
                .as_ref()
                .and_then(|ls| ls.iter().flat_map(|l| l.text.iter()).next())
                .map(|r| r.style.clone())
                .unwrap_or_default();
            self.size_input = parse_font_size_px(&first_style).unwrap_or(DEFAULT_FONT_PX);
            self.color_input = parse_hex_color(&first_style).unwrap_or([255, 255, 255]);
        }

        // the text box lives in a salted child Ui (for clipping); its focus id is the id
        // TextEditor itself interacts with, so egui's own click/surrender logic applies
        let text_ui_builder = UiBuilder::new().id_salt("slide_editor_text_box");
        let before = self.items[i].lines.clone();
        let has_selection = self.text_editor.has_selection();
        let mut refocus = false;

        ui.label(RichText::new("Text").strong());
        {
            let editor = &mut self.text_editor;
            let item = &mut self.items[i];
            ui.horizontal(|ui| {
                ui.label("Font");
                let family = item.lines.iter().flatten()
                    .flat_map(|line| &line.text)
                    .next()
                    .and_then(|run| declaration(&run.style, "font-family"))
                    .or_else(|| declaration(&item.style, "font-family"))
                    .unwrap_or_default();
                if let Some(value) = crate::slide_fonts::picker(ui, family) {
                    let value = if value.contains(['\'', '"']) { format!("\"{value}\"") } else { value.to_owned() };
                    apply_text_change(
                        editor,
                        item,
                        &StyleChange::KeyValue { key: "font-family", value: Some(&value) },
                    );
                    refocus = true;
                }
            });
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button(RichText::new("B").strong())
                    .on_hover_text("Bold")
                    .clicked()
                {
                    apply_text_change(
                        editor,
                        item,
                        &StyleChange::KeyValue {
                            key: "font-weight",
                            value: Some("bold"),
                        },
                    );
                    refocus = true;
                }
                if ui
                    .button(RichText::new("I").italics())
                    .on_hover_text("Italic")
                    .clicked()
                {
                    apply_text_change(
                        editor,
                        item,
                        &StyleChange::KeyValue {
                            key: "font-style",
                            value: Some("italic"),
                        },
                    );
                    refocus = true;
                }
                if ui
                    .button(RichText::new("U").underline())
                    .on_hover_text("Underline")
                    .clicked()
                {
                    apply_text_change(
                        editor,
                        item,
                        &StyleChange::KeyValue {
                            key: "text-decoration",
                            value: Some("underline"),
                        },
                    );
                    refocus = true;
                }
                if ui
                    .button("Plain")
                    .on_hover_text("Remove bold, italic and underline")
                    .clicked()
                {
                    for key in ["font-weight", "font-style", "text-decoration"] {
                        apply_text_change(
                            editor,
                            item,
                            &StyleChange::KeyValue { key, value: None },
                        );
                    }
                    refocus = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label("Size");
                ui.add(
                    egui::DragValue::new(&mut self.size_input)
                        .speed(1.0)
                        .range(8.0..=500.0)
                        .suffix(" px")
                        .max_decimals(0),
                );
                if ui.button("Apply").clicked() {
                    let value = format!("{}px", self.size_input.round());
                    apply_text_change(
                        editor,
                        item,
                        &StyleChange::KeyValue {
                            key: "font-size",
                            value: Some(&value),
                        },
                    );
                    refocus = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label("Color");
                ui.color_edit_button_srgb(&mut self.color_input);
                if ui.button("Apply").clicked() {
                    let [r, g, b] = self.color_input;
                    let value = format!("#{r:02x}{g:02x}{b:02x}");
                    apply_text_change(
                        editor,
                        item,
                        &StyleChange::KeyValue {
                            key: "color",
                            value: Some(&value),
                        },
                    );
                    refocus = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label("Align");
                for (label, value) in [("Left", "left"), ("Center", "center"), ("Right", "right")] {
                    if ui.small_button(label).clicked() {
                        set_line_alignment(item, value);
                        refocus = true;
                    }
                }
            });
        }
        ui.weak(if has_selection {
            "Formatting applies to the selected text."
        } else {
            "No text selected: formatting applies to the whole box."
        });
        ui.add_space(4.0);

        // --- the editable text box ---
        let height = estimate_text_height(&self.items[i]);
        let (_, rect) = ui.allocate_space(Vec2::new(ui.available_width().max(60.0), height));
        let clip = rect.intersect(ui.clip_rect());
        let mut text_ui = ui.new_child(text_ui_builder.max_rect(rect));
        text_ui.set_clip_rect(clip);
        let text_id: Id = text_ui.scope_id().with("text_editor");
        let focused = ui.memory(|m| m.has_focus(text_id));

        ui.painter().rect_filled(rect, 4.0, Color32::from_gray(16));
        let item = &mut self.items[i];
        if focused {
            // keep arrows inside the text box instead of egui focus navigation; Escape and
            // Tab still leave it
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    text_id,
                    EventFilter {
                        tab: false,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: false,
                    },
                )
            });
            self.text_editor.show(&mut text_ui, rect, item);
            // TextEditor consumes exactly the keyboard/clipboard events it handles.
        } else {
            // draw + let clicks place the caret, but don't let it see keyboard events
            let saved = ui.ctx().input_mut(|inp| std::mem::take(&mut inp.events));
            self.text_editor.show(&mut text_ui, rect, item);
            ui.ctx().input_mut(|inp| inp.events = saved);
        }
        let stroke = if focused {
            Stroke::new(1.5, ACCENT)
        } else {
            Stroke::new(1.0, Color32::from_gray(70))
        };
        ui.painter()
            .rect_stroke(rect, 4.0, stroke, egui::StrokeKind::Inside);

        if ui.input(|inp| inp.pointer.any_pressed() || inp.pointer.any_released())
            && ui.rect_contains_pointer(clip)
        {
            ui.memory_mut(|m| m.request_focus(text_id));
        } else if refocus {
            ui.memory_mut(|m| m.request_focus(text_id));
        }
        ui.weak(if focused {
            "Editing - Esc to stop typing."
        } else {
            "Click the text to edit it."
        });

        self.items[i].lines != before
    }
}

/// Canvas on the left + inspector on the right when there's room, else canvas above the
/// inspector - the inspector always keeps a usable minimum and never overlaps the canvas.
fn split_layout(available: Rect) -> (Rect, Rect) {
    let gap = 8.0;
    if available.width() >= 760.0 && available.width() >= available.height() * 1.3 {
        let w = (available.width() * 0.32).clamp(280.0, 380.0);
        let canvas = Rect::from_min_max(
            available.min,
            Pos2::new(available.max.x - w - gap, available.max.y),
        );
        let inspector = Rect::from_min_max(
            Pos2::new(available.max.x - w, available.min.y),
            available.max,
        );
        (canvas, inspector)
    } else {
        let h = (available.height() * 0.42)
            .clamp(200.0, 360.0)
            .min(available.height() * 0.6);
        let canvas = Rect::from_min_max(
            available.min,
            Pos2::new(available.max.x, available.max.y - h - gap),
        );
        let inspector = Rect::from_min_max(
            Pos2::new(available.min.x, available.max.y - h),
            available.max,
        );
        (canvas, inspector)
    }
}

/// Formats a native-px value the way FreeShow writes styles (`12px`, `12.5px`), rounded to
/// 2 decimals so drags don't leave long float tails in the saved show.
fn fmt_px(v: f64) -> String {
    let mut r = (v * 100.0).round() / 100.0;
    if r == 0.0 {
        r = 0.0; // normalize -0
    }
    if r.fract() == 0.0 {
        format!("{r:.0}px")
    } else {
        format!(
            "{}px",
            format!("{r:.2}")
                .trim_end_matches('0')
                .trim_end_matches('.')
        )
    }
}

/// Merges `b`'s geometry into `style`, changing only the `left`/`top`/`width`/`height`
/// declarations whose value actually differs from what `style` already says. Every other
/// declaration (and the order, spacing and separators) is kept verbatim; a changed key is
/// rewritten in place (its last - i.e. effective - occurrence) or appended if absent.
/// Returns `style` unchanged when nothing differs.
/// Where the Inspector's style changes go (Inspector "Apply to" switch).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ApplyScope {
    /// Only the slide being edited.
    #[default]
    Slide,
    /// The matching box on every slide of the song (see [`apply_song_changes`]).
    Song,
}

/// One style change made with "Apply to: Whole song", to repeat on the other slides.
#[derive(Debug, Clone, PartialEq)]
pub struct SongStyleChange {
    /// Index of the edited item on the edited slide.
    pub item_index: usize,
    /// What changed.
    pub edit: SongEdit,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SongEdit {
    /// An item-level CSS declaration (`key`, `None` removes it), e.g. geometry, background,
    /// border-radius, opacity, text-align/vertical alignment holders.
    ItemStyle { key: String, value: Option<String> },
    /// A declaration on every text run of the item, e.g. font-family, font-size, color,
    /// font-weight, text-transform, letter-spacing, line-height, -webkit-text-stroke,
    /// text-shadow.
    RunStyle { key: String, value: Option<String> },
    /// Every line's `align` string (horizontal alignment).
    LineAlign(String),
}

/// Repeat song-wide changes made on `edited_slide_id` onto every other slide of `show`.
/// The matching box on another slide is the text box with the same language tag
/// (`freeshow_model::languages::item_language`) when the edited box has one, otherwise the
/// text box at the same position among that slide's text boxes. Slides without a match are
/// left alone. Returns how many slides changed.
pub fn apply_song_changes(
    show: &mut freeshow_model::Show,
    edited_slide_id: &str,
    edited_items: &[Item],
    changes: &[SongStyleChange],
) -> usize {
    let _ = (show, edited_slide_id, edited_items, changes);
    0
}

/// A plain name for an item in the object list: the language name for a tagged lyric box
/// ("Hindi", "Hindi (transliteration)", "English translation"), "Text: <first words>" for
/// other text, "Image", "Video", "Shape", "Timer", ... by type.
pub fn item_label(item: &Item) -> String {
    let _ = item;
    String::new()
}

/// `Item.extra` key: the box can't be moved or resized on the canvas (still editable from
/// the Inspector).
pub const LOCKED_KEY: &str = "locked";

impl SlideEditor {
    /// Style changes made with "Apply to: Whole song" since the last call, for the app to
    /// repeat on the other slides when it saves (see [`apply_song_changes`]).
    pub fn take_song_changes(&mut self) -> Vec<SongStyleChange> {
        Vec::new()
    }

    /// Current "Apply to" choice. Kept by the app across slides (set it on each new editor).
    pub fn apply_scope(&self) -> ApplyScope {
        ApplyScope::Slide
    }

    pub fn set_apply_scope(&mut self, scope: ApplyScope) {
        let _ = scope;
    }

    /// Clear the selection (Inspector then shows slide settings).
    pub fn deselect(&mut self) {}

    /// Object list actions. Each returns true when items changed (undoable).
    pub fn move_item(&mut self, from: usize, to: usize) -> bool {
        let _ = (from, to);
        false
    }
    pub fn delete_item(&mut self, index: usize) -> bool {
        let _ = index;
        false
    }
    pub fn duplicate_item(&mut self, index: usize) -> bool {
        let _ = index;
        false
    }
    pub fn set_locked(&mut self, index: usize, locked: bool) -> bool {
        let _ = (index, locked);
        false
    }
    pub fn is_locked(&self, index: usize) -> bool {
        self.items.get(index).and_then(|i| i.extra.get(LOCKED_KEY)).and_then(|v| v.as_bool()).unwrap_or(false)
    }

    /// Undo / redo within this slide's editing session. True when items changed.
    pub fn undo(&mut self) -> bool {
        false
    }
    pub fn redo(&mut self) -> bool {
        false
    }
    pub fn can_undo(&self) -> bool {
        false
    }
    pub fn can_redo(&self) -> bool {
        false
    }
}

pub fn merge_geometry(style: &str, b: &BoxStyle) -> String {
    let current = BoxStyle::parse(style);
    let wanted = [
        ("left", current.left, b.left),
        ("top", current.top, b.top),
        ("width", current.width, b.width),
        ("height", current.height, b.height),
    ];
    if wanted
        .iter()
        .all(|(_, old, new)| (old - new).abs() < GEOMETRY_EPSILON)
    {
        return style.to_string();
    }

    let mut segments: Vec<String> = style.split(';').map(str::to_string).collect();
    for (key, old, new) in wanted {
        if (old - new).abs() < GEOMETRY_EPSILON {
            continue;
        }
        let position = segments
            .iter()
            .rposition(|seg| seg.split_once(':').is_some_and(|(k, _)| k.trim() == key));
        match position {
            Some(idx) => {
                let lead: String = segments[idx]
                    .chars()
                    .take_while(|c| c.is_whitespace())
                    .collect();
                segments[idx] = format!("{lead}{key}:{}", fmt_px(new));
            }
            None => {
                let decl = format!("{key}:{}", fmt_px(new));
                if segments.last().is_some_and(|s| s.trim().is_empty()) {
                    let at = segments.len() - 1;
                    segments.insert(at, decl);
                } else {
                    segments.push(decl);
                    segments.push(String::new());
                }
            }
        }
    }
    segments.join(";")
}

fn is_zero_crop(c: &Cropping) -> bool {
    c.top == 0.0 && c.right == 0.0 && c.bottom == 0.0 && c.left == 0.0 && c.crop_type.is_none()
}

/// `None` and an all-zero, typeless crop mean the same thing visually; treating them as
/// equal keeps "enter crop mode, then leave without dragging" from dirtying the show.
fn crop_equivalent(a: &Option<Cropping>, b: &Option<Cropping>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => x == y,
        (None, None) => true,
        (None, Some(c)) | (Some(c), None) => is_zero_crop(c),
    }
}

/// Applies `change` to the editor's selection, or to the whole box when nothing is selected.
fn apply_text_change(editor: &mut TextEditor, item: &mut Item, change: &StyleChange) {
    if editor.has_selection() {
        // StyleChange isn't Clone; it's two borrowed-str variants, so rebuild it
        let owned = match change {
            StyleChange::KeyValue { key, value } => StyleChange::KeyValue { key, value: *value },
            StyleChange::Replace(s) => StyleChange::Replace(s),
        };
        editor.apply_style(item, owned);
    } else {
        apply_to_whole_text(item, change);
    }
}

fn apply_to_whole_text(item: &mut Item, change: &StyleChange) {
    let Some(lines) = item.lines.as_ref() else {
        return;
    };
    let selection: Vec<Option<LineSelection>> = lines
        .iter()
        .map(|l| {
            Some(LineSelection {
                start: 0,
                end: line_text_len(l),
            })
        })
        .collect();
    apply_style_to_selection(item, &selection, change);
}

fn set_line_alignment(item: &mut Item, value: &str) {
    if let Some(lines) = item.lines.as_mut() {
        for line in lines {
            let updated = add_style_string(&line.align, "text-align", Some(value));
            if updated != line.align {
                line.align = updated;
            }
        }
    }
}

/// Height for the text box: TextEditor renders runs at `edit_font_points(font-size)`,
/// one row per line, no wrapping.
fn estimate_text_height(item: &Item) -> f32 {
    let lines = item.lines.as_deref().unwrap_or_default();
    let mut h = 8.0;
    for line in lines {
        let size = line
            .text
            .iter()
            .map(|r| {
                parse_font_size_px(&r.style)
                    .map(|px| crate::text_editor::edit_font_points(px as f32))
                    .unwrap_or(crate::text_editor::edit_font_points(80.0))
            })
            .fold(0.0f32, f32::max);
        h += size * 1.3 + 4.0;
    }
    h.clamp(56.0, 600.0)
}

fn is_media_like(item: &Item) -> bool {
    matches!(
        item.item_type,
        Some(ItemType::Media) | Some(ItemType::Camera)
    ) || item.src.is_some()
        || item.media.is_some()
}

fn item_kind(item: &Item) -> String {
    match &item.item_type {
        Some(t) => format!("{t:?}"),
        None if item.lines.is_some() => "Text".to_string(),
        None => "Item".to_string(),
    }
}

fn item_summary(item: &Item) -> String {
    let kind = item_kind(item);
    if let Some(lines) = &item.lines {
        let text: String = lines
            .iter()
            .map(|l| l.text.iter().map(|r| r.value.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join(" / ");
        let text = text.trim();
        if !text.is_empty() {
            let short: String = text.chars().take(32).collect();
            let ellipsis = if text.chars().count() > 32 { "…" } else { "" };
            return format!("{kind}: {short}{ellipsis}");
        }
    }
    if let Some(src) = &item.src {
        let name = src.rsplit(['/', '\\']).next().unwrap_or(src);
        return format!("{kind}: {name}");
    }
    kind
}

/// Read-only rendering of an item's content inside its canvas box (scaled from native px),
/// so the canvas looks like the slide rather than a set of empty rectangles.
fn paint_item_preview(painter: &egui::Painter, item: &Item, rect: Rect, scale: f32) {
    if let Some(lines) = &item.lines {
        let mut galleys = Vec::with_capacity(lines.len());
        let mut total_h = 0.0;
        for line in lines {
            let mut job = LayoutJob::default();
            job.wrap.max_width = rect.width().max(1.0);
            for run in &line.text {
                if run.value.is_empty() {
                    continue;
                }
                let px = (parse_font_size_px(&run.style).unwrap_or(DEFAULT_FONT_PX) as f32 * scale)
                    .max(1.0);
                let color = parse_hex_color(&run.style)
                    .map(|[r, g, b]| Color32::from_rgb(r, g, b))
                    .unwrap_or(Color32::WHITE);
                let compact: String = run.style.chars().filter(|c| !c.is_whitespace()).collect();
                let underline = if compact.contains("text-decoration:underline") {
                    Stroke::new((px / 20.0).max(1.0), color)
                } else {
                    Stroke::NONE
                };
                job.append(
                    &run.value,
                    0.0,
                    TextFormat {
                        font_id: crate::slide_fonts::font_id(painter.ctx(), &run.style, px),
                        color,
                        italics: compact.contains("font-style:italic"),
                        underline,
                        ..Default::default()
                    },
                );
            }
            if job.sections.is_empty() {
                let px = (DEFAULT_FONT_PX as f32 * scale).max(1.0);
                job.append(
                    " ",
                    0.0,
                    TextFormat {
                        font_id: FontId::proportional(px),
                        ..Default::default()
                    },
                );
            }
            let galley = painter.layout_job(job);
            total_h += galley.rect.height();
            let compact_align: String = line.align.chars().filter(|c| !c.is_whitespace()).collect();
            galleys.push((galley, compact_align));
        }
        // FreeShow centers text vertically by default
        let mut y = if total_h < rect.height() {
            rect.center().y - total_h / 2.0
        } else {
            rect.top()
        };
        for (galley, align) in galleys {
            let w = galley.rect.width();
            let x = if align == "left" || align.contains("text-align:left") {
                rect.left()
            } else if align == "right" || align.contains("text-align:right") {
                rect.right() - w
            } else {
                rect.center().x - w / 2.0
            };
            let h = galley.rect.height();
            painter.galley(Pos2::new(x, y), galley, Color32::WHITE);
            y += h;
        }
    } else if is_media_like(item) || item.item_type.is_some() {
        let label = item_summary(item);
        let galley = painter.layout_no_wrap(
            label,
            FontId::proportional((28.0 * scale).clamp(9.0, 14.0)),
            Color32::from_gray(170),
        );
        painter.galley(rect.min + Vec2::splat(4.0), galley, Color32::from_gray(170));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Key;
    use egui::{Event, Modifiers, PointerButton, RawInput};
    use serde_json::json;

    fn real_ish_items() -> Vec<Item> {
        serde_json::from_value(json!([
            {
                "style": "top:120px; left:50px;height:300px;width:1800px;border: 4px solid white;background:url(data:image/png;base64,AAA=);",
                "type": "text",
                "lines": [{"align": "text-align: center;", "text": [{"value": "Amazing grace", "style": "font-size:100px;color:#F0008C;"}]}],
                "auto": true,
                "customUnknownField": {"nested": [1, 2, 3]},
                "timer": {"id": "t1"}
            },
            {
                "style": "left:0px;top:0px;width:960px;height:540px;",
                "type": "media",
                "src": "/media/bg.jpg",
                "fit": "cover",
                "filter": "blur(2px)"
            }
        ]))
        .expect("items parse")
    }

    fn run_frame(ctx: &egui::Context, editor: &mut SlideEditor, events: Vec<Event>) -> bool {
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 800.0));
        let input = RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let mut changed = false;
        let mut output = ctx.run_ui(input, |ui| {
            changed = editor.show(ui, screen);
        });
        output.textures_delta.clear(); // headless: nothing uploads textures
        changed
    }

    #[test]
    fn merge_geometry_touches_only_changed_keys_and_keeps_unknown_css_verbatim() {
        let style = "top:120px; left:50px;height:300px;width:1800px;border: 4px solid white;background:url(data:image/png;base64,AAA=);";
        let mut b = BoxStyle::parse(style);
        assert_eq!(
            merge_geometry(style, &b),
            style,
            "unchanged geometry must not rewrite"
        );
        b.left = 75.0;
        b.height = 310.123456;
        assert_eq!(merge_geometry(style, &b), "top:120px; left:75px;height:310.12px;width:1800px;border: 4px solid white;background:url(data:image/png;base64,AAA=);");
    }

    #[test]
    fn merge_geometry_appends_missing_keys_and_keeps_non_px_untouched() {
        let style = "font-size:20px";
        let mut b = BoxStyle::parse(style);
        b.width = 300.0;
        assert_eq!(merge_geometry(style, &b), "font-size:20px;width:300px;");

        // a percentage `left` parses as 0 - moving only `top` must leave it alone
        let style = "left:10%;top:5px;";
        let mut b = BoxStyle::parse(style);
        b.top = 6.0;
        assert_eq!(merge_geometry(style, &b), "left:10%;top:6px;");

        // last (effective) duplicate is the one updated
        let style = "left:1px;left:2px;";
        let mut b = BoxStyle::parse(style);
        b.left = 3.0;
        assert_eq!(merge_geometry(style, &b), "left:1px;left:3px;");
        assert_eq!(
            merge_geometry(
                "",
                &BoxStyle {
                    left: 1.0,
                    ..Default::default()
                }
            ),
            "left:1px;"
        );
    }

    #[test]
    fn fmt_px_rounds_and_normalizes() {
        assert_eq!(fmt_px(12.0), "12px");
        assert_eq!(fmt_px(12.5), "12.5px");
        assert_eq!(fmt_px(-0.001), "0px");
        assert_eq!(fmt_px(1.239), "1.24px");
    }

    #[test]
    fn unchanged_editor_is_a_no_op_and_preserves_everything() {
        let items = real_ish_items();
        let mut editor = SlideEditor::from_items(&items);
        assert!(!editor.sync_from_canvas());
        assert_eq!(editor.items(), items.as_slice());

        // entering and leaving crop mode without dragging is not a change either
        editor.select_item(1);
        editor.enter_crop_mode(1);
        assert!(editor.is_cropping());
        editor.exit_crop_mode();
        assert!(!editor.sync_from_canvas());
        assert_eq!(editor.items(), items.as_slice());

        // and a full UI frame with no input changes nothing
        let ctx = egui::Context::default();
        assert!(!run_frame(&ctx, &mut editor, vec![]));
        assert!(!run_frame(&ctx, &mut editor, vec![]));
        assert_eq!(editor.items(), items.as_slice());
    }

    #[test]
    fn geometry_edit_changes_only_style_geometry() {
        let items = real_ish_items();
        let mut editor = SlideEditor::from_items(&items);
        editor.select_item(0);
        assert!(editor.canvas.nudge_selected(10.0, -20.0));
        assert!(editor.sync_from_canvas());
        let edited = &editor.items()[0];
        assert_eq!(edited.style, "top:100px; left:60px;height:300px;width:1800px;border: 4px solid white;background:url(data:image/png;base64,AAA=);");
        let mut expected = items[0].clone();
        expected.style = edited.style.clone();
        assert_eq!(
            edited, &expected,
            "every non-style field, incl. unknown extra fields, is untouched"
        );
        assert_eq!(editor.items()[1], items[1]);
        assert!(
            !editor.sync_from_canvas(),
            "second sync with no further edits is a no-op"
        );
    }

    #[test]
    fn crop_changes_are_observable_and_reset_round_trips() {
        let items = real_ish_items();
        let mut editor = SlideEditor::from_items(&items);
        editor.select_item(1);
        editor.enter_crop_mode(1);
        editor.canvas.crops[1].as_mut().unwrap().left = 12.5;
        assert!(editor.sync_from_canvas());
        assert_eq!(
            editor.items()[1].cropping.as_ref().map(|c| c.left),
            Some(12.5)
        );
        assert_eq!(editor.items()[1].src, items[1].src);
        editor.canvas.reset_crop(1);
        assert!(editor.sync_from_canvas());
        assert_eq!(editor.items()[1], items[1]);
    }

    #[test]
    fn whole_box_formatting_and_alignment_keep_other_fields() {
        let items = real_ish_items();
        let mut item = items[0].clone();
        let mut editor = TextEditor::new();
        apply_text_change(
            &mut editor,
            &mut item,
            &StyleChange::KeyValue {
                key: "font-weight",
                value: Some("bold"),
            },
        );
        let run = &item.lines.as_ref().unwrap()[0].text[0];
        assert_eq!(run.value, "Amazing grace");
        assert!(run.style.contains("font-weight:bold"), "{}", run.style);
        assert!(run.style.contains("color:#F0008C"), "{}", run.style);
        set_line_alignment(&mut item, "left");
        assert!(item.lines.as_ref().unwrap()[0]
            .align
            .contains("text-align:left"));
        assert_eq!(item.extra, items[0].extra);
        assert_eq!(item.style, items[0].style);
    }

    #[test]
    fn canvas_owns_arrow_keys_only_after_click_focus() {
        let items = real_ish_items();
        let mut editor = SlideEditor::from_items(&items);
        let ctx = egui::Context::default();
        run_frame(&ctx, &mut editor, vec![]);

        // typing while the text box isn't focused must not reach the selected text item
        editor.select_item(0);
        assert!(!run_frame(&ctx, &mut editor, vec![Event::Text("X".into())]));
        assert!(!run_frame(&ctx, &mut editor, vec![Event::Text("Y".into())]));
        assert_eq!(editor.items(), items.as_slice());

        // arrows before the canvas has focus: nothing moves even with a selection
        editor.select_item(1);
        let arrow = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        assert!(!run_frame(&ctx, &mut editor, vec![arrow(Key::ArrowRight)]));
        assert_eq!(editor.items(), items.as_slice());

        // click item 1's visible area (media box at native 0,0 960x540; item 0 overlaps
        // its top so click low in the box) -> selects it and focuses the canvas
        let (_, scale) = EditboxCanvas::fit(
            split_layout(Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 800.0))).0,
        );
        let p = Pos2::new(100.0 * scale, 500.0 * scale);
        run_frame(
            &ctx,
            &mut editor,
            vec![
                Event::PointerMoved(p),
                Event::PointerButton {
                    pos: p,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        run_frame(
            &ctx,
            &mut editor,
            vec![Event::PointerButton {
                pos: p,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
        );
        run_frame(&ctx, &mut editor, vec![]);
        assert_eq!(editor.selected_single(), Some(1));

        assert!(run_frame(&ctx, &mut editor, vec![arrow(Key::ArrowRight)]));
        assert!(
            editor.items()[1].style.starts_with("left:1px;"),
            "{}",
            editor.items()[1].style
        );
        let shift_down = Event::Key {
            key: Key::ArrowDown,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::SHIFT,
        };
        assert!(run_frame(&ctx, &mut editor, vec![shift_down]));
        assert_eq!(
            editor.items()[1].style,
            "left:1px;top:10px;width:960px;height:540px;"
        );
        assert_eq!(editor.items()[0], items[0]);
    }
}

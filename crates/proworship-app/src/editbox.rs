//! Phase 1 tasks #07 (drag/resize/snap) and #09 (image cropping) - a reusable Editbox
//! canvas operating on real `proworship_model::Item`s via `proworship_styles::BoxStyle` and
//! the crop math in `proworship_styles::crop`.
//!
//! The canvas only owns geometry (`boxes`) and crop (`crops`) state. Writing those back
//! into real items - without clobbering the rest of each item's style string or any
//! other field - is [`crate::slide_editor::SlideEditor`]'s job.
//!
//! Keyboard: the canvas is a focusable widget. Clicking anywhere on it (empty space,
//! an item, a handle) gives it keyboard focus; only while it has focus do arrow keys
//! nudge the selection (Shift = 10px), Cmd/Ctrl+A select every box and Escape leave
//! crop mode / clear the selection. Handled keys are consumed so nothing else in the
//! frame reacts to them, and nothing is read while another widget (e.g. a text field)
//! has focus.

use eframe::egui;
use egui::{Color32, EventFilter, Id, Key, Modifiers, Pos2, Rect, Sense, Stroke, Vec2};
use proworship_model::{Cropping, Item};
use proworship_styles::{crop_visible_rect, declaration, drag_crop_edge, BoxStyle, CropEdge};

use crate::slide_editor::{is_slide_background, LOCKED_KEY};
use std::collections::HashSet;

/// FreeShow's conventional default output resolution - every real sample style string
/// surveyed this session fits within this, and there's no per-show override in play yet
/// (Slide.settings.resolution exists in the model but wasn't present in any real sample).
pub const NATIVE_SIZE: Vec2 = Vec2::new(1920.0, 1080.0);
const SNAP_THRESHOLD: f32 = 6.0; // native-space pixels
pub(crate) const ACCENT: Color32 = Color32::from_rgb(0xa1, 0xa1, 0xa6);
const HANDLE: Color32 = Color32::from_rgb(0xff, 0xff, 0xff);

pub struct EditboxCanvas {
    pub boxes: Vec<BoxStyle>,
    pub crops: Vec<Option<Cropping>>,
    selected: HashSet<usize>,
    drag_active: Option<usize>,
    locked: HashSet<usize>,
    background: Option<usize>,
    pub(crate) double_clicked: Option<(usize, Pos2)>,
    pub(crate) editing_text: bool,
    resize_active: Option<usize>,
    marquee_start: Option<Pos2>,
    /// Which box (if any) is showing crop handles instead of the move/resize handle -
    /// entered explicitly via `enter_crop_mode`, since it only makes sense for exactly
    /// one selected (media) item at a time.
    crop_mode: Option<usize>,
    crop_drag_active: Option<CropEdge>,
    /// The caller already painted the slide background under the canvas.
    pub transparent_background: bool,
}

fn zero_crop() -> Cropping {
    Cropping {
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
        left: 0.0,
        crop_type: None,
    }
}

/// Use the same missing-size defaults as the slide renderer for legacy text boxes.
pub(crate) fn item_box(item: &Item) -> BoxStyle {
    let mut geometry = BoxStyle::parse(&item.style);
    if matches!(
        item.item_type,
        None | Some(proworship_model::ItemType::Text)
    ) {
        if declaration(&item.style, "width").is_none() {
            geometry.width = NATIVE_SIZE.x as f64;
        }
        if declaration(&item.style, "height").is_none() {
            geometry.height = NATIVE_SIZE.y as f64;
        }
    }
    geometry
}

pub(crate) fn screen_box(geometry: &BoxStyle, canvas: Rect, scale: f32) -> Rect {
    Rect::from_min_size(
        canvas.min + Vec2::new(geometry.left as f32, geometry.top as f32) * scale,
        Vec2::new(
            geometry.width.max(0.0) as f32,
            geometry.height.max(0.0) as f32,
        ) * scale,
    )
}

impl EditboxCanvas {
    pub fn from_items(items: &[Item]) -> Self {
        Self {
            boxes: items.iter().map(item_box).collect(),
            crops: items.iter().map(|i| i.cropping.clone()).collect(),
            selected: HashSet::new(),
            drag_active: None,
            locked: items
                .iter()
                .enumerate()
                .filter(|(_, item)| {
                    item.extra
                        .get(LOCKED_KEY)
                        .and_then(serde_json::Value::as_bool)
                        == Some(true)
                })
                .map(|(i, _)| i)
                .collect(),
            background: items.iter().position(is_slide_background),
            double_clicked: None,
            editing_text: false,
            resize_active: None,
            marquee_start: None,
            crop_mode: None,
            crop_drag_active: None,
            transparent_background: false,
        }
    }

    /// Full rewrite of every box's style (FreeShow `key:value;` form). Kept for callers
    /// that only care about geometry; [`crate::slide_editor::SlideEditor`] instead merges
    /// geometry into each item's existing style so untouched declarations survive verbatim.
    pub fn to_style_strings(&self) -> Vec<String> {
        self.boxes.iter().map(|b| b.to_style_string()).collect()
    }

    /// The 16:9 canvas rect (top-left anchored in `available`) and native->screen scale.
    pub fn fit(available: Rect) -> (Rect, f32) {
        let scale = (available.width() / NATIVE_SIZE.x)
            .min(available.height() / NATIVE_SIZE.y)
            .max(0.0);
        (
            Rect::from_min_size(available.min, NATIVE_SIZE * scale),
            scale,
        )
    }

    pub(crate) fn focus_id(ui: &egui::Ui) -> Id {
        ui.scope_id().with("editbox_canvas_bg")
    }

    /// Enters crop mode for `index` if it's the sole current selection; no-op otherwise
    /// (cropping is inherently a single-item operation).
    pub fn enter_crop_mode(&mut self, index: usize) {
        if index < self.crops.len() && self.selected.len() == 1 && self.selected.contains(&index) {
            self.crop_mode = Some(index);
            self.crops[index].get_or_insert_with(zero_crop);
        }
    }

    pub fn exit_crop_mode(&mut self) {
        self.crop_mode = None;
        self.crop_drag_active = None;
    }

    pub fn is_cropping(&self) -> bool {
        self.crop_mode.is_some()
    }

    /// Clears an item's crop entirely (and leaves crop mode if it was that item).
    pub fn reset_crop(&mut self, index: usize) {
        if let Some(c) = self.crops.get_mut(index) {
            *c = None;
        }
        if self.crop_mode == Some(index) {
            self.exit_crop_mode();
        }
    }

    /// `Some(index)` only when exactly one item is selected - the only time "crop this"
    /// is a well-defined action - `None` otherwise.
    pub fn selected_single(&self) -> Option<usize> {
        (self.selected.len() == 1).then(|| *self.selected.iter().next().unwrap())
    }

    /// Every selected index, ascending.
    pub fn selected_indices(&self) -> Vec<usize> {
        let mut v: Vec<usize> = self.selected.iter().copied().collect();
        v.sort_unstable();
        v
    }

    /// Replaces the selection with exactly `index` (ignored if out of range).
    pub fn select_only(&mut self, index: usize) {
        if index < self.boxes.len() {
            self.selected = HashSet::from([index]);
            if self.crop_mode.is_some_and(|c| c != index) {
                self.exit_crop_mode();
            }
        }
    }

    /// Deselects everything (and leaves crop mode).
    pub fn clear_selection(&mut self) {
        self.selected.clear();
        self.exit_crop_mode();
    }

    /// Nudges every selected box by `(dx, dy)` native pixels. Returns true if anything moved.
    pub fn nudge_selected(&mut self, dx: f64, dy: f64) -> bool {
        if (dx == 0.0 && dy == 0.0) || self.selected.is_empty() || self.crop_mode.is_some() {
            return false;
        }
        let mut changed = false;
        for &sel in self.selected.difference(&self.locked) {
            if self.background == Some(sel) {
                continue;
            }
            if let Some(b) = self.boxes.get_mut(sel) {
                b.left += dx;
                b.top += dy;
                changed = true;
            }
        }
        changed
    }

    /// Draws the canvas (scaled to fit `available`) and handles all interaction for one
    /// frame. Returns true if any box moved/resized/was cropped this frame.
    pub fn show(&mut self, ui: &mut egui::Ui, available: Rect) -> bool {
        self.show_with(ui, available, |_, _, _, _| {})
    }

    /// Like [`Self::show`], but calls `paint_content(painter, index, box_screen_rect, scale)`
    /// for every box after the canvas background and before outlines/handles, with the
    /// painter already clipped to the box - so a caller can render item content (text,
    /// media placeholders) underneath the editing chrome.
    pub fn show_with(
        &mut self,
        ui: &mut egui::Ui,
        available: Rect,
        mut paint_content: impl FnMut(&egui::Painter, usize, Rect, f32),
    ) -> bool {
        self.double_clicked = None;
        let (canvas_rect, scale) = Self::fit(available);
        if scale <= 0.0 {
            return false;
        }
        let focus_id = Self::focus_id(ui);

        // owned (not borrowed from `ui`) specifically so later `ui.interact(...)` calls
        // in this function (which need `&mut ui`) don't conflict with painter usage
        let painter = ui.painter().with_clip_rect(canvas_rect);
        if !self.transparent_background {
            painter.rect_filled(canvas_rect, 2.0, Color32::from_black_alpha(200));
        }
        painter.rect_stroke(
            canvas_rect,
            2.0,
            Stroke::new(1.0, Color32::from_gray(90)),
            egui::StrokeKind::Inside,
        );

        let mut changed = false;
        let box_rects: Vec<Rect> = self
            .boxes
            .iter()
            .map(|b| screen_box(b, canvas_rect, scale))
            .collect();

        for (i, rect) in box_rects.iter().enumerate() {
            let clip = rect.intersect(canvas_rect);
            if clip.is_positive() {
                paint_content(&painter.with_clip_rect(clip), i, *rect, scale);
            }
        }

        // --- background: click-drag on empty canvas = rubber-band select ---
        let canvas_response = ui.interact(canvas_rect, focus_id, Sense::click_and_drag());
        if canvas_response.drag_started() && self.resize_active.is_none() {
            self.marquee_start = canvas_response.interact_pointer_pos();
        }
        if let (Some(start), Some(cur)) =
            (self.marquee_start, canvas_response.interact_pointer_pos())
        {
            let marquee = Rect::from_two_pos(start, cur);
            painter.rect_filled(
                marquee,
                0.0,
                Color32::from_rgba_unmultiplied(0x4a, 0xd9, 0xff, 30),
            );
            painter.rect_stroke(
                marquee,
                0.0,
                Stroke::new(1.0, ACCENT),
                egui::StrokeKind::Outside,
            );
        }
        if canvas_response.drag_stopped() {
            if let (Some(start), Some(cur)) =
                (self.marquee_start, canvas_response.interact_pointer_pos())
            {
                let marquee = Rect::from_two_pos(start, cur);
                self.selected = box_rects
                    .iter()
                    .enumerate()
                    .filter(|(i, r)| self.background != Some(*i) && marquee.intersects(**r))
                    .map(|(i, _)| i)
                    .collect();
            }
            self.marquee_start = None;
        }
        if canvas_response.clicked() {
            self.selected.clear();
        }

        // --- each box: draggable body, resize handle when it's the sole selection ---
        for (i, rect) in box_rects.iter().enumerate() {
            if self.background == Some(i) {
                continue;
            }
            let locked = self.locked.contains(&i);
            let is_selected = self.selected.contains(&i);
            // Over the real slide, tints would change its colours (a selected full-slide
            // background turned parchment green), so only outlines and handles are drawn.
            if !self.transparent_background {
                let fill = if is_selected {
                    Color32::from_rgba_unmultiplied(0x4a, 0xd9, 0xff, 30)
                } else {
                    Color32::from_rgba_unmultiplied(255, 255, 255, 8)
                };
                painter.rect_filled(*rect, 2.0, fill);
            }
            let border = if is_selected {
                ACCENT
            } else {
                Color32::from_gray(140)
            };
            painter.rect_stroke(
                *rect,
                2.0,
                Stroke::new(if is_selected { 2.0 } else { 1.0 }, border),
                egui::StrokeKind::Outside,
            );

            if self.crop_mode == Some(i) {
                changed |= self.show_crop_handles(ui, *rect, i, scale);
                continue;
            }

            let body = ui.interact(
                rect.intersect(canvas_rect),
                ui.scope_id().with(("editbox_item", i)),
                if locked {
                    Sense::click()
                } else {
                    Sense::click_and_drag()
                },
            );
            if body.clicked() {
                if ui.input(|inp| inp.modifiers.shift) {
                    if !self.selected.insert(i) {
                        self.selected.remove(&i);
                    }
                } else {
                    self.selected = HashSet::from([i]);
                }
            }
            if body.double_clicked() {
                if let Some(pos) = body.interact_pointer_pos() {
                    self.double_clicked = Some((i, pos));
                    self.select_only(i);
                }
            }
            if body.drag_started() {
                // dragging an unselected box selects it first (like every design tool),
                // instead of silently doing nothing
                if !self.selected.contains(&i) {
                    self.selected = HashSet::from([i]);
                }
                self.drag_active = Some(i);
            }
            if self.drag_active == Some(i) && body.dragged() {
                let delta_native = body.drag_delta() / scale;
                if delta_native != Vec2::ZERO {
                    for &sel in self.selected.difference(&self.locked) {
                        self.boxes[sel].left += delta_native.x as f64;
                        self.boxes[sel].top += delta_native.y as f64;
                    }
                    changed = true;
                }
            }
            if body.drag_stopped() && self.drag_active == Some(i) {
                self.drag_active = None;
            }

            if !locked && self.selected.contains(&i) && self.selected.len() == 1 {
                let handle_size = 10.0;
                let handle_rect = Rect::from_min_size(
                    rect.right_bottom() - Vec2::splat(handle_size),
                    Vec2::splat(handle_size),
                );
                painter.rect_filled(handle_rect, 2.0, HANDLE);
                let handle = ui.interact(
                    handle_rect.intersect(canvas_rect),
                    ui.scope_id().with(("editbox_resize", i)),
                    Sense::click_and_drag(),
                );
                if handle.drag_started() {
                    self.resize_active = Some(i);
                }
                if self.resize_active == Some(i) && handle.dragged() {
                    let delta_native = handle.drag_delta() / scale;
                    if delta_native != Vec2::ZERO {
                        self.boxes[i].width =
                            (self.boxes[i].width + delta_native.x as f64).max(20.0);
                        self.boxes[i].height =
                            (self.boxes[i].height + delta_native.y as f64).max(20.0);
                        changed = true;
                    }
                }
                if handle.drag_stopped() {
                    self.resize_active = None;
                }
            }
        }

        // leaving the cropped item's selection (clicking elsewhere) ends crop mode
        if let Some(c) = self.crop_mode {
            if !(self.selected.len() == 1 && self.selected.contains(&c)) {
                self.exit_crop_mode();
            }
        }

        // --- snapping guides: compare the primary dragged/resized box's edges/center
        // against every other box's edges/center and the canvas center, in native space ---
        if let Some(active) = self.resize_active.or(self.drag_active) {
            changed |= self.snap_and_draw_guides(active, canvas_rect, scale, &painter);
        }

        // --- keyboard focus: any press on the canvas (background, item or handle) focuses it ---
        if !self.editing_text
            && ui.input(|i| i.pointer.any_pressed() || i.pointer.any_released())
            && ui.rect_contains_pointer(canvas_rect)
        {
            ui.memory_mut(|m| m.request_focus(focus_id));
        }
        if !self.editing_text && ui.memory(|m| m.has_focus(focus_id)) {
            // keep arrows/escape for ourselves instead of egui's focus navigation; Tab
            // still moves focus away normally
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    focus_id,
                    EventFilter {
                        tab: false,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                    },
                )
            });
            painter.rect_stroke(
                canvas_rect.shrink(1.0),
                2.0,
                Stroke::new(1.0, ACCENT.gamma_multiply(0.6)),
                egui::StrokeKind::Inside,
            );
            changed |= self.handle_keyboard(ui, focus_id);
        }

        changed
    }

    /// Only called while the canvas has keyboard focus. Consumes exactly the keys it acts on.
    fn handle_keyboard(&mut self, ui: &mut egui::Ui, focus_id: Id) -> bool {
        let can_nudge = !self.selected.is_empty() && self.crop_mode.is_none();
        let box_count = self.boxes.len();
        let (dx, dy, select_all, escape) = ui.input_mut(|i| {
            let mut dx = 0.0f64;
            let mut dy = 0.0f64;
            if can_nudge {
                // most specific (Shift) first: consume_key ignores extra Shift otherwise
                for (key, sx, sy) in [
                    (Key::ArrowLeft, -1.0, 0.0),
                    (Key::ArrowRight, 1.0, 0.0),
                    (Key::ArrowUp, 0.0, -1.0),
                    (Key::ArrowDown, 0.0, 1.0),
                ] {
                    let big = i.count_and_consume_key(Modifiers::SHIFT, key) as f64 * 10.0;
                    let small = i.count_and_consume_key(Modifiers::NONE, key) as f64;
                    dx += sx * (big + small);
                    dy += sy * (big + small);
                }
            }
            let select_all = box_count > 0 && i.consume_key(Modifiers::COMMAND, Key::A);
            let escape = i.consume_key(Modifiers::NONE, Key::Escape);
            (dx, dy, select_all, escape)
        });

        if select_all {
            self.exit_crop_mode();
            self.selected = (0..box_count)
                .filter(|i| self.background != Some(*i))
                .collect();
        }
        if escape {
            if self.crop_mode.is_some() {
                self.exit_crop_mode();
            } else if !self.selected.is_empty() {
                self.selected.clear();
            } else {
                ui.memory_mut(|m| m.surrender_focus(focus_id));
            }
        }
        self.nudge_selected(dx, dy)
    }

    /// Draws the dimmed cropped-out region plus 4 draggable edge handles at the current
    /// visible-rect boundary (via `proworship_styles::crop`), and applies any drag directly
    /// to the item's real `Cropping` percentages. Returns true if the crop changed.
    fn show_crop_handles(&mut self, ui: &mut egui::Ui, rect: Rect, i: usize, scale: f32) -> bool {
        let b = &self.boxes[i];
        let crop = self.crops[i].get_or_insert_with(zero_crop);
        let (vx, vy, vw, vh) = crop_visible_rect(b.width, b.height, crop);
        let visible_rect = Rect::from_min_size(
            rect.min + Vec2::new(vx as f32, vy as f32) * scale,
            Vec2::new(vw as f32, vh as f32) * scale,
        );

        // dim only the cropped-out strips around the visible rect - fetched fresh (not
        // passed in) since this method also needs `&mut ui` for `interact`, and
        // egui::Painter is a cheap context handle, not a long-lived borrow
        let painter = ui.painter().clone();
        let dim = Color32::from_black_alpha(160);
        painter.rect_filled(
            Rect::from_min_max(rect.min, Pos2::new(rect.max.x, visible_rect.min.y)),
            0.0,
            dim,
        );
        painter.rect_filled(
            Rect::from_min_max(Pos2::new(rect.min.x, visible_rect.max.y), rect.max),
            0.0,
            dim,
        );
        painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(rect.min.x, visible_rect.min.y),
                Pos2::new(visible_rect.min.x, visible_rect.max.y),
            ),
            0.0,
            dim,
        );
        painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(visible_rect.max.x, visible_rect.min.y),
                Pos2::new(rect.max.x, visible_rect.max.y),
            ),
            0.0,
            dim,
        );
        painter.rect_stroke(
            visible_rect,
            0.0,
            Stroke::new(2.0, ACCENT),
            egui::StrokeKind::Outside,
        );

        let mut changed = false;
        let handle_len = 24.0;
        let handle_thickness = 8.0;
        let edges: [(CropEdge, Rect); 4] = [
            (
                CropEdge::Left,
                Rect::from_center_size(
                    visible_rect.left_center(),
                    Vec2::new(handle_thickness, handle_len),
                ),
            ),
            (
                CropEdge::Right,
                Rect::from_center_size(
                    visible_rect.right_center(),
                    Vec2::new(handle_thickness, handle_len),
                ),
            ),
            (
                CropEdge::Top,
                Rect::from_center_size(
                    visible_rect.center_top(),
                    Vec2::new(handle_len, handle_thickness),
                ),
            ),
            (
                CropEdge::Bottom,
                Rect::from_center_size(
                    visible_rect.center_bottom(),
                    Vec2::new(handle_len, handle_thickness),
                ),
            ),
        ];

        for (edge, handle_rect) in edges {
            painter.rect_filled(handle_rect, 2.0, HANDLE);
            let response = ui.interact(
                handle_rect,
                ui.scope_id().with(("editbox_crop", i, edge)),
                Sense::click_and_drag(),
            );
            if response.drag_started() {
                self.crop_drag_active = Some(edge);
            }
            if self.crop_drag_active == Some(edge) && response.dragged() {
                let delta = response.drag_delta() / scale;
                let delta_px = match edge {
                    CropEdge::Left | CropEdge::Right => delta.x as f64,
                    CropEdge::Top | CropEdge::Bottom => delta.y as f64,
                };
                if delta_px != 0.0 {
                    let crop = self.crops[i].as_mut().expect("initialized above");
                    drag_crop_edge(
                        crop,
                        edge,
                        delta_px,
                        self.boxes[i].width,
                        self.boxes[i].height,
                    );
                    changed = true;
                }
            }
            if response.drag_stopped() {
                self.crop_drag_active = None;
            }
        }

        changed
    }

    /// Returns true if the snap actually moved the box.
    fn snap_and_draw_guides(
        &mut self,
        active: usize,
        canvas_rect: Rect,
        scale: f32,
        painter: &egui::Painter,
    ) -> bool {
        let Some(b) = self.boxes.get(active) else {
            return false;
        };
        let (left, top, right, bottom) = (b.left, b.top, b.left + b.width, b.top + b.height);
        let (cx, cy) = (b.left + b.width / 2.0, b.top + b.height / 2.0);
        let resizing = self.resize_active == Some(active);

        let mut targets_x: Vec<f64> = vec![0.0, NATIVE_SIZE.x as f64 / 2.0, NATIVE_SIZE.x as f64];
        let mut targets_y: Vec<f64> = vec![0.0, NATIVE_SIZE.y as f64 / 2.0, NATIVE_SIZE.y as f64];
        for (i, other) in self.boxes.iter().enumerate() {
            if i == active || self.background == Some(i) {
                continue;
            }
            targets_x.extend([
                other.left,
                other.left + other.width / 2.0,
                other.left + other.width,
            ]);
            targets_y.extend([
                other.top,
                other.top + other.height / 2.0,
                other.top + other.height,
            ]);
        }

        // while resizing only the moving (right/bottom) edges snap, by changing size;
        // while moving, any edge/center snaps by shifting the whole box
        let candidates_x: Vec<f64> = if resizing {
            vec![right]
        } else {
            vec![left, cx, right]
        };
        let candidates_y: Vec<f64> = if resizing {
            vec![bottom]
        } else {
            vec![top, cy, bottom]
        };
        let guide = Stroke::new(1.0, Color32::from_rgb(0x9a, 0xa4, 0xb4));

        let mut snap_dx = None;
        'x: for candidate in candidates_x {
            for t in &targets_x {
                if (*t - candidate).abs() < SNAP_THRESHOLD as f64 {
                    snap_dx = Some(t - candidate);
                    painter.vline(
                        canvas_rect.min.x + *t as f32 * scale,
                        canvas_rect.y_range(),
                        guide,
                    );
                    break 'x;
                }
            }
        }
        let mut snap_dy = None;
        'y: for candidate in candidates_y {
            for t in &targets_y {
                if (*t - candidate).abs() < SNAP_THRESHOLD as f64 {
                    snap_dy = Some(t - candidate);
                    painter.hline(
                        canvas_rect.x_range(),
                        canvas_rect.min.y + *t as f32 * scale,
                        guide,
                    );
                    break 'y;
                }
            }
        }

        let mut moved = false;
        let movers: Vec<usize> = if resizing {
            vec![active]
        } else {
            self.selected.difference(&self.locked).copied().collect()
        };
        if let Some(dx) = snap_dx.filter(|d| *d != 0.0) {
            for i in &movers {
                if resizing {
                    self.boxes[*i].width = (self.boxes[*i].width + dx).max(20.0);
                } else {
                    self.boxes[*i].left += dx;
                }
            }
            moved = true;
        }
        if let Some(dy) = snap_dy.filter(|d| *d != 0.0) {
            for i in &movers {
                if resizing {
                    self.boxes[*i].height = (self.boxes[*i].height + dy).max(20.0);
                } else {
                    self.boxes[*i].top += dy;
                }
            }
            moved = true;
        }
        moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(style: &str) -> Item {
        Item {
            style: style.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn crop_mode_requires_single_selection_and_selection_change_is_tracked() {
        let mut c = EditboxCanvas::from_items(&[
            item("left:0px;top:0px;width:100px;height:100px;"),
            item("left:200px;top:0px;width:100px;height:100px;"),
        ]);
        c.enter_crop_mode(0);
        assert!(!c.is_cropping(), "nothing selected -> no crop mode");
        c.select_only(0);
        c.enter_crop_mode(0);
        assert!(c.is_cropping());
        assert_eq!(c.crops[0], Some(zero_crop()));
        c.select_only(1);
        assert!(!c.is_cropping(), "selecting another item leaves crop mode");
    }

    #[test]
    fn nudge_moves_only_selection_and_not_while_cropping() {
        let mut c = EditboxCanvas::from_items(&[
            item("left:10px;top:20px;width:100px;height:100px;"),
            item("left:0px;top:0px;width:50px;height:50px;"),
        ]);
        assert!(!c.nudge_selected(1.0, 0.0), "no selection -> no-op");
        c.select_only(0);
        assert!(c.nudge_selected(-10.0, 1.0));
        assert_eq!((c.boxes[0].left, c.boxes[0].top), (0.0, 21.0));
        assert_eq!((c.boxes[1].left, c.boxes[1].top), (0.0, 0.0));
        c.enter_crop_mode(0);
        assert!(!c.nudge_selected(5.0, 5.0));
        c.reset_crop(0);
        assert!(!c.is_cropping());
        assert_eq!(c.crops[0], None);
    }

    #[test]
    fn fit_keeps_16_9_inside_available() {
        let (r, s) = EditboxCanvas::fit(Rect::from_min_size(
            Pos2::new(5.0, 7.0),
            Vec2::new(960.0, 1000.0),
        ));
        assert_eq!(r.min, Pos2::new(5.0, 7.0));
        assert!((s - 0.5).abs() < 1e-6);
        assert!((r.width() - 960.0).abs() < 1e-3 && (r.height() - 540.0).abs() < 1e-3);
    }
}

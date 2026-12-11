//! Edit one slide's real item records in place. Canvas geometry is merged into the
//! original style declaration by declaration, and crop is written only when it differs.
//! Untouched fields, including unknown declarations and item metadata, survive a save.
//! The canvas owns arrow-key movement. The inline editor owns typing while focused.

use crate::editbox::{item_box, screen_box, EditboxCanvas, ACCENT};
use crate::editor_inspector;
use crate::text_editor::TextEditor;
use canticle_model::languages::{item_language, item_role, language_name, LanguageRole};
use canticle_model::{add_style_string, Cropping, Item, ItemType, LineSelection, Show};
use canticle_styles::{declaration, parse_font_size_px, parse_hex_color, BoxStyle};
use eframe::egui;
use egui::text::LayoutJob;
use egui::{
    Color32, EventFilter, FontId, Id, Key, Modifiers, Pos2, Rect, Stroke, TextFormat, UiBuilder,
    Vec2,
};
use std::collections::VecDeque;

const DEFAULT_FONT_PX: f64 = 100.0;
const GEOMETRY_EPSILON: f64 = 0.01;
const HISTORY_LIMIT: usize = 100;
const SLIDE_BACKGROUND_KEY: &str = "proworshipSlideBackground";

pub struct SlideEditor {
    items: Vec<Item>,
    canvas: EditboxCanvas,
    text_editor: TextEditor,
    text_target: Option<usize>,
    formatting_selection: Option<(usize, Vec<Option<LineSelection>>)>,
    compositor_content: bool,
    apply_scope: ApplyScope,
    song_changes: Vec<SongStyleChange>,
    undo: VecDeque<Snapshot>,
    redo: Vec<Snapshot>,
    change_group: Option<ChangeGroup>,
}

struct Snapshot {
    items: Vec<Item>,
    selection: Option<usize>,
    song_changes: Vec<SongStyleChange>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChangeGroup {
    Pointer,
    Text(usize),
}

impl SlideEditor {
    pub fn from_items(items: &[Item]) -> Self {
        Self {
            items: items.to_vec(),
            canvas: EditboxCanvas::from_items(items),
            text_editor: TextEditor::new(),
            text_target: None,
            formatting_selection: None,
            compositor_content: false,
            apply_scope: ApplyScope::Slide,
            song_changes: Vec::new(),
            undo: VecDeque::new(),
            redo: Vec::new(),
            change_group: None,
        }
    }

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

    pub fn select_item(&mut self, index: usize) {
        if index < self.items.len() {
            self.finish_text();
            self.formatting_selection = None;
            self.canvas.select_only(index);
        }
    }

    /// Matches the canvas drawn by `show`, including the space reserved for the toolbar.
    pub fn canvas_rect(available: Rect) -> Option<Rect> {
        let (canvas_area, _) = split_layout(available);
        let (rect, scale) = EditboxCanvas::fit(canvas_area);
        (scale > 0.0).then_some(rect)
    }

    pub fn set_compositor_content(&mut self, painted: bool) {
        self.canvas.transparent_background = painted;
        self.compositor_content = painted;
    }

    /// Draws the slide, toolbar and Inspector. True when the persisted items changed.
    pub fn show(&mut self, ui: &mut egui::Ui, available: Rect) -> bool {
        let (canvas_area, inspector_area) = split_layout(available);
        let pointer_press = ui.input(|i| {
            if i.pointer.any_pressed() {
                i.pointer.interact_pos()
            } else {
                None
            }
        });
        let pointer_down = ui.input(|i| i.pointer.primary_down());
        if pointer_press.is_some() && self.change_group == Some(ChangeGroup::Pointer) {
            self.finish_change_group();
        }

        let before = self.snapshot();
        let typed = self.show_canvas(ui, canvas_area, pointer_press);
        self.show_inspector(ui, inspector_area, pointer_press);

        let mut changed = self.items != before.items;
        if changed {
            let group = if typed {
                self.text_target.map(ChangeGroup::Text)
            } else if pointer_down {
                Some(ChangeGroup::Pointer)
            } else {
                None
            };
            self.record(before, group);
        }
        if !pointer_down && self.change_group == Some(ChangeGroup::Pointer) {
            self.finish_change_group();
        }

        changed |= self.show_toolbar(ui, canvas_area);
        changed |= self.handle_history_shortcut(ui, inspector_area);
        if changed {
            ui.ctx().request_repaint();
        }
        ui.advance_cursor_after_rect(available);
        changed
    }

    fn show_canvas(
        &mut self,
        ui: &mut egui::Ui,
        canvas_area: Rect,
        pointer_press: Option<Pos2>,
    ) -> bool {
        let (canvas_rect, scale) = EditboxCanvas::fit(canvas_area);
        let inline_scope = ui.scope_id().with("slide_inline_text");
        let text_id = TextEditor::widget_id(inline_scope);
        if let Some(index) = self.text_target {
            let text_rect =
                screen_box(&self.canvas.boxes[index], canvas_rect, scale).intersect(canvas_rect);
            let escape = ui.memory(|m| m.has_focus(text_id))
                && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            let clicked_outside = pointer_press.is_some_and(|pos| !text_rect.contains(pos));
            if escape || clicked_outside || !text_rect.is_positive() {
                self.finish_text();
                if escape {
                    self.formatting_selection = None;
                }
                ui.memory_mut(|m| {
                    m.surrender_focus(text_id);
                    if escape {
                        m.request_focus(EditboxCanvas::focus_id(ui));
                    }
                });
            }
        }
        if self.text_target.is_none() && pointer_press.is_some_and(|pos| canvas_rect.contains(pos))
        {
            self.formatting_selection = None;
        }

        self.canvas.editing_text = self.text_target.is_some();
        self.canvas
            .show_with(ui, canvas_area, |painter, index, rect, scale| {
                let item = &self.items[index];
                if !self.compositor_content
                    || !matches!(item.item_type, None | Some(ItemType::Text))
                    || is_media_like(item)
                {
                    paint_item_preview(painter, item, rect, scale);
                }
            });
        self.sync_from_canvas();
        let mut start_at = None;
        if let Some((index, pos)) = self
            .canvas
            .double_clicked
            .filter(|(i, _)| is_text_box(&self.items[*i]))
        {
            self.text_editor = TextEditor::new();
            self.text_target = Some(index);
            self.formatting_selection = None;
            start_at = Some(pos);
        }

        if let Some(index) = self.text_target {
            let rect = screen_box(&self.canvas.boxes[index], canvas_rect, scale);
            let mut text_ui = ui.new_child(
                UiBuilder::new()
                    .max_rect(canvas_rect)
                    .scope_id(inline_scope),
            );
            text_ui.set_clip_rect(rect.intersect(canvas_rect).intersect(ui.clip_rect()));
            // The compositor already painted the previous text. Give the editing surface
            // an opaque backing while the inline caret and selection are visible.
            let fill = editor_inspector::fill_color(&self.items[index].style)
                .filter(|color| color.a() == 255)
                .unwrap_or(Color32::from_gray(26));
            text_ui.painter().rect_filled(rect, 0.0, fill);
            text_ui.painter().rect_stroke(
                rect,
                0.0,
                Stroke::new(1.5, ACCENT),
                egui::StrokeKind::Inside,
            );
            if start_at.is_some() || ui.memory(|m| m.has_focus(text_id)) {
                let changed = self.text_editor.show_inline(
                    &mut text_ui,
                    rect,
                    &mut self.items[index],
                    scale,
                    start_at,
                );
                ui.memory_mut(|m| {
                    // The second click was delivered to the box. Transfer focus after
                    // the text widget has processed the opening click.
                    if start_at.is_some() {
                        m.request_focus(text_id);
                    }
                    m.set_focus_lock_filter(
                        text_id,
                        EventFilter {
                            tab: false,
                            horizontal_arrows: true,
                            vertical_arrows: true,
                            escape: true,
                        },
                    );
                });
                return changed;
            } else {
                self.finish_text();
            }
        }

        false
    }

    fn show_inspector(
        &mut self,
        ui: &mut egui::Ui,
        inspector_area: Rect,
        pointer_press: Option<Pos2>,
    ) {
        let inspector_id = inspector_focus_id(ui);
        let inspector_focus = ui.interact(inspector_area, inspector_id, egui::Sense::click());
        let focused_before = ui.memory(|m| m.focused());
        let selected = self.selected_single();
        if self
            .formatting_selection
            .as_ref()
            .is_some_and(|(index, _)| Some(*index) != selected)
        {
            self.formatting_selection = None;
        }
        let selection = self
            .formatting_selection
            .as_ref()
            .map(|(_, ranges)| ranges.as_slice());
        let cropping = self.is_cropping();
        let previous_crop = selected
            .and_then(|i| self.items[i].cropping.as_ref())
            .is_some();
        let (outcome, background) = ui
            .scope_builder(
                UiBuilder::new()
                    .max_rect(inspector_area)
                    .id_salt("slide_inspector"),
                |ui| {
                    ui.set_clip_rect(inspector_area.intersect(ui.clip_rect()));
                    egui::Frame::NONE
                        .fill(ui.visuals().faint_bg_color)
                        .inner_margin(egui::Margin::same(10))
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    if selection.is_none() && selected.is_some() && !cropping {
                                        let outcome = editor_inspector::show(
                                            ui,
                                            &mut self.items,
                                            selected,
                                            None,
                                            &mut self.apply_scope,
                                        );
                                        (outcome, None)
                                    } else {
                                        editor_inspector::show_with_selection(
                                            ui,
                                            &mut self.items,
                                            selected,
                                            selection,
                                            &mut self.apply_scope,
                                            cropping,
                                        )
                                    }
                                })
                                .inner
                        })
                        .inner
                },
            )
            .inner;
        if inspector_focus.clicked()
            || (pointer_press.is_some_and(|pos| inspector_area.contains(pos))
                && ui.memory(|m| m.focused() == focused_before)
                && !focused_before.is_some_and(|id| inspector_widget(ui, inspector_area, id)))
        {
            ui.memory_mut(|m| m.request_focus(inspector_id));
        }

        if let Some([r, g, b]) = background {
            let item = Item {
                style: format!(
                    "left:0px;top:0px;width:1920px;height:1080px;background-color:#{r:02x}{g:02x}{b:02x};"
                ),
                extra: [(SLIDE_BACKGROUND_KEY.into(), true.into())]
                    .into_iter()
                    .collect(),
                ..Default::default()
            };
            self.remap_song_changes(|i| Some(i + 1));
            self.items.insert(0, item);
            self.rebuild_canvas(None);
        } else if outcome.changed {
            for (geometry, item) in self.canvas.boxes.iter_mut().zip(&self.items) {
                *geometry = item_box(item);
            }
        }
        self.song_changes.extend(outcome.song_changes);
        if let Some(index) = outcome.crop {
            if cropping {
                self.exit_crop_mode();
            } else {
                self.enter_crop_mode(index);
            }
        }
        if let Some(index) = selected.filter(|&i| previous_crop && self.items[i].cropping.is_none())
        {
            self.canvas.reset_crop(index);
        }
    }

    fn show_toolbar(&mut self, ui: &mut egui::Ui, canvas_area: Rect) -> bool {
        let mut changed = false;
        let (canvas_rect, _) = EditboxCanvas::fit(canvas_area);
        let toolbar_top = canvas_rect.bottom() + 4.0;
        let toolbar = Rect::from_min_max(
            Pos2::new(canvas_area.left(), toolbar_top),
            Pos2::new(canvas_area.right(), toolbar_top + 25.0),
        );
        ui.scope_builder(UiBuilder::new().max_rect(toolbar).id_salt("slide_editor_toolbar"), |ui| {
            ui.horizontal(|ui| {
                ui.menu_button("+ Add", |ui| {
                    for label in ["Text box", "Shape (rectangle)"] {
                        if ui.button(label).clicked() {
                            let item = if label == "Text box" {
                                Item {
                                    style: "left:360px;top:390px;width:1200px;height:300px;".into(),
                                    ..Item::text("Text")
                                }
                            } else {
                                Item {
                                    style: "left:560px;top:340px;width:800px;height:400px;background-color:#ffffff;".into(),
                                    ..Default::default()
                                }
                            };
                            let before = self.snapshot();
                            let index = self.items.len();
                            self.items.push(item);
                            self.rebuild_canvas(Some(index));
                            self.record(before, None);
                            changed = true;
                            ui.close();
                        }
                    }
                });
                if ui.add_enabled(self.can_undo(), egui::Button::new("Undo")).clicked() {
                    changed |= self.undo();
                }
                if ui.add_enabled(self.can_redo(), egui::Button::new("Redo")).clicked() {
                    changed |= self.redo();
                }
            });
        });

        changed
    }

    fn handle_history_shortcut(&mut self, ui: &egui::Ui, inspector_area: Rect) -> bool {
        let focused = ui.memory(|memory| memory.focused());
        let can_handle_history = self.text_target.is_none()
            && focused.is_some_and(|id| {
                id == EditboxCanvas::focus_id(ui)
                    || id == inspector_focus_id(ui)
                    || (inspector_widget(ui, inspector_area, id)
                        && egui::TextEdit::load_state(ui.ctx(), id).is_none())
            });
        if can_handle_history {
            let redo =
                ui.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z));
            let undo = !redo && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Z));
            if redo {
                return self.redo();
            } else if undo {
                return self.undo();
            }
        }
        false
    }

    fn finish_text(&mut self) {
        if let Some(index) = self.text_target.take() {
            self.formatting_selection = self
                .text_editor
                .selection(&self.items[index])
                .map(|ranges| (index, ranges));
            if self.change_group == Some(ChangeGroup::Text(index)) {
                self.finish_change_group();
            }
        }
    }

    fn sync_from_canvas(&mut self) -> bool {
        let mut changed = false;
        for (i, item) in self.items.iter_mut().enumerate() {
            let merged = merge_geometry_from(&item.style, &item_box(item), &self.canvas.boxes[i]);
            if merged != item.style {
                item.style = merged;
                changed = true;
            }
            if !crop_equivalent(&item.cropping, &self.canvas.crops[i]) {
                item.cropping = self.canvas.crops[i].clone();
                changed = true;
            }
        }
        changed
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            items: self.items.clone(),
            selection: self.selected_single(),
            song_changes: self.song_changes.clone(),
        }
    }

    fn rebuild_canvas(&mut self, selection: Option<usize>) {
        self.text_target = None;
        self.formatting_selection = None;
        self.canvas = EditboxCanvas::from_items(&self.items);
        self.canvas.transparent_background = self.compositor_content;
        if let Some(index) = selection {
            self.canvas.select_only(index);
        }
    }

    fn finish_change_group(&mut self) {
        if self.change_group.take().is_some()
            && self.undo.back().is_some_and(|snapshot| {
                snapshot.items == self.items && snapshot.song_changes == self.song_changes
            })
        {
            self.undo.pop_back();
        }
    }

    fn record(&mut self, before: Snapshot, group: Option<ChangeGroup>) {
        self.redo.clear();
        if group.is_none() || self.change_group != group {
            if self.undo.len() == HISTORY_LIMIT {
                self.undo.pop_front();
            }
            self.undo.push_back(before);
        }
        self.change_group = group;
    }

    fn restore(&mut self, snapshot: Snapshot) -> Snapshot {
        let previous = self.snapshot();
        self.items = snapshot.items;
        self.song_changes = snapshot.song_changes;
        self.rebuild_canvas(snapshot.selection);
        self.change_group = None;
        previous
    }

    fn remap_song_changes(&mut self, index_after: impl Fn(usize) -> Option<usize>) {
        self.song_changes.retain_mut(|change| {
            if let Some(index) = index_after(change.item_index) {
                change.item_index = index;
                true
            } else {
                false
            }
        });
    }
}

fn inspector_focus_id(ui: &egui::Ui) -> Id {
    ui.scope_id().with("slide_inspector_focus")
}

fn inspector_widget(ui: &egui::Ui, rect: Rect, id: Id) -> bool {
    ui.ctx()
        .read_response(id)
        .is_some_and(|response| rect.contains_rect(response.rect))
}

/// Reserve space under the canvas regardless of its aspect ratio so the toolbar starts
/// directly below the fitted 16:9 rect.
fn split_layout(available: Rect) -> (Rect, Rect) {
    let gap = 10.0;
    let toolbar = 31.0;
    if available.width() >= 550.0 {
        let w = (available.width() * 0.35).clamp(230.0, 300.0);
        let canvas = Rect::from_min_max(
            available.min,
            Pos2::new(
                available.right() - w - gap,
                (available.bottom() - toolbar).max(available.top()),
            ),
        );
        let inspector = Rect::from_min_max(
            Pos2::new(available.right() - w, available.top()),
            available.max,
        );
        (canvas, inspector)
    } else {
        let split = available.top() + available.height() * 0.56;
        let canvas = Rect::from_min_max(
            available.min,
            Pos2::new(
                available.right(),
                (split - toolbar - gap).max(available.top()),
            ),
        );
        let inspector = Rect::from_min_max(Pos2::new(available.left(), split), available.max);
        (canvas, inspector)
    }
}

/// Formats a native-px value the way FreeShow writes styles (`12px`, `12.5px`), rounded to
/// 2 decimals so drags don't leave long float tails in the saved show.
pub(crate) fn fmt_px(v: f64) -> String {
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
/// Match the language tag when present, or the position among text boxes otherwise.
pub fn apply_song_changes(
    show: &mut Show,
    edited_slide_id: &str,
    edited_items: &[Item],
    changes: &[SongStyleChange],
) -> usize {
    let edited_indices: Vec<_> = text_indices(edited_items).collect();
    let edits: Vec<_> = changes
        .iter()
        .filter_map(|change| {
            let position = edited_indices
                .iter()
                .position(|&i| i == change.item_index)?;
            let language = item_language(&edited_items[change.item_index]);
            Some((position, language, &change.edit))
        })
        .collect();
    if edits.is_empty() {
        return 0;
    }

    let mut changed = 0;
    for (id, slide) in &mut show.slides {
        if id == edited_slide_id {
            continue;
        }
        let indices: Vec<_> = text_indices(&slide.items).collect();
        let targets: Vec<_> = edits
            .iter()
            .filter_map(|&(position, language, edit)| {
                let index = match language {
                    Some(language) => indices
                        .iter()
                        .copied()
                        .find(|&i| item_language(&slide.items[i]) == Some(language)),
                    None => indices.get(position).copied(),
                };
                index.map(|index| (index, edit))
            })
            .collect();
        if targets.is_empty() {
            continue;
        }
        let before = slide.items.clone();
        for (index, edit) in targets {
            let item = &mut slide.items[index];
            match edit {
                SongEdit::ItemStyle { key, value } => apply_item_style(item, key, value.as_deref()),
                SongEdit::RunStyle { key, value } => apply_run_style(item, key, value.as_deref()),
                SongEdit::LineAlign(style) => apply_line_alignment(item, style),
            };
        }
        changed += usize::from(slide.items != before);
    }
    changed
}

fn text_indices(items: &[Item]) -> impl Iterator<Item = usize> + '_ {
    items
        .iter()
        .enumerate()
        .filter(|(_, item)| is_text_box(item))
        .map(|(i, _)| i)
}

pub(crate) fn is_text_box(item: &Item) -> bool {
    if is_slide_background(item) || is_media_like(item) {
        return false;
    }
    let text_type = match item.item_type {
        Some(ItemType::Text) => true,
        None => item.lines.is_some(),
        _ => false,
    };
    text_type
        && !(item.lines.as_ref().is_some_and(Vec::is_empty)
            && editor_inspector::fill_rgba(&item.style).is_some())
}

pub(crate) fn is_slide_background(item: &Item) -> bool {
    item.extra
        .get(SLIDE_BACKGROUND_KEY)
        .and_then(serde_json::Value::as_bool)
        == Some(true)
}

/// A plain name for an item in the object list, using lyric language and role when tagged.
pub fn item_label(item: &Item) -> String {
    if is_slide_background(item) {
        return "Background".into();
    }
    if is_text_box(item) {
        if let Some(code) = item_language(item) {
            let role = item_role(item);
            let base = code.strip_suffix("-Latn").unwrap_or(code);
            let name = language_name(base);
            return match role {
                LanguageRole::Primary => name.to_owned(),
                LanguageRole::Transliteration => format!("{name} (transliteration)"),
                LanguageRole::Translation => format!("{name} translation"),
            };
        }
        let mut words = String::new();
        for line in item.lines.iter().flatten() {
            if !words.is_empty() {
                words.push(' ');
            }
            for run in &line.text {
                words.push_str(&run.value);
            }
        }
        let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut chars = words.chars();
        let preview: String = chars.by_ref().take(32).collect();
        if preview.is_empty() {
            return "Text".into();
        }
        let ellipsis = if chars.next().is_some() { "…" } else { "" };
        return format!("Text: {preview}{ellipsis}");
    }
    if matches!(item.item_type, Some(ItemType::Media))
        || (item.item_type.is_none() && is_media_like(item))
    {
        let kind = item
            .media
            .as_ref()
            .and_then(|media| media.get("type"))
            .and_then(|kind| kind.as_str());
        let path = item
            .src
            .as_deref()
            .or_else(|| item.media.as_ref()?.get("path")?.as_str());
        return match kind {
            Some("video") => "Video",
            Some("image") => "Image",
            _ if path.is_some_and(canticle_compositor::background_paint::is_video_path) => "Video",
            _ if path.is_some() => "Image",
            _ => "Media",
        }
        .into();
    }
    match &item.item_type {
        Some(ItemType::Camera) => "Camera",
        Some(ItemType::Timer) => "Timer",
        Some(ItemType::Clock) => "Clock",
        Some(ItemType::Button) => "Button",
        Some(ItemType::Events) => "Events",
        Some(ItemType::Weather) => "Weather",
        Some(ItemType::Variable) => "Variable",
        Some(ItemType::Web) => "Web",
        Some(ItemType::QrCode) => "QR code",
        Some(ItemType::Icon) => "Icon",
        Some(ItemType::SlideTracker) => "Slide tracker",
        Some(ItemType::Visualizer) => "Visualizer",
        Some(ItemType::Captions) => "Captions",
        Some(ItemType::Metronome) => "Metronome",
        Some(ItemType::CurrentOutput) => "Current output",
        Some(ItemType::Chart) => "Chart",
        Some(ItemType::Table) => "Table",
        Some(ItemType::Media) => "Media",
        Some(ItemType::Other(_)) => "Item",
        Some(ItemType::Text) | None => "Shape",
    }
    .into()
}

/// `Item.extra` key: the box can't be moved or resized on the canvas (still editable from
/// the Inspector).
pub const LOCKED_KEY: &str = "locked";

impl SlideEditor {
    /// Style changes made with "Apply to: Whole song" since the last call.
    pub fn take_song_changes(&mut self) -> Vec<SongStyleChange> {
        // Handed-off changes are already outside this slide's history. Snapshots only
        // restore propagation that the caller hasn't drained yet.
        for snapshot in self.undo.iter_mut().chain(&mut self.redo) {
            snapshot.song_changes.clear();
        }
        std::mem::take(&mut self.song_changes)
    }

    pub fn apply_scope(&self) -> ApplyScope {
        self.apply_scope
    }

    pub fn set_apply_scope(&mut self, scope: ApplyScope) {
        self.apply_scope = scope;
    }

    pub fn deselect(&mut self) {
        self.finish_text();
        self.formatting_selection = None;
        self.canvas.clear_selection();
    }

    /// Move an item to its final zero-based position.
    pub fn move_item(&mut self, from: usize, to: usize) -> bool {
        if from == to
            || self.items.get(from).is_none_or(is_slide_background)
            || self.items.get(to).is_none_or(is_slide_background)
        {
            return false;
        }
        let before = self.snapshot();
        let index_after = |index| {
            if index == from {
                Some(to)
            } else if from < index && index <= to {
                Some(index - 1)
            } else if to <= index && index < from {
                Some(index + 1)
            } else {
                Some(index)
            }
        };
        let item = self.items.remove(from);
        self.items.insert(to, item);
        self.remap_song_changes(index_after);
        self.rebuild_canvas(before.selection.and_then(index_after));
        self.record(before, None);
        true
    }

    pub fn delete_item(&mut self, index: usize) -> bool {
        if index >= self.items.len() {
            return false;
        }
        let before = self.snapshot();
        let index_after = |old| (old != index).then(|| old - usize::from(old > index));
        self.items.remove(index);
        self.remap_song_changes(index_after);
        self.rebuild_canvas(before.selection.and_then(index_after));
        self.record(before, None);
        true
    }

    pub fn duplicate_item(&mut self, index: usize) -> bool {
        let Some(item) = self
            .items
            .get(index)
            .filter(|item| !is_slide_background(item))
        else {
            return false;
        };
        let before = self.snapshot();
        let mut duplicate = item.clone();
        duplicate.id = None;
        self.items.insert(index + 1, duplicate);
        self.remap_song_changes(|old| Some(old + usize::from(old > index)));
        self.rebuild_canvas(Some(index + 1));
        self.record(before, None);
        true
    }

    pub fn set_locked(&mut self, index: usize, locked: bool) -> bool {
        if index >= self.items.len() || self.is_locked(index) == locked {
            return false;
        }
        let before = self.snapshot();
        let extra = &mut self.items[index].extra;
        if locked {
            extra.insert(LOCKED_KEY.into(), true.into());
        } else {
            extra.remove(LOCKED_KEY);
        }
        self.rebuild_canvas(before.selection);
        self.record(before, None);
        true
    }

    pub fn is_locked(&self, index: usize) -> bool {
        self.items
            .get(index)
            .and_then(|i| i.extra.get(LOCKED_KEY))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    }

    /// Undo / redo within this slide's editing session. True when items changed.
    pub fn undo(&mut self) -> bool {
        let Some(snapshot) = self.undo.pop_back() else {
            return false;
        };
        let changed = snapshot.items != self.items;
        let previous = self.restore(snapshot);
        self.redo.push(previous);
        changed
    }

    pub fn redo(&mut self) -> bool {
        let Some(snapshot) = self.redo.pop() else {
            return false;
        };
        let changed = snapshot.items != self.items;
        let previous = self.restore(snapshot);
        self.undo.push_back(previous);
        changed
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

fn update_style(style: &mut String, key: &str, value: Option<&str>) -> bool {
    if declaration(style, key) == value {
        return false;
    }
    *style = add_style_string(style, key, value);
    true
}

pub(crate) fn apply_item_style(item: &mut Item, key: &str, value: Option<&str>) -> bool {
    let changed = update_style(&mut item.style, key, value);
    if key != "align-items" {
        return changed;
    }
    // FreeShow's vertical layout lives in item.align; keep the declaration mirrored
    // there so it also works in the output compositor.
    let align = item.align.as_deref().unwrap_or_default();
    if declaration(align, key) == value
        && (value.is_some() || align.contains(':') || align.is_empty())
    {
        return changed;
    }
    let style = add_style_string(if align.contains(':') { align } else { "" }, key, value);
    item.align = (!style.is_empty() && style != ";").then_some(style);
    true
}

pub(crate) fn apply_run_style(item: &mut Item, key: &str, value: Option<&str>) -> bool {
    let mut changed = false;
    for run in item
        .lines
        .iter_mut()
        .flatten()
        .flat_map(|line| &mut line.text)
    {
        changed |= update_style(&mut run.style, key, value);
    }
    changed
}

pub(crate) fn apply_line_alignment(item: &mut Item, new_align: &str) -> bool {
    let mut changed = false;
    for line in item.lines.iter_mut().flatten() {
        // An Inspector alignment declaration should keep the line's existing lyric fill.
        if let Some(value) =
            declaration(new_align, "text-align").filter(|v| format!("text-align:{v};") == new_align)
        {
            if !line.align.contains(':') {
                if line.align == value {
                    continue;
                }
                line.align.clear();
            }
            changed |= update_style(&mut line.align, "text-align", Some(value));
        } else if line.align != new_align {
            line.align = new_align.to_owned();
            changed = true;
        }
    }
    changed
}

/// Merges `b`'s geometry into `style`, changing only the `left`/`top`/`width`/`height`
/// declarations whose value actually differs from what `style` already says. Every other
/// declaration (and the order, spacing and separators) is kept verbatim; a changed key is
/// rewritten in place (its last - i.e. effective - occurrence) or appended if absent.
/// Returns `style` unchanged when nothing differs.
pub fn merge_geometry(style: &str, b: &BoxStyle) -> String {
    merge_geometry_from(style, &BoxStyle::parse(style), b)
}

pub(crate) fn merge_geometry_from(style: &str, current: &BoxStyle, b: &BoxStyle) -> String {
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

pub(crate) fn is_media_like(item: &Item) -> bool {
    matches!(
        item.item_type,
        Some(ItemType::Media) | Some(ItemType::Camera)
    ) || item.src.is_some()
        || item.media.is_some()
}

/// Read-only rendering of an item's content inside its canvas box (scaled from native px),
/// so the canvas looks like the slide rather than a set of empty rectangles.
fn paint_item_preview(painter: &egui::Painter, item: &Item, rect: Rect, scale: f32) {
    if let Some(fill) = editor_inspector::fill_color(&item.style) {
        let radius = declaration(&item.style, "border-radius")
            .and_then(editor_inspector::px)
            .unwrap_or(0.0);
        painter.rect_filled(rect, (radius as f32 * scale).clamp(0.0, 255.0), fill);
    }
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
    } else if is_media_like(item) || (item.item_type.is_some() && !is_text_box(item)) {
        let label = item_label(item);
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
    use crate::editbox::NATIVE_SIZE;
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
            changed |= editor.show(ui, screen);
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
        assert_eq!(
            merge_geometry(style, &b),
            "top:120px; left:75px;height:310.12px;width:1800px;border: 4px solid white;background:url(data:image/png;base64,AAA=);"
        );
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
        assert_eq!(
            edited.style,
            "top:100px; left:60px;height:300px;width:1800px;border: 4px solid white;background:url(data:image/png;base64,AAA=);"
        );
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
        assert!(apply_run_style(&mut item, "font-weight", Some("bold")));
        let run = &item.lines.as_ref().unwrap()[0].text[0];
        assert_eq!(run.value, "Amazing grace");
        assert!(run.style.contains("font-weight:bold"), "{}", run.style);
        assert!(run.style.contains("color:#F0008C"), "{}", run.style);
        assert!(apply_line_alignment(&mut item, "text-align:left;"));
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

    #[test]
    fn labels_use_lyric_languages_and_roles_and_recognize_other_items() {
        use canticle_model::languages::set_item_language;

        let mut lyric = Item::text("Grace");
        for (tag, role, label) in [
            ("hi", LanguageRole::Primary, "Hindi"),
            (
                "hi-Latn",
                LanguageRole::Transliteration,
                "Hindi (transliteration)",
            ),
            ("en", LanguageRole::Translation, "English translation"),
        ] {
            set_item_language(&mut lyric, tag, role);
            assert_eq!(item_label(&lyric), label);
        }
        assert_eq!(
            item_label(&Item::text("  Amazing   grace ")),
            "Text: Amazing grace"
        );
        assert_eq!(
            item_label(&Item::text(&"आ".repeat(33))),
            format!("Text: {}…", "आ".repeat(32))
        );
        assert_eq!(item_label(&Item::text("")), "Text");
        assert_eq!(
            item_label(&Item {
                style: "background-color:#fff;".into(),
                ..Default::default()
            }),
            "Shape"
        );
        assert_eq!(
            item_label(&Item {
                item_type: Some(ItemType::Timer),
                ..Default::default()
            }),
            "Timer"
        );
        assert_eq!(item_label(&real_ish_items()[1]), "Image");
        assert_eq!(
            item_label(&Item {
                item_type: Some(ItemType::Media),
                src: Some("/media/loop.MP4".into()),
                ..Default::default()
            }),
            "Video"
        );
    }

    #[test]
    fn song_edits_follow_tags_or_text_position_and_preserve_other_fields() {
        use canticle_model::languages::set_item_language;
        let mut hi = Item::text("पहली पंक्ति");
        set_item_language(&mut hi, "hi", LanguageRole::Primary);
        let mut en = Item::text("First line");
        set_item_language(&mut en, "en", LanguageRole::Translation);
        let plain = Item::text("Note");
        let media = real_ish_items().remove(1);
        let edited = vec![hi.clone(), media.clone(), en.clone(), plain.clone()];
        let mut other_hi = Item::text("दूसरी पंक्ति");
        set_item_language(&mut other_hi, "hi", LanguageRole::Primary);
        other_hi.style = "left:25px;unknown:keep;".into();
        let lines = other_hi.lines.as_mut().unwrap();
        let mut extra_line = lines[0].clone();
        extra_line.align = "background-color:#000;".into();
        extra_line.text.push(extra_line.text[0].clone());
        extra_line.text[1].source_dynamic_key = Some("metadata".into());
        lines.push(extra_line);
        let sibling = vec![en.clone(), other_hi, media.clone(), plain.clone()];
        let no_tag_match = vec![en.clone(), media.clone()];
        let mut show: Show = serde_json::from_value(json!({
            "name": "Song",
            "settings": { "activeLayout": "" },
            "timestamps": { "created": 0 },
            "slides": {
                "edited": { "notes": "", "items": edited },
                "sibling": { "notes": "", "items": sibling },
                "no_match": { "notes": "", "items": no_tag_match },
            },
            "layouts": {},
        }))
        .unwrap();
        let changes = [
            SongStyleChange {
                item_index: 0,
                edit: SongEdit::RunStyle {
                    key: "font-size".into(),
                    value: Some("72px".into()),
                },
            },
            SongStyleChange {
                item_index: 0,
                edit: SongEdit::ItemStyle {
                    key: "align-items".into(),
                    value: Some("flex-end".into()),
                },
            },
            SongStyleChange {
                item_index: 0,
                edit: SongEdit::LineAlign("text-align:left;".into()),
            },
            SongStyleChange {
                item_index: 3,
                edit: SongEdit::ItemStyle {
                    key: "width".into(),
                    value: Some("500px".into()),
                },
            },
            SongStyleChange {
                item_index: 1,
                edit: SongEdit::ItemStyle {
                    key: "width".into(),
                    value: Some("1px".into()),
                },
            },
            SongStyleChange {
                item_index: 99,
                edit: SongEdit::LineAlign("text-align:right;".into()),
            },
        ];

        assert_eq!(
            apply_song_changes(&mut show, "edited", &edited, &changes),
            1
        );
        assert_eq!(show.slides["edited"].items, edited);
        assert_eq!(show.slides["no_match"].items, no_tag_match);
        let items = &show.slides["sibling"].items;
        assert_eq!(items[0], en);
        assert_eq!(items[2], media);
        assert_eq!(items[3].style, "width:500px;");
        assert_eq!(
            items[1].style,
            "left:25px;unknown:keep;align-items:flex-end;"
        );
        assert_eq!(items[1].align.as_deref(), Some("align-items:flex-end;"));
        let lines = items[1].lines.as_deref().unwrap();
        assert!(lines
            .iter()
            .flat_map(|line| &line.text)
            .all(|run| run.style == "font-size:72px;" && run.value == "दूसरी पंक्ति"));
        assert_eq!(lines[0].align, "text-align:left;");
        assert_eq!(lines[1].align, "background-color:#000;text-align:left;");
        assert_eq!(
            lines[1].text[1].source_dynamic_key.as_deref(),
            Some("metadata")
        );
        assert_eq!(
            apply_song_changes(&mut show, "edited", &edited, &changes),
            0
        );
    }

    #[test]
    fn object_actions_restore_snapshots_and_remap_queued_style_changes() {
        let items = real_ish_items();
        let mut editor = SlideEditor::from_items(&items);
        editor.select_item(0);
        editor.set_apply_scope(ApplyScope::Song);
        editor.song_changes.push(SongStyleChange {
            item_index: 0,
            edit: SongEdit::LineAlign("text-align:left;".into()),
        });
        assert!(editor.move_item(0, 1));
        assert_eq!(editor.selected_single(), Some(1));
        assert_eq!(editor.song_changes[0].item_index, 1);
        assert!(editor.undo());
        assert_eq!(editor.items(), items.as_slice());
        assert_eq!(editor.song_changes[0].item_index, 0);
        assert!(editor.redo());
        assert_eq!(editor.take_song_changes()[0].item_index, 1);
        assert!(editor.take_song_changes().is_empty());

        assert!(editor.set_locked(1, true));
        assert!(editor.is_locked(1));
        assert!(!editor.canvas.nudge_selected(30.0, 20.0));
        assert!(!editor.set_locked(1, true));
        assert!(editor.duplicate_item(1));
        assert_eq!(editor.selected_single(), Some(2));
        assert_eq!(editor.items()[2], editor.items()[1]);
        assert!(editor.delete_item(1));
        assert_eq!(editor.selected_single(), Some(1));
        assert!(editor.undo());
        assert_eq!(editor.selected_single(), Some(2));
        assert!(editor.set_locked(2, false));
        assert!(!editor.can_redo());
        assert_eq!(editor.apply_scope(), ApplyScope::Song);
        editor.deselect();
        assert_eq!(editor.selected_single(), None);
    }

    fn mouse_button(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    fn key(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn double_click_edits_in_place_and_slide_undo_coalesces_typing() {
        let item = Item {
            style: "left:200px;top:120px;width:1200px;height:480px;".into(),
            ..Item::text("Grace")
        };
        let mut editor = SlideEditor::from_items(std::slice::from_ref(&item));
        let ctx = egui::Context::default();
        let canvas =
            SlideEditor::canvas_rect(Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 800.0)))
                .unwrap();
        let pos = screen_box(&item_box(&item), canvas, canvas.width() / NATIVE_SIZE.x).center();
        run_frame(&ctx, &mut editor, vec![]);
        for click in 0..2 {
            assert!(!run_frame(
                &ctx,
                &mut editor,
                vec![Event::PointerMoved(pos), mouse_button(pos, true)]
            ));
            assert!(!run_frame(
                &ctx,
                &mut editor,
                vec![mouse_button(pos, false)]
            ));
            if click == 0 {
                assert_eq!(editor.selected_single(), Some(0));
                assert_eq!(editor.text_target, None);
                assert!(!run_frame(
                    &ctx,
                    &mut editor,
                    vec![Event::Text("ignored".into())]
                ));
            }
        }
        assert_eq!(editor.text_target, Some(0));
        assert!(run_frame(&ctx, &mut editor, vec![Event::Text("A".into())]));
        assert!(run_frame(&ctx, &mut editor, vec![Event::Text("B".into())]));
        let edited = editor.items()[0].clone();
        assert!(edited.lines.as_ref().unwrap()[0].text[0]
            .value
            .contains("AB"));
        assert!(!run_frame(
            &ctx,
            &mut editor,
            vec![key(Key::Escape, Modifiers::NONE)]
        ));
        assert_eq!(editor.text_target, None);
        assert_eq!(editor.selected_single(), Some(0));
        assert!(run_frame(
            &ctx,
            &mut editor,
            vec![key(Key::Z, Modifiers::COMMAND)]
        ));
        assert_eq!(editor.items()[0], item);
        assert!(!editor.can_undo());
        assert!(run_frame(
            &ctx,
            &mut editor,
            vec![key(Key::Z, Modifiers::COMMAND | Modifiers::SHIFT)]
        ));
        assert_eq!(editor.items()[0], edited);
    }

    #[test]
    fn drag_uses_one_history_step_and_a_locked_box_still_selects() {
        let item = Item {
            style: "left:500px;top:300px;width:800px;height:200px;".into(),
            ..Item::text("Grace")
        };
        let mut editor = SlideEditor::from_items(std::slice::from_ref(&item));
        let ctx = egui::Context::default();
        let canvas =
            SlideEditor::canvas_rect(Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 800.0)))
                .unwrap();
        let pos = screen_box(&item_box(&item), canvas, canvas.width() / NATIVE_SIZE.x).center();
        run_frame(&ctx, &mut editor, vec![]);
        assert!(!run_frame(
            &ctx,
            &mut editor,
            vec![Event::PointerMoved(pos), mouse_button(pos, true)]
        ));
        let first = pos + Vec2::new(20.0, 0.0);
        let second = pos + Vec2::new(40.0, 10.0);
        assert!(run_frame(
            &ctx,
            &mut editor,
            vec![Event::PointerMoved(first)]
        ));
        assert!(run_frame(
            &ctx,
            &mut editor,
            vec![Event::PointerMoved(second)]
        ));
        run_frame(&ctx, &mut editor, vec![mouse_button(second, false)]);
        assert_eq!(editor.undo.len(), 1);
        assert!(editor.undo());
        assert_eq!(editor.items()[0], item);

        assert!(editor.set_locked(0, true));
        editor.deselect();
        run_frame(&ctx, &mut editor, vec![]);
        assert!(!run_frame(
            &ctx,
            &mut editor,
            vec![Event::PointerMoved(pos), mouse_button(pos, true)]
        ));
        assert!(!run_frame(
            &ctx,
            &mut editor,
            vec![mouse_button(pos, false)]
        ));
        assert_eq!(editor.selected_single(), Some(0));
        assert!(!run_frame(
            &ctx,
            &mut editor,
            vec![key(Key::ArrowRight, Modifiers::NONE)]
        ));
        assert_eq!(editor.items()[0].style, item.style);
    }
}

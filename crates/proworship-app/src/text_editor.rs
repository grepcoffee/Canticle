//! Task #08: the interactive half of inline rich-text editing - cursor placement/movement,
//! click-and-drag selection, clipboard input, and rich-text undo/redo. The wrapper owns
//! keyboard focus; this editor consumes only the events it handles. Edits retain complete
//! model run records, including metadata that must not be merged by CSS alone.
//!
use eframe::egui;
use egui::text::CCursor;
use egui::{Align, Color32, Key, Pos2, Rect, Sense, Stroke, TextFormat, Vec2};
use proworship_model::{
    add_style_string, insert_text, line_text_len, Item, Line, LineSelection, StyleChange,
};
use proworship_styles::{declaration, parse_hex_color};
use std::sync::Arc;

/// A position within the item's text: which line, and the char offset within that line's
/// plain concatenated text (matching the positions `proworship_model::text_edit` expects).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorPos {
    pub line: usize,
    pub char_idx: usize,
}

pub struct TextEditor {
    cursor: CursorPos,
    /// `Some` while a selection is active; the selection spans from here to `cursor`.
    anchor: Option<CursorPos>,
    undo: Vec<EditState>,
    redo: Vec<EditState>,
    // Changes made outside this editor invalidate history instead of being overwritten.
    observed_lines: Option<Vec<Line>>,
}

#[derive(Clone)]
struct EditState {
    lines: Vec<Line>,
    cursor: CursorPos,
    anchor: Option<CursorPos>,
}

const HISTORY_LIMIT: usize = 100;

/// Slide font sizes are authored for a 1920x1080 canvas. Standalone editors retain
/// the smaller field size; the canvas editor uses the actual slide scale.
pub(crate) fn edit_font_points(px: f32) -> f32 {
    (px * 0.18).clamp(11.0, 30.0)
}

#[derive(Default)]
struct TextLayout<'a> {
    scale: Option<f32>,
    style: &'a str,
    align: &'a str,
}

struct PlacedLine {
    galley: Arc<egui::Galley>,
    origin: Pos2,
}

impl TextLayout<'_> {
    fn format(&self, ctx: &egui::Context, style: &str) -> TextFormat {
        let property = |key| declaration(style, key).or_else(|| declaration(self.style, key));
        let font_px = property("font-size")
            .and_then(pixels)
            .filter(|size| *size > 0.0)
            .unwrap_or(if self.scale.is_some() { 100.0 } else { 80.0 });
        let size = self.scale.map_or_else(
            || edit_font_points(font_px),
            |s| (font_px * s).clamp(1.0, 10000.0),
        );
        let color = property("color")
            .filter(|value| value.is_ascii())
            .and_then(|value| parse_hex_color(&format!("color:{value}")))
            .map_or(Color32::WHITE, |[r, g, b]| Color32::from_rgb(r, g, b));
        let underline = property("text-decoration-line")
            .or_else(|| property("text-decoration"))
            .is_some_and(|s| s.split_whitespace().any(|s| s == "underline"));
        let font_style = format!("{};{style}", self.style);
        TextFormat {
            font_id: crate::slide_fonts::font_id(ctx, &font_style, size),
            color,
            italics: matches!(property("font-style"), Some("italic" | "oblique")),
            underline: if underline {
                Stroke::new((size / 20.0).max(1.0), color)
            } else {
                Stroke::NONE
            },
            line_height: self.scale.map(|scale| {
                let height = property("line-height")
                    .and_then(|value| {
                        pixels(value)
                            .or_else(|| value.parse::<f32>().ok().map(|ratio| ratio * font_px))
                    })
                    .filter(|height| (0.0..=10000.0).contains(height) && *height > 0.0)
                    .unwrap_or(font_px * 1.2);
                (height * scale).max(1.0)
            }),
            extra_letter_spacing: self.scale.map_or(0.0, |scale| {
                property("letter-spacing")
                    .and_then(|value| {
                        pixels(value).or_else(|| {
                            value
                                .strip_suffix("em")?
                                .trim()
                                .parse::<f32>()
                                .ok()
                                .map(|em| em * font_px)
                        })
                    })
                    .filter(|spacing| spacing.abs() <= 2.0 * font_px)
                    .unwrap_or(0.0)
                    * scale
            }),
            ..Default::default()
        }
    }

    fn lines(&self, ui: &egui::Ui, rect: Rect, lines: &[Line]) -> Vec<PlacedLine> {
        let (text_rect, gap) = if let Some(scale) = self.scale {
            let [top, right, bottom, left] = padding(self.style).map(|p| p * scale);
            let min = rect.min + Vec2::new(left, top);
            let max = (rect.max - Vec2::new(right, bottom)).max(min);
            (Rect::from_min_max(min, max), 0.0)
        } else {
            (rect.shrink(4.0), 4.0)
        };

        let mut placed = Vec::with_capacity(lines.len());
        let mut y = text_rect.top();
        for line in lines {
            let mut job = egui::text::LayoutJob::default();
            let align = declaration(&line.align, "text-align").unwrap_or(line.align.trim());
            if self.scale.is_some() {
                job.wrap.max_width = text_rect.width().max(1.0);
                job.halign = match align {
                    "start" | "left" | "justify" => Align::Min,
                    "end" | "right" => Align::Max,
                    _ => Align::Center,
                };
                job.justify = align == "justify";
            }
            let x = job
                .halign
                .align_size_within_range(0.0, text_rect.x_range())
                .min;
            for run in &line.text {
                job.append(&run.value, 0.0, self.format(ui.ctx(), &run.style));
            }
            if job.text.is_empty() {
                let style = line.text.first().map_or("", |run| run.style.as_str());
                job.append(" ", 0.0, self.format(ui.ctx(), style));
            }
            let galley = ui.fonts_mut(|f| f.layout_job(job));
            let height = if self.scale.is_some() {
                galley.rect.height()
            } else {
                galley.rect.height().max(20.0)
            };
            placed.push(PlacedLine {
                galley,
                origin: Pos2::new(x, y),
            });
            y += height + gap;
        }

        if self.scale.is_some() {
            let spare = (text_rect.bottom() - y).max(0.0);
            let vertical = declaration(self.align, "align-items").unwrap_or(self.align.trim());
            let shift = match vertical {
                "start" | "top" | "flex-start" => 0.0,
                "end" | "bottom" | "flex-end" => spare,
                _ => spare / 2.0,
            };
            for line in &mut placed {
                line.origin.y += shift;
            }
        }
        placed
    }
}

fn pixels(value: &str) -> Option<f32> {
    value
        .strip_suffix("px")?
        .trim()
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite())
}

fn padding(style: &str) -> [f32; 4] {
    let values: Option<Vec<_>> = declaration(style, "padding")
        .unwrap_or_default()
        .split_whitespace()
        .map(|v| if v == "0" { Some(0.0) } else { pixels(v) })
        .collect();
    match values.as_deref() {
        Some([all]) => [*all; 4],
        Some([vertical, horizontal]) => [*vertical, *horizontal, *vertical, *horizontal],
        Some([top, horizontal, bottom]) => [*top, *horizontal, *bottom, *horizontal],
        Some([top, right, bottom, left]) => [*top, *right, *bottom, *left],
        _ => [0.0; 4],
    }
}

fn hit_test(placed: &[PlacedLine], lines: &[Line], pos: Pos2) -> CursorPos {
    let line = placed.iter().enumerate().min_by(|(_, a), (_, b)| {
        let distance = |line: &PlacedLine| {
            let rect = line.galley.rect.translate(line.origin.to_vec2());
            (rect.top() - pos.y).max(pos.y - rect.bottom()).max(0.0)
        };
        distance(a).total_cmp(&distance(b))
    });
    let Some((index, line)) = line else {
        return CursorPos {
            line: 0,
            char_idx: 0,
        };
    };
    let caret = line.galley.cursor_from_pos(pos - line.origin);
    CursorPos {
        line: index,
        char_idx: caret.index.0.min(line_text_len(&lines[index])),
    }
}

impl TextEditor {
    pub fn new() -> Self {
        Self {
            cursor: CursorPos {
                line: 0,
                char_idx: 0,
            },
            anchor: None,
            undo: Vec::new(),
            redo: Vec::new(),
            observed_lines: None,
        }
    }

    /// Current selection as the per-line sparse array `apply_style_to_selection` expects,
    /// or `None` for every line if the cursor is merely placed (not a range selection).
    fn selection_per_line(&self, line_count: usize) -> Vec<Option<LineSelection>> {
        let mut out = vec![None; line_count];
        let Some(anchor) = self.anchor else {
            return out;
        };
        if line_count == 0 {
            return out;
        }

        let (lo, hi) = if (anchor.line, anchor.char_idx) <= (self.cursor.line, self.cursor.char_idx)
        {
            (anchor, self.cursor)
        } else {
            (self.cursor, anchor)
        };

        if lo.line == hi.line {
            out[lo.line] = Some(LineSelection {
                start: lo.char_idx,
                end: hi.char_idx,
            });
            return out;
        }
        out[lo.line] = Some(LineSelection {
            start: lo.char_idx,
            end: usize::MAX,
        }); // clamped per-line below by caller
        for selection in &mut out[lo.line + 1..hi.line] {
            *selection = Some(LineSelection {
                start: 0,
                end: usize::MAX,
            });
        }
        out[hi.line] = Some(LineSelection {
            start: 0,
            end: hi.char_idx,
        });
        out
    }

    pub fn has_selection(&self) -> bool {
        self.anchor.is_some_and(|a| a != self.cursor)
    }

    /// Applies a style change to the current selection (or does nothing if the cursor is
    /// merely placed with no range) - the toolbar's entry point into the ported logic.
    pub fn apply_style(&mut self, item: &mut Item, change: StyleChange) {
        self.sync_history(item);
        self.clamp_cursor(item);
        let Some(lines) = item.lines.as_mut() else {
            return;
        };
        if !self.has_selection() {
            return;
        }
        let before = self.snapshot(lines);
        let selection = self.selection_per_line(lines.len());
        for (line, sel) in lines.iter_mut().zip(selection) {
            let Some(sel) = sel else { continue };
            let mut offset = 0;
            let mut runs = Vec::new();
            for run in &line.text {
                let len = run.value.chars().count();
                let start = sel.start.saturating_sub(offset).min(len);
                let end = sel.end.saturating_sub(offset).min(len);
                offset += len;
                if start >= end {
                    runs.push(run.clone());
                    continue;
                }
                for (from, to, selected) in
                    [(0, start, false), (start, end, true), (end, len, false)]
                {
                    if from == to {
                        continue;
                    }
                    let mut part = run.clone();
                    part.value = run.value.chars().skip(from).take(to - from).collect();
                    if selected {
                        part.style = match &change {
                            StyleChange::KeyValue { key, value } => {
                                add_style_string(&part.style, key, *value)
                            }
                            StyleChange::Replace(style) => style.to_string(),
                        };
                    }
                    runs.push(part);
                }
            }
            line.text = runs;
        }
        self.record_edit(before, lines);
    }

    fn clamp_cursor(&mut self, item: &Item) {
        let lines = item.lines.as_deref().unwrap_or_default();
        let clamp = |pos: &mut CursorPos| {
            pos.line = pos.line.min(lines.len().saturating_sub(1));
            pos.char_idx = pos
                .char_idx
                .min(lines.get(pos.line).map(line_text_len).unwrap_or(0));
        };
        clamp(&mut self.cursor);
        if let Some(anchor) = &mut self.anchor {
            clamp(anchor);
        }
    }

    fn snapshot(&self, lines: &[Line]) -> EditState {
        EditState {
            lines: lines.to_vec(),
            cursor: self.cursor,
            anchor: self.anchor,
        }
    }

    fn sync_history(&mut self, item: &Item) {
        if self.observed_lines.as_ref() != item.lines.as_ref() {
            self.undo.clear();
            self.redo.clear();
            self.observed_lines = item.lines.clone();
        }
    }

    fn record_edit(&mut self, before: EditState, lines: &[Line]) {
        if before.lines != lines {
            if self.undo.len() == HISTORY_LIMIT {
                self.undo.remove(0);
            }
            self.undo.push(before);
            self.redo.clear();
        }
        self.observed_lines = Some(lines.to_vec());
    }

    fn restore_history(&mut self, lines: &mut Vec<Line>, redo: bool) {
        let state = if redo {
            self.redo.pop()
        } else {
            self.undo.pop()
        };
        let Some(state) = state else { return };
        let current = self.snapshot(lines);
        if redo {
            self.undo.push(current);
        } else {
            self.redo.push(current);
        }
        *lines = state.lines;
        self.cursor = state.cursor;
        self.anchor = state.anchor;
        self.observed_lines = Some(lines.clone());
    }

    fn selection_bounds(&self) -> Option<(CursorPos, CursorPos)> {
        let anchor = self.anchor.filter(|a| *a != self.cursor)?;
        Some(
            if (anchor.line, anchor.char_idx) <= (self.cursor.line, self.cursor.char_idx) {
                (anchor, self.cursor)
            } else {
                (self.cursor, anchor)
            },
        )
    }

    fn selected_text(&self, lines: &[Line]) -> Option<String> {
        let (lo, hi) = self.selection_bounds()?;
        Some(
            (lo.line..=hi.line)
                .map(|i| {
                    let start = if i == lo.line { lo.char_idx } else { 0 };
                    let end = if i == hi.line {
                        hi.char_idx
                    } else {
                        line_text_len(&lines[i])
                    };
                    lines[i]
                        .text
                        .iter()
                        .flat_map(|r| r.value.chars())
                        .skip(start)
                        .take(end - start)
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }

    fn replace_selection(&mut self, lines: &mut Vec<Line>, text: &str) {
        // Clipboard line endings become structural lines, never embedded CR characters.
        // Tabs are valid pasted content; other control characters are ignored.
        let text: String = text
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .chars()
            .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
            .collect();
        if text.is_empty() {
            return;
        }
        if lines.is_empty() {
            lines.push(Line {
                align: String::new(),
                text: Vec::new(),
                chords: None,
            });
        }
        self.delete_selection_if_any(lines);
        for (i, part) in text.split('\n').enumerate() {
            if i != 0 {
                let tail = split_line_at(&mut lines[self.cursor.line], self.cursor.char_idx);
                lines.insert(self.cursor.line + 1, tail);
                self.cursor = CursorPos {
                    line: self.cursor.line + 1,
                    char_idx: 0,
                };
            }
            let count = part.chars().count();
            if let Some(chords) = &mut lines[self.cursor.line].chords {
                for chord in chords {
                    if chord.pos >= self.cursor.char_idx as i64 {
                        chord.pos += count as i64;
                    }
                }
            }
            insert_text(&mut lines[self.cursor.line], self.cursor.char_idx, part);
            self.cursor.char_idx += count;
        }
        self.anchor = None;
    }

    /// Returns whether this event belongs to the focused editor. Clipboard commands use
    /// egui's platform events, not raw C/X/V keys, so they cannot execute twice.
    fn handle_event(
        &mut self,
        ctx: &egui::Context,
        lines: &mut Vec<Line>,
        event: &egui::Event,
    ) -> bool {
        let before = self.snapshot(lines);
        match event {
            egui::Event::Text(text) | egui::Event::Paste(text) => {
                self.replace_selection(lines, text)
            }
            egui::Event::Copy | egui::Event::Cut => {
                if let Some(text) = self.selected_text(lines) {
                    ctx.copy_text(text);
                    if matches!(event, egui::Event::Cut) {
                        self.delete_selection_if_any(lines);
                    }
                }
            }
            egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => {
                let command = (modifiers.command || modifiers.ctrl) && !modifiers.alt;
                if command {
                    match key {
                        Key::A if !modifiers.shift => {
                            self.anchor = Some(CursorPos {
                                line: 0,
                                char_idx: 0,
                            });
                            self.cursor = CursorPos {
                                line: lines.len().saturating_sub(1),
                                char_idx: lines.last().map(line_text_len).unwrap_or(0),
                            };
                        }
                        Key::Z => {
                            self.restore_history(lines, modifiers.shift);
                            return true;
                        }
                        Key::Y if !modifiers.shift => {
                            self.restore_history(lines, true);
                            return true;
                        }
                        _ => return false,
                    }
                } else if modifiers.alt || modifiers.mac_cmd {
                    return false;
                } else {
                    match key {
                        Key::Enter => self.replace_selection(lines, "\n"),
                        Key::Backspace | Key::Delete => {
                            if self.has_selection() {
                                self.delete_selection_if_any(lines);
                            } else if !lines.is_empty() {
                                if *key == Key::Backspace {
                                    if self.cursor.char_idx > 0 {
                                        delete_range(
                                            &mut lines[self.cursor.line],
                                            self.cursor.char_idx - 1,
                                            self.cursor.char_idx,
                                        );
                                        self.cursor.char_idx -= 1;
                                    } else if self.cursor.line > 0 {
                                        let previous = self.cursor.line - 1;
                                        let len = line_text_len(&lines[previous]);
                                        join_lines(lines, previous);
                                        self.cursor = CursorPos {
                                            line: previous,
                                            char_idx: len,
                                        };
                                    }
                                } else {
                                    let len = line_text_len(&lines[self.cursor.line]);
                                    if self.cursor.char_idx < len {
                                        delete_range(
                                            &mut lines[self.cursor.line],
                                            self.cursor.char_idx,
                                            self.cursor.char_idx + 1,
                                        );
                                    } else if self.cursor.line + 1 < lines.len() {
                                        join_lines(lines, self.cursor.line);
                                    }
                                }
                            }
                            self.anchor = None;
                        }
                        Key::ArrowLeft if !lines.is_empty() => {
                            self.move_cursor(lines, -1, modifiers.shift)
                        }
                        Key::ArrowRight if !lines.is_empty() => {
                            self.move_cursor(lines, 1, modifiers.shift)
                        }
                        Key::ArrowUp if !lines.is_empty() => {
                            self.move_line(lines, -1, modifiers.shift)
                        }
                        Key::ArrowDown if !lines.is_empty() => {
                            self.move_line(lines, 1, modifiers.shift)
                        }
                        Key::Home | Key::End if !lines.is_empty() => {
                            if modifiers.shift {
                                self.anchor.get_or_insert(self.cursor);
                            } else {
                                self.anchor = None;
                            }
                            self.cursor.char_idx = if *key == Key::Home {
                                0
                            } else {
                                line_text_len(&lines[self.cursor.line])
                            };
                        }
                        _ => return false,
                    }
                }
            }
            _ => return false,
        }
        self.record_edit(before, lines);
        true
    }

    /// Draws the item's lines with a caret and selection, and handles editing input.
    pub fn show(&mut self, ui: &mut egui::Ui, rect: Rect, item: &mut Item) -> bool {
        self.show_text(ui, rect, item, None, None)
    }

    pub(crate) fn show_inline(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        item: &mut Item,
        scale: f32,
        start_at: Option<Pos2>,
    ) -> bool {
        if item.lines.is_none() {
            let mut editable = Item {
                lines: Some(Vec::new()),
                ..item.clone()
            };
            if self.show_text(ui, rect, &mut editable, Some(scale), start_at) {
                item.lines = editable.lines;
                return true;
            }
            return false;
        }
        self.show_text(ui, rect, item, Some(scale), start_at)
    }

    pub(crate) fn widget_id(scope_id: egui::Id) -> egui::Id {
        scope_id.with("text_editor")
    }

    pub(crate) fn selection(&self, item: &Item) -> Option<Vec<Option<LineSelection>>> {
        self.has_selection()
            .then(|| self.selection_per_line(item.lines.as_ref().map_or(0, Vec::len)))
    }

    fn show_text(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        item: &mut Item,
        scale: Option<f32>,
        start_at: Option<Pos2>,
    ) -> bool {
        self.sync_history(item);
        self.clamp_cursor(item);
        let Some(lines) = item.lines.as_mut() else {
            return false;
        };
        let before = lines.clone();
        let layout = TextLayout {
            scale,
            style: if scale.is_some() { &item.style } else { "" },
            align: item.align.as_deref().unwrap_or_default(),
        };

        let response = ui
            .interact(
                rect,
                Self::widget_id(ui.scope_id()),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(egui::CursorIcon::Text);
        if let Some(pos) = start_at.or(response.interact_pointer_pos()) {
            if start_at.is_some() || response.drag_started() || response.clicked() {
                if start_at.is_none() && ui.input(|i| i.modifiers.shift) {
                    self.anchor.get_or_insert(self.cursor);
                } else {
                    self.anchor = None;
                }
                self.cursor = hit_test(&layout.lines(ui, rect, lines), lines, pos);
            } else if response.dragged() {
                self.anchor.get_or_insert(self.cursor);
                self.cursor = hit_test(&layout.lines(ui, rect, lines), lines, pos);
            }
        }

        // The wrapper owns focus. Leave unrelated shortcuts and pointer events intact.
        let events = ui.input(|i| i.events.clone());
        let mut consumed = Vec::new();
        for (i, event) in events.iter().enumerate() {
            if self.handle_event(ui.ctx(), lines, event) {
                consumed.push(i);
            }
        }
        ui.input_mut(|input| {
            let mut index = 0;
            input.events.retain(|_| {
                let keep = !consumed.contains(&index);
                index += 1;
                keep
            });
        });

        let painter = ui.painter();
        let mut layout_lines = layout.lines(ui, rect, lines);
        if layout_lines.is_empty() {
            layout_lines = layout.lines(ui, rect, &Item::text("").lines.unwrap_or_default());
        }
        let selection = self.selection_per_line(lines.len());
        let highlight = ui.visuals().selection.bg_fill.gamma_multiply(0.6);
        for (index, line) in layout_lines.iter().enumerate() {
            if let Some(Some(range)) = selection.get(index) {
                let end = range.end.min(line_text_len(&lines[index]));
                let mut offset = 0;
                for row in &line.galley.rows {
                    let len = row.glyphs.len();
                    let start = range.start.saturating_sub(offset).min(len);
                    let end = end.saturating_sub(offset).min(len);
                    if start < end {
                        let left = row.x_offset(start.into());
                        let right = row.x_offset(end.into());
                        let origin = line.origin + row.pos.to_vec2();
                        painter.rect_filled(
                            Rect::from_min_max(
                                origin + Vec2::new(left, 0.0),
                                origin + Vec2::new(right, row.size.y),
                            ),
                            0.0,
                            highlight,
                        );
                    }
                    offset += row.char_count_including_newline().0;
                }
            }
            painter.galley(line.origin, line.galley.clone(), Color32::WHITE);
        }
        if let Some(line) = layout_lines.get(self.cursor.line) {
            let caret = line
                .galley
                .pos_from_cursor(CCursor::new(self.cursor.char_idx))
                .translate(line.origin.to_vec2());
            painter.vline(
                caret.left(),
                caret.y_range(),
                Stroke::new(1.5, crate::editbox::ACCENT),
            );
        }

        *lines != before
    }

    fn delete_selection_if_any(&mut self, lines: &mut Vec<Line>) {
        if !self.has_selection() {
            return;
        }
        let Some(anchor) = self.anchor else { return };
        let (lo, hi) = if (anchor.line, anchor.char_idx) <= (self.cursor.line, self.cursor.char_idx)
        {
            (anchor, self.cursor)
        } else {
            (self.cursor, anchor)
        };

        if lo.line == hi.line {
            delete_range(&mut lines[lo.line], lo.char_idx, hi.char_idx);
        } else {
            let lo_len = line_text_len(&lines[lo.line]);
            delete_range(&mut lines[lo.line], lo.char_idx, lo_len);
            delete_range(&mut lines[hi.line], 0, hi.char_idx);
            lines.drain((lo.line + 1)..hi.line);
            join_lines(lines, lo.line);
        }

        self.cursor = lo;
        self.anchor = None;
    }

    fn move_cursor(&mut self, lines: &[Line], delta: i64, extend: bool) {
        if !extend {
            if let Some((lo, hi)) = self.selection_bounds() {
                self.cursor = if delta < 0 { lo } else { hi };
                self.anchor = None;
                return;
            }
            self.anchor = None;
        } else {
            self.anchor.get_or_insert(self.cursor);
        }

        if delta < 0 {
            if self.cursor.char_idx > 0 {
                self.cursor.char_idx -= 1;
            } else if self.cursor.line > 0 {
                self.cursor.line -= 1;
                self.cursor.char_idx = line_text_len(&lines[self.cursor.line]);
            }
        } else {
            let len = line_text_len(&lines[self.cursor.line]);
            if self.cursor.char_idx < len {
                self.cursor.char_idx += 1;
            } else if self.cursor.line + 1 < lines.len() {
                self.cursor.line += 1;
                self.cursor.char_idx = 0;
            }
        }
    }

    fn move_line(&mut self, lines: &[Line], delta: i64, extend: bool) {
        if !extend {
            self.anchor = None;
        } else {
            self.anchor.get_or_insert(self.cursor);
        }

        let new_line = self.cursor.line as i64 + delta;
        if new_line < 0 || new_line as usize >= lines.len() {
            return;
        }
        self.cursor.line = new_line as usize;
        self.cursor.char_idx = self
            .cursor
            .char_idx
            .min(line_text_len(&lines[self.cursor.line]));
    }
}

/// Splits a line in two at `pos`, returning the new (second) line and leaving the original
/// holding everything before `pos` - the "Enter" keystroke's structural operation, which has
/// no JS counterpart to port since the DOM just inserts a `<br>` there.
fn split_line_at(line: &mut Line, pos: usize) -> Line {
    let mut tail = line.clone();
    tail.text.clear();
    let mut head_runs = Vec::new();
    let mut offset = 0;
    for run in &line.text {
        let len = run.value.chars().count();
        let split = pos.saturating_sub(offset).min(len);
        if split > 0 || offset + len == pos {
            let mut head = run.clone();
            head.value = run.value.chars().take(split).collect();
            head_runs.push(head);
        }
        if split < len || offset + len == pos {
            let mut rest = run.clone();
            rest.value = run.value.chars().skip(split).collect();
            tail.text.push(rest);
        }
        offset += len;
    }
    if head_runs.is_empty() {
        if let Some(run) = line.text.first() {
            let mut empty = run.clone();
            empty.value.clear();
            head_runs.push(empty);
        }
    }
    line.text = head_runs;
    // Chord positions are line-relative; keep their records with the corresponding text.
    if let Some(chords) = &mut line.chords {
        let mut following = Vec::new();
        chords.retain(|chord| {
            if chord.pos >= pos as i64 {
                let mut moved = chord.clone();
                moved.pos -= pos as i64;
                following.push(moved);
                false
            } else {
                true
            }
        });
        tail.chords = Some(following);
    }
    tail
}

/// The model helper combines runs by CSS alone. Keep full run records here so distinct
/// dynamic/template metadata and unknown CSS survive deletion, including an empty line.
fn delete_range(line: &mut Line, start: usize, end: usize) {
    if start >= end {
        return;
    }
    let fallback = line.text.first().cloned();
    if let Some(chords) = &mut line.chords {
        chords.retain_mut(|chord| {
            if chord.pos >= end as i64 {
                chord.pos -= (end - start) as i64;
                true
            } else {
                chord.pos < start as i64
            }
        });
    }
    let mut offset = 0;
    line.text.retain_mut(|run| {
        let len = run.value.chars().count();
        let from = start.saturating_sub(offset).min(len);
        let to = end.saturating_sub(offset).min(len);
        offset += len;
        if from >= to {
            return true;
        }
        run.value = run
            .value
            .chars()
            .enumerate()
            .filter_map(|(i, c)| (i < from || i >= to).then_some(c))
            .collect();
        !run.value.is_empty()
    });
    if line.text.is_empty() {
        if let Some(mut run) = fallback {
            run.value.clear();
            line.text.push(run);
        }
    }
}

fn join_lines(lines: &mut Vec<Line>, index: usize) {
    let offset = line_text_len(&lines[index]) as i64;
    let next = lines.remove(index + 1);
    lines[index].text.extend(next.text);
    if let Some(chords) = next.chords {
        lines[index]
            .chords
            .get_or_insert_with(Vec::new)
            .extend(chords.into_iter().map(|mut chord| {
                chord.pos += offset;
                chord
            }));
    }
}

impl Default for TextEditor {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers};
    use proworship_model::{Chords, TextRun};

    fn pos(line: usize, char_idx: usize) -> CursorPos {
        CursorPos { line, char_idx }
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

    fn plain(item: &Item) -> String {
        item.lines
            .as_ref()
            .unwrap()
            .iter()
            .map(|line| {
                line.text
                    .iter()
                    .map(|run| run.value.as_str())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn frame(
        ctx: &egui::Context,
        editor: &mut TextEditor,
        item: &mut Item,
        events: Vec<Event>,
    ) -> (bool, egui::FullOutput, Vec<Event>) {
        let mut changed = false;
        let mut remaining = Vec::new();
        let mut output = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                changed = editor.show(
                    ui,
                    Rect::from_min_size(Pos2::ZERO, Vec2::new(600.0, 400.0)),
                    item,
                );
                remaining = ui.input(|i| i.events.clone());
            },
        );
        output.textures_delta.clear();
        (changed, output, remaining)
    }

    fn copied(output: &egui::FullOutput) -> Vec<&str> {
        output
            .platform_output
            .commands
            .iter()
            .filter_map(|command| match command {
                egui::OutputCommand::CopyText(text) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    fn rich_item() -> Item {
        let mut item = Item::text("");
        item.extra.insert(
            "unknownFutureField".into(),
            serde_json::json!({"keep": [1, 2]}),
        );
        item.lines = Some(vec![Line {
            align: "text-align:center;future-align:keep;".into(),
            text: vec![
                TextRun {
                    value: "héllo".into(),
                    style: "color:#ff0000;future-css:keep;".into(),
                    custom_type: Some("disableTemplate".into()),
                    source_dynamic_key: Some("first".into()),
                },
                TextRun {
                    value: "世界".into(),
                    style: "color:#0000ff;".into(),
                    custom_type: Some("future-type".into()),
                    source_dynamic_key: Some("second".into()),
                },
            ],
            chords: None,
        }]);
        item
    }

    #[test]
    fn paste_replaces_unicode_selection_preserving_runs_and_item_metadata() {
        let ctx = egui::Context::default();
        let mut editor = TextEditor::new();
        let mut item = rich_item();
        let original = item.clone();
        editor.anchor = Some(pos(0, 2));
        editor.cursor = pos(0, 6);
        let (changed, _, remaining) = frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![Event::Paste("🙂".into())],
        );
        assert!(changed);
        assert!(remaining.is_empty());
        assert_eq!(plain(&item), "hé🙂界");
        assert_eq!(editor.cursor, pos(0, 3));
        assert!(!editor.has_selection());
        let runs = &item.lines.as_ref().unwrap()[0].text;
        let original_runs = &original.lines.as_ref().unwrap()[0].text;
        assert_eq!(runs.len(), 2);
        for (run, original) in runs.iter().zip(original_runs) {
            assert_eq!(run.style, original.style);
            assert_eq!(run.custom_type, original.custom_type);
            assert_eq!(run.source_dynamic_key, original.source_dynamic_key);
        }
        assert_eq!(item.extra, original.extra);
    }

    #[test]
    fn multiline_paste_normalizes_line_endings_and_preserves_blank_lines() {
        let ctx = egui::Context::default();
        let mut editor = TextEditor::new();
        let mut item = Item::text("prefixTAIL");
        editor.cursor = pos(0, 6);
        frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![Event::Paste("α\r\n\rβ\n\t\n".into())],
        );
        assert_eq!(plain(&item), "prefixα\n\nβ\n\t\nTAIL");
        assert_eq!(editor.cursor, pos(4, 0));
        assert_eq!(item.lines.as_ref().unwrap().len(), 5);
        assert!(item
            .lines
            .as_ref()
            .unwrap()
            .iter()
            .flat_map(|l| &l.text)
            .all(|r| !r.value.contains(['\r', '\n'])));
        frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![key(Key::Z, Modifiers::COMMAND)],
        );
        assert_eq!(plain(&item), "prefixTAIL");
        assert_eq!(editor.cursor, pos(0, 6));
    }

    #[test]
    fn multiline_selection_copy_cut_and_undo_restore_exact_rich_state() {
        let ctx = egui::Context::default();
        let mut editor = TextEditor::new();
        let mut item = rich_item();
        frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![Event::Paste("one\ntwo\n".into())],
        );
        editor.anchor = Some(pos(2, 2)); // reversed selection
        editor.cursor = pos(0, 1);
        let original = item.clone();
        let (changed, output, remaining) = frame(&ctx, &mut editor, &mut item, vec![Event::Copy]);
        assert!(!changed);
        assert_eq!(copied(&output), vec!["ne\ntwo\nhé"]);
        assert!(remaining.is_empty());
        let (changed, output, _) = frame(&ctx, &mut editor, &mut item, vec![Event::Cut]);
        assert!(changed);
        assert_eq!(copied(&output), vec!["ne\ntwo\nhé"]);
        assert_eq!(plain(&item), "ollo世界");
        frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![key(Key::Z, Modifiers::COMMAND)],
        );
        assert_eq!(item, original);
        assert_eq!(editor.anchor, Some(pos(2, 2)));
        assert_eq!(editor.cursor, pos(0, 1));
        frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![Event::Paste("NEW\nEND".into())],
        );
        assert_eq!(plain(&item), "oNEW\nENDllo世界");
        assert_eq!(editor.cursor, pos(1, 3));
    }

    #[test]
    fn select_all_supports_command_and_control_and_clipboard_keys_are_not_reprocessed() {
        for modifiers in [Modifiers::COMMAND, Modifiers::CTRL] {
            let ctx = egui::Context::default();
            let mut editor = TextEditor::new();
            let mut item = Item::text("abc");
            let (_, _, remaining) =
                frame(&ctx, &mut editor, &mut item, vec![key(Key::A, modifiers)]);
            assert!(remaining.is_empty());
            assert_eq!(
                editor.selected_text(item.lines.as_ref().unwrap()),
                Some("abc".into())
            );
            let raw_cut = key(Key::X, modifiers);
            let (_, output, remaining) = frame(
                &ctx,
                &mut editor,
                &mut item,
                vec![raw_cut.clone(), Event::Cut],
            );
            assert_eq!(copied(&output), vec!["abc"]);
            assert_eq!(remaining, vec![raw_cut]);
            assert_eq!(plain(&item), "");
            assert_eq!(editor.undo.len(), 1);
        }
    }

    #[test]
    fn undo_redo_restores_formatting_metadata_and_selection() {
        let ctx = egui::Context::default();
        let mut editor = TextEditor::new();
        let mut item = rich_item();
        let original = item.clone();
        editor.anchor = Some(pos(0, 1));
        editor.cursor = pos(0, 6);
        editor.apply_style(
            &mut item,
            StyleChange::KeyValue {
                key: "font-weight",
                value: Some("bold"),
            },
        );
        let formatted = item.clone();
        assert_ne!(formatted, original);
        assert_eq!(formatted.lines.as_ref().unwrap()[0].text.len(), 4);
        frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![key(Key::Z, Modifiers::COMMAND)],
        );
        assert_eq!(item, original);
        assert_eq!(editor.anchor, Some(pos(0, 1)));
        assert_eq!(editor.cursor, pos(0, 6));
        frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![key(Key::Z, Modifiers::COMMAND | Modifiers::SHIFT)],
        );
        assert_eq!(item, formatted);
        frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![key(Key::Z, Modifiers::CTRL)],
        );
        frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![key(Key::Y, Modifiers::CTRL)],
        );
        assert_eq!(item, formatted);
        assert_eq!(item.extra, original.extra);
    }

    #[test]
    fn undo_boundaries_and_noop_edits_do_not_dirty_or_destroy_redo() {
        let ctx = egui::Context::default();
        let mut editor = TextEditor::new();
        let mut item = Item::text("");
        for event in [
            key(Key::Backspace, Modifiers::NONE),
            key(Key::Delete, Modifiers::NONE),
            key(Key::Z, Modifiers::COMMAND),
            key(Key::Y, Modifiers::CTRL),
            Event::Cut,
            Event::Copy,
            Event::Paste(String::new()),
        ] {
            let (changed, output, _) = frame(&ctx, &mut editor, &mut item, vec![event]);
            assert!(!changed);
            assert!(copied(&output).is_empty());
        }
        assert!(editor.undo.is_empty());
        frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![Event::Text("a".into()), Event::Text("b".into())],
        );
        frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![key(Key::Z, Modifiers::COMMAND)],
        );
        assert_eq!(plain(&item), "a");
        // At the end, Delete changes nothing and leaves the redo entry intact.
        assert!(
            !frame(
                &ctx,
                &mut editor,
                &mut item,
                vec![key(Key::Delete, Modifiers::NONE)]
            )
            .0
        );
        frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![key(Key::Y, Modifiers::CTRL)],
        );
        assert_eq!(plain(&item), "ab");
        assert!(
            !frame(
                &ctx,
                &mut editor,
                &mut item,
                vec![key(Key::Y, Modifiers::CTRL)]
            )
            .0
        );
        frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![
                key(Key::Z, Modifiers::COMMAND),
                Event::Text("c".into()),
                key(Key::Y, Modifiers::CTRL),
            ],
        );
        assert_eq!(plain(&item), "ac");
        assert!(editor.redo.is_empty());
    }

    #[test]
    fn empty_line_collection_is_editable_and_undo_restores_it() {
        let ctx = egui::Context::default();
        let mut editor = TextEditor::new();
        let mut item = Item {
            lines: Some(Vec::new()),
            ..Default::default()
        };
        assert!(
            !frame(
                &ctx,
                &mut editor,
                &mut item,
                vec![
                    key(Key::A, Modifiers::COMMAND),
                    key(Key::Delete, Modifiers::NONE)
                ]
            )
            .0
        );
        frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![key(Key::Enter, Modifiers::NONE)],
        );
        assert_eq!(item.lines.as_ref().unwrap().len(), 2);
        assert_eq!(editor.cursor, pos(1, 0));
        frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![key(Key::Z, Modifiers::COMMAND)],
        );
        assert!(item.lines.as_ref().unwrap().is_empty());
        frame(&ctx, &mut editor, &mut item, vec![Event::Text("ok".into())]);
        assert_eq!(plain(&item), "ok");
    }

    #[test]
    fn enter_at_end_keeps_typing_style_and_chords_survive_split_join_undo() {
        let ctx = egui::Context::default();
        let mut editor = TextEditor::new();
        let mut item = rich_item();
        item.lines.as_mut().unwrap()[0].chords = Some(vec![Chords {
            id: "chord".into(),
            pos: 5,
            key: "Cm".into(),
        }]);
        let original = item.clone();
        editor.cursor = pos(0, 3);
        frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![key(Key::Enter, Modifiers::NONE)],
        );
        assert_eq!(plain(&item), "hél\nlo世界");
        assert_eq!(
            item.lines.as_ref().unwrap()[1].chords.as_ref().unwrap()[0].pos,
            2
        );
        frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![key(Key::Backspace, Modifiers::NONE)],
        );
        assert_eq!(plain(&item), "héllo世界");
        assert_eq!(
            item.lines.as_ref().unwrap()[0].chords,
            original.lines.as_ref().unwrap()[0].chords
        );
        frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![
                key(Key::Z, Modifiers::COMMAND),
                key(Key::Z, Modifiers::COMMAND),
            ],
        );
        assert_eq!(item, original);
        editor.cursor = pos(0, 7);
        frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![key(Key::Enter, Modifiers::NONE), Event::Text("!".into())],
        );
        let new_run = &item.lines.as_ref().unwrap()[1].text[0];
        assert_eq!(new_run.value, "!");
        assert_eq!(new_run.style, "color:#0000ff;");
        assert_eq!(new_run.source_dynamic_key.as_deref(), Some("second"));
    }

    #[test]
    fn deleting_first_run_neither_panics_nor_merges_distinct_metadata() {
        let ctx = egui::Context::default();
        let mut editor = TextEditor::new();
        let mut item = rich_item();
        let lines = item.lines.as_mut().unwrap();
        lines[0].text[1].style = lines[0].text[0].style.clone();
        frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![key(Key::Delete, Modifiers::NONE)],
        );
        assert_eq!(plain(&item), "éllo世界");
        assert_eq!(item.lines.as_ref().unwrap()[0].text.len(), 2);
        editor.anchor = Some(pos(0, 0));
        editor.cursor = pos(0, 4);
        frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![key(Key::Delete, Modifiers::NONE)],
        );
        assert_eq!(plain(&item), "世界");
        assert_eq!(
            item.lines.as_ref().unwrap()[0].text[0]
                .source_dynamic_key
                .as_deref(),
            Some("second")
        );
    }

    #[test]
    fn unrelated_shortcuts_are_left_available_and_navigation_is_not_an_edit() {
        let ctx = egui::Context::default();
        let mut editor = TextEditor::new();
        let mut item = Item::text("abc");
        let events = vec![
            key(Key::S, Modifiers::COMMAND),
            key(Key::A, Modifiers::COMMAND | Modifiers::ALT),
            key(Key::ArrowLeft, Modifiers::ALT),
            key(Key::Enter, Modifiers::COMMAND),
        ];
        let (changed, _, remaining) = frame(&ctx, &mut editor, &mut item, events.clone());
        assert!(!changed);
        assert_eq!(remaining, events);
        let (changed, _, remaining) = frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![
                key(Key::End, Modifiers::SHIFT),
                key(Key::ArrowLeft, Modifiers::NONE),
            ],
        );
        assert!(!changed);
        assert!(remaining.is_empty());
        assert_eq!(editor.cursor, pos(0, 0));
        assert!(!editor.has_selection());
        assert!(editor.undo.is_empty());
    }

    #[test]
    fn external_line_changes_invalidate_history_and_clamp_selection() {
        let ctx = egui::Context::default();
        let mut editor = TextEditor::new();
        let mut item = Item::text("abc");
        frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![Event::Paste("first\nsecond".into())],
        );
        editor.anchor = Some(pos(1, 6));
        item.lines = Item::text("outside").lines;
        let (changed, _, _) = frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![key(Key::Z, Modifiers::COMMAND)],
        );
        assert!(!changed);
        assert_eq!(plain(&item), "outside");
        assert_eq!(editor.anchor, Some(pos(0, 6)));
        assert!(editor.undo.is_empty());
        assert!(editor.redo.is_empty());
    }

    #[test]
    fn history_is_bounded_and_empty_paste_does_not_delete_selection() {
        let ctx = egui::Context::default();
        let mut editor = TextEditor::new();
        let mut item = Item::text("seed");
        for _ in 0..HISTORY_LIMIT + 1 {
            frame(&ctx, &mut editor, &mut item, vec![Event::Text("x".into())]);
        }
        assert_eq!(editor.undo.len(), HISTORY_LIMIT);
        for _ in 0..HISTORY_LIMIT + 1 {
            frame(
                &ctx,
                &mut editor,
                &mut item,
                vec![key(Key::Z, Modifiers::COMMAND)],
            );
        }
        assert_eq!(plain(&item), "xseed");
        frame(
            &ctx,
            &mut editor,
            &mut item,
            vec![key(Key::A, Modifiers::COMMAND)],
        );
        assert!(
            !frame(
                &ctx,
                &mut editor,
                &mut item,
                vec![Event::Paste("\0\u{7}".into())]
            )
            .0
        );
        assert_eq!(plain(&item), "xseed");
        assert!(editor.has_selection());
    }
}

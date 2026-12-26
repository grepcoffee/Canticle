//! Edit mode's left column, in place of the Library while editing (ProPresenter-style):
//! - **Slides**: every slide of the song as a small thumbnail (same renderer as slide
//!   cards) with its number and group label; click to edit that slide (`goto_slide`);
//!   up/down arrow keys move between slides when the list has focus.
//! - **Objects**: the edited slide's items top-most first, named with
//!   `slide_editor::item_label`; click selects on the canvas; drag to reorder (front/back);
//!   a lock toggle (`set_locked`); right-click: Duplicate, Delete, Bring to Front, Send to
//!   Back.
//! - A "Done" button returns to Show mode.

use eframe::egui;

use canticle_app::slide_editor::{item_label, SlideEditor};
use canticle_model::{LayoutCursor, Show};

use super::{output_view, sidebar_rows::item_row, slide_group_label, theme, CanticleApp};

#[derive(Clone, Copy)]
struct ObjectDrag {
    slide: egui::Id,
    index: usize,
}

enum ObjectAction {
    Select(usize),
    Lock(usize, bool),
    Move(usize, usize),
    Duplicate(usize),
    Delete(usize),
}

impl CanticleApp {
    /// Draw the edit-mode left column in `ui`.
    pub(super) fn editor_sidebar(&mut self, ui: &mut egui::Ui) {
        let done = ui
            .horizontal(|ui| {
                ui.strong("Slides");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.button("Done").clicked()
                })
                .inner
            })
            .inner;
        if done {
            self.leave_slide_editor();
            if !self.edit_mode {
                ui.ctx().request_repaint();
                return;
            }
        }

        let slides_height = (ui.available_height() - 30.0).max(0.0) * 0.58;
        ui.allocate_ui(egui::vec2(ui.available_width(), slides_height), |ui| {
            if let (Some(show), Some(cursor)) = (self.load_selected_show(), &self.current_cursor) {
                if let Some(resolved) = cursor.current(&show).filter(|_| !self.editor_notes_dirty) {
                    self.editor_notes.clone_from(&resolved.slide.notes);
                }
                if let Some(index) = self.editor_slides(ui, &show, cursor) {
                    self.apply_live_command(super::live_commands::LiveCommand::Cue(index));
                }
            } else {
                ui.weak("No slides");
            }
        });

        ui.separator();
        ui.strong("Objects");
        let Some(editor) = &mut self.editbox else {
            return;
        };
        let position = self
            .current_cursor
            .as_ref()
            .map(|cursor| (&cursor.layout_id, cursor.index));
        let slide = ui.make_persistent_id(("slide_objects", self.selected, position));
        if editor_objects(ui, editor, slide) {
            self.mark_editor_dirty();
        }
    }

    fn editor_slides(
        &self,
        ui: &mut egui::Ui,
        show: &Show,
        cursor: &LayoutCursor,
    ) -> Option<usize> {
        let len = cursor.len(show);
        if len == 0 {
            ui.weak("No slides");
            return None;
        }

        let list_id = ui.make_persistent_id("editor_slide_list");
        let list = ui.interact(
            ui.available_rect_before_wrap(),
            list_id,
            egui::Sense::click(),
        );
        let mut target = None;
        if list.has_focus() {
            ui.memory_mut(|memory| {
                memory.set_focus_lock_filter(
                    list_id,
                    egui::EventFilter {
                        vertical_arrows: true,
                        ..Default::default()
                    },
                )
            });
            target = ui.input_mut(|input| {
                let up = input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp);
                let down = input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown);
                if up {
                    (0..cursor.index.min(len))
                        .rev()
                        .find(|&i| cursor.resolve_at(show, i).is_some())
                } else if down {
                    (cursor.index + 1..len).find(|&i| cursor.resolve_at(show, i).is_some())
                } else {
                    None
                }
            });
        }

        let position = (self.selected, cursor.layout_id.clone(), cursor.index);
        let current_moved = ui.data_mut(|data| {
            let previous = data.get_temp::<(Option<usize>, String, usize)>(list_id);
            let changed = previous.as_ref() != Some(&position);
            data.insert_temp(list_id, position);
            changed
        });
        let reveal = target.or(current_moved.then_some(cursor.index));
        egui::ScrollArea::vertical()
            .id_salt("slide_thumbnails")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for index in 0..len {
                    let Some(slide) = cursor.resolve_at(show, index) else {
                        continue;
                    };
                    let (row, response) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 52.0),
                        egui::Sense::CLICK,
                    );
                    let current = index == cursor.index;
                    if reveal == Some(index) {
                        response.scroll_to_me(None);
                    }
                    if response.clicked() {
                        list.request_focus();
                        target = Some(index);
                    }
                    if !ui.is_rect_visible(row) {
                        continue;
                    }
                    if current || response.hovered() {
                        ui.painter().rect_filled(
                            row,
                            4.0,
                            if current {
                                theme::SELECTION
                            } else {
                                theme::PRIMARY_LIGHTER
                            },
                        );
                    }

                    let thumb = egui::Rect::from_min_size(
                        row.left_top() + egui::vec2(6.0, 4.0),
                        egui::vec2(76.0, 42.75),
                    );
                    let snapshot = self.slide_thumbnail_snapshot(show, &slide);
                    output_view::paint_thumbnail(
                        ui,
                        thumb,
                        &snapshot,
                        self.output_target_format,
                        usize::MAX - 1 - index,
                    );

                    let number = index + 1;
                    let title = slide_group_label(slide.slide)
                        .filter(|group| !group.is_empty())
                        .map_or_else(|| number.to_string(), |group| format!("{number}  {group}"));
                    let label = egui::Rect::from_min_max(
                        egui::pos2(thumb.right() + 8.0, row.top()),
                        row.right_bottom() - egui::vec2(4.0, 0.0),
                    );
                    ui.put(label, egui::Label::new(title).truncate().selectable(false));
                }
            });
        target
    }
}

fn editor_objects(ui: &mut egui::Ui, editor: &mut SlideEditor, slide: egui::Id) -> bool {
    let count = editor.items().len();
    if count == 0 {
        ui.weak("No objects");
        return false;
    }
    let mut action = None;
    egui::ScrollArea::vertical()
        .id_salt(slide)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for index in (0..count).rev() {
                let locked = editor.is_locked(index);
                let name = item_label(&editor.items()[index]);
                let row = ui.horizontal(|ui| {
                    let lock_width = 52.0;
                    let name_width =
                        (ui.available_width() - lock_width - ui.spacing().item_spacing.x).max(0.0);
                    let response = ui
                        .allocate_ui(egui::vec2(name_width, 26.0), |ui| {
                            item_row(ui, editor.selected_single() == Some(index), None, &name, "")
                        })
                        .inner;
                    let lock = ui.add_sized(
                        [lock_width, 22.0],
                        egui::Button::selectable(locked, if locked { "Locked" } else { "Lock" }),
                    );
                    if lock
                        .on_hover_text(if locked {
                            "Unlock object"
                        } else {
                            "Lock object"
                        })
                        .clicked()
                    {
                        action = Some(ObjectAction::Lock(index, !locked));
                    }
                    response
                });
                let response = row.inner;
                if response.clicked() {
                    action = Some(ObjectAction::Select(index));
                }
                response.dnd_set_drag_payload(ObjectDrag { slide, index });
                response.context_menu(|ui| {
                    let choices = [
                        ("Duplicate", true, ObjectAction::Duplicate(index)),
                        ("Delete", true, ObjectAction::Delete(index)),
                        (
                            "Bring to Front",
                            index != count - 1,
                            ObjectAction::Move(index, count - 1),
                        ),
                        ("Send to Back", index != 0, ObjectAction::Move(index, 0)),
                    ];
                    for (label, enabled, choice) in choices {
                        if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                            action = Some(choice);
                            ui.close();
                        }
                    }
                });

                let drag = row
                    .response
                    .dnd_hover_payload::<ObjectDrag>()
                    .filter(|drag| drag.slide == slide && drag.index < count);
                let drop = drag.zip(ui.input(|input| input.pointer.interact_pos()));
                if let Some((drag, pointer)) = drop {
                    let rect = row.response.rect;
                    let above = pointer.y < rect.center().y;
                    let insertion = index + usize::from(above);
                    let destination = insertion - usize::from(drag.index < insertion);
                    if destination != drag.index {
                        let y = if above { rect.top() } else { rect.bottom() };
                        ui.painter().hline(
                            rect.x_range(),
                            y,
                            egui::Stroke::new(2.0, theme::ACCENT),
                        );
                        if row.response.dnd_release_payload::<ObjectDrag>().is_some() {
                            action = Some(ObjectAction::Move(drag.index, destination));
                        }
                    }
                }
            }
        });
    match action {
        Some(ObjectAction::Select(index)) => {
            editor.select_item(index);
            false
        }
        Some(ObjectAction::Lock(index, locked)) => editor.set_locked(index, locked),
        Some(ObjectAction::Move(from, to)) => editor.move_item(from, to),
        Some(ObjectAction::Duplicate(index)) => editor.duplicate_item(index),
        Some(ObjectAction::Delete(index)) => editor.delete_item(index),
        None => false,
    }
}

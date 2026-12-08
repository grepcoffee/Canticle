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

use super::FreeShowApp;

impl FreeShowApp {
    /// Draw the edit-mode left column in `ui`.
    pub(super) fn editor_sidebar(&mut self, ui: &mut egui::Ui) {
        let _ = ui;
    }
}

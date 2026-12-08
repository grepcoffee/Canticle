//! The slide editor's Inspector (right column), ProPresenter-style but friendlier: every
//! control applies live (no Apply buttons), grouped in collapsible sections with plain
//! labels, and an "Apply to: This slide / Whole song" switch at the top.
//!
//! - Nothing selected: **Slide** — background colour, and a note that backgrounds/media are
//!   set from the Media drawer.
//! - Text item selected: **Text** (font, size, bold/italic/underline, colour, ALL CAPS,
//!   horizontal align, vertical align top/middle/bottom, line spacing, letter spacing,
//!   outline colour+width, shadow on/off+colour) and **Box** (size presets Full screen /
//!   Lower third / Centered / Top half / Bottom half, X Y W H, fill colour + opacity, corner
//!   radius, padding).
//! - Other items: **Box** only (plus the existing crop button for media).
//!
//! The selected-text editing box under the old inspector is gone: text is edited on the
//! canvas (double-click a text box).

use eframe::egui;
use freeshow_model::Item;

use crate::slide_editor::{ApplyScope, SongStyleChange};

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
/// place. `text_selection` is the text editor's current selection inside the selected item,
/// when the operator has selected part of the text (formatting then applies to that part
/// only, like today); `None` formats the whole box.
pub fn show(
    ui: &mut egui::Ui,
    items: &mut [Item],
    selected: Option<usize>,
    text_selection: Option<freeshow_model::LineSelection>,
    scope: &mut ApplyScope,
) -> InspectorOutcome {
    let _ = (ui, items, selected, text_selection, scope);
    InspectorOutcome::default()
}

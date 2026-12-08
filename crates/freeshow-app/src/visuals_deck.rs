//! The Visuals drawer tab: a Resolume-style grid of motion loops and stills (rows are
//! layers, columns are songs or moments). Drawing only; every intent is returned as a
//! [`VisualsAction`] for `visuals.rs` to apply. (visuals-deck: agent V3 implements.)

use super::visuals::VisualsAction;
use eframe::egui;

impl super::FreeShowApp {
    pub(super) fn show_visuals_tab(&mut self, ui: &mut egui::Ui) {
        if let Some(action) = deck_ui(ui, &self.visuals_deck, &self.visuals_live, self.selected.and_then(|i| self.listings.get(i)).map(|l| (l.id.as_str(), l.name.as_str()))) {
            self.apply_visuals_action(action);
        }
    }
}

/// `open_show`: id and name of the show open in the editor, for "Use for this song".
fn deck_ui(ui: &mut egui::Ui, _deck: &freeshow_model::VisualsDeck, _live: &super::visuals::VisualsLive, _open_show: Option<(&str, &str)>) -> Option<VisualsAction> {
    ui.weak("Visuals");
    None
}

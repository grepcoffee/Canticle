//! ProWorship ⇄ Resolume Arena: the link state, the Resolume drawer tab (a mirror of
//! Arena's composition with what's playing), song cues, and Settings › Integrations ›
//! Resolume. Talks to Arena only through `freeshow_resolume`.
//! (resolume: agent R2 implements; this file is the contract.)

use eframe::egui;

/// The app's Resolume link. Off until the church switches it on in Settings.
#[derive(Default)]
pub(super) struct ResolumeLink {
    pub(super) connection: Option<freeshow_resolume::Connection>,
}

impl ResolumeLink {
    /// Send a command if connected; does nothing otherwise.
    pub(super) fn send(&self, command: freeshow_resolume::Command) {
        if let Some(connection) = &self.connection {
            connection.send(command);
        }
    }
}

impl super::FreeShowApp {
    pub(super) fn show_resolume_tab(&mut self, ui: &mut egui::Ui) {
        ui.weak("Resolume");
    }
}

use canticle_compositor::overlay_paint::{OverlayBoxItem, OverlayTextItem};
use eframe::egui;

use super::{
    right_panel::{MessageDef, TransportMode},
    stage_layouts::{fitted_text, Align},
    CanticleApp,
};

const RECENT_LIMIT: usize = 10;
pub(super) const BAND_Y: f32 = 0.84;
const BAND_COLOR: [u8; 3] = [18, 18, 22];
const FONT_HEIGHT: f32 = 0.055;

pub(super) fn overlay(text: &str) -> (Vec<OverlayTextItem>, Vec<OverlayBoxItem>) {
    let text = OverlayTextItem {
        text: text.to_owned(),
        box_fraction: (0.04, 0.86, 0.92, 0.12),
        color: [255, 255, 255],
        font_size_fraction: FONT_HEIGHT,
        align: Default::default(),
    };
    let box_item = OverlayBoxItem {
        box_fraction: (0.0, BAND_Y, 1.0, 1.0 - BAND_Y),
        fill: Some(BAND_COLOR),
        border: None,
        is_circle: false,
    };
    (vec![text], vec![box_item])
}

impl CanticleApp {
    pub(super) fn show_audience_message(&mut self, index: usize) {
        let Some(message) = self.rp.data.messages.get(index) else {
            return;
        };
        if message.text.trim().is_empty() {
            return;
        }
        let message = message.clone();
        let recent = &mut self.rp.data.recent_messages;
        recent.retain(|item| item.text != message.text);
        recent.insert(0, message);
        recent.truncate(RECENT_LIMIT);
        self.rp.active_message = Some(index);
        self.rp.recent_message = None;
        self.rp.mode = TransportMode::Message;
        self.screen_test.end_for_live_or_clear();
        self.refresh_global_overlays();
    }

    pub(super) fn clear_messages(&mut self) {
        self.rp.active_message = None;
        self.rp.recent_message = None;
        self.stage.show_message(false);
        self.refresh_global_overlays();
    }

    pub(super) fn message_controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    self.rp.audience_message().is_some() || self.stage.message_shown,
                    egui::Button::new("Clear Messages"),
                )
                .clicked()
            {
                self.clear_messages();
            }
        });
        if self.rp.data.recent_messages.is_empty() {
            return;
        }
        egui::CollapsingHeader::new("Recent audience messages").show(ui, |ui| {
            let mut chosen = None;
            for (index, message) in self.rp.data.recent_messages.iter().enumerate() {
                if ui.add(egui::Button::new(&message.text).wrap()).clicked() {
                    chosen = Some(index);
                }
            }
            if let Some(index) = chosen {
                let message = self.rp.data.recent_messages.remove(index);
                self.rp.data.recent_messages.insert(0, message.clone());
                self.rp.active_message = None;
                self.rp.recent_message = Some(message);
                self.rp.mode = TransportMode::Message;
                self.screen_test.end_for_live_or_clear();
                self.refresh_global_overlays();
            }
        });
    }
}

impl super::right_panel::RightPanel {
    pub(super) fn audience_message(&self) -> Option<&MessageDef> {
        self.active_message
            .and_then(|i| self.data.messages.get(i))
            .or(self.recent_message.as_ref())
    }
}

pub(super) fn paint(ui: &mut egui::Ui, canvas: egui::Rect, text: &str) {
    let band = egui::Rect::from_min_max(
        egui::pos2(canvas.left(), canvas.top() + canvas.height() * BAND_Y),
        canvas.max,
    );
    let [red, green, blue] = BAND_COLOR;
    ui.painter()
        .rect_filled(band, 0.0, egui::Color32::from_rgb(red, green, blue));
    fitted_text(
        ui,
        band.shrink2(egui::vec2(canvas.width() * 0.04, band.height() * 0.12)),
        text,
        canvas.height() * FONT_HEIGHT,
        egui::Color32::WHITE,
        Align::Center,
        false,
    );
}

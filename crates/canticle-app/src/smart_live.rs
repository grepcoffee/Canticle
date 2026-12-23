//! Smart controls for use during a service.

use std::sync::{Arc, Weak};
use std::time::Duration;

use canticle_ai::scripture::{MatchKind, ScriptureIndex};
use eframe::egui::{self, text::LayoutJob, Color32, RichText, TextFormat};

use super::{
    smart::{Suggestion, SuggestionAction},
    theme, CanticleApp, DrawerTab, SettingsTab,
};

impl CanticleApp {
    pub(super) fn smart_live_toggle_listening(&mut self) {
        if self.smart.stt.listener.is_some() {
            self.smart_toggle_listening();
        } else if self.smart.stt.model == Some(canticle_stt::ModelIntegrity::Ok) {
            self.open_drawer_tab(DrawerTab::Smart);
            self.smart_toggle_listening();
        } else {
            self.open_smart_setup();
        }
    }

    /// Listening is not ready (speech model missing or Smart off): open Smart settings,
    /// or in Presenter, which has no Settings, say what is needed instead.
    pub(super) fn open_smart_setup(&mut self) {
        if self.shows(super::app_mode::Panel::Settings) {
            self.open_settings(SettingsTab::Smart);
        } else {
            self.library_message = Some(crate::notice::LibraryNotice::warn(
                "Listening is not set up on this computer. Switch to Setup and open Settings › Smart to get it ready.",
            ));
        }
    }

    pub(super) fn show_smart_live(&mut self, ui: &mut egui::Ui) {
        let area = ui.available_rect_before_wrap();
        if !self.smart.engine.settings.enabled {
            let height =
                3.0 * ui.spacing().interact_size.y + 2.0 * ui.spacing().item_spacing.y + 6.0;
            ui.add_space((area.height() - height).max(0.0) / 2.0);
            ui.vertical_centered(|ui| {
                ui.label(body("Smart features are off").strong());
                ui.add_space(6.0);
                if ui
                    .add(action_button("Turn On Smart Features", theme::ACCENT))
                    .clicked()
                {
                    self.smart.engine.settings.enabled = true;
                }
                if ui.button(body("Smart Settings…")).clicked() {
                    self.open_smart_setup();
                }
            });
            return;
        }

        const GUTTER: f32 = 22.0;
        let width = area.width() - 2.0 * GUTTER;
        let mut left = area.left();
        for (column, fraction) in [0.36, 0.37, 0.27].into_iter().enumerate() {
            let right = left + fraction * width;
            let rect = egui::Rect::from_min_max(
                egui::pos2(left, area.top()),
                egui::pos2(right, area.bottom()),
            );
            if column > 0 {
                ui.painter().vline(
                    left - GUTTER / 2.0,
                    area.y_range(),
                    egui::Stroke::new(1.0, theme::SEPARATOR),
                );
            }
            let mut column_ui = ui.new_child(egui::UiBuilder::new().id_salt(column).max_rect(rect));
            column_ui.set_clip_rect(ui.clip_rect().intersect(rect));
            column_ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            match column {
                0 => self.smart_live_transcript(&mut column_ui),
                1 => self.smart_live_detections(&mut column_ui),
                _ => self.smart_live_queue(&mut column_ui),
            }
            left = right + GUTTER;
        }
    }

    fn smart_live_transcript(&mut self, ui: &mut egui::Ui) {
        let listening = self.smart.stt.listener.is_some();
        let (label, color) = if listening {
            ("Stop", theme::SYS_RED)
        } else {
            ("Listen", theme::ACCENT)
        };
        if column_header(ui, "Live Transcript", |ui| {
            ui.add(action_button(label, color))
        })
        .clicked()
        {
            self.smart_live_toggle_listening();
        }

        let stt = &self.smart.stt;
        let (status, color) = if let Some(error) = &stt.error {
            (error.as_str(), theme::SYS_RED)
        } else if stt.listener.is_some() {
            ("Listening", theme::SYS_GREEN)
        } else if stt.download.is_some() {
            ("Downloading speech model…", theme::SYS_ORANGE)
        } else {
            match stt.model {
                Some(canticle_stt::ModelIntegrity::Ok) => {
                    ("Microphone ready", theme::TEXT_SECONDARY)
                }
                Some(_) => ("Speech model setup required", theme::SYS_ORANGE),
                None => {
                    ui.ctx().request_repaint_after(Duration::from_millis(200));
                    ("Checking speech model…", theme::TEXT_SECONDARY)
                }
            }
        };
        let level = stt
            .listener
            .as_ref()
            .map_or(0.0, |listener| listener.level());
        egui::Sides::new()
            .height(16.0)
            .shrink_left()
            .truncate()
            .show(
                ui,
                |ui| {
                    ui.add(egui::Label::new(caption(status).color(color)).truncate())
                        .on_hover_text(status);
                },
                |ui| {
                    meter(ui, 50.0, level, theme::SYS_GREEN)
                        .on_hover_text("Microphone input level");
                },
            );

        const INPUT_HEIGHT: f32 = 24.0;
        const TRANSCRIPT_PADDING: i8 = 9;
        let transcript_height =
            (ui.available_height() - INPUT_HEIGHT - ui.spacing().item_spacing.y).max(0.0);
        if transcript_height > 2.0 * f32::from(TRANSCRIPT_PADDING) {
            egui::Frame::new()
                .fill(theme::FIELD_BG)
                .stroke(hairline())
                .corner_radius(8)
                .inner_margin(TRANSCRIPT_PADDING)
                .show(ui, |ui| {
                    let scroll_height = (transcript_height
                        - 2.0 * (f32::from(TRANSCRIPT_PADDING) + hairline().width))
                        .max(0.0);
                    egui::ScrollArea::vertical()
                        .id_salt("transcript")
                        .max_height(scroll_height)
                        .auto_shrink([false, false])
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            if self.smart.transcript.is_empty() && self.smart.stt.interim.is_empty()
                            {
                                ui.label(body("Waiting for speech…").color(theme::TEXT_SECONDARY));
                            } else {
                                let index = self.smart.index.as_ref().map(|(_, index)| index);
                                let mut job = finalized_layout(ui, &self.smart.transcript, index);
                                if !stt.interim.is_empty() {
                                    let mut format = TextFormat::simple(
                                        egui::FontId::proportional(13.0),
                                        theme::TEXT_SECONDARY,
                                    );
                                    format.italics = true;
                                    if !job.text.is_empty() {
                                        job.append(" ", 0.0, format.clone());
                                    }
                                    append_transcript(
                                        &mut job,
                                        &stt.interim,
                                        index.map(Arc::as_ref),
                                        format,
                                    );
                                }
                                ui.label(job);
                            }
                        });
                });
        }

        let has_input = !self.smart.input.trim().is_empty();
        let (edit, send) = egui::Sides::new().height(INPUT_HEIGHT).shrink_left().show(
            ui,
            |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.smart.input)
                        .id_salt("smart_live_input")
                        .font(egui::FontId::proportional(13.0))
                        .hint_text("Type what was said…")
                        .desired_width(f32::INFINITY),
                )
            },
            |ui| ui.add_enabled(has_input, egui::Button::new(body("Send"))),
        );
        if send.clicked() || (edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
            let words = std::mem::take(&mut self.smart.input);
            self.smart_hear(&words);
            edit.request_focus();
        }
    }

    fn smart_live_detections(&mut self, ui: &mut egui::Ui) {
        self.pending_scripture_card(ui);
        let empty = self.smart.engine.suggestions.is_empty();
        if column_header(ui, "Detections", |ui| clear_button(ui, empty)).clicked() {
            self.smart.engine.suggestions.clear();
            self.smart.engine.smart_action = None;
            self.drop_pending_scripture();
        }
        let mut present = None;
        let mut enqueue = None;
        let mut dismiss = None;
        egui::ScrollArea::vertical()
            .id_salt("detections")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if let Some(status) = &self.smart.status {
                    ui.label(caption(status));
                }
                if self.smart.engine.suggestions.is_empty() {
                    let message = if self.bible.is_some() {
                        "No detections yet."
                    } else {
                        "Add a Bible to detect scripture."
                    };
                    ui.label(body(message).color(theme::TEXT_SECONDARY));
                }
                for suggestion in &self.smart.engine.suggestions {
                    ui.push_id(suggestion.id, |ui| {
                        card().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(body(&suggestion.content).strong());
                            let scripture = suggestion.scripture();
                            let kind = match &suggestion.action {
                                SuggestionAction::OpenBible(_) => "Translation",
                                SuggestionAction::GoToSlide { .. } => "Lyrics",
                                _ if scripture.is_some_and(|m| m.kind == MatchKind::Content) => {
                                    "Verse text"
                                }
                                _ => "Reference",
                            };
                            ui.horizontal(|ui| {
                                confidence(ui, suggestion.confidence);
                                ui.label(caption(kind));
                            });
                            if let Some(text) = scripture
                                .and_then(|m| self.scripture_text(m))
                                .filter(|text| !text.is_empty())
                            {
                                preview(ui, &text, 3);
                            }
                            let queued = self.smart.queue.iter().any(|s| s.id == suggestion.id);
                            let (action, remove) = egui::Sides::new().height(21.0).show(
                                ui,
                                |ui| {
                                    let present =
                                        ui.add(action_button("Present", theme::ACCENT)).clicked();
                                    let enqueue = ui
                                        .add_enabled(
                                            !queued,
                                            egui::Button::new(body(if queued {
                                                "Queued"
                                            } else {
                                                "Queue"
                                            })),
                                        )
                                        .clicked();
                                    (present, enqueue)
                                },
                                |ui| dismiss_button(ui, "Dismiss detection"),
                            );
                            if action.0 {
                                present = Some(suggestion.clone());
                            }
                            if action.1 {
                                enqueue = Some(suggestion.id);
                            }
                            if remove.clicked() {
                                dismiss = Some(suggestion.id);
                            }
                        });
                    });
                }
            });
        if let Some(suggestion) = present {
            self.smart.dequeue(suggestion.id);
            self.run_live_suggestion(suggestion);
        }
        if let Some(id) = enqueue {
            self.smart.enqueue(id);
        }
        if let Some(id) = dismiss {
            if self.smart.pending.as_ref().is_some_and(|pending| {
                self.smart
                    .engine
                    .suggestions
                    .iter()
                    .any(|s| s.id == id && s.content == pending.scripture.reference)
            }) {
                self.drop_pending_scripture();
            }
            self.smart.engine.remove(id);
        }
    }

    fn smart_live_queue(&mut self, ui: &mut egui::Ui) {
        let empty = self.smart.queue.is_empty();
        if column_header(ui, "Queue", |ui| clear_button(ui, empty)).clicked() {
            self.smart.queue.clear();
        }
        let mut present = None;
        let mut remove = None;
        egui::ScrollArea::vertical()
            .id_salt("queue")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if let Some(status) = self.song_follow.status() {
                    card().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(caption("Following").strong());
                            if status.paused {
                                ui.label(caption("Paused").color(theme::SYS_ORANGE));
                            }
                        });
                        ui.label(body(&status.song).strong());
                        if !status.section.is_empty() {
                            ui.label(caption(&status.section));
                        }
                        if let Some(line) = &status.line {
                            preview(ui, line, 2);
                        }
                        ui.horizontal_wrapped(|ui| {
                            confidence(ui, status.confidence);
                            let label = if status.paused {
                                "Resume Following"
                            } else {
                                "Take Over"
                            };
                            if ui.button(body(label)).clicked() {
                                self.song_follow_toggle_pause();
                            }
                        });
                    });
                }
                if self.smart.queue.is_empty() {
                    ui.label(body("Nothing queued.").color(theme::TEXT_SECONDARY));
                }
                for Suggestion { id, content, .. } in &self.smart.queue {
                    ui.push_id(id, |ui| {
                        card().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(body(content).strong());
                            let (go, discard) = egui::Sides::new().height(21.0).show(
                                ui,
                                |ui| ui.add(action_button("Present ▶", theme::ACCENT)),
                                |ui| dismiss_button(ui, "Remove from queue"),
                            );
                            if go.clicked() {
                                present = Some(*id);
                            }
                            if discard.clicked() {
                                remove = Some(*id);
                            }
                        });
                    });
                }
            });
        if let Some(id) = present {
            self.present_queued(id);
        }
        if let Some(id) = remove {
            self.smart.dequeue(id);
        }
    }
}

struct FinalizedLayout {
    index: Option<Weak<ScriptureIndex>>,
    job: LayoutJob,
}

fn finalized_layout(ui: &egui::Ui, text: &str, index: Option<&Arc<ScriptureIndex>>) -> LayoutJob {
    let id = ui.make_persistent_id("finalized_layout");
    let cached = ui.data(|data| data.get_temp::<Arc<FinalizedLayout>>(id));
    if let Some(cached) = cached {
        let previous_index = cached.index.as_ref().map(Weak::as_ptr);
        if previous_index == index.map(Arc::as_ptr) && cached.job.text == text {
            return cached.job.clone();
        }
    }
    let mut job = LayoutJob::default();
    let format = TextFormat::simple(egui::FontId::proportional(13.0), theme::TEXT_PRIMARY);
    append_transcript(&mut job, text, index.map(Arc::as_ref), format);
    ui.data_mut(|data| {
        data.insert_temp(
            id,
            Arc::new(FinalizedLayout {
                index: index.map(Arc::downgrade),
                job: job.clone(),
            }),
        )
    });
    job
}

fn append_transcript(
    job: &mut LayoutJob,
    text: &str,
    index: Option<&ScriptureIndex>,
    format: TextFormat,
) {
    let spans = index.map_or_else(Vec::new, |index| index.reference_spans(text));
    let mut highlight = format.clone();
    highlight.background = theme::FIELD_BG.lerp_to_gamma(theme::ACCENT, 0.30);
    highlight.expand_bg = 1.0;
    let mut start = 0;
    for span in spans {
        job.append(&text[start..span.start], 0.0, format.clone());
        job.append(&text[span.clone()], 0.0, highlight.clone());
        start = span.end;
    }
    job.append(&text[start..], 0.0, format);
}

fn column_header(
    ui: &mut egui::Ui,
    title: &str,
    action: impl FnOnce(&mut egui::Ui) -> egui::Response,
) -> egui::Response {
    egui::Sides::new()
        .height(26.0)
        .shrink_left()
        .truncate()
        .show(
            ui,
            |ui| {
                ui.label(body(title).strong());
            },
            action,
        )
        .1
}

fn clear_button(ui: &mut egui::Ui, empty: bool) -> egui::Response {
    ui.add_enabled(!empty, egui::Button::new(caption("Clear all")).frame(false))
}

fn dismiss_button(ui: &mut egui::Ui, hint: &str) -> egui::Response {
    ui.add(egui::Button::new(body("×")).frame(false))
        .on_hover_text(hint)
}

fn body(text: impl Into<String>) -> RichText {
    RichText::new(text).size(13.0)
}

fn caption(text: impl Into<String>) -> RichText {
    RichText::new(text).size(11.0).color(theme::TEXT_SECONDARY)
}

fn action_button(text: &str, fill: Color32) -> egui::Button<'_> {
    egui::Button::new(body(text).color(Color32::WHITE))
        .fill(fill)
        .corner_radius(5)
}

fn card() -> egui::Frame {
    egui::Frame::new()
        .fill(theme::GROUP_BG)
        .stroke(hairline())
        .inner_margin(8)
        .corner_radius(9)
}

fn hairline() -> egui::Stroke {
    egui::Stroke::new(1.0, theme::SEPARATOR)
}

fn confidence(ui: &mut egui::Ui, percent: u8) {
    let color = match percent {
        90.. => theme::SYS_GREEN,
        60..=89 => theme::SYS_ORANGE,
        _ => theme::TEXT_SECONDARY,
    };
    meter(ui, 36.0, f32::from(percent) / 100.0, color);
    ui.label(caption(format!("{percent}%")).color(color));
}

fn meter(ui: &mut egui::Ui, width: f32, level: f32, color: Color32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 5.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 2.5, theme::FIELD_BG);
    if level > 0.0 {
        ui.painter().rect_filled(
            rect.with_max_x(rect.left() + width * level.min(1.0)),
            2.5,
            color,
        );
    }
    response
}

fn preview(ui: &mut egui::Ui, text: &str, rows: usize) {
    let mut job = LayoutJob::simple(
        text.to_owned(),
        egui::FontId::proportional(13.0),
        theme::TEXT_SECONDARY,
        ui.available_width(),
    );
    job.wrap.max_rows = rows;
    ui.label(job).on_hover_text(text);
}

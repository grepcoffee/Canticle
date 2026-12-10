//! Lyrics into Resolume Arena ("native first, Arena boost"). ProWorship renders every
//! output itself; these feeds hand the live slide's words to Arena as well:
//!
//! - **NDI**: the existing Audience-window feed (`ndi_output`).
//! - **Syphon**: the text layer alone over a transparent background, published as a
//!   Syphon source for apps on this Mac. Rendered offscreen with the output compositor
//!   and republished only when the words (or the frame size) change.
//! - **Text Block**: the slide's plain text pushed to a chosen Arena clip's text
//!   parameter over Arena's public REST API, once per slide change.
//!
//! All three follow the first configured screen, including a virtual one, so Arena can
//! take the lyrics with no Audience window open.

use super::{settings_window, theme, ProWorshipApp};
use eframe::egui;
use proworship_capture::syphon::{self, SyphonRuntime, SyphonServer};
use proworship_compositor::layer_capture::{self, TextLayer};
use proworship_resolume::{Command, Composition};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

const DEFAULT_SYPHON_NAME: &str = "ProWorship Lyrics";
const SYPHON_SIZES: [[u32; 2]; 3] = [[1280, 720], [1920, 1080], [3840, 2160]];
/// How often Text Block rechecks that Arena is still there, to resend after a reconnect.
const TEXT_BLOCK_RECHECK: Duration = Duration::from_secs(2);

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct SyphonSettings {
    pub(super) enabled: bool,
    pub(super) name: String,
    pub(super) size: [u32; 2],
}

impl Default for SyphonSettings {
    fn default() -> Self {
        Self { enabled: false, name: DEFAULT_SYPHON_NAME.to_owned(), size: [1920, 1080] }
    }
}

impl SyphonSettings {
    fn source_name(&self) -> &str {
        match self.name.trim() {
            "" => DEFAULT_SYPHON_NAME,
            name => name,
        }
    }

    fn frame_size(&self) -> [u32; 2] {
        if SYPHON_SIZES.contains(&self.size) {
            self.size
        } else {
            SyphonSettings::default().size
        }
    }
}

/// One feed's state for the indicator.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum FeedState {
    Off,
    /// Enabled but not delivering, with the reason.
    Waiting(String),
    /// Delivering, with a short detail.
    Live(String),
}

#[derive(Default)]
pub(super) struct LyricsFeeds {
    syphon: Option<SyphonServer>,
    syphon_name: String,
    syphon_error: Option<String>,
    /// The layer and size last published, so unchanged slides are never re-rendered.
    published: Option<(TextLayer, [u32; 2])>,
    /// (clip id, text) last pushed to Arena.
    text_block_sent: Option<(i64, String)>,
    text_block_checked: Option<Instant>,
}

/// Offscreen resources for the Syphon text layer; never aliases an on-screen surface.
fn capture_resource_key() -> u64 {
    egui::Id::unique("lyrics_feed_syphon_capture").value()
}

impl LyricsFeeds {
    fn stop_syphon(&mut self, frame: &eframe::Frame) {
        if self.syphon.take().is_some() {
            if let Some(render_state) = frame.wgpu_render_state() {
                proworship_compositor::release_surface_resources(
                    &mut render_state.renderer.write().callback_resources,
                    capture_resource_key(),
                );
            }
        }
        self.published = None;
    }

    /// Whether `text` for `clip` differs from what Arena was last sent. Pure, so the
    /// once-per-slide-change rule is testable without Arena.
    fn text_block_due(&self, clip: i64, text: &str) -> bool {
        self.text_block_sent.as_ref().is_none_or(|(sent_clip, sent)| *sent_clip != clip || sent != text)
    }
}

impl ProWorshipApp {
    /// The output the lyrics feeds follow: the first configured screen's output (virtual
    /// screens included), else the first output.
    fn lyrics_feed_output(&self) -> Option<&super::OutputWindow> {
        self.screens
            .screens
            .iter()
            .find_map(|screen| self.outputs.iter().find(|output| output.screen == screen.id))
            .or_else(|| self.outputs.first())
    }

    pub(super) fn lyrics_feeds_tick(&mut self, frame: &eframe::Frame) {
        if self.capture.is_some() {
            return;
        }
        self.syphon_tick(frame);
        self.text_block_tick();
    }

    fn syphon_tick(&mut self, frame: &eframe::Frame) {
        let settings = self.ndi_output.syphon_settings().clone();
        if !settings.enabled {
            self.lyrics_feeds.stop_syphon(frame);
            self.lyrics_feeds.syphon_error = None;
            return;
        }
        let runtime = match SyphonRuntime::load() {
            Ok(runtime) => runtime,
            Err(error) => {
                self.lyrics_feeds.syphon_error = Some(error.to_string());
                return;
            }
        };
        let name = settings.source_name().to_owned();
        if self.lyrics_feeds.syphon.is_some() && self.lyrics_feeds.syphon_name != name {
            self.lyrics_feeds.stop_syphon(frame);
        }
        if self.lyrics_feeds.syphon.is_none() {
            if self.lyrics_feeds.syphon_error.is_some() && self.lyrics_feeds.syphon_name == name {
                return; // creation failed for this name; wait for a settings change
            }
            self.lyrics_feeds.syphon_name = name.clone();
            match SyphonServer::new(runtime, &name) {
                Ok(server) => {
                    self.lyrics_feeds.syphon = Some(server);
                    self.lyrics_feeds.syphon_error = None;
                }
                Err(error) => {
                    self.lyrics_feeds.syphon_error = Some(error.to_string());
                    return;
                }
            }
        }

        let layer = self.lyrics_feed_output().map(super::output_view::text_layer).unwrap_or_default();
        let size = settings.frame_size();
        let feeds = &mut self.lyrics_feeds;
        if feeds.published.as_ref().is_some_and(|(published, at)| *published == layer && *at == size) {
            return;
        }
        let Some(render_state) = frame.wgpu_render_state() else {
            feeds.syphon_error = Some("GPU rendering unavailable".into());
            return;
        };
        let rendered = {
            let mut renderer = render_state.renderer.write();
            layer_capture::render_text_layer(
                &render_state.device,
                &render_state.queue,
                &mut renderer.callback_resources,
                capture_resource_key(),
                &layer,
                size,
            )
        };
        let Some(server) = feeds.syphon.as_mut() else { return };
        match rendered.and_then(|mut pixels| {
            syphon::unpremultiply(&mut pixels);
            server
                .publish_rgba(size[0] as usize, size[1] as usize, &pixels)
                .map_err(|error| error.to_string())
        }) {
            Ok(()) => {
                feeds.published = Some((layer, size));
                feeds.syphon_error = None;
            }
            Err(error) => feeds.syphon_error = Some(error),
        }
    }

    fn text_block_tick(&mut self) {
        let prefs = self.resolume.prefs;
        if !prefs.enabled || !prefs.text_block || prefs.text_block_clip == 0 {
            self.lyrics_feeds.text_block_sent = None;
            return;
        }
        // Forget what was sent once Arena goes away, so the slide is resent on reconnect.
        let recheck = self
            .lyrics_feeds
            .text_block_checked
            .is_none_or(|at| at.elapsed() >= TEXT_BLOCK_RECHECK);
        let text = self.lyrics_feed_output().map(super::output_view::plain_text).unwrap_or_default();
        let due = self.lyrics_feeds.text_block_due(prefs.text_block_clip, &text);
        if !due && !recheck {
            return;
        }
        self.lyrics_feeds.text_block_checked = Some(Instant::now());
        if !self.resolume.is_online() {
            self.lyrics_feeds.text_block_sent = None;
            return;
        }
        if due {
            self.resolume.send(Command::SetClipText(prefs.text_block_clip, text.clone()));
            self.lyrics_feeds.text_block_sent = Some((prefs.text_block_clip, text));
        }
    }

    /// NDI, Syphon and Text Block, in that order, for the indicator.
    pub(super) fn lyrics_feed_states(&self) -> [(&'static str, FeedState); 3] {
        let ndi = if !self.ndi_output.enabled() {
            FeedState::Off
        } else {
            match self.ndi_output.feed_status(!self.outputs.is_empty()) {
                Ok(detail) => FeedState::Live(detail),
                Err(reason) => FeedState::Waiting(reason),
            }
        };
        let feeds = &self.lyrics_feeds;
        let syphon = if !self.ndi_output.syphon_settings().enabled {
            FeedState::Off
        } else if let Some(error) = &feeds.syphon_error {
            FeedState::Waiting(error.clone())
        } else if let Some(server) = &feeds.syphon {
            if server.has_clients() {
                FeedState::Live("receiver connected".into())
            } else {
                FeedState::Live("publishing, no receiver yet".into())
            }
        } else {
            FeedState::Waiting("Starting…".into())
        };
        let prefs = self.resolume.prefs;
        let text_block = if !prefs.text_block {
            FeedState::Off
        } else if !prefs.enabled {
            FeedState::Waiting("Arena link is off".into())
        } else if prefs.text_block_clip == 0 {
            FeedState::Waiting("Choose a Text Block clip".into())
        } else if !self.resolume.is_online() {
            FeedState::Waiting("Arena offline".into())
        } else {
            let status = self.resolume.status();
            let clip = super::resolume::online_composition(&status)
                .and_then(|composition| clip_label(composition, prefs.text_block_clip));
            FeedState::Live(clip.unwrap_or_else(|| format!("clip {}", prefs.text_block_clip)))
        };
        [("NDI", ndi), ("Syphon", syphon), ("Text Block", text_block)]
    }

    /// The compact indicator: a dot per feed (green live, amber waiting, grey off).
    pub(super) fn lyrics_feed_indicator(&self, ui: &mut egui::Ui) {
        let states = self.lyrics_feed_states();
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("Lyrics to Arena").color(theme::TEXT_SECONDARY));
            for (name, state) in &states {
                let (color, hover) = match state {
                    FeedState::Off => (theme::TEXT_TERTIARY, format!("{name}: off")),
                    FeedState::Waiting(reason) => (theme::SYS_ORANGE, format!("{name}: {reason}")),
                    FeedState::Live(detail) => (theme::SYS_GREEN, format!("{name}: live ({detail})")),
                };
                let text_color = if matches!(state, FeedState::Off) { theme::TEXT_TERTIARY } else { theme::TEXT_PRIMARY };
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                    ui.painter().circle_filled(rect.center(), 4.0, color);
                    ui.label(egui::RichText::new(*name).color(text_color));
                })
                .response
                .on_hover_text(hover);
            }
        });
    }

    /// Settings › Resolume: turn each feed on or off and pick the Text Block clip.
    pub(super) fn lyrics_feeds_settings(&mut self, ui: &mut egui::Ui) {
        settings_window::heading(ui, "Lyrics to Arena");
        let mut ndi = self.ndi_output.enabled();
        let mut prefs = self.resolume.prefs;
        let status = self.resolume.status();
        let composition = super::resolume::online_composition(&status);
        settings_window::group(ui, |form| {
            if form.toggle("NDI (Audience window)", &mut ndi) {
                self.ndi_output.set_enabled(ndi);
            }
            let syphon = self.ndi_output.syphon_settings_mut();
            form.toggle("Syphon (lyrics only, transparent)", &mut syphon.enabled);
            if syphon.enabled {
                form.row("Syphon name", |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut syphon.name)
                            .hint_text(DEFAULT_SYPHON_NAME)
                            .desired_width(220.0),
                    );
                });
                form.row("Syphon size", |ui| {
                    let [w, h] = syphon.frame_size();
                    egui::ComboBox::from_id_salt("syphon_size")
                        .selected_text(format!("{w} × {h}"))
                        .show_ui(ui, |ui| {
                            for size in SYPHON_SIZES {
                                ui.selectable_value(&mut syphon.size, size, format!("{} × {}", size[0], size[1]));
                            }
                        });
                });
            }
            form.toggle("Arena Text Block", &mut prefs.text_block);
            if prefs.text_block {
                form.row("Text Block clip", |ui| text_block_picker(ui, composition, &mut prefs.text_block_clip));
            }
            form.custom(|ui| self.lyrics_feed_indicator(ui));
        });
        settings_window::footnote(
            ui,
            "In Arena, add Syphon › “ProWorship Lyrics” to a layer above your visuals, or a \
             Sources › Text Block clip and choose it here. Text Block updates once per slide.",
        );
        let config_dir = self.paths.as_ref().ok().map(|paths| paths.config_dir.clone());
        self.resolume.apply_preferences(prefs, config_dir.as_deref(), ui.ctx());
    }
}

/// "Layer › Clip" for a clip id.
fn clip_label(composition: &Composition, clip_id: i64) -> Option<String> {
    composition.layers.iter().find_map(|layer| {
        layer
            .clips
            .iter()
            .find(|clip| clip.id == clip_id)
            .map(|clip| format!("{} › {}", layer.name, if clip.name.is_empty() { "Clip" } else { &clip.name }))
    })
}

fn text_block_picker(ui: &mut egui::Ui, composition: Option<&Composition>, clip_id: &mut i64) {
    let Some(composition) = composition else {
        ui.label(if *clip_id == 0 {
            "Connect Arena to choose a clip".to_owned()
        } else {
            format!("Clip {clip_id} (Arena offline)")
        });
        return;
    };
    let selected = match *clip_id {
        0 => "Choose clip…".to_owned(),
        id => clip_label(composition, id).unwrap_or_else(|| format!("Clip {id} (not in this composition)")),
    };
    egui::ComboBox::from_id_salt("arena_text_block_clip")
        .selected_text(selected)
        .width(240.0)
        .show_ui(ui, |ui| {
            ui.selectable_value(clip_id, 0, "None");
            // Top layer first, as Arena shows them.
            for layer in composition.layers.iter().rev() {
                for clip in layer.clips.iter().filter(|clip| clip.has_media && clip.id > 0) {
                    let label = format!("{} › {}", layer.name, if clip.name.is_empty() { "Clip" } else { &clip.name });
                    ui.selectable_value(clip_id, clip.id, label);
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syphon_settings_default_when_missing_from_old_files() {
        let partial: SyphonSettings = serde_json::from_str(r#"{"enabled":true}"#).unwrap();
        assert_eq!(partial.source_name(), DEFAULT_SYPHON_NAME);
        assert_eq!(partial.frame_size(), [1920, 1080]);
        let odd: SyphonSettings = serde_json::from_str(r#"{"size":[10,10],"name":"  "}"#).unwrap();
        assert_eq!(odd.frame_size(), [1920, 1080]);
    }

    #[test]
    fn text_block_sends_once_per_change() {
        let mut feeds = LyricsFeeds::default();
        assert!(feeds.text_block_due(5, "Be Thou my vision"));
        feeds.text_block_sent = Some((5, "Be Thou my vision".into()));
        assert!(!feeds.text_block_due(5, "Be Thou my vision"));
        assert!(feeds.text_block_due(5, "O Lord of my heart"));
        assert!(feeds.text_block_due(6, "Be Thou my vision"), "a new clip gets the current slide");
        assert!(feeds.text_block_due(5, ""), "clearing the slide clears Arena");
    }
}

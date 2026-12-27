//! Offline Help checklist for a black audience screen or silent playback.
//!
//! The panel diagnoses from live in-memory state and cached probes. It never
//! paints on an audience output, never reads the disk on the UI thread, and
//! never applies a fix until the operator clicks.

use super::{theme, CanticleApp};
use canticle_app::audio::OutputDeviceStatus;
use eframe::egui;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const PROBE_EVERY: Duration = Duration::from_secs(20);

/// Which checklist the operator asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum HelpTopic {
    #[default]
    BlackScreen,
    NoSound,
}

/// A click the operator can take. Diagnosis never runs these on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HelpAction {
    OpenAudience,
    ConfigureScreens,
    IdentifyScreens,
    OpenPlans,
    OpenAudioTab,
    ShowCurrentSlide,
    Recheck,
}

/// Cached FFmpeg and audio-device probes, plus the open checklist.
#[derive(Default)]
pub(super) struct HelpPanel {
    pub open: bool,
    pub topic: HelpTopic,
    ffmpeg_ready: Option<bool>,
    ffmpeg_at: Option<Instant>,
    ffmpeg_rx: Option<mpsc::Receiver<bool>>,
    audio: Option<OutputDeviceStatus>,
    audio_at: Option<Instant>,
    audio_rx: Option<mpsc::Receiver<OutputDeviceStatus>>,
}

/// Live facts the checklist paints. Built from memory and cached probes only.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct HelpSnapshot {
    pub audience_open: bool,
    pub audience_count: usize,
    pub stage_open: bool,
    pub display_count: usize,
    pub extra_display: bool,
    pub screen_issues: Vec<String>,
    pub cleared_text: bool,
    pub cleared_background: bool,
    pub cleared_effect: bool,
    /// True when at least one cleared output still has its own source and slide.
    pub can_restore_cleared: bool,
    pub ffmpeg_ready: Option<bool>,
    pub missing_media: MissingMediaStatus,
    pub audio_device: Option<OutputDeviceStatus>,
    pub audio_volume: f32,
    pub audio_error: Option<String>,
    pub audio_playing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MissingMediaStatus {
    NoPlan,
    Checking,
    Ready { missing: Vec<String> },
}

/// One row on the checklist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HelpRow {
    pub title: String,
    pub detail: String,
    pub ok: bool,
    pub action: Option<(HelpAction, &'static str)>,
}

pub(super) fn is_audio_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        ".mp3", ".wav", ".m4a", ".aac", ".flac", ".ogg", ".aiff", ".aif",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

/// Black-screen rows from a snapshot. Pure: no I/O and no side effects.
pub(super) fn black_screen_rows(snapshot: &HelpSnapshot, can_configure: bool) -> Vec<HelpRow> {
    let mut rows = Vec::new();

    rows.push(HelpRow {
        title: if snapshot.audience_open {
            format!("Audience outputs open ({})", snapshot.audience_count)
        } else {
            "Audience outputs are closed".into()
        },
        detail: if snapshot.audience_open {
            if snapshot.stage_open {
                "The audience windows are open. Stage is open too.".into()
            } else {
                "The audience windows are open.".into()
            }
        } else {
            "Turn Audience on so the projector can show a slide.".into()
        },
        ok: snapshot.audience_open,
        action: if snapshot.audience_open {
            None
        } else {
            Some((HelpAction::OpenAudience, "Open Audience"))
        },
    });

    let display_ok = snapshot.screen_issues.is_empty();
    rows.push(HelpRow {
        title: if snapshot.display_count == 1 {
            "1 display connected".into()
        } else {
            format!("{} displays connected", snapshot.display_count)
        },
        detail: if display_ok {
            if snapshot.extra_display {
                "Assigned screens can see their displays.".into()
            } else {
                "No extra projector is listed. Window or Virtual screens still work.".into()
            }
        } else {
            snapshot.screen_issues.join(" ")
        },
        ok: display_ok,
        action: if display_ok {
            Some((HelpAction::IdentifyScreens, "Identify Screens"))
        } else if can_configure {
            Some((HelpAction::ConfigureScreens, "Configure Screens…"))
        } else {
            Some((HelpAction::IdentifyScreens, "Identify Screens"))
        },
    });

    let cleared = snapshot.cleared_text || snapshot.cleared_background || snapshot.cleared_effect;
    let mut cleared_bits = Vec::new();
    if snapshot.cleared_text {
        cleared_bits.push("text");
    }
    if snapshot.cleared_background {
        cleared_bits.push("background");
    }
    if snapshot.cleared_effect {
        cleared_bits.push("effect");
    }
    rows.push(HelpRow {
        title: if cleared {
            format!("Cleared layers: {}", cleared_bits.join(", "))
        } else {
            "No layers are cleared".into()
        },
        detail: if cleared {
            cleared_layers_detail(
                snapshot.cleared_text,
                snapshot.cleared_background,
                snapshot.cleared_effect,
                snapshot.can_restore_cleared,
            )
        } else if snapshot.audience_open {
            "Text, background and effect are not cleared.".into()
        } else {
            "Open Audience first, then check whether Clear hid the slide.".into()
        },
        ok: !cleared,
        action: if cleared && snapshot.audience_open && snapshot.can_restore_cleared {
            Some((HelpAction::ShowCurrentSlide, "Restore cleared layers"))
        } else {
            None
        },
    });

    rows.push(HelpRow {
        title: match snapshot.ffmpeg_ready {
            Some(true) => "FFmpeg is available".into(),
            Some(false) => "FFmpeg is missing".into(),
            None => "Checking FFmpeg…".into(),
        },
        detail: match snapshot.ffmpeg_ready {
            Some(true) => "Video backgrounds can decode.".into(),
            Some(false) => {
                "Video clips stay blank without FFmpeg. On a Mac, install it with Homebrew, then reopen Canticle.".into()
            }
            None => "Looking for ffmpeg and ffprobe off the UI thread.".into(),
        },
        ok: snapshot.ffmpeg_ready != Some(false),
        action: None,
    });

    rows.push(missing_media_row(&snapshot.missing_media, false));
    rows
}

/// No-sound rows from a snapshot. Pure: no I/O and no side effects.
pub(super) fn no_sound_rows(snapshot: &HelpSnapshot) -> Vec<HelpRow> {
    let mut rows = Vec::new();

    let device_ok = snapshot
        .audio_device
        .as_ref()
        .is_some_and(|device| device.available);
    rows.push(HelpRow {
        title: match &snapshot.audio_device {
            Some(device) if device.available => match device.name.as_deref() {
                Some(name) if !name.is_empty() => format!("Audio device: {name}"),
                _ => "Audio device is available".into(),
            },
            Some(_) => "No audio device".into(),
            None => "Checking audio device…".into(),
        },
        detail: match &snapshot.audio_device {
            Some(device) if device.available => {
                "Canticle can open the default output. Check the desk and cable if the room is still silent.".into()
            }
            Some(device) => device
                .error
                .clone()
                .unwrap_or_else(|| "No audio output device is available.".into()),
            None => "Looking for the default output off the UI thread.".into(),
        },
        ok: snapshot.audio_device.is_none() || device_ok,
        action: Some((HelpAction::OpenAudioTab, "Open Audio tab")),
    });

    let volume_ok = snapshot.audio_volume > 0.0;
    rows.push(HelpRow {
        title: if volume_ok {
            format!("Audio volume {:.0}%", snapshot.audio_volume * 100.0)
        } else {
            "Audio volume is 0%".into()
        },
        detail: if volume_ok {
            if snapshot.audio_playing {
                "A track is playing in the Audio tab.".into()
            } else {
                "Volume is up. Play a track from the Audio tab to test the desk.".into()
            }
        } else {
            "Raise Volume on the Audio tab, then play a track.".into()
        },
        ok: volume_ok,
        action: Some((HelpAction::OpenAudioTab, "Open Audio tab")),
    });

    if let Some(error) = snapshot
        .audio_error
        .as_deref()
        .filter(|error| !error.is_empty())
    {
        rows.push(HelpRow {
            title: "Last audio error".into(),
            detail: error.to_string(),
            ok: false,
            action: Some((HelpAction::OpenAudioTab, "Open Audio tab")),
        });
    }

    rows.push(missing_media_row(&snapshot.missing_media, true));

    rows.push(HelpRow {
        title: match snapshot.ffmpeg_ready {
            Some(true) => "FFmpeg is available".into(),
            Some(false) => "FFmpeg is missing".into(),
            None => "Checking FFmpeg…".into(),
        },
        detail: match snapshot.ffmpeg_ready {
            Some(true) => "Video clips with sound can decode.".into(),
            Some(false) => {
                "A video with sound will not play without FFmpeg, so the room stays silent.".into()
            }
            None => "Looking for ffmpeg and ffprobe off the UI thread.".into(),
        },
        ok: snapshot.ffmpeg_ready != Some(false),
        action: None,
    });

    rows
}

pub(super) fn cleared_layers_detail(
    text: bool,
    background: bool,
    effect: bool,
    can_restore: bool,
) -> String {
    let mut detail: String = match (text, background, effect) {
        (true, true, true) => {
            "Clear hid text, background and effect. The projector stays black until those layers are shown again.".into()
        }
        (true, true, false) => {
            "Clear hid the slide text and background. The projector can look black until those layers are shown again.".into()
        }
        (true, false, true) => {
            "Clear hid the slide text and turned the effect off. The background can still show.".into()
        }
        (true, false, false) => {
            "Clear hid the slide text. Lyrics stay off until that output's own slide is shown again.".into()
        }
        (false, true, true) => {
            "Clear hid the background and turned the effect off. Slide text can still show.".into()
        }
        (false, true, false) => {
            "Clear hid the background. Slide text can still show.".into()
        }
        (false, false, true) => {
            "Clear turned the effect off. Slide text and background can still show.".into()
        }
        (false, false, false) => "Text, background and effect are not cleared.".into(),
    };
    if (text || background || effect) && !can_restore {
        detail.push_str(" Cue that output's slide again; Help will not guess a different song.");
    }
    detail
}

fn output_is_cleared(output: &super::OutputWindow) -> bool {
    output.cleared_text || output.cleared_background || output.cleared_effect
}

fn output_can_restore(output: &super::OutputWindow) -> bool {
    output_is_cleared(output)
        && output
            .source
            .as_ref()
            .is_some_and(|source| !source.is_empty())
        && (output.slide_index.is_some()
            || output.cleared_slide_index.is_some()
            || output
                .slide_id
                .as_ref()
                .is_some_and(|slide_id| !slide_id.is_empty()))
}

fn restore_slide_index(
    output: &super::OutputWindow,
    show: &canticle_model::Show,
    cursor: &canticle_model::LayoutCursor,
) -> Option<usize> {
    if let Some(slide_id) = output.slide_id.as_deref().filter(|id| !id.is_empty()) {
        if let Some(index) = cursor
            .layout(show)
            .and_then(|layout| layout.slides.iter().position(|slide| slide.id == slide_id))
        {
            return Some(index);
        }
    }
    output
        .slide_index
        .or(output.cleared_slide_index)
        .filter(|index| cursor.resolve_at(show, *index).is_some())
}

fn missing_media_row(status: &MissingMediaStatus, audio_only: bool) -> HelpRow {
    match status {
        MissingMediaStatus::NoPlan => HelpRow {
            title: "Missing media: no plan open".into(),
            detail: "Open today's plan so Canticle can reuse the pre-service media check.".into(),
            ok: true,
            action: Some((HelpAction::OpenPlans, "Open Plans")),
        },
        MissingMediaStatus::Checking => HelpRow {
            title: "Checking missing media…".into(),
            detail: "The plan scan runs in the background. This window does not read the disk."
                .into(),
            ok: true,
            action: None,
        },
        MissingMediaStatus::Ready { missing } => {
            let names: Vec<&str> = missing
                .iter()
                .filter(|name| !audio_only || is_audio_filename(name))
                .map(String::as_str)
                .collect();
            if names.is_empty() {
                HelpRow {
                    title: if audio_only {
                        "No missing audio files".into()
                    } else {
                        "No missing media".into()
                    },
                    detail: "The last plan scan found every referenced file.".into(),
                    ok: true,
                    action: None,
                }
            } else {
                HelpRow {
                    title: if names.len() == 1 {
                        format!("Missing: {}", names[0])
                    } else {
                        format!("{} media files are missing", names.len())
                    },
                    detail: names.join(", "),
                    ok: false,
                    action: Some((HelpAction::OpenPlans, "Open Plans")),
                }
            }
        }
    }
}

fn paint_help_icon(ui: &mut egui::Ui, kind: HelpIcon, ok: bool) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
    let painter = ui.painter();
    let color = if ok { theme::ACCENT } else { theme::SYS_YELLOW };
    let stroke = egui::Stroke::new(1.2, color);
    match kind {
        HelpIcon::Output => {
            painter.rect_stroke(rect.shrink(2.0), 1.5, stroke, egui::StrokeKind::Inside);
            painter.rect_filled(
                egui::Rect::from_center_size(rect.center(), egui::vec2(6.0, 4.0)),
                0.5,
                color.gamma_multiply(0.7),
            );
        }
        HelpIcon::Display => {
            painter.rect_stroke(
                egui::Rect::from_center_size(
                    rect.center() - egui::vec2(0.0, 1.0),
                    egui::vec2(12.0, 8.0),
                ),
                1.5,
                stroke,
                egui::StrokeKind::Inside,
            );
            painter.line_segment(
                [
                    rect.center() + egui::vec2(-3.0, 5.5),
                    rect.center() + egui::vec2(3.0, 5.5),
                ],
                stroke,
            );
        }
        HelpIcon::Layers => {
            painter.rect_stroke(
                egui::Rect::from_min_size(rect.min + egui::vec2(2.0, 5.0), egui::vec2(10.0, 7.0)),
                1.0,
                stroke,
                egui::StrokeKind::Inside,
            );
            painter.rect_stroke(
                egui::Rect::from_min_size(rect.min + egui::vec2(4.0, 3.0), egui::vec2(10.0, 7.0)),
                1.0,
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        HelpIcon::Ffmpeg => {
            painter.rect_stroke(rect.shrink(2.5), 1.5, stroke, egui::StrokeKind::Inside);
            painter.line_segment(
                [
                    rect.center() + egui::vec2(-2.0, -3.0),
                    rect.center() + egui::vec2(3.0, 0.0),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    rect.center() + egui::vec2(3.0, 0.0),
                    rect.center() + egui::vec2(-2.0, 3.0),
                ],
                stroke,
            );
        }
        HelpIcon::Audio => {
            painter.circle_stroke(rect.center() - egui::vec2(2.0, 0.0), 2.4, stroke);
            painter.line_segment(
                [
                    rect.center() + egui::vec2(0.4, -2.4),
                    rect.center() + egui::vec2(0.4, 2.4),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    rect.center() + egui::vec2(0.4, -2.4),
                    rect.center() + egui::vec2(4.5, -4.5),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    rect.center() + egui::vec2(0.4, 2.4),
                    rect.center() + egui::vec2(4.5, 4.5),
                ],
                stroke,
            );
        }
        HelpIcon::Media => {
            painter.rect_stroke(rect.shrink(2.0), 2.0, stroke, egui::StrokeKind::Inside);
            painter.circle_filled(rect.center() + egui::vec2(-2.0, 1.5), 1.6, color);
        }
    }
}

#[derive(Clone, Copy)]
enum HelpIcon {
    Output,
    Display,
    Layers,
    Ffmpeg,
    Audio,
    Media,
}

fn icon_for_row(topic: HelpTopic, index: usize, title: &str) -> HelpIcon {
    if title.starts_with("Missing")
        || title.starts_with("No missing")
        || title.starts_with("Checking missing")
    {
        return HelpIcon::Media;
    }
    if title.contains("FFmpeg") {
        return HelpIcon::Ffmpeg;
    }
    match (topic, index) {
        (HelpTopic::BlackScreen, 0) => HelpIcon::Output,
        (HelpTopic::BlackScreen, 1) => HelpIcon::Display,
        (HelpTopic::BlackScreen, 2) => HelpIcon::Layers,
        (HelpTopic::BlackScreen, 3) => HelpIcon::Ffmpeg,
        (HelpTopic::NoSound, 0) => HelpIcon::Audio,
        (HelpTopic::NoSound, _) if title.contains("volume") || title.contains("Volume") => {
            HelpIcon::Audio
        }
        _ => HelpIcon::Media,
    }
}

impl HelpPanel {
    pub(super) fn open_topic(&mut self, topic: HelpTopic) {
        self.open = true;
        self.topic = topic;
        self.ffmpeg_at = None;
        self.audio_at = None;
    }

    fn poll_probes(&mut self) {
        if let Some(rx) = &self.ffmpeg_rx {
            match rx.try_recv() {
                Ok(ready) => {
                    self.ffmpeg_ready = Some(ready);
                    self.ffmpeg_at = Some(Instant::now());
                    self.ffmpeg_rx = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.ffmpeg_rx = None;
                }
            }
        }
        if let Some(rx) = &self.audio_rx {
            match rx.try_recv() {
                Ok(status) => {
                    self.audio = Some(status);
                    self.audio_at = Some(Instant::now());
                    self.audio_rx = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.audio_rx = None;
                }
            }
        }
    }

    fn start_probes_if_needed(&mut self, ctx: &egui::Context) {
        let ffmpeg_stale = self.ffmpeg_at.is_none_or(|at| at.elapsed() >= PROBE_EVERY);
        if self.ffmpeg_rx.is_none() && (self.ffmpeg_ready.is_none() || ffmpeg_stale) {
            let (tx, rx) = mpsc::channel();
            self.ffmpeg_rx = Some(rx);
            let ctx = ctx.clone();
            let spawned = std::thread::Builder::new()
                .name("help-ffmpeg".into())
                .spawn(move || {
                    let ready = canticle_compositor::video_health::video_tools_ready();
                    let _ = tx.send(ready);
                    ctx.request_repaint();
                });
            if spawned.is_err() {
                self.ffmpeg_rx = None;
                self.ffmpeg_ready = Some(false);
                self.ffmpeg_at = Some(Instant::now());
            }
        }

        let audio_stale = self.audio_at.is_none_or(|at| at.elapsed() >= PROBE_EVERY);
        if self.audio_rx.is_none() && (self.audio.is_none() || audio_stale) {
            let (tx, rx) = mpsc::channel();
            self.audio_rx = Some(rx);
            let ctx = ctx.clone();
            let spawned = std::thread::Builder::new()
                .name("help-audio".into())
                .spawn(move || {
                    let status = canticle_app::audio::probe_default_output();
                    let _ = tx.send(status);
                    ctx.request_repaint();
                });
            if spawned.is_err() {
                self.audio_rx = None;
                self.audio = Some(OutputDeviceStatus {
                    available: false,
                    name: None,
                    error: Some("Could not check the audio device.".into()),
                });
                self.audio_at = Some(Instant::now());
            }
        }
    }
}

impl CanticleApp {
    pub(super) fn help_panel_tick(&mut self, ctx: &egui::Context) {
        if !self.help.open {
            return;
        }
        self.help.poll_probes();
        self.help.start_probes_if_needed(ctx);
        if self.help.ffmpeg_rx.is_some() || self.help.audio_rx.is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
        } else {
            ctx.request_repaint_after(PROBE_EVERY);
        }
    }

    fn help_snapshot(&mut self) -> HelpSnapshot {
        self.refresh_screen_issues();
        let displays = self.display_cache();
        let extra_display = displays.iter().any(|display| !display.is_control_display());
        let cleared_text = self.outputs.iter().any(|output| output.cleared_text);
        let cleared_background = self.outputs.iter().any(|output| output.cleared_background);
        let cleared_effect = self.outputs.iter().any(|output| output.cleared_effect);
        let can_restore_cleared = self.outputs.iter().any(output_can_restore);
        let missing_media = if self.selected_plan.is_none() {
            MissingMediaStatus::NoPlan
        } else if !self.media_check.completed && self.media_check.missing.is_empty() {
            MissingMediaStatus::Checking
        } else {
            MissingMediaStatus::Ready {
                missing: self
                    .media_check
                    .missing
                    .iter()
                    .map(|file| file.filename.clone())
                    .collect(),
            }
        };
        HelpSnapshot {
            audience_open: !self.outputs.is_empty(),
            audience_count: self.outputs.len(),
            stage_open: !self.stage.screens.is_empty(),
            display_count: displays.len(),
            extra_display,
            screen_issues: self
                .media_check
                .screens
                .iter()
                .map(|issue| issue.detail.clone())
                .collect(),
            cleared_text,
            cleared_background,
            cleared_effect,
            can_restore_cleared,
            ffmpeg_ready: self.help.ffmpeg_ready,
            missing_media,
            audio_device: self.help.audio.clone(),
            audio_volume: self.rp.audio_volume(),
            audio_error: self.rp.error.clone(),
            audio_playing: self.rp.playing_audio_index().is_some(),
        }
    }

    pub(super) fn apply_help_action(&mut self, action: HelpAction) {
        match action {
            HelpAction::OpenAudience => {
                if self.outputs.is_empty() {
                    self.open_all_screens();
                }
            }
            HelpAction::ConfigureScreens => {
                if self.allows_command(super::menu_bar::MenuCommand::ConfigureScreens) {
                    self.leave_pages();
                    self.open_configure_screens();
                }
            }
            HelpAction::IdentifyScreens => {
                self.screens.identify_until = Some(Instant::now() + Duration::from_secs(4));
            }
            HelpAction::OpenPlans => {
                self.library_tab = super::LibraryTab::Plans;
                self.library_hidden = false;
            }
            HelpAction::OpenAudioTab => {
                self.rp.tab = super::right_panel::RightTab::Audio;
            }
            HelpAction::ShowCurrentSlide => self.restore_cleared_outputs(),
            HelpAction::Recheck => {
                self.help.ffmpeg_at = None;
                self.help.audio_at = None;
                self.help.ffmpeg_ready = None;
                self.help.audio = None;
                self.request_media_rescan();
            }
        }
    }

    /// Put cleared layers back from each output's own source and slide.
    /// Uncleared outputs are left alone. The browsed library selection is ignored.
    fn restore_cleared_outputs(&mut self) {
        let indexes: Vec<usize> = self
            .outputs
            .iter()
            .enumerate()
            .filter(|(_, output)| output_can_restore(output))
            .map(|(index, _)| index)
            .collect();
        for index in indexes {
            self.restore_cleared_output(index);
        }
    }

    fn restore_cleared_output(&mut self, output_index: usize) {
        let Some(output) = self.outputs.get(output_index) else {
            return;
        };
        if !output_can_restore(output) {
            return;
        }
        let source_id = output.source.clone().unwrap_or_default();
        let layout_id = output.show_layout.clone();
        let cleared_text = output.cleared_text;
        let cleared_background = output.cleared_background;
        let cleared_effect = output.cleared_effect;
        let saved_effect = output.cleared_effect_kind;
        let Some(listing_index) = self.listing_index_for_show_id(&source_id) else {
            return;
        };
        let Ok(paths) = &self.paths else {
            return;
        };
        let Some(listing) = self.listings.get(listing_index) else {
            return;
        };
        let Ok((_, show)) = canticle_store::load_show(&paths.shows_dir(), &listing.name) else {
            return;
        };
        let Some(cursor) = canticle_model::LayoutCursor::for_layout(&show, layout_id.as_deref())
        else {
            return;
        };
        let Some(output) = self.outputs.get(output_index) else {
            return;
        };
        let Some(slide_index) = restore_slide_index(output, &show, &cursor) else {
            return;
        };
        let Some(resolved) = cursor.resolve_at(&show, slide_index) else {
            return;
        };
        let new_text = super::slide_preview_text(resolved.slide);
        let new_items = resolved.slide.items.clone();
        let new_background_path = resolved
            .background
            .and_then(|id| show.media.get(id))
            .and_then(|media| media.path.clone());
        let (overlay_text_items, overlay_box_items) = self
            .overlays
            .as_ref()
            .map(|overlays| super::resolve_overlay_items(overlays, resolved.overlays))
            .unwrap_or_default();
        let copyright_items = super::copyright_display::items_for_slide(
            &show.meta,
            &show.name,
            slide_index,
            cursor.len(&show),
            &self.copyright_settings(),
        );
        let look_themes = self.theme_list();
        let slide_id = resolved.slide_data.id.clone();
        let layout_id = cursor.layout_id.clone();
        let template = show.settings.template.clone();
        let theme = self
            .outputs
            .get(output_index)
            .and_then(|output| Self::theme_for_show(&show, &output.look, &look_themes));
        let native_effect = theme
            .map(super::themes::lyrics_effect)
            .unwrap_or("none")
            .to_owned();
        let native_theme = theme.map(|theme| theme.items.clone());
        let look = self
            .outputs
            .get(output_index)
            .map(|output| output.look.clone())
            .unwrap_or_default();
        let native_blocks = if look.native_lyrics || native_effect != "none" {
            Self::native_lyrics_blocks(&show, &cursor, &look, native_theme.as_deref())
        } else {
            Vec::new()
        };
        let native_suppressed = if look.native_lyrics || native_effect != "none" {
            Self::native_lyrics_suppressed(&show, &cursor)
        } else {
            Vec::new()
        };

        let Some(output) = self.outputs.get_mut(output_index) else {
            return;
        };
        if cleared_text {
            output.slide_index = Some(slide_index);
            output.slide_id = Some(slide_id);
            output.show_layout = Some(layout_id);
            output.text = new_text;
            output.slide_items = new_items;
            output.overlay_text_items = overlay_text_items;
            output.overlay_box_items = overlay_box_items;
            output.copyright_text_items = copyright_items;
            output.source_theme_id = template;
            output.look_theme = native_theme.clone();
            output.native_lyrics_theme = native_theme;
            output.native_lyrics_effect = native_effect;
            output.native_lyrics_blocks = native_blocks;
            output.native_lyrics_suppressed = native_suppressed;
            output.native_lyrics_index = output.slide_index;
            output.native_lyrics_previous = None;
            output.native_lyrics_started = None;
        }
        if cleared_background {
            output.background_path = new_background_path;
        }
        if cleared_effect {
            output.effect =
                saved_effect.unwrap_or(canticle_compositor::effects_paint::EffectKind::None);
        }
        output.needs_restore = false;
        output.transition = None;
        output.reset_clear_flags();
    }

    /// Control-window checklist. Audience viewports never call this.
    pub(super) fn help_window(&mut self, ctx: &egui::Context) {
        if !self.help.open {
            return;
        }
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.help.open = false;
            return;
        }
        let snapshot = self.help_snapshot();
        let can_configure = self.allows_command(super::menu_bar::MenuCommand::ConfigureScreens);
        let rows = match self.help.topic {
            HelpTopic::BlackScreen => black_screen_rows(&snapshot, can_configure),
            HelpTopic::NoSound => no_sound_rows(&snapshot),
        };
        let mut open = true;
        let mut action = None;
        let mut topic = self.help.topic;
        egui::Window::new("Black screen or no sound")
            .id(egui::Id::unique("canticle_help_checklist"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .fade_in(false)
            .default_width(420.0)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(
                    egui::RichText::new(
                        "This checklist stays on the control window. It only reports status. A fix runs when you click it.",
                    )
                    .size(12.0)
                    .color(theme::TEXT_SECONDARY),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui
                        .selectable_label(topic == HelpTopic::BlackScreen, "Black screen")
                        .clicked()
                    {
                        topic = HelpTopic::BlackScreen;
                    }
                    if ui
                        .selectable_label(topic == HelpTopic::NoSound, "No sound")
                        .clicked()
                    {
                        topic = HelpTopic::NoSound;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Recheck").clicked() {
                            action = Some(HelpAction::Recheck);
                        }
                    });
                });
                ui.add_space(8.0);
                egui::ScrollArea::vertical()
                    .id_salt("help_checklist_rows")
                    .max_height(420.0)
                    .show(ui, |ui| {
                        for (index, row) in rows.iter().enumerate() {
                            ui.horizontal(|ui| {
                                paint_help_icon(ui, icon_for_row(topic, index, &row.title), row.ok);
                                ui.vertical(|ui| {
                                    ui.label(
                                        egui::RichText::new(&row.title)
                                            .size(13.0)
                                            .color(if row.ok {
                                                theme::TEXT_PRIMARY
                                            } else {
                                                theme::SYS_YELLOW
                                            }),
                                    );
                                    ui.label(
                                        egui::RichText::new(&row.detail)
                                            .size(11.0)
                                            .color(theme::TEXT_SECONDARY),
                                    );
                                });
                            });
                            if let Some((help_action, label)) = row.action {
                                ui.horizontal(|ui| {
                                    ui.add_space(22.0);
                                    if ui.small_button(label).clicked() {
                                        action = Some(help_action);
                                    }
                                });
                            }
                            ui.add_space(8.0);
                        }
                    });
            });
        self.help.topic = topic;
        if !open {
            self.help.open = false;
        }
        if let Some(action) = action {
            self.apply_help_action(action);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use canticle_app::audio::OutputDeviceStatus;

    fn ready_snapshot() -> HelpSnapshot {
        HelpSnapshot {
            audience_open: true,
            audience_count: 1,
            stage_open: false,
            display_count: 2,
            extra_display: true,
            screen_issues: Vec::new(),
            cleared_text: false,
            cleared_background: false,
            cleared_effect: false,
            can_restore_cleared: false,
            ffmpeg_ready: Some(true),
            missing_media: MissingMediaStatus::Ready {
                missing: Vec::new(),
            },
            audio_device: Some(OutputDeviceStatus {
                available: true,
                name: Some("Parish Desk".into()),
                error: None,
            }),
            audio_volume: 1.0,
            audio_error: None,
            audio_playing: false,
        }
    }

    #[test]
    fn black_screen_flags_closed_outputs_and_cleared_layers() {
        let mut snapshot = ready_snapshot();
        snapshot.audience_open = false;
        snapshot.audience_count = 0;
        snapshot.cleared_text = true;
        snapshot.cleared_background = true;
        let rows = black_screen_rows(&snapshot, true);
        assert!(rows[0].title.contains("closed"));
        assert_eq!(
            rows[0].action,
            Some((HelpAction::OpenAudience, "Open Audience"))
        );
        assert!(rows[2].title.contains("text"));
        assert!(rows[2].title.contains("background"));
        assert!(!rows[2].ok);
        assert!(
            rows[2].action.is_none(),
            "cleared layers stay a diagnosis until Audience is open"
        );
        snapshot.audience_open = true;
        snapshot.audience_count = 1;
        snapshot.can_restore_cleared = true;
        let rows = black_screen_rows(&snapshot, true);
        assert_eq!(
            rows[2].action,
            Some((HelpAction::ShowCurrentSlide, "Restore cleared layers"))
        );
        assert!(rows[2].detail.contains("text and background"));
        assert!(rows[2].detail.contains("look black"));
    }

    #[test]
    fn cleared_effect_or_background_does_not_claim_the_projector_is_black() {
        let effect = cleared_layers_detail(false, false, true, true);
        assert!(effect.contains("effect"));
        assert!(effect.contains("can still show"));
        assert!(!effect.to_lowercase().contains("black"));
        let background = cleared_layers_detail(false, true, false, true);
        assert!(background.contains("background"));
        assert!(background.contains("Slide text can still show"));
        assert!(!background.to_lowercase().contains("black"));
        let text = cleared_layers_detail(true, false, false, true);
        assert!(text.contains("slide text"));
        assert!(!text.to_lowercase().contains("projector stays black"));
        let all = cleared_layers_detail(true, true, true, true);
        assert!(all.contains("projector stays black"));
        let unrestorable = cleared_layers_detail(true, false, false, false);
        assert!(unrestorable.contains("will not guess"));
    }

    #[test]
    fn black_screen_reports_disconnected_display_and_missing_amazing_grace_still() {
        let mut snapshot = ready_snapshot();
        snapshot.screen_issues =
            vec!["Audience is assigned to a display that is not connected.".into()];
        snapshot.ffmpeg_ready = Some(false);
        snapshot.missing_media = MissingMediaStatus::Ready {
            missing: vec!["amazing-grace-still.png".into()],
        };
        let rows = black_screen_rows(&snapshot, true);
        assert!(!rows[1].ok);
        assert!(rows[1].detail.contains("not connected"));
        assert_eq!(
            rows[1].action,
            Some((HelpAction::ConfigureScreens, "Configure Screens…"))
        );
        assert!(!rows[3].ok);
        assert!(rows[3].title.contains("FFmpeg"));
        assert!(!rows[4].ok);
        assert!(rows[4].detail.contains("amazing-grace-still.png"));
        assert_eq!(rows[4].action, Some((HelpAction::OpenPlans, "Open Plans")));
    }

    #[test]
    fn no_sound_flags_missing_device_zero_volume_and_missing_hymn() {
        let mut snapshot = ready_snapshot();
        snapshot.audio_device = Some(OutputDeviceStatus {
            available: false,
            name: None,
            error: Some("No audio output device is available.".into()),
        });
        snapshot.audio_volume = 0.0;
        snapshot.audio_error = Some("Could not play Amazing Grace.mp3: open audio device".into());
        snapshot.missing_media = MissingMediaStatus::Ready {
            missing: vec![
                "amazing-grace-still.png".into(),
                "amazing-grace-hymn.mp3".into(),
            ],
        };
        let rows = no_sound_rows(&snapshot);
        assert!(!rows[0].ok);
        assert!(rows[0].title.contains("No audio device"));
        assert!(!rows[1].ok);
        assert!(rows[1].title.contains("0%"));
        assert!(rows.iter().any(|row| row.title == "Last audio error"));
        let missing = rows
            .iter()
            .find(|row| row.title.contains("Missing") || row.title.contains("missing"))
            .expect("missing audio row");
        assert!(missing.detail.contains("amazing-grace-hymn.mp3"));
        assert!(
            !missing.detail.contains("amazing-grace-still.png"),
            "no-sound lists missing audio, not stills"
        );
    }

    #[test]
    fn healthy_status_offers_no_automatic_fix() {
        let snapshot = ready_snapshot();
        let black = black_screen_rows(&snapshot, true);
        assert!(black.iter().all(|row| row.ok));
        assert!(black
            .iter()
            .all(|row| row.action != Some((HelpAction::OpenAudience, "Open Audience"))));
        assert!(black.iter().all(|row| {
            row.action != Some((HelpAction::ShowCurrentSlide, "Restore cleared layers"))
        }));
        let sound = no_sound_rows(&snapshot);
        assert!(sound
            .iter()
            .filter(|row| row.title != "Last audio error")
            .all(|row| row.ok));
    }

    #[test]
    fn missing_media_check_does_not_invent_files_before_the_scan() {
        let mut snapshot = ready_snapshot();
        snapshot.missing_media = MissingMediaStatus::Checking;
        let rows = black_screen_rows(&snapshot, true);
        assert!(rows[4].title.contains("Checking"));
        assert!(rows[4].ok);
        snapshot.missing_media = MissingMediaStatus::NoPlan;
        let rows = black_screen_rows(&snapshot, true);
        assert!(rows[4].title.contains("no plan"));
        assert_eq!(rows[4].action, Some((HelpAction::OpenPlans, "Open Plans")));
    }

    #[test]
    fn audio_filenames_use_public_domain_extensions_only() {
        assert!(is_audio_filename("amazing-grace-hymn.mp3"));
        assert!(is_audio_filename("Holy-Holy-Holy.WAV"));
        assert!(!is_audio_filename("amazing-grace-still.png"));
        assert!(!is_audio_filename("loop.mp4"));
    }
}

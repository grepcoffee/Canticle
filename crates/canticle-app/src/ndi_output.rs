//! Broadcast the first audience viewport using eframe's compositor screenshots.

use super::settings_window::{footnote, group, heading};
use super::{CanticleApp, SettingsTab};
use canticle_capture::ndi::{NdiError, NdiRuntime, NdiSender};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const SETTINGS_FILE: &str = "proworship-ndi.json";
const NDI_TOOLS: &str = "https://ndi.video/tools/";
const DEFAULT_NAME: &str = "Canticle Audience";
const FRAME_RATES: [u32; 4] = [25, 30, 50, 60];
const CONNECTION_INTERVAL: Duration = Duration::from_secs(1);
const NAME_EDIT_DELAY: Duration = Duration::from_millis(350);
// A screenshot command issued in an immediate viewport is painted on its next pass.
const MAX_PENDING_SCREENSHOTS: usize = 2;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    enabled: bool,
    name: String,
    fps: u32,
    /// The lyrics-only Syphon feed (see `lyrics_feeds`). Saved in this file so the video
    /// outputs share one settings file; absent in files from older versions.
    syphon: super::lyrics_feeds::SyphonSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            name: DEFAULT_NAME.to_owned(),
            fps: 30,
            syphon: Default::default(),
        }
    }
}

impl Settings {
    fn source_name(&self) -> &str {
        let name = self.name.trim();
        if name.is_empty() {
            DEFAULT_NAME
        } else {
            name
        }
    }
}

#[derive(Default)]
pub(super) struct NdiOutput {
    settings: Settings,
    saved: Settings,
    settings_path: Option<PathBuf>,
    save_error: Option<String>,
    name_edited_at: Option<Instant>,
    worker: Option<Worker>,
    worker_error: Option<String>,
    capture: CapturePacing,
}

impl NdiOutput {
    pub(super) fn load(config_dir: &Path) -> Self {
        let path = config_dir.join(SETTINGS_FILE);
        let (settings, warning) = canticle_store::load_with_backup::<Settings>(&path);
        let mut settings = settings.unwrap_or_default();
        if !FRAME_RATES.contains(&settings.fps) {
            settings.fps = Settings::default().fps;
        }
        let mut output = Self::default();
        output.saved = settings.clone();
        output.settings = settings;
        output.settings_path = Some(path);
        output.save_error = warning;
        output
    }

    fn save_if_changed(&mut self) {
        if self.settings == self.saved {
            return;
        }
        self.saved = self.settings.clone();
        let Some(path) = &self.settings_path else {
            return;
        };
        let result = serde_json::to_vec_pretty(&self.settings)
            .map_err(anyhow::Error::from)
            .and_then(|json| canticle_store::save_with_backup(path, &json));
        self.save_error = result
            .err()
            .map(|error| format!("Could not save NDI settings ({error})"));
    }

    pub(super) fn capture_viewport(&mut self, ctx: &egui::Context) {
        let Some(worker) = &self.worker else { return };
        if !self.settings.enabled {
            return;
        }
        let revision = {
            let state = worker
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !matches!(state.live, LiveStatus::Ready { .. })
                || !state
                    .target
                    .as_ref()
                    .is_some_and(|target| target.viewport == ctx.viewport_id())
            {
                return;
            }
            state.revision
        };

        // Immediate viewports are painted as part of a pass of the control
        // window. Wake that window even when the slide itself is static.
        let fps = self.settings.fps;
        let period = Duration::from_secs_f64(1.0 / f64::from(fps));
        let now = Instant::now();
        let pacing = &mut self.capture;
        if pacing.revision != revision || pacing.fps != fps {
            pacing.revision = revision;
            pacing.fps = fps;
            pacing.deadline = None;
        }
        let deadline = pacing.deadline.unwrap_or(now);
        if now >= deadline {
            if let Some(slot) = pacing
                .pending
                .iter_mut()
                .find(|slot| slot.strong_count() == 0)
            {
                let pending = Arc::new(());
                *slot = Arc::downgrade(&pending);
                let next = deadline + period;
                pacing.deadline = Some(if next > now { next } else { now + period });
                let commands = Arc::downgrade(&worker.commands);
                ctx.request_screenshot(move |image| {
                    // The callback may be dropped without running when a viewport
                    // closes or the readback fails. Its token then also expires.
                    let _pending = pending;
                    if let Some(commands) = commands.upgrade() {
                        let _ = commands.try_send(Command::Frame(Frame {
                            image,
                            fps,
                            revision,
                        }));
                    }
                });
            }
        }
        let delay = pacing
            .deadline
            .unwrap_or(now)
            .saturating_duration_since(now);
        ctx.request_repaint_after_for(
            if delay.is_zero() { period } else { delay },
            egui::ViewportId::ROOT,
        );
    }
}

impl NdiOutput {
    pub(super) fn syphon_settings(&self) -> &super::lyrics_feeds::SyphonSettings {
        &self.settings.syphon
    }

    pub(super) fn syphon_settings_mut(&mut self) -> &mut super::lyrics_feeds::SyphonSettings {
        &mut self.settings.syphon
    }

    pub(super) fn enabled(&self) -> bool {
        self.settings.enabled
    }

    /// The NDI sender name (without the machine name receivers put in front).
    pub(super) fn source_name(&self) -> &str {
        self.settings.source_name()
    }

    pub(super) fn set_enabled(&mut self, enabled: bool) {
        if enabled && !self.settings.enabled {
            self.worker_error = None;
        }
        self.settings.enabled = enabled;
    }

    /// For the lyrics-feed indicator: `Ok(detail)` while frames are going out,
    /// `Err(reason)` while enabled but not sending.
    pub(super) fn feed_status(&self, has_outputs: bool) -> Result<String, String> {
        if !has_outputs {
            return Err("Open an Audience window".into());
        }
        if let Some(error) = &self.worker_error {
            return Err(error.clone());
        }
        let Some(worker) = &self.worker else {
            return Err("Starting…".into());
        };
        let state = worker
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(Err(error)) = &state.runtime {
            return Err(error.to_string());
        }
        match &state.live {
            LiveStatus::Ready {
                video: Some(video),
                connections,
            } if video.sent_at.elapsed() < CONNECTION_INTERVAL => Ok(format!(
                "{} × {}, {connections} receiver{}",
                video.size[0],
                video.size[1],
                if *connections == 1 { "" } else { "s" }
            )),
            LiveStatus::Failed(error) => Err(error.to_string()),
            _ => Err("Waiting for video…".into()),
        }
    }
}

impl Drop for NdiOutput {
    fn drop(&mut self) {
        self.save_if_changed();
    }
}

#[derive(Default)]
struct CapturePacing {
    revision: u64,
    fps: u32,
    deadline: Option<Instant>,
    pending: [Weak<()>; MAX_PENDING_SCREENSHOTS],
}

struct Frame {
    image: Arc<egui::ColorImage>,
    fps: u32,
    revision: u64,
}

struct Target {
    viewport: egui::ViewportId,
    name: String,
}

#[derive(Clone, Copy)]
struct VideoInfo {
    size: [usize; 2],
    fps: u32,
    sent_at: Instant,
}

#[derive(Clone, Default)]
enum LiveStatus {
    #[default]
    Idle,
    Starting,
    Failed(NdiError),
    Ready {
        video: Option<VideoInfo>,
        connections: u32,
    },
}

#[derive(Default)]
struct WorkerState {
    runtime: Option<Result<PathBuf, NdiError>>,
    live: LiveStatus,
    target: Option<Target>,
    revision: u64,
}

enum Command {
    Wake,
    Frame(Frame),
    Stop,
}

struct Worker {
    commands: Arc<mpsc::SyncSender<Command>>,
    state: Arc<Mutex<WorkerState>>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    fn new(ctx: egui::Context) -> std::io::Result<Self> {
        let state = Arc::new(Mutex::new(WorkerState::default()));
        let shared = Arc::clone(&state);
        let (commands, rx) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("ndi-output".to_owned())
            .spawn(move || run_worker(rx, &shared, &ctx))?;
        Ok(Self {
            commands: Arc::new(commands),
            state,
            thread: Some(thread),
        })
    }

    fn set_target(&self, viewport: Option<egui::ViewportId>, name: &str) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let old = state
            .target
            .as_ref()
            .map(|target| (target.viewport, target.name.as_str()));
        if old == viewport.map(|id| (id, name)) {
            return;
        }
        state.revision += 1;
        state.target = viewport.map(|viewport| Target {
            viewport,
            name: name.to_owned(),
        });
        state.live = if viewport.is_some() {
            LiveStatus::Starting
        } else {
            LiveStatus::Idle
        };
        drop(state);
        // A full queue already has work that will wake the worker.
        let _ = self.commands.try_send(Command::Wake);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Only on app shutdown. The worker destroys the sender before unloading NDI.
        let _ = self.commands.send(Command::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run_worker(rx: mpsc::Receiver<Command>, shared: &Mutex<WorkerState>, ctx: &egui::Context) {
    let runtime = NdiRuntime::load();
    shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .runtime = Some(
        runtime
            .as_ref()
            .map(|runtime| runtime.path().to_path_buf())
            .map_err(Clone::clone),
    );
    ctx.request_repaint_of(egui::ViewportId::ROOT);
    let Ok(runtime) = runtime else { return };

    let mut sender: Option<NdiSender<'_>> = None;
    let mut revision = 0;
    let mut video = None;
    let mut connections = 0;
    let mut last_poll = Instant::now();
    loop {
        let command = if sender.is_some() {
            let timeout = CONNECTION_INTERVAL.saturating_sub(last_poll.elapsed());
            match rx.recv_timeout(timeout) {
                Ok(command) => command,
                Err(mpsc::RecvTimeoutError::Timeout) => Command::Wake,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            let Ok(command) = rx.recv() else { break };
            command
        };
        if matches!(command, Command::Stop) {
            break;
        }

        let change = {
            let state = shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (state.revision != revision).then(|| {
                (
                    state.revision,
                    state.target.as_ref().map(|target| target.name.clone()),
                )
            })
        };
        if let Some((new_revision, name)) = change {
            revision = new_revision;
            sender = None;
            video = None;
            connections = 0;
            last_poll = Instant::now();
            let live = match name.map(|name| NdiSender::new(&runtime, &name)) {
                Some(Ok(new_sender)) => {
                    connections = new_sender.connections();
                    sender = Some(new_sender);
                    LiveStatus::Ready { video, connections }
                }
                Some(Err(error)) => LiveStatus::Failed(error),
                None => LiveStatus::Idle,
            };
            publish_live(shared, revision, live);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }

        let Some(sender) = &sender else { continue };
        if let Command::Frame(frame) = command {
            if frame.revision == revision {
                let height = frame.image.height();
                let (width, rgba) = ndi_pixels(&frame.image);
                match sender.send_rgba(width, height, &rgba, frame.fps) {
                    Ok(()) => {
                        video = Some(VideoInfo {
                            size: [width, height],
                            fps: frame.fps,
                            sent_at: Instant::now(),
                        })
                    }
                    Err(error) => {
                        publish_live(shared, revision, LiveStatus::Failed(error));
                        continue;
                    }
                }
            }
        }
        if last_poll.elapsed() >= CONNECTION_INTERVAL {
            connections = sender.connections();
            last_poll = Instant::now();
        }
        publish_live(shared, revision, LiveStatus::Ready { video, connections });
    }
}

fn publish_live(shared: &Mutex<WorkerState>, revision: u64, live: LiveStatus) {
    let mut state = shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if state.revision == revision {
        state.live = live;
    }
}

fn ndi_pixels(image: &egui::ColorImage) -> (usize, Cow<'_, [u8]>) {
    let width = image.width();
    let rgba = straight_rgba(image);
    if width.is_multiple_of(2) {
        return (width, rgba);
    }

    // NDI converts to 4:2:2 internally and needs an even width.
    // Repeat the rightmost pixel to preserve the whole audience frame.
    let padded_width = width + 1;
    let mut padded = Vec::with_capacity(padded_width * image.height() * 4);
    for row in rgba.chunks_exact(width * 4) {
        padded.extend_from_slice(row);
        padded.extend_from_slice(&row[row.len() - 4..]);
    }
    (padded_width, Cow::Owned(padded))
}

fn straight_rgba(image: &egui::ColorImage) -> Cow<'_, [u8]> {
    let bytes = image.as_raw();
    if bytes.iter().skip(3).step_by(4).all(|&alpha| alpha == 255) {
        return Cow::Borrowed(bytes);
    }
    Cow::Owned(
        image
            .pixels()
            .iter()
            .flat_map(egui::Color32::to_srgba_unmultiplied)
            .collect(),
    )
}

impl CanticleApp {
    /// The audience window NDI sends: the one showing the earliest configured screen,
    /// so closing or reopening other windows never moves the feed to another screen.
    pub(super) fn ndi_output_viewport(&self) -> Option<egui::ViewportId> {
        // Prefer a real windowed/display screen; virtual outputs have no viewport to capture.
        self.screens
            .screens
            .iter()
            .filter(|screen| !screen.is_virtual())
            .find_map(|screen| {
                self.outputs
                    .iter()
                    .find(|output| output.screen == screen.id)
            })
            .or_else(|| {
                self.outputs.iter().find(|output| {
                    self.screens
                        .by_id(&output.screen)
                        .is_some_and(|s| !s.is_virtual())
                })
            })
            .map(|output| output.id)
    }

    pub(super) fn ndi_tick(&mut self, ctx: &egui::Context) {
        // The one-shot CLI screenshot mode never initializes network output.
        if self.capture.is_some() {
            return;
        }

        let settings_visible = self.show_settings && self.settings_tab == SettingsTab::Screens;
        let audience = self.ndi_output_viewport();
        let ndi = &mut self.ndi_output;
        if (ndi.settings.enabled || settings_visible)
            && ndi.worker.is_none()
            && ndi.worker_error.is_none()
        {
            match Worker::new(ctx.clone()) {
                Ok(worker) => ndi.worker = Some(worker),
                Err(error) => {
                    ndi.worker_error = Some(format!("Could not start NDI output ({error})"))
                }
            }
        }

        let editing_name = ndi
            .name_edited_at
            .is_some_and(|at| at.elapsed() < NAME_EDIT_DELAY);
        if !editing_name {
            ndi.name_edited_at = None;
            ndi.save_if_changed();
        }
        if let Some(worker) = &ndi.worker {
            let viewport = if ndi.settings.enabled && !self.stage_in_main && !ctx.embed_viewports()
            {
                audience
            } else {
                None
            };
            if viewport.is_none() || !editing_name {
                worker.set_target(viewport, ndi.settings.source_name());
            }
        }
    }

    pub(super) fn ndi_settings_ui(&mut self, ui: &mut egui::Ui) {
        let ndi = &mut self.ndi_output;
        let (runtime, live) = ndi
            .worker
            .as_ref()
            .map(|worker| {
                let state = worker
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                (state.runtime.clone(), state.live.clone())
            })
            .unwrap_or_default();
        heading(ui, "NDI");
        group(ui, |f| {
            let mut enabled = ndi.settings.enabled;
            if f.toggle("Enable NDI output", &mut enabled) {
                ndi.set_enabled(enabled);
            }
            f.row("Source name", |ui| {
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut ndi.settings.name)
                            .hint_text(DEFAULT_NAME)
                            .desired_width(220.0),
                    )
                    .changed()
                {
                    ndi.name_edited_at = Some(Instant::now());
                }
            });
            f.row("Frame rate", |ui| {
                egui::ComboBox::from_id_salt("ndi_frame_rate")
                    .selected_text(format!("{} fps", ndi.settings.fps))
                    .show_ui(ui, |ui| {
                        for fps in FRAME_RATES {
                            ui.selectable_value(&mut ndi.settings.fps, fps, format!("{fps} fps"));
                        }
                    });
            });
            f.row("NDI runtime", |ui| match &runtime {
                Some(Ok(path)) => {
                    let path = path.display().to_string();
                    ui.add(egui::Label::new(format!("Found at {path}")).truncate())
                        .on_hover_text(path);
                }
                Some(Err(NdiError::NotInstalled)) => {
                    ui.hyperlink_to("Install NDI Tools to enable NDI output", NDI_TOOLS);
                }
                Some(Err(error @ NdiError::RuntimeUnavailable { .. })) => {
                    ui.hyperlink_to("NDI runtime unavailable", NDI_TOOLS)
                        .on_hover_text(error.to_string());
                }
                Some(Err(error)) => {
                    ui.label(error.to_string());
                }
                None => {
                    ui.label(
                        ndi.worker_error
                            .as_deref()
                            .unwrap_or("Checking for NDI Tools…"),
                    );
                }
            });
            f.row("Output status", |ui| {
                let status = if !ndi.settings.enabled {
                    "Off".to_owned()
                } else if self.outputs.is_empty() {
                    "Open an Audience window to send video".to_owned()
                } else if matches!(runtime, Some(Err(_))) || ndi.worker_error.is_some() {
                    "Unavailable".to_owned()
                } else {
                    match &live {
                        LiveStatus::Idle | LiveStatus::Starting => "Starting…".to_owned(),
                        LiveStatus::Failed(error) => error.to_string(),
                        LiveStatus::Ready { video, .. } => match video
                            .filter(|frame| frame.sent_at.elapsed() < CONNECTION_INTERVAL)
                        {
                            Some(frame) => format!(
                                "Sending {} × {} at {} fps (target)",
                                frame.size[0], frame.size[1], frame.fps
                            ),
                            None => "Waiting for video…".to_owned(),
                        },
                    }
                };
                ui.label(status);
            });
            if ndi.settings.enabled {
                if let LiveStatus::Ready { connections, .. } = live {
                    f.row("Connected receivers", |ui| {
                        ui.label(connections.to_string());
                    });
                }
            }
        });
        footnote(
            ui,
            "NDI sends video from the first open Audience window using its configured Look.",
        );
        if let Some(error) = &ndi.save_error {
            footnote(ui, error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_from_older_versions_load_with_syphon_off() {
        let old: Settings =
            serde_json::from_str(r#"{"enabled":true,"name":"Sanctuary","fps":30}"#).unwrap();
        assert!(old.enabled);
        assert_eq!(old.name, "Sanctuary");
        assert!(old.syphon == super::super::lyrics_feeds::SyphonSettings::default());
        assert!(!old.syphon.enabled);
    }

    #[test]
    fn ndi_name_saved_before_the_rename_is_kept() {
        let saved: Settings =
            serde_json::from_str(r#"{"enabled":true,"name":"ProWorship Audience","fps":30}"#)
                .unwrap();
        assert_eq!(saved.source_name(), "ProWorship Audience");
        assert_eq!(Settings::default().source_name(), "Canticle Audience");
    }

    #[test]
    fn ndi_pixels_borrow_opaque_even_frames() {
        let image = egui::ColorImage::new([2, 1], vec![egui::Color32::RED, egui::Color32::BLUE]);
        let (width, bytes) = ndi_pixels(&image);
        assert_eq!(width, 2);
        assert!(matches!(bytes, Cow::Borrowed(_)));
        assert_eq!(&*bytes, &[255, 0, 0, 255, 0, 0, 255, 255]);
    }

    #[test]
    fn ndi_pixels_unmultiply_alpha_and_pad_odd_widths_per_row() {
        let translucent_red = egui::Color32::from_rgba_premultiplied(128, 0, 0, 128);
        let image = egui::ColorImage::new([1, 2], vec![translucent_red, egui::Color32::BLUE]);
        let (width, bytes) = ndi_pixels(&image);
        assert_eq!(width, 2);
        assert_eq!(
            &*bytes,
            &[255, 0, 0, 128, 255, 0, 0, 128, 0, 0, 255, 255, 0, 0, 255, 255],
        );
    }
}

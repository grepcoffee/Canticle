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
pub(super) struct Settings {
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
    last_key: Option<AudienceKey>,
    capture_generation: u64,
    /// The source name after the operator stopped typing it.
    applied_name: String,
    /// What the output host says, while it sends NDI instead of this process.
    pub(crate) hosted: Option<NdiReport>,
}

/// NDI as the process that sends it sees it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct NdiReport {
    runtime: Option<Result<PathBuf, NdiError>>,
    live: LiveStatus,
}

impl NdiReport {
    /// The host only reports video while it is going out, so what it last said is current.
    fn current(&self) -> LiveStatus {
        let mut live = self.live.clone();
        if let LiveStatus::Ready {
            video: Some(video), ..
        } = &mut live
        {
            video.sent_at = Instant::now();
        }
        live
    }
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

    /// Reload saved NDI settings without stopping a running sender.
    pub(super) fn reload_persisted(&mut self, config_dir: &Path) {
        let path = config_dir.join(SETTINGS_FILE);
        let (settings, warning) = canticle_store::load_with_backup::<Settings>(&path);
        let mut settings = settings.unwrap_or_default();
        if !FRAME_RATES.contains(&settings.fps) {
            settings.fps = Settings::default().fps;
        }
        self.saved = settings.clone();
        self.settings = settings;
        self.settings_path = Some(path);
        self.save_error = warning;
        self.name_edited_at = None;
    }

    fn save_if_changed(&mut self) {
        if self.settings == self.saved {
            return;
        }
        self.saved = self.settings.clone();
        let Some(path) = &self.settings_path else {
            return;
        };
        let result = canticle_store::save_prefs(path, &self.settings);
        self.save_error = result
            .err()
            .map(|error| format!("Could not save NDI settings ({error})"));
    }

    /// Whether this process has no NDI sender and is not about to make one.
    pub(crate) fn released(&self) -> bool {
        self.worker.as_ref().is_none_or(|worker| {
            let state = worker
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.target.is_none() && !state.holding
        })
    }

    /// The source name and frame rate for the output host to send with.
    pub(crate) fn feed(&self) -> (String, u32) {
        let name = if self.applied_name.is_empty() {
            self.settings.source_name()
        } else {
            &self.applied_name
        };
        (name.to_owned(), self.settings.fps)
    }

    /// In the output host: send what control asked for, or nothing.
    pub(crate) fn host_apply(
        &mut self,
        ctx: &egui::Context,
        feed: Option<(Option<egui::ViewportId>, &str, u32)>,
    ) {
        self.settings.enabled = feed.is_some();
        let Some((viewport, name, fps)) = feed else {
            if let Some(worker) = &self.worker {
                worker.set_target(None, "");
            }
            return;
        };
        name.clone_into(&mut self.settings.name);
        self.settings.fps = fps;
        if viewport.is_some() && self.worker.is_none() && self.worker_error.is_none() {
            self.start_worker(ctx);
        }
        if let Some(worker) = &self.worker {
            worker.set_target(viewport, self.settings.source_name());
        }
    }

    fn start_worker(&mut self, ctx: &egui::Context) {
        match Worker::new(ctx.clone()) {
            Ok(worker) => self.worker = Some(worker),
            Err(error) => self.worker_error = Some(format!("Could not start NDI output ({error})")),
        }
    }

    /// This process's own runtime and sender status.
    fn local_status(&self) -> (Option<Result<PathBuf, NdiError>>, LiveStatus) {
        self.worker
            .as_ref()
            .map(|worker| {
                let state = worker
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                (state.runtime.clone(), state.live.clone())
            })
            .unwrap_or_default()
    }

    /// The runtime and sender status of whichever process sends NDI.
    fn status(&self) -> (Option<Result<PathBuf, NdiError>>, LiveStatus) {
        let (runtime, live) = self.local_status();
        match &self.hosted {
            Some(host) => (host.runtime.clone().or(runtime), host.current()),
            None => (runtime, live),
        }
    }

    /// What the output host tells control.
    pub(crate) fn report(&self) -> NdiReport {
        let (runtime, mut live) = self.local_status();
        if let LiveStatus::Ready { video, .. } = &mut live {
            *video = video.filter(|frame| frame.sent_at.elapsed() < CONNECTION_INTERVAL);
        }
        if self.worker_error.is_some() {
            live = LiveStatus::Failed(NdiError::CreateSender);
        }
        NdiReport { runtime, live }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn capture_viewport(
        &mut self,
        ctx: &egui::Context,
        output: &super::OutputWindow,
        visuals: &[canticle_compositor::visuals_paint::VisualLayerFrame],
        override_slide_backgrounds: bool,
        identifying: bool,
        screen_index: usize,
        config: &super::screens::ScreenConfig,
        screen_test: Option<super::screen_test::Pattern>,
    ) {
        let Some(worker) = &self.worker else { return };
        if !self.settings.enabled {
            return;
        }
        let (revision, captured_generation, have_frame) = {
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
            let have_frame = matches!(state.live, LiveStatus::Ready { video: Some(_), .. });
            (state.revision, state.captured_generation, have_frame)
        };

        // Immediate viewports are painted as part of a pass of the control
        // window. Wake that window even when the slide itself is static.
        let fps = self.settings.fps;
        let period = Duration::from_secs_f64(1.0 / f64::from(fps));
        let now = Instant::now();
        if self.capture.revision != revision || self.capture.fps != fps {
            self.capture.revision = revision;
            self.capture.fps = fps;
            self.capture.deadline = None;
            self.last_key = None;
            self.capture_generation = 0;
        }
        let hint = AudienceHint::from_live(
            ctx,
            output,
            visuals,
            override_slide_backgrounds,
            identifying,
            screen_index,
            config,
            screen_test,
        );
        let deadline = self.capture.deadline.unwrap_or(now);
        if now >= deadline {
            if hint.animated || self.last_key.as_ref() != Some(&hint.key) {
                self.capture_generation = self.capture_generation.saturating_add(1);
                self.last_key = Some(hint.key.clone());
            }
            let need_readback = needs_gpu_readback(
                hint.animated,
                have_frame,
                self.capture_generation,
                captured_generation,
            );
            if need_readback {
                if let Some(slot) = self
                    .capture
                    .pending
                    .iter_mut()
                    .find(|slot| slot.strong_count() == 0)
                {
                    let pending = Arc::new(());
                    *slot = Arc::downgrade(&pending);
                    let next = deadline + period;
                    self.capture.deadline = Some(if next > now { next } else { now + period });
                    let commands = Arc::downgrade(&worker.commands);
                    let generation = self.capture_generation;
                    ctx.request_screenshot(move |image| {
                        // The callback may be dropped without running when a viewport
                        // closes or the readback fails. Its token then also expires.
                        let _pending = pending;
                        if let Some(commands) = commands.upgrade() {
                            let _ = commands.try_send(Command::Frame(Frame {
                                image,
                                fps,
                                revision,
                                generation,
                            }));
                        }
                    });
                }
            } else {
                let next = deadline + period;
                self.capture.deadline = Some(if next > now { next } else { now + period });
            }
        }
        let delay = self
            .capture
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

    pub(crate) fn enabled(&self) -> bool {
        self.settings.enabled
    }

    #[cfg(test)]
    pub(crate) fn worker_started(&self) -> bool {
        self.worker.is_some()
    }

    /// The NDI sender name (without the machine name receivers put in front).
    pub(super) fn source_name(&self) -> &str {
        self.settings.source_name()
    }

    pub(crate) fn set_enabled(&mut self, enabled: bool) {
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
        if self.hosted.is_none() && self.worker.is_none() {
            return Err("Starting…".into());
        }
        let (runtime, live) = self.status();
        if let Some(Err(error)) = &runtime {
            return Err(error.to_string());
        }
        match &live {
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

/// What the audience window is showing, compared so a still picture can skip GPU
/// readback. Video, visuals, effects, transitions, overlays, timers and messages
/// are part of the key; anything live sets `animated`.
#[derive(Clone, Debug, PartialEq)]
struct AudienceKey {
    size_px: [u32; 2],
    pixels_per_point_bits: u32,
    text: String,
    slide_items: Vec<canticle_model::Item>,
    slide_is_song: bool,
    bg: egui::Color32,
    effect: canticle_compositor::effects_paint::EffectKind,
    background_path: Option<String>,
    overlay_text_items: Vec<canticle_compositor::overlay_paint::OverlayTextItem>,
    overlay_box_items: Vec<canticle_compositor::overlay_paint::OverlayBoxItem>,
    global_text_items: Vec<canticle_compositor::overlay_paint::OverlayTextItem>,
    global_box_items: Vec<canticle_compositor::overlay_paint::OverlayBoxItem>,
    message_text_items: Vec<canticle_compositor::overlay_paint::OverlayTextItem>,
    message_box_items: Vec<canticle_compositor::overlay_paint::OverlayBoxItem>,
    countdowns: Vec<super::countdowns::Countdown>,
    look: super::screens::Look,
    look_theme: Option<Vec<canticle_model::Item>>,
    native_lyrics_theme: Option<Vec<canticle_model::Item>>,
    copyright_text_items: Vec<canticle_compositor::overlay_paint::OverlayTextItem>,
    native_lyrics_blocks: Vec<String>,
    native_lyrics_suppressed: Vec<bool>,
    native_lyrics_index: Option<usize>,
    native_lyrics_previous: Option<usize>,
    native_lyrics_effect: String,
    native_lyrics_animating: bool,
    transition_active: bool,
    visuals: Vec<canticle_compositor::visuals_paint::VisualLayerFrame>,
    override_slide_backgrounds: bool,
    identifying: bool,
    identify_index: usize,
    identify_name: String,
    identify_color: [u8; 3],
    screen_test: Option<super::screen_test::Pattern>,
    draw_marks: bool,
}

struct AudienceHint {
    key: AudienceKey,
    animated: bool,
}

impl AudienceHint {
    #[allow(clippy::too_many_arguments)]
    fn from_live(
        ctx: &egui::Context,
        output: &super::OutputWindow,
        visuals: &[canticle_compositor::visuals_paint::VisualLayerFrame],
        override_slide_backgrounds: bool,
        identifying: bool,
        screen_index: usize,
        config: &super::screens::ScreenConfig,
        screen_test: Option<super::screen_test::Pattern>,
    ) -> Self {
        let pixels_per_point = ctx.pixels_per_point();
        let size_px = ctx.input(|input| {
            input.viewport().inner_rect.map_or([0, 0], |rect| {
                [
                    (rect.width() * pixels_per_point).round().max(1.0) as u32,
                    (rect.height() * pixels_per_point).round().max(1.0) as u32,
                ]
            })
        });
        let visuals = if output.look.background {
            visuals.to_vec()
        } else {
            Vec::new()
        };
        let background_path = output
            .look
            .background
            .then(|| output.background_path.clone())
            .flatten();
        let draw_marks = super::draw::marks_visible_on_output(ctx, output);
        let transition_active = output
            .transition
            .as_ref()
            .is_some_and(|transition| transition.started.elapsed() < transition.duration);
        let animated = Self::picture_is_live(
            output,
            &visuals,
            override_slide_backgrounds,
            identifying,
            draw_marks,
            screen_test,
        ) || size_px == [0, 0];
        Self {
            animated,
            key: AudienceKey {
                size_px,
                pixels_per_point_bits: pixels_per_point.to_bits(),
                text: output.text.clone(),
                slide_items: output.slide_items.clone(),
                slide_is_song: output.slide_is_song,
                bg: output.bg,
                effect: output.effect,
                background_path,
                overlay_text_items: output.overlay_text_items.clone(),
                overlay_box_items: output.overlay_box_items.clone(),
                global_text_items: output.global_text_items.clone(),
                global_box_items: output.global_box_items.clone(),
                message_text_items: output.message_text_items.clone(),
                message_box_items: output.message_box_items.clone(),
                countdowns: output.countdowns.clone(),
                look: output.look.clone(),
                look_theme: output.look_theme.clone(),
                native_lyrics_theme: output.native_lyrics_theme.clone(),
                copyright_text_items: output.copyright_text_items.clone(),
                native_lyrics_blocks: output.native_lyrics_blocks.clone(),
                native_lyrics_suppressed: output.native_lyrics_suppressed.clone(),
                native_lyrics_index: output.native_lyrics_index,
                native_lyrics_previous: output.native_lyrics_previous,
                native_lyrics_effect: output.native_lyrics_effect.clone(),
                native_lyrics_animating: super::output_view::native_lyrics_animating(output),
                transition_active,
                visuals,
                override_slide_backgrounds,
                identifying,
                identify_index: screen_index,
                identify_name: config.name.clone(),
                identify_color: config.color,
                screen_test,
                draw_marks,
            },
        }
    }

    fn picture_is_live(
        output: &super::OutputWindow,
        visuals: &[canticle_compositor::visuals_paint::VisualLayerFrame],
        override_slide_backgrounds: bool,
        identifying: bool,
        draw_marks: bool,
        screen_test: Option<super::screen_test::Pattern>,
    ) -> bool {
        let visuals = if output.look.background { visuals } else { &[] };
        let background_path = output
            .look
            .background
            .then_some(output.background_path.as_deref())
            .flatten();
        let video = background_path
            .is_some_and(canticle_compositor::background_paint::is_video_path)
            && !(override_slide_backgrounds && !visuals.is_empty());
        let transition_active = output
            .transition
            .as_ref()
            .is_some_and(|transition| transition.started.elapsed() < transition.duration);
        let message_visible = output.look.messages
            && output
                .message_text_items
                .first()
                .is_some_and(|item| !item.text.trim().is_empty());
        video
            || super::visuals::frames_need_repaint(visuals)
            || !visuals.is_empty()
            || (output.look.background
                && output.effect != canticle_compositor::effects_paint::EffectKind::None)
            || transition_active
            || super::output_view::native_lyrics_animating(output)
            || !output.countdowns.is_empty()
            || message_visible
            || draw_marks
            || identifying
            || screen_test.is_some()
    }
}

/// Skip GPU readback only when a frame has already gone out and the picture is still.
fn needs_gpu_readback(
    animated: bool,
    have_frame: bool,
    capture_generation: u64,
    captured_generation: u64,
) -> bool {
    animated || !have_frame || capture_generation != captured_generation
}

struct Frame {
    image: Arc<egui::ColorImage>,
    fps: u32,
    revision: u64,
    generation: u64,
}

struct Target {
    viewport: egui::ViewportId,
    name: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct VideoInfo {
    size: [usize; 2],
    fps: u32,
    #[serde(skip, default = "Instant::now")]
    sent_at: Instant,
}

/// The send time does not count: a host reports only when something else changes.
impl PartialEq for VideoInfo {
    fn eq(&self, other: &Self) -> bool {
        self.size == other.size && self.fps == other.fps
    }
}

impl Eq for VideoInfo {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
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
    captured_generation: u64,
    /// The worker thread has a sender, or is making one.
    holding: bool,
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
    let mut last_frame: Option<Frame> = None;
    let mut captured_generation = 0;
    let mut next_send = Instant::now();
    loop {
        let command = if sender.is_some() {
            let mut timeout = CONNECTION_INTERVAL.saturating_sub(last_poll.elapsed());
            if last_frame.is_some() {
                timeout = timeout.min(next_send.saturating_duration_since(Instant::now()));
            }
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
            let mut state = shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (state.revision != revision).then(|| {
                let name = state.target.as_ref().map(|target| target.name.clone());
                state.holding |= name.is_some();
                (state.revision, name)
            })
        };
        if let Some((new_revision, name)) = change {
            revision = new_revision;
            sender = None;
            video = None;
            connections = 0;
            last_frame = None;
            captured_generation = 0;
            last_poll = Instant::now();
            next_send = Instant::now();
            let live = match name.map(|name| NdiSender::new(&runtime, &name)) {
                Some(Ok(new_sender)) => {
                    connections = new_sender.connections();
                    sender = Some(new_sender);
                    LiveStatus::Ready { video, connections }
                }
                Some(Err(error)) => LiveStatus::Failed(error),
                None => LiveStatus::Idle,
            };
            shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .holding = sender.is_some();
            publish_live(shared, revision, captured_generation, live);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }

        let Some(sender) = &sender else { continue };
        let incoming_frame = matches!(command, Command::Frame(_));
        if let Command::Frame(frame) = command {
            if frame.revision == revision {
                last_frame = Some(frame);
            }
        }
        let now = Instant::now();
        let due = last_frame
            .as_ref()
            .is_some_and(|frame| frame.revision == revision)
            && (incoming_frame || now >= next_send);
        if due {
            if let Some(frame) = last_frame.as_ref() {
                let height = frame.image.height();
                let (width, rgba) = ndi_pixels(&frame.image);
                match sender.send_rgba(width, height, &rgba, frame.fps) {
                    Ok(()) => {
                        captured_generation = frame.generation;
                        video = Some(VideoInfo {
                            size: [width, height],
                            fps: frame.fps,
                            sent_at: Instant::now(),
                        });
                        let period = Duration::from_secs_f64(1.0 / f64::from(frame.fps.max(1)));
                        next_send = Instant::now() + period;
                    }
                    Err(error) => {
                        publish_live(
                            shared,
                            revision,
                            captured_generation,
                            LiveStatus::Failed(error),
                        );
                        continue;
                    }
                }
            }
        }
        if last_poll.elapsed() >= CONNECTION_INTERVAL {
            connections = sender.connections();
            last_poll = Instant::now();
        }
        publish_live(
            shared,
            revision,
            captured_generation,
            LiveStatus::Ready { video, connections },
        );
    }
}

fn publish_live(
    shared: &Mutex<WorkerState>,
    revision: u64,
    captured_generation: u64,
    live: LiveStatus,
) {
    let mut state = shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if state.revision == revision {
        state.live = live;
        state.captured_generation = captured_generation;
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

    pub(crate) fn ndi_tick(&mut self, ctx: &egui::Context) {
        // The one-shot CLI screenshot mode never initializes network output.
        if self.capture.is_some() {
            return;
        }
        if !self.allow_output(crate::practice::OutputPath::Ndi) {
            return;
        }

        let settings_visible = self.show_settings && self.settings_tab == SettingsTab::Screens;
        // With the output host the sender is there. Here, wait until a host that was
        // told to quit has gone, so two senders never share the name.
        let hosting = self.output_process.hosting();
        let host_gone = self.output_process.released();
        let audience = self.ndi_output_viewport();
        let ndi = &mut self.ndi_output;
        if (ndi.settings.enabled || settings_visible)
            && ndi.worker.is_none()
            && ndi.worker_error.is_none()
        {
            ndi.start_worker(ctx);
        }

        let editing_name = ndi
            .name_edited_at
            .is_some_and(|at| at.elapsed() < NAME_EDIT_DELAY);
        if !editing_name {
            ndi.name_edited_at = None;
            ndi.applied_name = ndi.settings.source_name().to_owned();
            ndi.save_if_changed();
        }
        if !hosting {
            ndi.hosted = None;
        }
        if let Some(worker) = &ndi.worker {
            let wanted = ndi.settings.enabled && !self.stage_in_main && !ctx.embed_viewports();
            if wanted && !hosting && !host_gone {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
            let viewport = if wanted && !hosting && host_gone {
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
        let (runtime, live) = ndi.status();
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

    fn still_hint(output: &super::super::OutputWindow) -> AudienceHint {
        AudienceHint {
            animated: false,
            key: AudienceKey {
                size_px: [1920, 1080],
                pixels_per_point_bits: 1.0f32.to_bits(),
                text: output.text.clone(),
                slide_items: output.slide_items.clone(),
                slide_is_song: output.slide_is_song,
                bg: output.bg,
                effect: output.effect,
                background_path: output.background_path.clone(),
                overlay_text_items: output.overlay_text_items.clone(),
                overlay_box_items: output.overlay_box_items.clone(),
                global_text_items: output.global_text_items.clone(),
                global_box_items: output.global_box_items.clone(),
                message_text_items: output.message_text_items.clone(),
                message_box_items: output.message_box_items.clone(),
                countdowns: output.countdowns.clone(),
                look: output.look.clone(),
                look_theme: output.look_theme.clone(),
                native_lyrics_theme: output.native_lyrics_theme.clone(),
                copyright_text_items: output.copyright_text_items.clone(),
                native_lyrics_blocks: output.native_lyrics_blocks.clone(),
                native_lyrics_suppressed: output.native_lyrics_suppressed.clone(),
                native_lyrics_index: output.native_lyrics_index,
                native_lyrics_previous: output.native_lyrics_previous,
                native_lyrics_effect: output.native_lyrics_effect.clone(),
                native_lyrics_animating: false,
                transition_active: false,
                visuals: Vec::new(),
                override_slide_backgrounds: false,
                identifying: false,
                identify_index: 0,
                identify_name: "Audience".into(),
                identify_color: [255, 255, 255],
                screen_test: None,
                draw_marks: false,
            },
        }
    }

    #[test]
    fn still_slide_skips_readback_after_the_first_sent_frame() {
        assert!(needs_gpu_readback(false, false, 1, 0));
        assert!(!needs_gpu_readback(false, true, 1, 1));
        assert!(needs_gpu_readback(false, true, 2, 1));
        assert!(needs_gpu_readback(true, true, 1, 1));
    }

    #[test]
    fn lyric_slide_overlay_and_look_changes_are_part_of_the_key() {
        let mut output = super::super::OutputWindow::blank(egui::ViewportId::from_hash_of("ndi"));
        output.text = "Amazing grace, how sweet the sound".into();
        let first = still_hint(&output);
        output
            .overlay_text_items
            .push(canticle_compositor::overlay_paint::OverlayTextItem {
                text: "Public domain".into(),
                box_fraction: (0.1, 0.9, 0.8, 0.08),
                color: [255, 255, 255],
                font_size_fraction: 0.03,
                align: canticle_compositor::overlay_paint::OverlayAlign::Center,
            });
        let with_overlay = still_hint(&output);
        assert_ne!(first.key, with_overlay.key);
        output.look.max_lines = 2;
        let with_look = still_hint(&output);
        assert_ne!(with_overlay.key, with_look.key);
        output.countdowns.push(super::super::countdowns::Countdown {
            name: "Sermon".into(),
            value: "5:00".into(),
            template: super::super::countdowns::Template::Corner,
            clock: None,
        });
        assert_ne!(with_look.key, still_hint(&output).key);
    }

    #[test]
    fn video_visuals_effects_transitions_timers_and_messages_stay_live() {
        let mut output = super::super::OutputWindow::blank(egui::ViewportId::from_hash_of("ndi"));
        output.background_path = Some("/tmp/loop.mp4".into());
        assert!(AudienceHint::picture_is_live(
            &output,
            &[],
            false,
            false,
            false,
            None
        ));
        output.background_path = None;
        output.effect = canticle_compositor::effects_paint::EffectKind::Snow;
        assert!(AudienceHint::picture_is_live(
            &output,
            &[],
            false,
            false,
            false,
            None
        ));
        output.effect = canticle_compositor::effects_paint::EffectKind::None;
        output.transition = Some(super::super::ActiveTransition {
            kind: canticle_compositor::transition_geometry::TransitionKind::Fade,
            easing: "linear".into(),
            started: Instant::now(),
            duration: Duration::from_secs(1),
            outgoing: canticle_compositor::transition_paint::SlideSnapshot {
                text: String::new(),
                items: Vec::new(),
                background_path: None,
                overlay_text_items: Vec::new(),
                overlay_box_items: Vec::new(),
            },
            outgoing_native_lyrics: None,
        });
        assert!(AudienceHint::picture_is_live(
            &output,
            &[],
            false,
            false,
            false,
            None
        ));
        output.transition = None;
        output.countdowns.push(super::super::countdowns::Countdown {
            name: "Sermon".into(),
            value: "5:00".into(),
            template: super::super::countdowns::Template::Corner,
            clock: None,
        });
        assert!(AudienceHint::picture_is_live(
            &output,
            &[],
            false,
            false,
            false,
            None
        ));
        output.countdowns.clear();
        output
            .message_text_items
            .push(canticle_compositor::overlay_paint::OverlayTextItem {
                text: "Please be seated".into(),
                box_fraction: (0.0, 0.8, 1.0, 0.2),
                color: [255, 255, 255],
                font_size_fraction: 0.04,
                align: canticle_compositor::overlay_paint::OverlayAlign::Center,
            });
        assert!(AudienceHint::picture_is_live(
            &output,
            &[],
            false,
            false,
            false,
            None
        ));
        output.message_text_items.clear();
        let visual = canticle_compositor::visuals_paint::VisualLayerFrame {
            layer_id: "bg".into(),
            path: Some("/tmp/still.png".into()),
            previous: None,
            fade: 1.0,
            opacity: 1.0,
            blend: canticle_model::BlendMode::Normal,
            effects: Default::default(),
            previous_effects: Default::default(),
        };
        assert!(AudienceHint::picture_is_live(
            &output,
            &[visual],
            false,
            false,
            false,
            None
        ));
        assert!(!AudienceHint::picture_is_live(
            &output,
            &[],
            false,
            false,
            false,
            None
        ));
    }

    #[test]
    fn what_the_host_reports_is_what_control_shows() {
        // Sent a while ago on the host's clock: the report only carries video that is
        // going out, so control treats it as current.
        let report = NdiReport {
            runtime: Some(Ok(PathBuf::from("/runtime/libndi.dylib"))),
            live: LiveStatus::Ready {
                video: Some(VideoInfo {
                    size: [1920, 1080],
                    fps: 30,
                    sent_at: Instant::now() - Duration::from_secs(60),
                }),
                connections: 2,
            },
        };
        let sent = serde_json::to_string(&report).unwrap();
        let mut ndi = NdiOutput::default();
        ndi.set_enabled(true);
        ndi.hosted = Some(serde_json::from_str(&sent).unwrap());
        assert_eq!(ndi.feed_status(true).unwrap(), "1920 × 1080, 2 receivers");
        // A missing runtime reads the same as it does in this process.
        ndi.hosted = Some(NdiReport {
            runtime: Some(Err(NdiError::NotInstalled)),
            live: LiveStatus::Idle,
        });
        assert_eq!(
            ndi.feed_status(true).unwrap_err(),
            NdiError::NotInstalled.to_string()
        );
        // Asked for nothing, a host has no sender to report and starts none.
        let mut host = NdiOutput::default();
        host.host_apply(&egui::Context::default(), None);
        assert!(host.released() && !host.worker_started());
        assert!(host.report() == NdiReport::default());
    }
}

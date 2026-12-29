//! The `output-host` process: its own event loop, showing the audience windows from the
//! last scene control sent. It keeps them up if control stops talking.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use canticle_compositor::video_health::live_video_failures;
use eframe::{egui, egui_wgpu, wgpu};

use super::clocks;
use super::protocol::{line, Feeds, FromHost, Identify, NdiFeed, Scene, SyphonFeed, ToHost};
use super::screens_claim;
use crate::{
    cover_display, display_sleep, draw,
    lyrics_feeds::SyphonPublisher,
    ndi_output::NdiOutput,
    output_view, screen_test, screens,
    stage_layouts::{self, StageLayout},
    stage_view::StageSnapshot,
    OutputWindow,
};

/// Names the host that currently owns the screens, so an orphaned one can step aside.
pub(super) const OWNER_FILE: &str = "proworship-output-host-owner";

/// Test hook (debug builds only): append `<wall ms> <window id> <audience|stage>` for every
/// render pass an output gets, and `<wall ms> 0 syphon <framework>` while it publishes.
const FRAME_LOG_ENV: &str = "PROWORSHIP_OUTPUT_FRAME_LOG";

/// Shortest time between two frames. An occluded window gets no vsync, and without a
/// floor an animated slide would spin a core.
const MIN_FRAME: Duration = Duration::from_millis(4);

/// How long after control dies before another copy's screens count against an orphan:
/// the system releases a dying process's lock around the same time as its pipe.
const CLAIM_SETTLE: Duration = Duration::from_secs(1);

/// How long the close button stays after the mouse last did anything.
const CLOSE_BUTTON_SECS: f64 = 5.0;

/// How long after starting the host hands the keyboard back if it finds it has it.
const STARTUP_FOCUS: Duration = Duration::from_secs(3);

/// winit activates every app it launches, and macOS 14 ignores its "not over other
/// apps", so a host started by the active control app takes the keyboard from it.
/// True if the keyboard had to be handed back.
#[cfg(target_os = "macos")]
fn decline_activation() -> bool {
    let active = objc2::MainThreadMarker::new()
        .is_some_and(|mtm| objc2_app_kit::NSApplication::sharedApplication(mtm).isActive());
    if active {
        activate_control();
    }
    active
}

#[cfg(not(target_os = "macos"))]
fn decline_activation() -> bool {
    false
}

/// Keep the screens up when this app is hidden, from the Dock or by control's
/// "Hide Others".
#[cfg(target_os = "macos")]
fn keep_on_screen() {
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return;
    };
    for window in objc2_app_kit::NSApplication::sharedApplication(mtm)
        .windows()
        .iter()
    {
        window.setCanHide(false);
    }
}

#[cfg(not(target_os = "macos"))]
fn keep_on_screen() {}

/// Bring newly opened windows above other apps' windows without taking the keyboard
/// (they start behind them because the host is never the active app).
#[cfg(target_os = "macos")]
fn order_front() {
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return;
    };
    for window in objc2_app_kit::NSApplication::sharedApplication(mtm)
        .windows()
        .iter()
    {
        if window.isVisible() {
            window.orderFrontRegardless();
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn order_front() {}

/// The keys newly pressed in one window. Held keys are not repeated: control has the
/// keyboard by then. A modifier on its own is not forwarded: handing over the keyboard
/// as Cmd goes down would put the Q that follows on control's own menu, not in here.
fn pressed_keys(events: &[egui::Event]) -> Vec<(egui::Key, egui::Modifiers)> {
    events
        .iter()
        .filter_map(|event| match *event {
            egui::Event::Key {
                key,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } if !is_modifier(key) => Some((key, modifiers)),
            _ => None,
        })
        .collect()
}

/// Not for a key that hides or minimizes control: activating it would undo that.
fn hands_keyboard_back(typed: &[(egui::Key, egui::Modifiers)]) -> bool {
    typed
        .iter()
        .any(|&(key, modifiers)| super::window_key(key, modifiers).is_none())
}

fn is_modifier(key: egui::Key) -> bool {
    use egui::Key::*;
    matches!(
        key,
        SuperLeft
            | SuperRight
            | ControlLeft
            | ControlRight
            | AltLeft
            | AltRight
            | ShiftLeft
            | ShiftRight
    )
}

/// Give the keyboard back to the control app.
#[cfg(target_os = "macos")]
fn activate_control() {
    use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
    let parent = std::os::unix::process::parent_id() as i32;
    if let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(parent) {
        app.activateWithOptions(NSApplicationActivationOptions::empty());
    }
}

/// Elsewhere control focuses its own window when told about the key.
#[cfg(not(target_os = "macos"))]
fn activate_control() {}

/// Identify ends on the wall clock, so it goes away while control is stuck.
fn identify_live(identify: &Identify, now_ms: u64) -> bool {
    now_ms < identify.until_ms
}

/// Nobody can see this window, so it gets no frames to paint.
fn out_of_sight(viewport: &egui::ViewportInfo) -> bool {
    viewport.occluded == Some(true) || viewport.minimized == Some(true)
}

/// The scene number to report to control now, if any. `ready` is whether anything has
/// ever been painted: until then only a real paint counts.
fn scene_shown(seq: u64, painted: u64, ready: bool, all_out_of_sight: bool) -> u64 {
    if ready && all_out_of_sight {
        seq
    } else {
        painted
    }
}

/// What the host noted the moment its input ended.
#[derive(Clone)]
pub(super) struct Orphaning {
    /// What the owner file said then. Anything written before, such as by a second copy
    /// of the app started meanwhile, is not a takeover.
    pub owner: Option<String>,
    pub at: Instant,
}

/// How this host tells that the screens were taken over, or are needed.
pub(super) struct Ownership {
    pub token: String,
    pub config_dir: Option<PathBuf>,
}

impl Ownership {
    fn path(&self) -> Option<PathBuf> {
        Some(self.config_dir.as_ref()?.join(OWNER_FILE))
    }

    /// Take the screens over from any older host.
    fn claim(&self) {
        if let Some(path) = self.path() {
            if let Err(error) = std::fs::write(&path, &self.token) {
                eprintln!(
                    "Canticle output: could not write {}: {error}",
                    path.display()
                );
            }
        }
    }

    /// Whether this host should make way. Only an orphan ever does: for a copy of the
    /// app started since, or for a running copy that has screens of its own up.
    pub(super) fn replaced(&self, orphan: Option<&Orphaning>) -> bool {
        let Some(orphan) = orphan else {
            return false;
        };
        let owner = read_owner(self.path().as_deref());
        let taken = owner != orphan.owner
            && owner.is_some_and(|owner| !owner.trim().is_empty() && owner.trim() != self.token);
        taken
            || (orphan.at.elapsed() >= CLAIM_SETTLE
                && self
                    .config_dir
                    .as_deref()
                    .is_some_and(screens_claim::claimed))
    }
}

fn read_owner(path: Option<&Path>) -> Option<String> {
    std::fs::read_to_string(path?).ok()
}

/// The keys that close an orphaned output window.
fn closes_orphan(key: egui::Key, modifiers: egui::Modifiers) -> bool {
    match key {
        egui::Key::Escape => true,
        egui::Key::W | egui::Key::Q => modifiers.command,
        _ => false,
    }
}

/// A full-screen window has no title bar, so an orphaned one grows a button for the
/// mouse. It shows only after the mouse does something, and returns true when clicked.
fn orphan_close_button(ui: &mut egui::Ui, rect: egui::Rect) -> bool {
    let id = egui::Id::unique(("orphan_close", ui.ctx().viewport_id()));
    let now = ui.input(|i| i.time);
    let used = ui.input(|i| {
        i.events.iter().any(|event| {
            matches!(
                event,
                egui::Event::PointerMoved(_) | egui::Event::PointerButton { .. }
            )
        })
    });
    if used {
        ui.data_mut(|data| data.insert_temp(id, now + CLOSE_BUTTON_SECS));
    }
    let until: f64 = ui.data(|data| data.get_temp(id)).unwrap_or(0.0);
    if now >= until {
        return false;
    }
    let button = close_button_rect(rect);
    let response = ui.interact(button, id, egui::Sense::click());
    let fill = if response.hovered() { 0x48 } else { 0x1c };
    ui.painter()
        .rect_filled(button, 8.0, egui::Color32::from_gray(fill));
    ui.painter().rect_stroke(
        button,
        8.0,
        egui::Stroke::new(2.0, egui::Color32::WHITE),
        egui::StrokeKind::Inside,
    );
    ui.painter().text(
        button.center(),
        egui::Align2::CENTER_CENTER,
        "Close this output",
        egui::FontId::proportional(button.height() * 0.45),
        egui::Color32::WHITE,
    );
    response.clicked()
}

/// Top right of the window, sized to be found on a projector.
fn close_button_rect(rect: egui::Rect) -> egui::Rect {
    let height = (rect.height() * 0.07).clamp(32.0, 72.0);
    let size = egui::vec2(height * 6.0, height);
    let margin = height * 0.5;
    egui::Rect::from_min_size(
        egui::pos2(rect.right() - size.x - margin, rect.top() + margin),
        size,
    )
}

#[derive(Default)]
struct Inbox {
    /// The newest scene and its number.
    scene: Option<(u64, Box<Scene>)>,
    /// Control asked whether the drawing thread is alive.
    ping: bool,
    quit: bool,
    /// Input ended without `Quit`: control is gone.
    orphaned: Option<Orphaning>,
}

fn read_control(
    inbox: &Mutex<Inbox>,
    input: impl BufRead,
    wake: impl Fn(),
    unreadable: impl Fn(),
    owner: impl FnOnce() -> Option<String>,
) {
    let mut seq = 0;
    for text in input.lines().map_while(Result::ok) {
        let Ok(message) = serde_json::from_str::<ToHost>(&text) else {
            eprintln!("Canticle output: could not read a message");
            unreadable();
            continue;
        };
        let mut inbox = inbox.lock().unwrap_or_else(PoisonError::into_inner);
        match message {
            ToHost::Seq(next) => seq = next,
            ToHost::Scene(scene) => inbox.scene = Some((seq, scene)),
            ToHost::Quit => inbox.quit = true,
            ToHost::Ping => inbox.ping = true,
        }
        drop(inbox);
        wake();
    }
    // Read now, not when the event loop gets round to it: an app opened right after the
    // crash writes its token within moments.
    let orphaning = Orphaning {
        owner: owner(),
        at: Instant::now(),
    };
    inbox
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .orphaned = Some(orphaning);
    wake();
}

/// Tell control something. Failure just means control is gone.
fn say(message: &FromHost) {
    if let Some(text) = line(message) {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
    }
}

/// Runs inside an output window's render pass, so it proves the scene reached it.
#[derive(Clone)]
struct FrameMark {
    painted: Arc<AtomicU64>,
    seq: u64,
    log: Option<Arc<Mutex<std::fs::File>>>,
    id: u64,
    kind: &'static str,
}

impl egui_wgpu::CallbackTrait for FrameMark {
    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        _pass: &mut wgpu::RenderPass<'static>,
        _resources: &egui_wgpu::CallbackResources,
    ) {
        self.painted.fetch_max(self.seq, Ordering::Relaxed);
        if let Some(Ok(mut log)) = self.log.as_ref().map(|log| log.lock()) {
            let now = super::wall_ms(Instant::now());
            let _ = writeln!(log, "{now} {} {}", self.id, self.kind);
        }
    }
}

/// One output window and what it shows.
struct HostWindow {
    id: u64,
    title: String,
    placement: Option<screens::Placement>,
    content: Content,
}

enum Content {
    Audience {
        window: Box<OutputWindow>,
        test_pattern: Option<(screen_test::Pattern, String)>,
        identify: Option<Identify>,
    },
    /// What is live is in [`HostApp::stage`], shared by the stage windows.
    Stage { layout: StageLayout },
}

#[derive(Default)]
struct StageContent {
    snapshot: StageSnapshot,
    preview: Option<OutputWindow>,
}

/// GPU resources of the audience preview inside stage window `id`.
fn stage_preview_key(id: u64) -> u64 {
    egui::Id::unique(("output_host_stage_preview", id)).value()
}

struct HostApp {
    inbox: Arc<Mutex<Inbox>>,
    windows: Vec<HostWindow>,
    stage: StageContent,
    visuals: Vec<canticle_compositor::visuals_paint::VisualLayerFrame>,
    fades: Vec<crate::visuals::LayerFade>,
    override_slide_backgrounds: bool,
    draw: Option<draw::WireFrame>,
    /// Centre of control's window: its display is not covered.
    operator: Option<egui::Pos2>,
    placements: HashMap<u64, screens::Placement>,
    /// Closed by the operator; stays closed until control stops sending it.
    closed: HashSet<u64>,
    /// GPU resources to drop before the next paint.
    release: Vec<u64>,
    orphaned: bool,
    /// Number of the scene being shown; 0 before the first.
    seq: u64,
    /// Newest scene number an output window has painted.
    painted: Arc<AtomicU64>,
    /// Newest scene number reported to control.
    shown: u64,
    ownership: Ownership,
    /// Windows already brought to the front.
    fronted: HashSet<u64>,
    /// Frames left until newly created windows are brought to the front.
    front_in: u8,
    last_frame: Instant,
    started: Instant,
    /// The keyboard is on its way back to control, which will come forward with it.
    handing_back: bool,
    display_sleep: display_sleep::DisplaySleep,
    frame_log: Option<Arc<Mutex<std::fs::File>>>,
    ndi: NdiOutput,
    ndi_feed: Option<NdiFeed>,
    syphon: SyphonPublisher,
    syphon_feed: Option<SyphonFeed>,
    /// An output window has painted, so the screens were taken over.
    drawing: bool,
    reported: Feeds,
}

impl HostApp {
    fn accept(&mut self, scene: Scene) {
        let ids: HashSet<u64> = scene
            .windows
            .iter()
            .map(|w| w.id)
            .chain(scene.stage.windows.iter().map(|w| w.id))
            .collect();
        for old in &self.windows {
            if !ids.contains(&old.id) {
                self.release.push(match old.content {
                    Content::Audience { .. } => old.id,
                    Content::Stage { .. } => stage_preview_key(old.id),
                });
                self.placements.remove(&old.id);
            }
        }
        self.closed.retain(|id| ids.contains(id));
        let audience = scene.windows.into_iter().map(|scene| HostWindow {
            id: scene.id,
            title: scene.title,
            placement: scene.placement,
            content: Content::Audience {
                window: Box::new(scene.output.window(viewport_id(scene.id))),
                test_pattern: scene.test_pattern,
                identify: scene.identify,
            },
        });
        let stage = scene.stage.windows.into_iter().map(|scene| HostWindow {
            id: scene.id,
            title: scene.title,
            placement: Some(scene.placement),
            content: Content::Stage {
                layout: scene.layout,
            },
        });
        self.windows = audience.chain(stage).collect();
        self.stage = StageContent {
            snapshot: scene.stage.snapshot,
            preview: scene
                .stage
                .preview
                .map(|output| output.window(egui::ViewportId::ROOT)),
        };
        self.visuals = scene.visuals;
        self.fades = scene.fades;
        self.override_slide_backgrounds = scene.override_slide_backgrounds;
        self.draw = scene.draw;
        self.operator = scene.operator;
        self.ndi_feed = scene.ndi;
        self.syphon_feed = scene.syphon;
    }

    /// Carry on what control computes each frame, so it keeps moving while control
    /// is blocked: countdowns, the stage clock and message flash, and crossfades.
    fn advance_clocks(&mut self, ctx: &egui::Context) {
        let now = super::wall_ms(Instant::now());
        let mut ticking = false;
        for window in &mut self.windows {
            if let Content::Audience { window: output, .. } = &mut window.content {
                ticking |= clocks::countdowns(&mut output.countdowns, now);
            }
        }
        if let Some(preview) = &mut self.stage.preview {
            ticking |= clocks::countdowns(&mut preview.countdowns, now);
        }
        ticking |= clocks::stage(&mut self.stage.snapshot, now);
        if clocks::fades(&mut self.visuals, &mut self.fades, now) {
            ctx.request_repaint();
        } else if ticking {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    /// Send and publish what the last scene asked for, and say how it is going.
    fn run_feeds(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let closed = &self.closed;
        let ndi = self.ndi_feed.as_ref().map(|feed| {
            let window = feed.window.filter(|id| !closed.contains(id));
            (window.map(viewport_id), feed.name.as_str(), feed.fps)
        });
        self.ndi.host_apply(ctx, ndi);
        let render_state = frame.wgpu_render_state();
        match &self.syphon_feed {
            Some(feed) => {
                self.syphon
                    .publish(render_state, &feed.name, feed.size, &feed.layer);
                if self.syphon.running() {
                    self.log_syphon();
                }
            }
            None => self.syphon.turn_off(render_state),
        }
        let feeds = Feeds {
            ndi: self.ndi.report(),
            syphon: self.syphon_feed.is_some().then(|| self.syphon.report()),
            video_failures: live_video_failures(),
        };
        if feeds != self.reported {
            self.reported = feeds.clone();
            say(&FromHost::Feeds(Box::new(feeds)));
        }
    }

    fn log_syphon(&self) {
        let Some(Ok(mut log)) = self.frame_log.as_ref().map(|log| log.lock()) else {
            return;
        };
        if let Ok(runtime) = canticle_capture::syphon::SyphonRuntime::load() {
            let now = super::wall_ms(Instant::now());
            let _ = writeln!(log, "{now} 0 syphon {}", runtime.path().display());
        }
    }

    /// Drop finished transitions and the resources of windows that went away.
    fn release_resources(&mut self, resources: &mut egui_wgpu::CallbackResources) {
        for key in self.release.drain(..) {
            canticle_compositor::release_surface_resources(resources, key);
        }
        let finish = |output: &mut OutputWindow| {
            if output
                .transition
                .as_ref()
                .is_some_and(|t| t.started.elapsed() >= t.duration)
            {
                output.transition = None;
            }
            output.transition.is_none()
        };
        let preview_finished = self.stage.preview.as_mut().is_none_or(finish);
        for window in &mut self.windows {
            let (finished, key) = match &mut window.content {
                Content::Audience { window: output, .. } => (finish(output), window.id),
                Content::Stage { .. } => (preview_finished, stage_preview_key(window.id)),
            };
            if finished {
                canticle_compositor::release_transition_resources(resources, key);
            }
        }
    }

    /// Tell control the newest scene that is on screen. The first time also takes the
    /// screens over from any older host.
    fn report_shown(&mut self, all_out_of_sight: bool) {
        let painted = self.painted.load(Ordering::Relaxed);
        if painted > 0 && !self.drawing {
            self.drawing = true;
            self.ownership.claim();
        }
        self.say_shown(scene_shown(
            self.seq,
            painted,
            self.drawing,
            all_out_of_sight,
        ));
    }

    fn say_shown(&mut self, shown: u64) {
        if shown > self.shown {
            self.shown = shown;
            say(&FromHost::Shown { seq: shown });
        }
    }

    /// With no window to paint, for Syphon alone, a scene is done with once taken.
    fn say_taken(&mut self) {
        if self.seq > self.shown {
            self.shown = self.seq;
            say(&FromHost::Taken { seq: self.seq });
        }
    }

    fn open_windows(&self) -> usize {
        self.windows
            .iter()
            .filter(|w| !self.closed.contains(&w.id))
            .count()
    }
}

fn viewport_id(id: u64) -> egui::ViewportId {
    egui::ViewportId::from_hash_of(("canticle_output_host", id))
}

impl eframe::App for HostApp {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // eframe shows the root after its first frame, whatever the builder said.
        if ctx.input(|i| i.viewport().visible()) != Some(false) {
            ctx.send_viewport_cmd_to(
                egui::ViewportId::ROOT,
                egui::ViewportCommand::Visible(false),
            );
        }
        // The root window is never shown; without this eframe would not call `ui`.
        ctx.send_viewport_cmd_to(
            egui::ViewportId::ROOT,
            egui::ViewportCommand::RequestPaintWhileHidden,
        );
        // Clock items on slides, and the owner check below.
        ctx.request_repaint_after(Duration::from_millis(250));
        let (scene, ping, quit, orphaned) = {
            let mut inbox = self.inbox.lock().unwrap_or_else(PoisonError::into_inner);
            (
                inbox.scene.take(),
                std::mem::take(&mut inbox.ping),
                inbox.quit,
                inbox.orphaned.clone(),
            )
        };
        if ping {
            say(&FromHost::Alive);
        }
        if let Some((seq, scene)) = scene {
            self.seq = seq;
            self.accept(*scene);
        }
        if orphaned.is_some() && !self.orphaned {
            // Another app comes forward when control dies; keep the last frame in view.
            self.front_in = 3;
        }
        self.orphaned = orphaned.is_some();
        // An orphan keeps the keyboard: there is nobody to give it to.
        if !self.orphaned && self.started.elapsed() < STARTUP_FOCUS {
            if decline_activation() {
                self.handing_back = true;
            } else if std::mem::take(&mut self.handing_back) {
                // Control's window came forward with the keyboard, over ours.
                self.front_in = 3;
            }
        }
        if self.open_windows() == 0 {
            self.say_taken();
        }
        if self.seq > 0 {
            self.run_feeds(ctx, frame);
        }
        let replaced = self.ownership.replaced(orphaned.as_ref());
        // An orphan with nothing left to show has no reason to stay.
        if quit || replaced || (self.orphaned && self.open_windows() == 0) {
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if self.seq == 0 {
            return;
        }
        std::thread::sleep(MIN_FRAME.saturating_sub(self.last_frame.elapsed()));
        self.last_frame = Instant::now();
        let ctx = ui.ctx().clone();
        let Some(render_state) = frame.wgpu_render_state() else {
            return;
        };
        let format = Some(render_state.target_format);
        self.release_resources(&mut render_state.renderer.write().callback_resources);
        self.advance_clocks(&ctx);
        draw::install_wire_frame(&ctx, self.draw.as_ref());
        let mut closed_now = Vec::new();
        let mut shown = Vec::new();
        let mut all_out_of_sight = true;
        let mut typed = Vec::new();
        for window in &self.windows {
            if self.closed.contains(&window.id) {
                continue;
            }
            let id = viewport_id(window.id);
            let builder = match &window.placement {
                Some(placement) => {
                    match self.placements.get(&window.id) {
                        Some(old) if old != placement => {
                            for command in placement.commands_from(old) {
                                ctx.send_viewport_cmd_to(id, command);
                            }
                        }
                        _ => {}
                    }
                    self.placements.insert(window.id, placement.clone());
                    shown.push((window.title.clone(), placement.clone()));
                    placement.builder(window.title.clone())
                }
                None => egui::ViewportBuilder::default()
                    .with_title(window.title.clone())
                    .with_inner_size([960.0, 540.0]),
            }
            // Opening a screen must not take the keyboard from the operator.
            .with_active(false);
            let orphaned = self.orphaned;
            let mark = FrameMark {
                painted: self.painted.clone(),
                seq: self.seq,
                log: self.frame_log.clone(),
                id: window.id,
                kind: match window.content {
                    Content::Audience { .. } => "audience",
                    Content::Stage { .. } => "stage",
                },
            };
            let ndi = &mut self.ndi;
            let feeds_this = self
                .ndi_feed
                .as_ref()
                .is_some_and(|feed| feed.window == Some(window.id));
            let (closed, hidden, keys) = ctx.show_viewport_immediate(id, builder, |ui, class| {
                let rect = ui.max_rect();
                match &window.content {
                    Content::Audience {
                        window: output,
                        test_pattern,
                        identify,
                    } => {
                        output_view::paint_live(
                            ui,
                            rect,
                            output,
                            format,
                            window.id,
                            &self.visuals,
                            self.override_slide_backgrounds,
                        );
                        if let Some((pattern, name)) = test_pattern {
                            screen_test::paint_pattern(ui, rect, *pattern, name);
                        }
                        let identify = identify
                            .as_ref()
                            .filter(|i| identify_live(i, super::wall_ms(Instant::now())));
                        if let Some(identify) = identify {
                            screens::paint_identify(ui, rect, identify.number, &identify.config);
                        }
                        if feeds_this
                            && class == egui::ViewportClass::Immediate
                            && !ui.input(|i| i.viewport().close_requested())
                        {
                            ndi.capture_viewport(
                                ui.ctx(),
                                output,
                                &self.visuals,
                                self.override_slide_backgrounds,
                                identify.is_some(),
                                identify.map_or(0, |i| i.number),
                                &identify.map(|i| i.config.clone()).unwrap_or_default(),
                                test_pattern.as_ref().map(|(pattern, _)| *pattern),
                            );
                        }
                    }
                    Content::Stage { layout } => {
                        let key = stage_preview_key(window.id);
                        let snapshot = &self.stage.snapshot;
                        stage_layouts::paint_layout(ui, rect, layout, snapshot, |ui, r| {
                            if let Some(output) = &self.stage.preview {
                                output_view::paint(ui, r, output, format, key);
                            }
                        });
                    }
                }
                // Added on every pass: egui may run this twice and keep only the second.
                ui.painter()
                    .add(egui_wgpu::Callback::new_paint_callback(rect, mark.clone()));
                if mark.log.is_some() {
                    ui.ctx().request_repaint();
                }
                let clicked_close = orphaned && orphan_close_button(ui, rect);
                ui.input(|i| {
                    let close = clicked_close
                        || i.viewport().close_requested()
                        || (orphaned && i.events.iter().any(|event| {
                            matches!(event, egui::Event::Key { key, pressed: true, modifiers, .. }
                                    if closes_orphan(*key, *modifiers))
                        }));
                    let keys = if orphaned {
                        Vec::new()
                    } else {
                        pressed_keys(&i.events)
                    };
                    (close, out_of_sight(i.viewport()), keys)
                })
            });
            all_out_of_sight &= hidden;
            typed.extend(keys);
            if closed {
                closed_now.push(window.id);
            }
        }
        cover_display::apply(&shown, self.operator);
        keep_on_screen();
        if !typed.is_empty() {
            // This process acts on no shortcuts, so hand the keyboard back to the one
            // that does, along with what was typed.
            if hands_keyboard_back(&typed) {
                activate_control();
                say(&FromHost::Focus);
            }
            for (key, modifiers) in typed {
                say(&FromHost::Key { key, modifiers });
            }
        }
        self.report_shown(all_out_of_sight);
        let open: HashSet<u64> = self
            .windows
            .iter()
            .map(|w| w.id)
            .filter(|id| !self.closed.contains(id))
            .collect();
        if !open.is_subset(&self.fronted) {
            // They exist as OS windows only once this frame has finished.
            self.front_in = 3;
        }
        self.fronted = open;
        if self.front_in > 0 {
            self.front_in -= 1;
            if self.front_in == 0 {
                order_front();
            } else {
                ctx.request_repaint();
            }
        }
        for id in closed_now {
            self.closed.insert(id);
            // Only one of the two holds anything; releasing the other does nothing.
            self.release.extend([id, stage_preview_key(id)]);
            self.placements.remove(&id);
            say(&FromHost::Closed { id });
            ctx.request_repaint();
        }
        self.display_sleep.set_wanted(self.open_windows() > 0);
    }

    fn on_exit(&mut self) {
        // Both senders go before the process does.
        self.ndi = NdiOutput::default();
        self.syphon.stop(None);
        self.display_sleep.release();
    }

    fn persist_egui_memory(&self) -> bool {
        false
    }
}

/// egui's own quit shortcut would close the window a Cmd+Q lands on, before control has
/// had its say. An orphan acts on the key itself (`closes_orphan`).
fn leave_quit_to_control(ctx: &egui::Context) {
    ctx.options_mut(|options| options.quit_shortcuts.clear());
}

/// Run the host until control says `Quit`, or the orphaned windows are closed.
pub(crate) fn run(config_dir: Option<&Path>) -> eframe::Result<()> {
    let inbox = Arc::new(Mutex::new(Inbox::default()));
    let ownership = Ownership {
        token: format!("{}-{}", std::process::id(), super::wall_ms(Instant::now())),
        config_dir: config_dir.map(Path::to_path_buf),
    };
    let frame_log_path = std::env::var_os(FRAME_LOG_ENV).filter(|_| cfg!(debug_assertions));
    let frame_log = frame_log_path.and_then(|path| {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .ok()
            .map(|file| Arc::new(Mutex::new(file)))
    });
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Canticle Output")
            .with_inner_size([64.0, 64.0])
            .with_visible(false)
            .with_active(false),
        persist_window: false,
        persistence_path: config_dir.map(|dir| dir.join("proworship-output-host.ron")),
        #[cfg(target_os = "macos")]
        event_loop_builder: Some(Box::new(|builder| {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            builder.with_activate_ignoring_other_apps(false);
            // Its Quit and Hide would act on the output windows. Without it those keys
            // are forwarded to control like any other.
            builder.with_default_menu(false);
        })),
        ..Default::default()
    };
    eframe::run_native(
        "Canticle Output",
        options,
        Box::new(move |cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            crate::install_fonts(&cc.egui_ctx);
            leave_quit_to_control(&cc.egui_ctx);
            let shared = inbox.clone();
            let ctx = cc.egui_ctx.clone();
            let owner = ownership.path();
            std::thread::Builder::new()
                .name("output-host-input".into())
                .spawn(move || {
                    read_control(
                        &shared,
                        std::io::stdin().lock(),
                        || ctx.request_repaint(),
                        || say(&FromHost::Unreadable),
                        || read_owner(owner.as_deref()),
                    )
                })?;
            Ok(Box::new(HostApp {
                inbox,
                windows: Vec::new(),
                stage: StageContent::default(),
                visuals: Vec::new(),
                fades: Vec::new(),
                override_slide_backgrounds: false,
                draw: None,
                operator: None,
                placements: HashMap::new(),
                closed: HashSet::new(),
                release: Vec::new(),
                orphaned: false,
                seq: 0,
                painted: Arc::default(),
                shown: 0,
                ownership,
                fronted: HashSet::new(),
                front_in: 0,
                last_frame: Instant::now(),
                started: Instant::now(),
                handing_back: false,
                display_sleep: display_sleep::DisplaySleep::new(),
                frame_log,
                ndi: NdiOutput::default(),
                ndi_feed: None,
                syphon: SyphonPublisher::default(),
                syphon_feed: None,
                drawing: false,
                reported: Feeds::default(),
            }))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn end_of_input_orphans_the_host_and_keeps_the_last_scene() {
        let inbox = Mutex::new(Inbox::default());
        let scene = line(&ToHost::Scene(Box::default())).unwrap();
        let input = std::io::Cursor::new(scene);
        read_control(&inbox, input, || {}, || {}, || Some("then".into()));
        let inbox = inbox.lock().unwrap();
        assert!(inbox.scene.is_some());
        // The baseline is read as the input ends, before anything else can write.
        assert_eq!(
            inbox.orphaned.as_ref().unwrap().owner.as_deref(),
            Some("then")
        );
        assert!(!inbox.quit);
    }

    #[test]
    fn a_ping_is_left_for_the_drawing_thread_to_answer() {
        let inbox = Mutex::new(Inbox::default());
        let input = std::io::Cursor::new(line(&ToHost::Ping).unwrap());
        read_control(&inbox, input, || {}, || {}, || None);
        assert!(inbox.lock().unwrap().ping);
    }

    #[test]
    fn quit_is_not_mistaken_for_a_dead_control() {
        let inbox = Mutex::new(Inbox::default());
        let quit = line(&ToHost::Quit).unwrap();
        let input = std::io::Cursor::new(format!("junk\n{quit}"));
        read_control(&inbox, input, || {}, || {}, || None);
        assert!(inbox.lock().unwrap().quit);
    }

    #[test]
    fn a_scene_that_cannot_be_read_is_reported_not_dropped_in_silence() {
        // A NaN is written as `null`, which does not read back as a number.
        let mut scene = Scene::default();
        scene.windows.push(super::super::protocol::WindowScene {
            id: 1,
            title: String::new(),
            placement: Some(screens::Placement {
                rect: Some(egui::Rect::from_min_size(
                    egui::pos2(f32::NAN, 0.0),
                    egui::vec2(1.0, 1.0),
                )),
                borderless: false,
                on_top: false,
                monitor: None,
            }),
            test_pattern: None,
            identify: None,
            output: super::super::protocol::OutputState::of(&OutputWindow::blank(
                egui::ViewportId::ROOT,
            )),
        });
        let sent = format!(
            "{}{}",
            line(&ToHost::Seq(4)).unwrap(),
            line(&ToHost::Scene(Box::new(scene))).unwrap()
        );
        let inbox = Mutex::new(Inbox::default());
        let reports = std::cell::Cell::new(0);
        read_control(
            &inbox,
            std::io::Cursor::new(sent),
            || {},
            || reports.set(reports.get() + 1),
            || None,
        );
        assert_eq!(reports.get(), 1);
        assert!(inbox.lock().unwrap().scene.is_none());
    }

    #[test]
    fn a_scene_keeps_its_number() {
        let inbox = Mutex::new(Inbox::default());
        let sent = format!(
            "{}{}",
            line(&ToHost::Seq(7)).unwrap(),
            line(&ToHost::Scene(Box::default())).unwrap()
        );
        let input = std::io::Cursor::new(sent);
        read_control(&inbox, input, || {}, || {}, || None);
        assert_eq!(inbox.lock().unwrap().scene.as_ref().unwrap().0, 7);
    }

    #[test]
    fn nothing_counts_as_shown_before_the_first_paint() {
        // A new host with nothing painted says nothing, even with its windows hidden.
        assert_eq!(scene_shown(3, 0, false, true), 0);
        assert_eq!(scene_shown(3, 3, false, false), 3);
        // Later, only a paint counts while a window can be seen.
        assert_eq!(scene_shown(5, 3, true, false), 3);
        // A covered window gets no frames; that is not a hang.
        assert_eq!(scene_shown(5, 3, true, true), 5);
    }

    fn ownership(name: &str) -> (Ownership, PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "canticle-output-host-owner-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ownership = Ownership {
            token: "mine".into(),
            config_dir: Some(dir.clone()),
        };
        let path = dir.join(OWNER_FILE);
        (ownership, path, dir)
    }

    fn orphaned_now(path: &Path) -> Orphaning {
        Orphaning {
            owner: read_owner(Some(path)),
            at: Instant::now(),
        }
    }

    #[test]
    fn only_a_token_written_after_control_died_supersedes() {
        let (ownership, path, dir) = ownership("newer");
        ownership.claim();
        assert!(!ownership.replaced(None));
        let orphan = orphaned_now(&path);
        assert!(!ownership.replaced(Some(&orphan)));
        std::fs::write(&path, "").unwrap();
        assert!(!ownership.replaced(Some(&orphan)));
        // Written before the orphan first looks, but after control died: still counts.
        std::fs::write(&path, "theirs\n").unwrap();
        assert!(ownership.replaced(Some(&orphan)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_second_launch_before_control_dies_leaves_the_screens_up() {
        let (ownership, path, dir) = ownership("second");
        ownership.claim();
        // A second copy starts, and perhaps quits, while control is still alive.
        std::fs::write(&path, "control-2").unwrap();
        assert!(!ownership.replaced(None));
        // Then control dies.
        let orphan = orphaned_now(&path);
        assert!(!ownership.replaced(Some(&orphan)));
        // Opening the app again after that still retires the orphan.
        std::fs::write(&path, "control-3").unwrap();
        assert!(ownership.replaced(Some(&orphan)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_orphan_makes_way_for_a_running_copy_that_has_screens_up() {
        let (ownership, path, dir) = ownership("covered");
        ownership.claim();
        let mut other = screens_claim::ScreensClaim::default();
        other.set(&dir, true, true);
        let mut orphan = orphaned_now(&path);
        // Its own dead control may not have let go of the lock yet.
        assert!(!ownership.replaced(Some(&orphan)));
        orphan.at = Instant::now() - CLAIM_SETTLE;
        assert!(ownership.replaced(Some(&orphan)));
        assert!(
            !ownership.replaced(None),
            "a host with a control never does"
        );
        other.set(&dir, false, true);
        assert!(!ownership.replaced(Some(&orphan)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_orphan_window_can_be_closed_with_the_mouse() {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1920.0, 1080.0));
        let button = close_button_rect(screen).center();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>| {
            time += 0.1;
            let input = egui::RawInput {
                screen_rect: Some(screen),
                time: Some(time),
                events,
                ..Default::default()
            };
            let mut clicked = false;
            let mut output = ctx.run_ui(input, |ui| {
                clicked |= orphan_close_button(ui, screen);
            });
            output.textures_delta.clear();
            (clicked, output.shapes.len())
        };
        let click = |pressed| egui::Event::PointerButton {
            pos: button,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let idle = frame(Vec::new()).1;
        // The mouse moving brings the button up, without closing anything.
        let (clicked, shown) = frame(vec![egui::Event::PointerMoved(button)]);
        assert!(!clicked && shown > idle);
        frame(Vec::new());
        assert!(!frame(vec![click(true)]).0);
        assert!(frame(vec![click(false)]).0);
    }

    #[test]
    fn the_quit_shortcut_does_not_close_the_window_it_lands_on() {
        let ctx = egui::Context::default();
        leave_quit_to_control(&ctx);
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::Q,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }],
            ..Default::default()
        };
        let out = ctx.run_ui(input, |_| {});
        let commands = out.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .clone();
        out.drop_without_applying_deltas();
        assert!(!commands.contains(&egui::ViewportCommand::Close));
    }

    #[test]
    fn a_modifier_going_down_first_is_not_forwarded() {
        let press = |key, modifiers| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        // Cmd then Q, as typed: the frame with only Cmd must leave the keyboard here,
        // or Q goes to control's own menu.
        for key in [
            egui::Key::SuperLeft,
            egui::Key::SuperRight,
            egui::Key::ControlLeft,
            egui::Key::ControlRight,
            egui::Key::AltLeft,
            egui::Key::AltRight,
            egui::Key::ShiftLeft,
            egui::Key::ShiftRight,
        ] {
            assert_eq!(pressed_keys(&[press(key, egui::Modifiers::COMMAND)]), []);
        }
        assert_eq!(
            pressed_keys(&[press(egui::Key::Q, egui::Modifiers::COMMAND)]),
            [(egui::Key::Q, egui::Modifiers::COMMAND)]
        );
    }

    #[test]
    fn hide_and_minimize_keys_do_not_bring_control_forward() {
        let command = egui::Modifiers::MAC_CMD | egui::Modifiers::COMMAND;
        assert!(!hands_keyboard_back(&[(egui::Key::H, command)]));
        assert!(!hands_keyboard_back(&[(egui::Key::M, command)]));
        assert!(hands_keyboard_back(&[(egui::Key::Q, command)]));
        assert!(hands_keyboard_back(&[(
            egui::Key::Space,
            egui::Modifiers::NONE
        )]));
    }

    #[test]
    fn an_orphan_closes_on_escape_or_the_quit_shortcuts_only() {
        let none = egui::Modifiers::NONE;
        let command = egui::Modifiers::COMMAND;
        assert!(closes_orphan(egui::Key::Escape, none));
        assert!(closes_orphan(egui::Key::W, command));
        assert!(closes_orphan(egui::Key::Q, command));
        assert!(!closes_orphan(egui::Key::W, none));
        assert!(!closes_orphan(egui::Key::Space, none));
    }

    #[test]
    fn identify_ends_by_itself_while_control_says_nothing() {
        let identify = Identify {
            number: 0,
            config: Default::default(),
            until_ms: 5_000,
        };
        assert!(identify_live(&identify, 4_999));
        assert!(!identify_live(&identify, 5_000));
    }
}

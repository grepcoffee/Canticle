//! The `output-host` process: its own event loop, showing the audience windows from the
//! last scene control sent. It keeps them up if control stops talking.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use eframe::{egui, egui_wgpu, wgpu};

use super::protocol::{line, FromHost, Scene, ToHost, WindowScene};
use crate::{display_sleep, draw, output_view, screen_test, screens, OutputWindow};

/// Names the host that currently owns the screens, so an orphaned one can step aside.
pub(super) const OWNER_FILE: &str = "proworship-output-host-owner";

/// Test hook (debug builds only): append `<wall ms> <window id>` for every render pass an output gets.
const FRAME_LOG_ENV: &str = "PROWORSHIP_OUTPUT_FRAME_LOG";

/// Shortest time between two frames. An occluded window gets no vsync, and without a
/// floor an animated slide would spin a core.
const MIN_FRAME: Duration = Duration::from_millis(4);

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

/// The owner file, as this host uses it to tell that the screens were taken over.
pub(super) struct Ownership {
    pub token: String,
    pub path: Option<PathBuf>,
    /// What the file said when this host was orphaned. Anything written before then,
    /// such as by a second copy of the app started meanwhile, is not a takeover.
    pub at_orphaning: Option<Option<String>>,
}

impl Ownership {
    fn read(&self) -> Option<String> {
        std::fs::read_to_string(self.path.as_ref()?).ok()
    }

    /// Take the screens over from any older host.
    fn claim(&self) {
        if let Some(path) = &self.path {
            if let Err(error) = std::fs::write(path, &self.token) {
                eprintln!(
                    "Canticle output: could not write {}: {error}",
                    path.display()
                );
            }
        }
    }

    /// Whether this host should make way. Only an orphan ever does.
    pub(super) fn replaced(&mut self, orphaned: bool) -> bool {
        if !orphaned {
            return false;
        }
        let owner = self.read();
        let before = self.at_orphaning.get_or_insert_with(|| owner.clone());
        owner != *before
            && owner.is_some_and(|owner| !owner.trim().is_empty() && owner.trim() != self.token)
    }
}

/// The keys that close an orphaned output window.
fn closes_orphan(key: egui::Key, modifiers: egui::Modifiers) -> bool {
    match key {
        egui::Key::Escape => true,
        egui::Key::W | egui::Key::Q => modifiers.command,
        _ => false,
    }
}

#[derive(Default)]
struct Inbox {
    /// The newest scene and its number.
    scene: Option<(u64, Box<Scene>)>,
    quit: bool,
    /// Input ended without `Quit`: control is gone.
    orphaned: bool,
}

fn read_control(inbox: &Mutex<Inbox>, input: impl BufRead, wake: impl Fn(), unreadable: impl Fn()) {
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
        }
        drop(inbox);
        wake();
    }
    inbox
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .orphaned = true;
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
            let _ = writeln!(log, "{now} {}", self.id);
        }
    }
}

struct HostApp {
    inbox: Arc<Mutex<Inbox>>,
    windows: Vec<(WindowScene, OutputWindow)>,
    visuals: Vec<canticle_compositor::visuals_paint::VisualLayerFrame>,
    override_slide_backgrounds: bool,
    draw: Option<draw::WireFrame>,
    placements: HashMap<u64, screens::Placement>,
    /// Closed by the operator; stays closed until control stops sending it.
    closed: HashSet<u64>,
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
    display_sleep: display_sleep::DisplaySleep,
    frame_log: Option<Arc<Mutex<std::fs::File>>>,
}

impl HostApp {
    fn accept(&mut self, scene: Scene) {
        let ids: HashSet<u64> = scene.windows.iter().map(|w| w.id).collect();
        for (old, _) in &self.windows {
            if !ids.contains(&old.id) {
                self.release.push(old.id);
                self.placements.remove(&old.id);
            }
        }
        self.closed.retain(|id| ids.contains(id));
        self.windows = scene
            .windows
            .into_iter()
            .map(|window| {
                let built = window.output.window(viewport_id(window.id));
                (window, built)
            })
            .collect();
        self.visuals = scene.visuals;
        self.override_slide_backgrounds = scene.override_slide_backgrounds;
        self.draw = scene.draw;
    }

    /// Tell control the newest scene that is on screen. The first time also takes the
    /// screens over from any older host.
    fn report_shown(&mut self, all_out_of_sight: bool) {
        let painted = self.painted.load(Ordering::Relaxed);
        let shown = scene_shown(self.seq, painted, self.shown > 0, all_out_of_sight);
        if shown <= self.shown {
            return;
        }
        if self.shown == 0 {
            self.ownership.claim();
        }
        self.shown = shown;
        say(&FromHost::Shown { seq: shown });
    }

    fn open_windows(&self) -> usize {
        self.windows
            .iter()
            .filter(|(w, _)| !self.closed.contains(&w.id))
            .count()
    }
}

fn viewport_id(id: u64) -> egui::ViewportId {
    egui::ViewportId::from_hash_of(("canticle_output_host", id))
}

impl eframe::App for HostApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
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
        let (scene, quit, orphaned) = {
            let mut inbox = self.inbox.lock().unwrap_or_else(PoisonError::into_inner);
            (inbox.scene.take(), inbox.quit, inbox.orphaned)
        };
        if let Some((seq, scene)) = scene {
            self.seq = seq;
            self.accept(*scene);
        }
        if orphaned && !self.orphaned {
            // Another app comes forward when control dies; keep the last frame in view.
            self.front_in = 3;
        }
        self.orphaned = orphaned;
        let replaced = self.ownership.replaced(orphaned);
        // An orphan with nothing left to show has no reason to stay.
        if quit || replaced || (orphaned && self.open_windows() == 0) {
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
        {
            let mut renderer = render_state.renderer.write();
            let resources = &mut renderer.callback_resources;
            for key in self.release.drain(..) {
                canticle_compositor::release_surface_resources(resources, key);
            }
            for (scene, window) in &mut self.windows {
                if window
                    .transition
                    .as_ref()
                    .is_some_and(|t| t.started.elapsed() >= t.duration)
                {
                    window.transition = None;
                }
                if window.transition.is_none() {
                    canticle_compositor::release_transition_resources(resources, scene.id);
                }
            }
        }
        draw::install_wire_frame(&ctx, self.draw.as_ref());
        let mut closed_now = Vec::new();
        let mut all_out_of_sight = true;
        let mut typed = false;
        for (scene, window) in &self.windows {
            if self.closed.contains(&scene.id) {
                continue;
            }
            let id = viewport_id(scene.id);
            let builder = match &scene.placement {
                Some(placement) => {
                    match self.placements.get(&scene.id) {
                        Some(old) if old != placement => {
                            for command in placement.commands_from(old) {
                                ctx.send_viewport_cmd_to(id, command);
                            }
                        }
                        _ => {}
                    }
                    self.placements.insert(scene.id, placement.clone());
                    placement.builder(scene.title.clone())
                }
                None => egui::ViewportBuilder::default()
                    .with_title(scene.title.clone())
                    .with_inner_size([960.0, 540.0]),
            }
            // Opening a screen must not take the keyboard from the operator.
            .with_active(false);
            let orphaned = self.orphaned;
            let mark = FrameMark {
                painted: self.painted.clone(),
                seq: self.seq,
                log: self.frame_log.clone(),
                id: scene.id,
            };
            let (closed, hidden, key) = ctx.show_viewport_immediate(id, builder, |ui, _class| {
                let rect = ui.max_rect();
                output_view::paint_live(
                    ui,
                    rect,
                    window,
                    format,
                    scene.id,
                    &self.visuals,
                    self.override_slide_backgrounds,
                );
                if let Some((pattern, name)) = &scene.test_pattern {
                    screen_test::paint_pattern(ui, rect, *pattern, name);
                }
                // Added on every pass: egui may run this twice and keep only the second.
                ui.painter()
                    .add(egui_wgpu::Callback::new_paint_callback(rect, mark.clone()));
                if mark.log.is_some() {
                    ui.ctx().request_repaint();
                }
                ui.input(|i| {
                    let close = i.viewport().close_requested()
                        || (orphaned && i.events.iter().any(|event| {
                            matches!(event, egui::Event::Key { key, pressed: true, modifiers, .. }
                                    if closes_orphan(*key, *modifiers))
                        }));
                    let key = !orphaned
                        && i.events.iter().any(|event| {
                            matches!(
                                event,
                                egui::Event::Key {
                                    pressed: true,
                                    repeat: false,
                                    ..
                                }
                            )
                        });
                    (close, out_of_sight(i.viewport()), key)
                })
            });
            all_out_of_sight &= hidden;
            typed |= key;
            if closed {
                closed_now.push(scene.id);
            }
        }
        if typed {
            // This process ignores shortcuts, so hand the keyboard back to the one that
            // does not.
            activate_control();
            say(&FromHost::Focus);
        }
        self.report_shown(all_out_of_sight);
        let open: HashSet<u64> = self
            .windows
            .iter()
            .map(|(w, _)| w.id)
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
            self.release.push(id);
            self.placements.remove(&id);
            say(&FromHost::Closed { id });
            ctx.request_repaint();
        }
        self.display_sleep.set_wanted(self.open_windows() > 0);
    }

    fn on_exit(&mut self) {
        self.display_sleep.release();
    }

    fn persist_egui_memory(&self) -> bool {
        false
    }
}

/// Run the host until control says `Quit`, or the orphaned windows are closed.
pub(crate) fn run(config_dir: Option<&Path>) -> eframe::Result<()> {
    let inbox = Arc::new(Mutex::new(Inbox::default()));
    let ownership = Ownership {
        token: format!("{}-{}", std::process::id(), super::wall_ms(Instant::now())),
        path: config_dir.map(|dir| dir.join(OWNER_FILE)),
        at_orphaning: None,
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
        })),
        ..Default::default()
    };
    eframe::run_native(
        "Canticle Output",
        options,
        Box::new(move |cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            crate::install_fonts(&cc.egui_ctx);
            let shared = inbox.clone();
            let ctx = cc.egui_ctx.clone();
            std::thread::Builder::new()
                .name("output-host-input".into())
                .spawn(move || {
                    read_control(
                        &shared,
                        std::io::stdin().lock(),
                        || ctx.request_repaint(),
                        || say(&FromHost::Unreadable),
                    )
                })?;
            Ok(Box::new(HostApp {
                inbox,
                windows: Vec::new(),
                visuals: Vec::new(),
                override_slide_backgrounds: false,
                draw: None,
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
                display_sleep: display_sleep::DisplaySleep::new(),
                frame_log,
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
        read_control(&inbox, std::io::Cursor::new(scene), || {}, || {});
        let inbox = inbox.lock().unwrap();
        assert!(inbox.scene.is_some());
        assert!(inbox.orphaned);
        assert!(!inbox.quit);
    }

    #[test]
    fn quit_is_not_mistaken_for_a_dead_control() {
        let inbox = Mutex::new(Inbox::default());
        let quit = line(&ToHost::Quit).unwrap();
        let input = std::io::Cursor::new(format!("junk\n{quit}"));
        read_control(&inbox, input, || {}, || {});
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
        read_control(&inbox, std::io::Cursor::new(sent), || {}, || {});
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

    fn ownership(name: &str) -> (Ownership, PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "canticle-output-host-owner-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let ownership = Ownership {
            token: "mine".into(),
            path: Some(path.clone()),
            at_orphaning: None,
        };
        (ownership, path)
    }

    #[test]
    fn only_a_token_written_after_control_died_supersedes() {
        let (mut ownership, path) = ownership("newer");
        assert!(!ownership.replaced(true));
        ownership.claim();
        assert!(!ownership.replaced(true));
        std::fs::write(&path, "").unwrap();
        assert!(!ownership.replaced(true));
        std::fs::write(&path, "theirs\n").unwrap();
        assert!(ownership.replaced(true));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_second_launch_before_control_dies_leaves_the_screens_up() {
        let (mut ownership, path) = ownership("second");
        ownership.claim();
        // A second copy starts, and perhaps quits, while control is still alive.
        std::fs::write(&path, "control-2").unwrap();
        assert!(!ownership.replaced(false));
        // Then control dies.
        assert!(!ownership.replaced(true));
        assert!(!ownership.replaced(true));
        // Opening the app again after that still retires the orphan.
        std::fs::write(&path, "control-3").unwrap();
        assert!(ownership.replaced(true));
        let _ = std::fs::remove_file(path);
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
}

//! The `output-host` process: its own event loop, showing the audience windows from the
//! last scene control sent. It keeps them up if control stops talking.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use eframe::{egui, egui_wgpu, wgpu};

use super::protocol::{line, FromHost, Scene, ToHost, WindowScene};
use crate::{display_sleep, draw, output_view, screen_test, screens, OutputWindow};

/// Names the host that currently owns the screens, so an orphaned one can step aside.
const OWNER_FILE: &str = "proworship-output-host-owner";

/// Test hook: append `<wall ms> <window id>` for every render pass an output gets.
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

/// Another host has taken over since this one wrote `token`.
fn superseded(token: &str, owner: Option<&str>) -> bool {
    owner.is_some_and(|owner| !owner.trim().is_empty() && owner.trim() != token)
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
    scene: Option<Box<Scene>>,
    quit: bool,
    /// Input ended without `Quit`: control is gone.
    orphaned: bool,
}

fn read_control(inbox: &Mutex<Inbox>, input: impl BufRead, wake: impl Fn()) {
    for text in input.lines().map_while(Result::ok) {
        let Ok(message) = serde_json::from_str::<ToHost>(&text) else {
            eprintln!("Canticle output: ignored an unreadable message");
            continue;
        };
        let mut inbox = inbox.lock().unwrap_or_else(PoisonError::into_inner);
        match message {
            ToHost::Scene(scene) => inbox.scene = Some(scene),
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

struct FrameMark {
    log: Arc<Mutex<std::fs::File>>,
    id: u64,
}

impl egui_wgpu::CallbackTrait for FrameMark {
    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        _pass: &mut wgpu::RenderPass<'static>,
        _resources: &egui_wgpu::CallbackResources,
    ) {
        if let Ok(mut log) = self.log.lock() {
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
    received: bool,
    token: String,
    owner: Option<PathBuf>,
    ready_sent: bool,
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
        self.received = true;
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
        if let Some(scene) = scene {
            self.accept(*scene);
        }
        if orphaned && !self.orphaned {
            // Another app comes forward when control dies; keep the last frame in view.
            self.front_in = 3;
        }
        self.orphaned = orphaned;
        let replaced = orphaned
            && self.owner.as_ref().is_some_and(|path| {
                superseded(&self.token, std::fs::read_to_string(path).ok().as_deref())
            });
        // An orphan with nothing left to show has no reason to stay.
        if quit || replaced || (orphaned && self.open_windows() == 0) {
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if !self.received {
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
        if !self.ready_sent {
            self.ready_sent = true;
            if let Some(path) = &self.owner {
                if let Err(error) = std::fs::write(path, &self.token) {
                    eprintln!(
                        "Canticle output: could not write {}: {error}",
                        path.display()
                    );
                }
            }
            say(&FromHost::Ready);
        }
        draw::install_wire_frame(&ctx, self.draw.as_ref());
        let mut closed_now = Vec::new();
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
            let frame_log = self.frame_log.clone();
            let closed = ctx.show_viewport_immediate(id, builder, |ui, _class| {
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
                if let Some(log) = frame_log.clone() {
                    ui.painter().add(egui_wgpu::Callback::new_paint_callback(
                        rect,
                        FrameMark { log, id: scene.id },
                    ));
                    ui.ctx().request_repaint();
                }
                ui.input(|i| {
                    i.viewport().close_requested()
                        || (orphaned && i.events.iter().any(|event| {
                            matches!(event, egui::Event::Key { key, pressed: true, modifiers, .. }
                                    if closes_orphan(*key, *modifiers))
                        }))
                })
            });
            if closed {
                closed_now.push(scene.id);
            }
        }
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
    let token = format!("{}-{}", std::process::id(), super::wall_ms(Instant::now()));
    let owner = config_dir.map(|dir| dir.join(OWNER_FILE));
    let frame_log = std::env::var_os(FRAME_LOG_ENV).and_then(|path| {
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
                    read_control(&shared, std::io::stdin().lock(), || ctx.request_repaint())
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
                received: false,
                token,
                owner,
                ready_sent: false,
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
        read_control(&inbox, std::io::Cursor::new(scene), || {});
        let inbox = inbox.lock().unwrap();
        assert!(inbox.scene.is_some());
        assert!(inbox.orphaned);
        assert!(!inbox.quit);
    }

    #[test]
    fn quit_is_not_mistaken_for_a_dead_control() {
        let inbox = Mutex::new(Inbox::default());
        let quit = line(&ToHost::Quit).unwrap();
        read_control(&inbox, std::io::Cursor::new(format!("junk\n{quit}")), || {});
        assert!(inbox.lock().unwrap().quit);
    }

    #[test]
    fn only_a_newer_host_supersedes() {
        assert!(!superseded("a", None));
        assert!(!superseded("a", Some("a\n")));
        assert!(!superseded("a", Some("")));
        assert!(superseded("a", Some("b")));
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

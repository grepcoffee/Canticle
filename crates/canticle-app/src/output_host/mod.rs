//! Audience and stage windows in a separate process, so they keep presenting when the control
//! window's event loop is blocked or the control process dies. Off unless asked for
//! (`--output-process` or `PROWORSHIP_OUTPUT_PROCESS=1`). See `docs/OUTPUT_PROCESS.md`.
//!
//! `protocol` is what crosses the pipe, `link` is the control side that keeps a host
//! running, and `host` is the other process. This file joins them to the app.

mod clocks;
mod host;
mod link;
mod protocol;
mod screens_claim;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use canticle_compositor::{video_health::LiveVideoFailure, visuals_paint::VisualLayerFrame};
use eframe::egui;

pub(crate) use host::run as run_host;
pub(crate) use screens_claim::ScreensClaim;

use crate::{
    cover_display, draw, menu_bar, notice::LibraryNotice, output_resource_key, practice,
    stage_layouts::ItemKind, stage_view::StageFrame, CanticleApp,
};

/// The hidden first argument that makes this binary the output host.
pub(crate) const SUBCOMMAND: &str = "output-host";

const FLAG_ENV: &str = "PROWORSHIP_OUTPUT_PROCESS";

pub(crate) fn enabled_by_env() -> bool {
    std::env::var_os(FLAG_ENV).is_some_and(|value| value == "1")
}

/// How far the two clocks may move apart before the anchor is taken again.
const CLOCK_SLACK_MS: u64 = 50;

/// How often control looks for a changed display while the host has the screens.
const DISPLAY_CHECK: Duration = Duration::from_secs(2);

/// One reference point, so a given `Instant` keeps becoming the same wall-clock value.
#[derive(Clone, Copy)]
struct Anchor {
    at: Instant,
    unix: u64,
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// The anchor in `cell`, taken again if it no longer agrees with the wall clock:
/// macOS stops `Instant` during sleep, and the wall clock can be set.
fn anchor_in(cell: &Mutex<Option<Anchor>>) -> Anchor {
    let mut cell = cell.lock().unwrap_or_else(PoisonError::into_inner);
    let now = Anchor {
        at: Instant::now(),
        unix: unix_ms(),
    };
    match *cell {
        Some(old)
            if (old.unix + now.at.saturating_duration_since(old.at).as_millis() as u64)
                .abs_diff(now.unix)
                <= CLOCK_SLACK_MS =>
        {
            old
        }
        _ => *cell.insert(now),
    }
}

static ANCHOR: Mutex<Option<Anchor>> = Mutex::new(None);

fn wall_ms_with(anchor: Anchor, at: Instant) -> u64 {
    match at.checked_duration_since(anchor.at) {
        Some(after) => anchor.unix + after.as_millis() as u64,
        None => anchor
            .unix
            .saturating_sub(anchor.at.duration_since(at).as_millis() as u64),
    }
}

pub(crate) fn wall_ms(at: Instant) -> u64 {
    wall_ms_with(anchor_in(&ANCHOR), at)
}

/// The `Instant` for a start time that crossed the pipe. A start is never in the
/// future, so one that looks it (the clock was set back) starts now instead of leaving
/// the old slide up until the clock catches up.
pub(crate) fn from_wall_ms(ms: u64) -> Instant {
    let anchor = anchor_in(&ANCHOR);
    let now = Instant::now();
    let ago = wall_ms_with(anchor, now).saturating_sub(ms);
    now.checked_sub(Duration::from_millis(ago)).unwrap_or(now)
}

/// Control-side state.
#[derive(Default)]
pub(crate) struct OutputProcess {
    pub enabled: bool,
    link: Option<link::Link>,
    /// Hosts told to quit that may not have gone yet.
    retiring: Vec<link::Retiring>,
    /// Why the host was given up on for the rest of this run.
    failed: bool,
    said_on: bool,
    /// What the current host last said about NDI and Syphon.
    feeds: protocol::Feeds,
    /// Quit was chosen while something was live; asking first.
    confirm_quit: bool,
    /// "Quit Canticle" was answered: the close request that follows goes through.
    quit_confirmed: bool,
    /// This frame's close request was refused so the question could be asked.
    close_held: bool,
}

/// A macOS window shortcut. The menu does these for a key typed in control; one
/// forwarded from an output window never reaches it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowKey {
    Hide,
    HideOthers,
    Minimize,
}

pub(crate) fn window_key(key: egui::Key, modifiers: egui::Modifiers) -> Option<WindowKey> {
    if !modifiers.mac_cmd || modifiers.ctrl || modifiers.shift {
        return None;
    }
    match (key, modifiers.alt) {
        (egui::Key::H, false) => Some(WindowKey::Hide),
        (egui::Key::H, true) => Some(WindowKey::HideOthers),
        (egui::Key::M, false) => Some(WindowKey::Minimize),
        _ => None,
    }
}

fn act_on_window_key(ctx: &egui::Context, key: WindowKey) {
    if key == WindowKey::Minimize {
        ctx.send_viewport_cmd_to(
            egui::ViewportId::ROOT,
            egui::ViewportCommand::Minimized(true),
        );
        return;
    }
    // The host's windows refuse to hide (`keep_on_screen`), so neither takes them down.
    #[cfg(target_os = "macos")]
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
        match key {
            WindowKey::HideOthers => app.hideOtherApplications(None),
            _ => app.hide(None),
        }
    }
}

impl OutputProcess {
    pub(crate) fn confirming_quit(&self) -> bool {
        self.confirm_quit
    }

    /// The window was asked to close and is staying open.
    pub(crate) fn close_held(&self) -> bool {
        self.close_held
    }

    /// Videos the host says it cannot play.
    pub(crate) fn video_failures(&self) -> &[LiveVideoFailure] {
        &self.feeds.video_failures
    }

    /// A host is (being) started and owns the audience windows.
    pub(crate) fn running(&self) -> bool {
        self.link.is_some()
    }

    /// The host is where the audience and stage windows, NDI and Syphon belong.
    pub(crate) fn hosting(&self) -> bool {
        self.enabled && !self.failed
    }

    /// No host is up, and every one told to quit has gone.
    pub(crate) fn released(&self) -> bool {
        self.link.is_none() && self.retired()
    }

    fn retired(&self) -> bool {
        self.retiring.iter().all(link::Retiring::done)
    }

    /// Close the host without waiting for it.
    pub(crate) fn stop(&mut self) {
        self.feeds = Default::default();
        self.retiring.retain(|old| !old.done());
        if let Some(link) = self.link.take() {
            self.retiring.push(link.retire());
        }
    }

    /// Close the host and wait until it has exited or been killed. For app exit only.
    pub(crate) fn shutdown(&mut self) {
        self.stop();
        for old in self.retiring.drain(..) {
            old.wait();
        }
    }
}

/// The helper app in a packaged macOS build that the host runs from.
const HELPER: &str = "Helpers/Canticle Output.app/Contents/MacOS";

/// What to run as the host. Inside a `.app` it must be the helper bundle: a host run
/// from the app's own bundle counts as the app running, so after control dies macOS
/// would refuse to open Canticle again.
fn host_executable(control: &Path) -> std::io::Result<PathBuf> {
    let bundled = control
        .parent()
        .filter(|macos| macos.ends_with("Contents/MacOS"))
        .and_then(Path::parent)
        .zip(control.file_name());
    let Some((contents, name)) = bundled else {
        return Ok(control.to_path_buf());
    };
    let helper = contents.join(HELPER).join(name);
    if helper.is_file() {
        Ok(helper)
    } else {
        Err(std::io::Error::other(
            "this copy of Canticle is missing its output helper",
        ))
    }
}

/// The host's `PATH`: it looks for `ffmpeg` beside itself, which from the helper is not
/// where control would look.
fn host_path(control: &Path, path: &std::ffi::OsStr) -> Option<std::ffi::OsString> {
    let macos = control.parent()?;
    let resources = macos.parent()?.join("Resources");
    let mut dirs = vec![macos.to_path_buf(), resources.join("ffmpeg"), resources];
    dirs.extend(std::env::split_paths(path));
    std::env::join_paths(dirs).ok()
}

/// Make any host left over from an earlier run close its windows: only an orphaned host
/// acts on this, so a second running copy keeps its screens.
pub(crate) fn retire_orphans(config_dir: &Path) {
    let owner = config_dir.join(host::OWNER_FILE);
    // No file means no host has ever drawn for this library.
    if !owner.is_file() {
        return;
    }
    let token = format!("control-{}-{}", std::process::id(), unix_ms());
    if let Err(error) = std::fs::write(&owner, token) {
        eprintln!("Canticle: could not write {}: {error}", owner.display());
    }
}

fn spawn_host(config_dir: Option<PathBuf>) -> link::Spawn {
    Box::new(move || {
        let control = std::env::current_exe()?;
        let program = host_executable(&control)?;
        let mut command = Command::new(&program);
        if program != control {
            let path = std::env::var_os("PATH").unwrap_or_default();
            if let Some(path) = host_path(&control, &path) {
                command.env("PATH", path);
            }
        }
        command.arg(SUBCOMMAND);
        if let Some(dir) = &config_dir {
            command.arg(dir);
        }
        // A pipe inherited as stderr would break when control dies, and a host that
        // then logs would panic. A terminal stays valid.
        let log = if std::io::IsTerminal::is_terminal(&std::io::stderr()) {
            Stdio::inherit()
        } else {
            Stdio::null()
        };
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(log);
        // Signals sent to control's process group must not take the screens down.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut child = command.spawn()?;
        let input = child.stdin.take().ok_or_else(missing_pipe)?;
        let output = child.stdout.take().ok_or_else(missing_pipe)?;
        Ok(link::HostIo {
            input: Box::new(input),
            output: Box::new(output),
            kill: Box::new(move || {
                let _ = child.kill();
                let _ = child.wait();
            }),
        })
    })
}

fn missing_pipe() -> std::io::Error {
    std::io::Error::other("the output process has no pipe")
}

impl CanticleApp {
    /// Keep the output host showing what the audience and stage windows should show.
    /// Returns true when the host has them, so this process must not open its own.
    pub(crate) fn sync_output_process(
        &mut self,
        ctx: &egui::Context,
        visuals: &[VisualLayerFrame],
        stage: Option<&StageFrame>,
    ) -> bool {
        if !self.output_process.enabled || self.capture.is_some() {
            return false;
        }
        let events = self
            .output_process
            .link
            .as_ref()
            .map(link::Link::drain_events)
            .unwrap_or_default();
        for event in events {
            self.on_host_event(ctx, event);
        }
        if self.output_process.failed {
            return false;
        }
        let mut scene = self.output_scene(ctx, visuals, stage);
        // A host told to quit may still hold the sender names.
        if self.output_process.retired() {
            scene.ndi = self.ndi_feed();
            scene.syphon = self
                .hosted_syphon_feed()
                .filter(|_| !self.lyrics_feeds.syphon.running())
                .map(|(name, size, layer)| protocol::SyphonFeed { name, size, layer });
        } else {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        self.ndi_output.hosted = self
            .ndi_output
            .enabled()
            .then(|| self.output_process.feeds.ndi.clone());
        self.lyrics_feeds.hosted = scene
            .syphon
            .is_some()
            .then(|| self.output_process.feeds.syphon.clone().unwrap_or_default());
        if !scene.needs_host() {
            self.output_process.stop();
            return true;
        }
        // Output windows in another process send this one no events, so look for a
        // plugged or unplugged display even when nothing else is moving.
        ctx.request_repaint_after(DISPLAY_CHECK);
        let Some(message) = protocol::line(&protocol::ToHost::Scene(Box::new(scene))) else {
            self.give_up_on_output_process("what to show could not be sent to it");
            return false;
        };
        if !std::mem::replace(&mut self.output_process.said_on, true) {
            self.library_message = Some(LibraryNotice::warn(
                "Audience and stage screens run in a separate output process (experimental).",
            ));
        }
        let config_dir = self.paths.as_ref().ok().map(|p| p.config_dir.clone());
        let wake = ctx.clone();
        self.output_process
            .link
            .get_or_insert_with(|| {
                link::Link::start(
                    spawn_host(config_dir),
                    Arc::new(move || wake.request_repaint()),
                    link::Timing::default(),
                )
            })
            .publish(message);
        true
    }

    /// A key pressed in one of the host's windows, acted on as if it was typed here.
    fn forwarded_key(&mut self, ctx: &egui::Context, key: egui::Key, modifiers: egui::Modifiers) {
        // Someone clicked an output window to drive the show, not to type into
        // whatever field was left focused here.
        if ctx.text_edit_focused() && !modifiers.command && key != egui::Key::Escape {
            return;
        }
        if let Some(key) = window_key(key, modifiers) {
            act_on_window_key(ctx, key);
            return;
        }
        // Easy to hit with an output window clicked, so ask first. Ahead of the menu:
        // without a native one, egui's own quit shortcut would take the key.
        if key == egui::Key::Q
            && modifiers.command
            && !self.restore_running()
            && self.anything_is_live()
        {
            self.ask_before_quit(ctx);
            return;
        }
        // The native menu only sees keys pressed in this process.
        if let Some(command) = menu_bar::accelerator_command(key, modifiers) {
            if !self.restore_running() {
                self.run_menu_command(ctx, command);
            }
            return;
        }
        self.menu_edit_events
            .extend([true, false].map(|pressed| egui::Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            }));
        ctx.request_repaint();
    }

    /// Ask in the control window, brought forward so the question can be seen.
    pub(crate) fn ask_before_quit(&mut self, ctx: &egui::Context) {
        self.output_process.confirm_quit = true;
        self.on_host_event(ctx, link::LinkEvent::Focus);
        // Focusing does not raise control while another app is active, which the
        // output host is. Float it until the question is answered.
        set_control_level(ctx, egui::WindowLevel::AlwaysOnTop);
    }

    /// The close button, Alt+F4 and Ctrl+Q quit too, so they ask like Quit does. Call
    /// from `logic`: it also runs while the window is hidden, when `ui` does not.
    ///
    /// Logging out or shutting down does not come this way: macOS terminates the app,
    /// and Windows sends no close request for it.
    pub(crate) fn hold_close_while_live(&mut self, ctx: &egui::Context) {
        self.output_process.close_held = false;
        if !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        let confirmed = std::mem::take(&mut self.output_process.quit_confirmed);
        // Closes the app sends itself (UI capture, the smoke test) are not the
        // operator's. A restore refuses every close on its own.
        let scripted = self.capture.is_some()
            || self
                .smoke_quit
                .as_ref()
                .is_some_and(super::startup::SmokeQuit::sent);
        if confirmed || scripted || self.restore_running() || !self.anything_is_live() {
            return;
        }
        self.output_process.close_held = true;
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::CancelClose);
        self.ask_before_quit(ctx);
    }

    /// The question for a Quit while live. Drawn in the control window only, never on
    /// an output.
    pub(crate) fn show_quit_confirm_dialog(&mut self, ctx: &egui::Context) {
        if !self.output_process.confirm_quit {
            return;
        }
        let mut quit = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("confirm_quit_live")).show(ctx, |ui| {
            ui.set_min_width(360.0);
            ui.heading("Quit while live?");
            ui.add_space(6.0);
            ui.label("Quitting closes every output and stops the live presentation.");
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                cancel = ui.button("Cancel").clicked();
                quit = ui.button("Quit Canticle").clicked();
            });
        });
        if quit || cancel || modal.should_close() {
            self.output_process.confirm_quit = false;
            set_control_level(ctx, egui::WindowLevel::Normal);
        }
        if quit {
            self.output_process.quit_confirmed = true;
            // The same close request as the menu's Quit, with its unsaved-edits guards.
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
        }
    }

    fn on_host_event(&mut self, ctx: &egui::Context, event: link::LinkEvent) {
        match event {
            link::LinkEvent::Closed(id) => {
                self.outputs
                    .retain(|output| output_resource_key(output.id) != id);
                let stage = self
                    .stage
                    .screens
                    .iter()
                    .find(|screen| output_resource_key(screen.id) == id)
                    .map(|screen| screen.id);
                if let Some(window) = stage {
                    self.close_stage_window(window);
                }
            }
            link::LinkEvent::Focus => {
                for command in [
                    egui::ViewportCommand::Minimized(false),
                    egui::ViewportCommand::Focus,
                ] {
                    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, command);
                }
            }
            link::LinkEvent::Key { key, modifiers } => self.forwarded_key(ctx, key, modifiers),
            link::LinkEvent::Feeds(feeds) => self.output_process.feeds = *feeds,
            link::LinkEvent::Relaunched(why) => {
                self.output_process.feeds = Default::default();
                self.library_message = Some(LibraryNotice::warn(format!(
                    "The output process was started again because {why}. Check the \
                     audience and stage screens."
                )));
            }
            link::LinkEvent::Failed(why) => self.give_up_on_output_process(&why),
        }
    }

    /// Show the output windows in this process for the rest of the run.
    fn give_up_on_output_process(&mut self, why: &str) {
        self.output_process.failed = true;
        self.output_process.stop();
        self.ndi_output.hosted = None;
        self.lyrics_feeds.hosted = None;
        self.library_message = Some(LibraryNotice::error(format!(
            "The separate output process could not be used because {why}. Audience and \
             stage screens are now shown by Canticle itself and will freeze if it does."
        )));
    }

    /// What the host should send over NDI. Not until this process has let go of its
    /// own sender.
    fn ndi_feed(&self) -> Option<protocol::NdiFeed> {
        if !self.ndi_output.enabled()
            || !self.ndi_output.released()
            || !self.allow_output(practice::OutputPath::Ndi)
        {
            return None;
        }
        let (name, fps) = self.ndi_output.feed();
        Some(protocol::NdiFeed {
            window: self.ndi_output_viewport().map(output_resource_key),
            name,
            fps,
        })
    }

    fn output_scene(
        &self,
        ctx: &egui::Context,
        visuals: &[VisualLayerFrame],
        stage: Option<&StageFrame>,
    ) -> protocol::Scene {
        let identify_until = self
            .screens
            .identify_until
            .filter(|_| self.screens.identifying());
        let mut windows = Vec::new();
        for (index, output) in self.outputs.iter().enumerate() {
            if !self.allow_output(practice::OutputPath::AudienceWindow) {
                break;
            }
            let number = self.screens.index_of(&output.screen);
            let config = number
                .map(|n| self.screens.screens[n].clone())
                .unwrap_or_default();
            if config.is_virtual() {
                continue;
            }
            windows.push(protocol::WindowScene {
                id: output_resource_key(output.id),
                title: self.output_title(output, &config.name),
                placement: self.output_placements.get(&output.id).cloned(),
                test_pattern: self
                    .screen_test
                    .pattern_on(&config.id)
                    .map(|pattern| (pattern, config.name.clone())),
                identify: identify_until.map(|until| protocol::Identify {
                    number: number.unwrap_or(index),
                    config: config.clone(),
                    until_ms: wall_ms(until),
                }),
                output: protocol::OutputState::of(output),
            });
        }
        protocol::Scene {
            windows,
            stage: stage
                .map(|frame| self.stage_scene(frame))
                .unwrap_or_default(),
            visuals: visuals.to_vec(),
            override_slide_backgrounds: self.visuals_deck.override_slide_backgrounds,
            draw: draw::wire_frame(ctx),
            fades: self.visuals_fades(),
            operator: cover_display::operator_position(ctx),
            ndi: None,
            syphon: None,
        }
    }

    fn stage_scene(&self, frame: &StageFrame) -> protocol::StageScene {
        if frame.windows.is_empty() {
            return Default::default();
        }
        let wants_preview = frame.windows.iter().any(|window| {
            window
                .layout
                .items
                .iter()
                .any(|item| item.kind == ItemKind::ScreenPreview)
        });
        protocol::StageScene {
            windows: frame
                .windows
                .iter()
                .map(|window| protocol::StageWindow {
                    id: output_resource_key(window.id),
                    title: window.title.clone(),
                    placement: window.placement.clone(),
                    layout: window.layout.clone(),
                })
                .collect(),
            snapshot: frame.snapshot.clone(),
            preview: wants_preview
                .then(|| self.preview_output_index())
                .flatten()
                .and_then(|i| self.outputs.get(i))
                .map(protocol::OutputState::of),
        }
    }

    /// Say, to an output host orphaned by another copy of Canticle, that this copy has
    /// screens up.
    pub(crate) fn sync_screens_claim(&mut self, ctx: &egui::Context) {
        let Ok(paths) = &self.paths else {
            return;
        };
        let audience = self.outputs.iter().any(|output| {
            !self
                .screens
                .by_id(&output.screen)
                .is_some_and(|config| config.is_virtual())
        }) && self.allow_output(practice::OutputPath::AudienceWindow);
        let stage = self.stage.screens.iter().any(|screen| !screen.is_virtual())
            && self.allow_output(practice::OutputPath::StageWindow);
        let config_dir = paths.config_dir.clone();
        let retry =
            self.screens_claim
                .set(&config_dir, audience || stage, self.output_process.enabled);
        if let Some(wait) = retry {
            ctx.request_repaint_after(wait);
        }
    }
}

/// Test hook for `scripts/verify-output-host.sh`, in debug builds only:
/// `PROWORSHIP_BLOCK_UI=AFTER:FOR` (milliseconds) sleeps on the UI thread once.
pub(crate) fn test_block_ui(ctx: &egui::Context) {
    if !cfg!(debug_assertions) {
        return;
    }
    static PLAN: OnceLock<Option<(Instant, Duration)>> = OnceLock::new();
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let plan = PLAN.get_or_init(|| {
        let value = std::env::var("PROWORSHIP_BLOCK_UI").ok()?;
        let (after, hold) = value.split_once(':')?;
        Some((
            Instant::now() + Duration::from_millis(after.parse().ok()?),
            Duration::from_millis(hold.parse().ok()?),
        ))
    });
    let Some((at, hold)) = *plan else {
        return;
    };
    let now = Instant::now();
    if now < at {
        ctx.request_repaint_after(at - now);
    } else if !DONE.swap(true, std::sync::atomic::Ordering::Relaxed) {
        eprintln!("ui-block-start {}", wall_ms(Instant::now()));
        std::thread::sleep(hold);
        eprintln!("ui-block-end {}", wall_ms(Instant::now()));
    }
}

fn set_control_level(ctx: &egui::Context, level: egui::WindowLevel) {
    ctx.send_viewport_cmd_to(
        egui::ViewportId::ROOT,
        egui::ViewportCommand::WindowLevel(level),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(dir: &std::path::Path) -> CanticleApp {
        CanticleApp::with_config(Some(dir), false)
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "canticle-output-host-{name}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn output(name: &str) -> crate::OutputWindow {
        crate::OutputWindow::blank(egui::ViewportId::from_hash_of(name))
    }

    #[test]
    fn with_the_flag_off_the_app_keeps_its_own_audience_windows() {
        let dir = temp_dir("off");
        let mut app = app(&dir);
        app.outputs.push(output("a"));
        assert!(!app.sync_output_process(&egui::Context::default(), &[], None));
        assert!(!app.output_process.running());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn virtual_screens_are_not_sent_to_the_host() {
        let dir = temp_dir("virtual");
        let mut app = app(&dir);
        let mut screen = app.screens.screens.first().cloned().unwrap_or_default();
        screen.id = "virtual".into();
        screen.virtual_screen = true;
        app.screens.screens.push(screen);
        app.outputs.push(output("real"));
        app.outputs.push(output("helper"));
        app.outputs[1].screen = "virtual".into();
        let scene = app.output_scene(&egui::Context::default(), &[], None);
        assert_eq!(scene.windows.len(), 1);
        assert_eq!(scene.windows[0].id, output_resource_key(app.outputs[0].id));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stage_screens_and_identify_cross_the_pipe() {
        let dir = temp_dir("stage");
        let mut app = app(&dir);
        app.outputs.push(output("a"));
        app.stage.add_screen();
        app.stage.add_screen();
        app.stage.screens[1].virtual_screen = true;
        // The layout that has the audience preview and the chord chart.
        for layout in ["preview", "chords"] {
            app.stage.screens[0].layout = app
                .stage
                .layouts
                .iter()
                .find(|l| l.id == layout)
                .map(|l| l.id.clone())
                .expect("starter layout");
            app.screens.identify_until = Some(Instant::now() + Duration::from_secs(5));
            let mut frame = app.stage_frame().expect("stage is on");
            frame.snapshot.current = "Amazing grace".into();
            frame.snapshot.chords_current = Some(canticle_model::chord_sheet::SheetSection {
                label: "Verse 1".into(),
                lines: vec![canticle_model::chords::line_from_chordpro(
                    "A[D]mazing [G]grace",
                    "",
                )],
                repeat: false,
            });
            let scene = app.output_scene(&egui::Context::default(), &[], Some(&frame));
            assert_eq!(
                scene.stage.windows.len(),
                1,
                "virtual screens have no window"
            );
            assert_eq!(
                scene.stage.windows[0].id,
                output_resource_key(app.stage.screens[0].id)
            );
            assert_eq!(scene.stage.preview.is_some(), layout == "preview");
            let identify = scene.windows[0].identify.as_ref().expect("identifying");
            assert!(identify.until_ms > unix_ms());
            let sent = protocol::line(&scene).unwrap();
            let received: protocol::Scene = serde_json::from_str(&sent).unwrap();
            assert!(received == scene);
        }
        app.screens.identify_until = None;
        let scene = app.output_scene(&egui::Context::default(), &[], None);
        assert!(scene.windows[0].identify.is_none() && scene.stage.windows.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn instants_cross_the_wall_clock_without_drifting() {
        let then = Instant::now();
        let back = from_wall_ms(wall_ms(then));
        let drift = if back > then {
            back - then
        } else {
            then - back
        };
        assert!(drift <= Duration::from_millis(2), "{drift:?}");
    }

    #[test]
    fn a_skewed_anchor_is_taken_again() {
        let eight_hours = 8 * 60 * 60 * 1000;
        // Behind, as after the computer slept, and ahead, as after the clock was set back.
        for unix in [unix_ms() - eight_hours, unix_ms() + eight_hours] {
            let cell = Mutex::new(Some(Anchor {
                at: Instant::now(),
                unix,
            }));
            let sent = wall_ms_with(anchor_in(&cell), Instant::now());
            assert!(sent.abs_diff(unix_ms()) <= CLOCK_SLACK_MS);
        }
    }

    #[test]
    fn a_start_time_in_the_future_starts_now() {
        let started = from_wall_ms(unix_ms() + 60_000);
        assert!(started <= Instant::now());
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn a_packaged_app_runs_the_host_from_its_helper_bundle() {
        let dir = temp_dir("bundle");
        let macos = dir.join("Canticle.app/Contents/MacOS");
        let control = macos.join("canticle");
        // Without the helper the app must not run the host from its own bundle.
        assert!(host_executable(&control).is_err());
        let helper = dir.join("Canticle.app/Contents").join(HELPER);
        std::fs::create_dir_all(&helper).unwrap();
        std::fs::write(helper.join("canticle"), "").unwrap();
        assert_eq!(host_executable(&control).unwrap(), helper.join("canticle"));
        let bare = dir.join("target/debug/canticle");
        assert_eq!(host_executable(&bare).unwrap(), bare);
        let path = host_path(&control, std::ffi::OsStr::new("/usr/bin")).unwrap();
        assert_eq!(std::env::split_paths(&path).next(), Some(macos));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_new_control_retires_an_orphan_and_writes_nothing_where_no_host_has_been() {
        let dir = temp_dir("retire");
        let owner = dir.join(host::OWNER_FILE);
        let _ = std::fs::remove_file(&owner);
        retire_orphans(&dir);
        assert!(!owner.exists());
        std::fs::write(&owner, "123-456").unwrap();
        let host = host::Ownership {
            token: "123-456".into(),
            config_dir: Some(dir.clone()),
        };
        let orphan = host::Orphaning {
            owner: Some("123-456".into()),
            at: Instant::now(),
        };
        assert!(!host.replaced(Some(&orphan)));
        retire_orphans(&dir);
        assert!(host.replaced(Some(&orphan)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn giving_up_on_the_host_returns_to_in_process_windows_and_says_so() {
        let dir = temp_dir("giveup");
        let mut app = app(&dir);
        app.output_process.enabled = true;
        app.outputs.push(output("a"));
        app.give_up_on_output_process("it did not start drawing");
        assert!(!app.sync_output_process(&egui::Context::default(), &[], None));
        assert!(app.library_message.is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn closing_a_window_on_the_host_closes_that_output_or_stage_screen() {
        let dir = temp_dir("close");
        let mut app = app(&dir);
        let ctx = egui::Context::default();
        app.outputs.push(output("a"));
        app.stage.add_screen();
        app.stage.add_screen();
        let kept = app.stage.screens[1].id;
        for id in [app.outputs[0].id, app.stage.screens[0].id] {
            app.on_host_event(&ctx, link::LinkEvent::Closed(output_resource_key(id)));
        }
        assert!(app.outputs.is_empty());
        assert_eq!(app.stage.screens.len(), 1);
        assert_eq!(app.stage.screens[0].id, kept);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_key_from_an_output_window_is_typed_into_control() {
        let dir = temp_dir("keys");
        let mut app = app(&dir);
        let ctx = egui::Context::default();
        app.on_host_event(
            &ctx,
            link::LinkEvent::Key {
                key: egui::Key::ArrowRight,
                modifiers: egui::Modifiers::NONE,
            },
        );
        let pressed: Vec<bool> = app
            .menu_edit_events
            .iter()
            .filter_map(|event| match event {
                egui::Event::Key {
                    key: egui::Key::ArrowRight,
                    pressed,
                    ..
                } => Some(*pressed),
                _ => None,
            })
            .collect();
        assert_eq!(pressed, [true, false]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn what_the_host_says_about_the_feeds_is_kept_until_it_is_replaced() {
        let dir = temp_dir("feeds");
        let mut app = app(&dir);
        let ctx = egui::Context::default();
        let feeds = protocol::Feeds {
            syphon: Some(Default::default()),
            ..Default::default()
        };
        app.on_host_event(&ctx, link::LinkEvent::Feeds(Box::new(feeds.clone())));
        assert!(app.output_process.feeds == feeds);
        app.on_host_event(&ctx, link::LinkEvent::Relaunched("it stopped".into()));
        assert!(app.output_process.feeds == Default::default());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn syphon_alone_needs_a_host_and_ndi_alone_does_not() {
        let dir = temp_dir("syphon-only");
        let mut app = app(&dir);
        app.ndi_output.set_enabled(true);
        let mut scene = app.output_scene(&egui::Context::default(), &[], None);
        scene.ndi = app.ndi_feed();
        assert!(scene.windows.is_empty() && scene.ndi.is_some());
        assert!(!scene.needs_host());
        app.ndi_output.syphon_settings_mut().enabled = true;
        let (name, size, layer) = app.hosted_syphon_feed().expect("Syphon needs no window");
        scene.syphon = Some(protocol::SyphonFeed { name, size, layer });
        assert!(scene.needs_host());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ndi_and_syphon_are_asked_of_the_host() {
        let dir = temp_dir("senders");
        let mut app = app(&dir);
        assert!(app.ndi_feed().is_none() && app.hosted_syphon_feed().is_none());
        app.outputs.push(output("a"));
        app.outputs[0].screen = app.screens.screens[0].id.clone();
        app.ndi_output.set_enabled(true);
        app.ndi_output.syphon_settings_mut().enabled = true;
        let ndi = app.ndi_feed().expect("NDI is on");
        assert_eq!(ndi.window, Some(output_resource_key(app.outputs[0].id)));
        assert_eq!(ndi.name, app.ndi_output.source_name());
        let (name, size, layer) = app.hosted_syphon_feed().expect("Syphon is on");
        let mut scene = app.output_scene(&egui::Context::default(), &[], None);
        scene.ndi = Some(ndi);
        scene.syphon = Some(protocol::SyphonFeed { name, size, layer });
        let sent = protocol::line(&scene).unwrap();
        assert!(serde_json::from_str::<protocol::Scene>(&sent).unwrap() == scene);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// One frame of the quit question; returns what it asked of the control window and
    /// where its buttons are.
    fn quit_frame(
        app: &mut CanticleApp,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> (Vec<egui::ViewportCommand>, Vec<(String, egui::Pos2)>) {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| app.show_quit_confirm_dialog(ui.ctx()));
        let commands = out.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .clone();
        let buttons = out
            .platform_output
            .accesskit_update
            .take()
            .into_iter()
            .flat_map(|tree| tree.nodes)
            .filter_map(|(_, node)| {
                let at = node.bounds()?;
                Some((
                    node.label()?.to_string(),
                    egui::pos2((at.x0 + at.x1) as f32 / 2.0, (at.y0 + at.y1) as f32 / 2.0),
                ))
            })
            .collect();
        out.drop_without_applying_deltas();
        (commands, buttons)
    }

    fn click(at: egui::Pos2) -> Vec<egui::Event> {
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        vec![egui::Event::PointerMoved(at), button(true), button(false)]
    }

    #[test]
    fn the_quit_question_closes_the_app_only_on_its_quit_button() {
        let dir = temp_dir("quit-question");
        let mut app = app(&dir);
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let esc = vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }];
        for answer in ["Cancel", "Esc", "Quit Canticle"] {
            app.output_process.confirm_quit = true;
            quit_frame(&mut app, &ctx, Vec::new());
            let (commands, buttons) = quit_frame(&mut app, &ctx, Vec::new());
            assert!(!commands.contains(&egui::ViewportCommand::Close));
            // The menu's Quit, or a second Cmd+Q, does not get past the question.
            let other = egui::Context::default();
            let out = other.run_ui(Default::default(), |ui| {
                app.run_menu_command(ui.ctx(), menu_bar::MenuCommand::Quit);
            });
            let asked = out.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .clone();
            out.drop_without_applying_deltas();
            assert!(!asked.contains(&egui::ViewportCommand::Close), "{asked:?}");
            let events = match answer {
                "Esc" => esc.clone(),
                label => click(buttons.iter().find(|(l, _)| l == label).unwrap().1),
            };
            let (commands, _) = quit_frame(&mut app, &ctx, events);
            assert_eq!(
                commands.contains(&egui::ViewportCommand::Close),
                answer == "Quit Canticle",
                "{answer}"
            );
            assert!(!app.output_process.confirming_quit(), "{answer}");
            assert_eq!(
                std::mem::take(&mut app.output_process.quit_confirmed),
                answer == "Quit Canticle",
                "{answer}"
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_forwarded_quit_asks_first_only_while_something_is_live() {
        let dir = temp_dir("forwarded-quit");
        let mut app = app(&dir);
        let quit = |app: &mut CanticleApp| {
            let ctx = egui::Context::default();
            let out = ctx.run_ui(Default::default(), |ui| {
                let modifiers = if cfg!(target_os = "macos") {
                    egui::Modifiers::MAC_CMD | egui::Modifiers::COMMAND
                } else {
                    egui::Modifiers::CTRL | egui::Modifiers::COMMAND
                };
                app.forwarded_key(ui.ctx(), egui::Key::Q, modifiers);
            });
            let commands = out.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .clone();
            out.drop_without_applying_deltas();
            commands
        };
        // Elsewhere the key is handed to egui, not run as a menu command.
        let idle = quit(&mut app);
        #[cfg(target_os = "macos")]
        assert!(idle.contains(&egui::ViewportCommand::Close), "{idle:?}");
        assert!(!app.output_process.confirming_quit());

        app.outputs.push(output("a"));
        for _ in 0..2 {
            let commands = quit(&mut app);
            assert!(!commands.contains(&egui::ViewportCommand::Close));
            assert!(commands.contains(&egui::ViewportCommand::Focus));
            assert!(app.output_process.confirming_quit());
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_menu_quit_asks_first_while_something_is_live() {
        let dir = temp_dir("menu-quit");
        let mut app = app(&dir);
        let quit = |app: &mut CanticleApp| {
            let ctx = egui::Context::default();
            let out = ctx.run_ui(Default::default(), |ui| {
                app.run_menu_command(ui.ctx(), menu_bar::MenuCommand::Quit);
            });
            let commands = out.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .clone();
            out.drop_without_applying_deltas();
            commands
        };
        assert!(quit(&mut app).contains(&egui::ViewportCommand::Close));

        app.outputs.push(output("a"));
        let commands = quit(&mut app);
        assert!(!commands.contains(&egui::ViewportCommand::Close));
        assert!(commands.contains(&egui::ViewportCommand::Focus));
        assert!(app.output_process.confirming_quit());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// One frame in which the window is asked to close, as the close button does.
    fn close_frame(app: &mut CanticleApp, hidden: bool) -> Vec<egui::ViewportCommand> {
        let ctx = egui::Context::default();
        let mut input = egui::RawInput::default();
        let root = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        root.events.push(egui::ViewportEvent::Close);
        root.minimized = Some(hidden);
        let mut frame = eframe::Frame::_new_kittest();
        if hidden {
            // eframe runs `logic` alone for a hidden window.
            let mut out = ctx.run_logic(&input, |ctx| eframe::App::logic(app, ctx, &mut frame));
            out.viewport_commands
                .remove(&egui::ViewportId::ROOT)
                .unwrap_or_default()
        } else {
            let out = ctx.run_ui(input, |ui| eframe::App::logic(app, ui.ctx(), &mut frame));
            let commands = out.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .clone();
            out.drop_without_applying_deltas();
            commands
        }
    }

    #[test]
    fn closing_the_window_asks_first_only_while_something_is_live() {
        for (hidden, output_process) in [(false, false), (false, true), (true, true)] {
            let dir = temp_dir("close-button");
            let mut app = app(&dir);
            app.output_process.enabled = output_process;

            let commands = close_frame(&mut app, hidden);
            assert!(!commands.contains(&egui::ViewportCommand::CancelClose));
            assert!(!app.output_process.confirming_quit());

            app.outputs.push(output("a"));
            // A second click while the question is up does not get past it.
            for _ in 0..2 {
                let commands = close_frame(&mut app, hidden);
                assert!(commands.contains(&egui::ViewportCommand::CancelClose));
                assert!(commands.contains(&egui::ViewportCommand::Focus));
                assert!(commands.contains(&egui::ViewportCommand::WindowLevel(
                    egui::WindowLevel::AlwaysOnTop
                )));
                assert!(app.output_process.confirming_quit());
                assert!(app.output_process.close_held());
            }

            // What "Quit Canticle" leaves behind lets one close through.
            app.output_process.quit_confirmed = true;
            let commands = close_frame(&mut app, hidden);
            assert!(!commands.contains(&egui::ViewportCommand::CancelClose));
            assert!(!app.output_process.close_held());
            assert!(close_frame(&mut app, hidden).contains(&egui::ViewportCommand::CancelClose));
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn a_close_the_app_sends_itself_is_not_held() {
        let dir = temp_dir("smoke-close");
        let mut app = app(&dir);
        app.outputs.push(output("a"));
        app.smoke_quit = Some(crate::startup::SmokeQuit::already_sent());
        assert!(!close_frame(&mut app, false).contains(&egui::ViewportCommand::CancelClose));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn hide_and_minimize_from_an_output_window_act_on_control_without_taking_it_forward() {
        use egui::{Key, Modifiers};
        let command = Modifiers::MAC_CMD | Modifiers::COMMAND;
        assert_eq!(window_key(Key::H, command), Some(WindowKey::Hide));
        assert_eq!(
            window_key(Key::H, command | Modifiers::ALT),
            Some(WindowKey::HideOthers)
        );
        assert_eq!(window_key(Key::M, command), Some(WindowKey::Minimize));
        assert_eq!(window_key(Key::Q, command), None);
        // Ctrl+H and Ctrl+M elsewhere are ordinary keys.
        assert_eq!(window_key(Key::H, Modifiers::COMMAND), None);

        let dir = temp_dir("window-keys");
        let mut app = app(&dir);
        app.outputs.push(output("a"));
        let ctx = egui::Context::default();
        let out = ctx.run_ui(Default::default(), |ui| {
            app.forwarded_key(ui.ctx(), Key::M, command);
        });
        let commands = out.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .clone();
        out.drop_without_applying_deltas();
        assert!(commands.contains(&egui::ViewportCommand::Minimized(true)));
        assert!(!commands.contains(&egui::ViewportCommand::Focus));
        assert!(app.menu_edit_events.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}

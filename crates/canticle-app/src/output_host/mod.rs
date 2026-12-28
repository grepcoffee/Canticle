//! Audience windows in a separate process, so they keep presenting when the control
//! window's event loop is blocked or the control process dies. Off unless asked for
//! (`--output-process` or `PROWORSHIP_OUTPUT_PROCESS=1`). See `docs/OUTPUT_PROCESS.md`.
//!
//! `protocol` is what crosses the pipe, `link` is the control side that keeps a host
//! running, and `host` is the other process. This file joins them to the app.

mod host;
mod link;
mod protocol;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use canticle_compositor::visuals_paint::VisualLayerFrame;
use eframe::egui;

pub(crate) use host::run as run_host;

use crate::{draw, notice::LibraryNotice, output_resource_key, practice, CanticleApp};

/// The hidden first argument that makes this binary the output host.
pub(crate) const SUBCOMMAND: &str = "output-host";

const FLAG_ENV: &str = "PROWORSHIP_OUTPUT_PROCESS";

pub(crate) fn enabled_by_env() -> bool {
    std::env::var_os(FLAG_ENV).is_some_and(|value| value == "1")
}

/// How far the two clocks may move apart before the anchor is taken again.
const CLOCK_SLACK_MS: u64 = 50;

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
    said_ndi: bool,
    said_identify: bool,
}

impl OutputProcess {
    /// A host is (being) started and owns the audience windows.
    pub(crate) fn running(&self) -> bool {
        self.link.is_some()
    }

    /// Close the host without waiting for it.
    pub(crate) fn stop(&mut self) {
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
    /// Keep the output host showing what the audience windows should show. Returns
    /// true when the host has them, so this process must not open its own.
    pub(crate) fn sync_output_process(
        &mut self,
        ctx: &egui::Context,
        visuals: &[VisualLayerFrame],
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
            match event {
                link::LinkEvent::Closed(id) => self
                    .outputs
                    .retain(|output| output_resource_key(output.id) != id),
                link::LinkEvent::Focus => {
                    for command in [
                        egui::ViewportCommand::Minimized(false),
                        egui::ViewportCommand::Focus,
                    ] {
                        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, command);
                    }
                }
                link::LinkEvent::Relaunched(why) => {
                    self.library_message = Some(LibraryNotice::warn(format!(
                        "The output process was started again because {why}. Check the \
                         audience screens."
                    )));
                }
                link::LinkEvent::Failed(why) => self.give_up_on_output_process(&why),
            }
        }
        if self.output_process.failed {
            return false;
        }
        // NDI sends screenshots of this process's own audience window (stage 3).
        if self.ndi_output.enabled() {
            self.output_process.stop();
            if !std::mem::replace(&mut self.output_process.said_ndi, true) {
                self.library_message = Some(LibraryNotice::warn(
                    "NDI output is on, so audience screens are shown by Canticle itself, not \
                     the separate output process.",
                ));
            }
            return false;
        }
        let scene = self.audience_scene(ctx, visuals);
        if scene.windows.is_empty() {
            self.output_process.stop();
            return true;
        }
        if self.screens.identifying()
            && !std::mem::replace(&mut self.output_process.said_identify, true)
        {
            self.library_message = Some(LibraryNotice::warn(
                "Identify does not yet draw on audience screens run by the separate output \
                 process.",
            ));
        }
        let Some(message) = protocol::line(&protocol::ToHost::Scene(Box::new(scene))) else {
            self.give_up_on_output_process("what to show could not be sent to it");
            return false;
        };
        if !std::mem::replace(&mut self.output_process.said_on, true) {
            self.library_message = Some(LibraryNotice::warn(
                "Audience screens run in a separate output process (experimental). Stage \
                 screens do not yet, and still freeze if Canticle does.",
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

    /// Show the audience windows in this process for the rest of the run.
    fn give_up_on_output_process(&mut self, why: &str) {
        self.output_process.failed = true;
        self.output_process.stop();
        self.library_message = Some(LibraryNotice::error(format!(
            "The separate output process could not be used because {why}. Audience screens \
             are now shown by Canticle itself and will freeze if it does."
        )));
    }

    fn audience_scene(&self, ctx: &egui::Context, visuals: &[VisualLayerFrame]) -> protocol::Scene {
        let mut windows = Vec::new();
        for output in &self.outputs {
            if !self.allow_output(practice::OutputPath::AudienceWindow) {
                break;
            }
            let config = self
                .screens
                .index_of(&output.screen)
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
                output: protocol::OutputState::of(output),
            });
        }
        protocol::Scene {
            windows,
            visuals: visuals.to_vec(),
            override_slide_backgrounds: self.visuals_deck.override_slide_backgrounds,
            draw: draw::wire_frame(ctx),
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
        assert!(!app.sync_output_process(&egui::Context::default(), &[]));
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
        let scene = app.audience_scene(&egui::Context::default(), &[]);
        assert_eq!(scene.windows.len(), 1);
        assert_eq!(scene.windows[0].id, output_resource_key(app.outputs[0].id));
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
        let mut orphan = host::Ownership {
            token: "123-456".into(),
            path: Some(owner.clone()),
            at_orphaning: None,
        };
        assert!(!orphan.replaced(true));
        retire_orphans(&dir);
        assert!(orphan.replaced(true));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn giving_up_on_the_host_returns_to_in_process_windows_and_says_so() {
        let dir = temp_dir("giveup");
        let mut app = app(&dir);
        app.output_process.enabled = true;
        app.outputs.push(output("a"));
        app.give_up_on_output_process("it did not start drawing");
        assert!(!app.sync_output_process(&egui::Context::default(), &[]));
        assert!(app.library_message.is_some());
        let _ = std::fs::remove_dir_all(dir);
    }
}

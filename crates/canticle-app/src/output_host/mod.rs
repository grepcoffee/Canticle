//! Audience windows in a separate process, so they keep presenting when the control
//! window's event loop is blocked or the control process dies. Off unless asked for
//! (`--output-process` or `PROWORSHIP_OUTPUT_PROCESS=1`). See `docs/OUTPUT_PROCESS.md`.
//!
//! `protocol` is what crosses the pipe, `link` is the control side that keeps a host
//! running, and `host` is the other process. This file joins them to the app.

mod host;
mod link;
mod protocol;

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};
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

/// One reference point, so a given `Instant` always becomes the same wall-clock value.
fn anchor() -> (Instant, u64) {
    static ANCHOR: OnceLock<(Instant, u64)> = OnceLock::new();
    *ANCHOR.get_or_init(|| {
        let unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        (Instant::now(), unix.as_millis() as u64)
    })
}

pub(crate) fn wall_ms(at: Instant) -> u64 {
    let (then, unix) = anchor();
    match at.checked_duration_since(then) {
        Some(after) => unix + after.as_millis() as u64,
        None => unix.saturating_sub(then.duration_since(at).as_millis() as u64),
    }
}

pub(crate) fn from_wall_ms(ms: u64) -> Instant {
    let (then, unix) = anchor();
    if ms >= unix {
        then + Duration::from_millis(ms - unix)
    } else {
        then.checked_sub(Duration::from_millis(unix - ms))
            .unwrap_or(then)
    }
}

/// Control-side state.
#[derive(Default)]
pub(crate) struct OutputProcess {
    pub enabled: bool,
    link: Option<link::Link>,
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

    pub(crate) fn stop(&mut self) {
        self.link = None;
    }
}

fn spawn_host(config_dir: Option<PathBuf>) -> link::Spawn {
    Box::new(move || {
        let mut command = Command::new(std::env::current_exe()?);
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
                link::LinkEvent::Relaunched => {
                    self.library_message = Some(LibraryNotice::warn(
                        "The output process stopped and was started again.",
                    ));
                }
                link::LinkEvent::Failed(why) => {
                    self.output_process.failed = true;
                    self.output_process.link = None;
                    self.library_message = Some(LibraryNotice::error(format!(
                        "The separate output process could not run ({why}). Audience screens \
                         are now shown by Canticle itself and will freeze if it does."
                    )));
                }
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
            return self.output_process.running();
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

/// Test hook for `scripts/verify-output-host.sh`: `PROWORSHIP_BLOCK_UI=AFTER:FOR`
/// (milliseconds) sleeps on the UI thread once.
pub(crate) fn test_block_ui(ctx: &egui::Context) {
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
        assert!(drift <= Duration::from_millis(1));
        assert_eq!(wall_ms(then), wall_ms(then));
    }
}

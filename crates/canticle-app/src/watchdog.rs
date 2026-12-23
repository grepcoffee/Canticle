//! Freeze watchdog. The UI thread stamps a heartbeat every frame; a monitor thread
//! notices when that stamp goes stale during a live service, writes a stall report
//! next to crash logs, and asks the window to redraw. It never kills or restarts
//! the process.
//!
//! False positives this module is built to avoid:
//! - **Idle, event-driven redraws.** A stall is reported only while a frame is in
//!   progress or the last frame said continuous progress was expected (audience or
//!   stage windows, playing visuals, a live remote). An idle control window that
//!   waits for input is left alone.
//! - **System sleep / wake.** If the monitor thread's own wait overshoots, or wall
//!   time jumps further than the monotonic clock, the gap is treated as sleep.
//! - **Native file dialogs.** Pickers take [`file_dialog_guard`] so a blocked
//!   dialog is an expected pause. Sermon, Bible, library, and (when present)
//!   media-relink pickers share `pick_import_paths`, which already takes that guard.
//! - **Minimised or covered windows.** eframe 0.38 skips `App::ui` when the
//!   control window is hidden and no output viewport is visible, so the heartbeat
//!   also runs from `App::logic`. Hidden state pauses detection until a later
//!   logic tick or frame says the window is shown again.
//! - **Debugger pause.** While a debugger is attached, detection pauses. A
//!   breakpoint that stops only the UI thread is still indistinguishable from a
//!   freeze; that case is accepted and documented here.
//!
//! When a pause or sleep ends, stall timing restarts from that moment so the
//! paused interval is not counted as a freeze.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How long the UI may go without finishing a frame before a live stall is recorded.
pub(crate) const STALL_AFTER: Duration = Duration::from_secs(5);
/// How often the monitor thread samples the heartbeat.
pub(crate) const POLL_EVERY: Duration = Duration::from_millis(500);
/// Extra delay on the monitor wait, or extra wall-clock jump, treated as sleep/wake.
pub(crate) const SLEEP_SLACK: Duration = Duration::from_secs(2);

/// Monotonic and wall-clock milliseconds. Tests inject a fake clock.
pub(crate) trait Clock: Send + Sync {
    fn mono_ms(&self) -> u64;
    fn wall_ms(&self) -> u64;
}

/// Real clocks: `Instant` for intervals, `SystemTime` for sleep/wake skew.
pub(crate) struct SystemClock {
    start: Instant,
}

impl SystemClock {
    pub(crate) fn new() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

impl Clock for SystemClock {
    fn mono_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    fn wall_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }
}

/// True when the control window is minimised or fully covered.
///
/// eframe treats either state as hidden and skips `App::ui` unless a child
/// viewport is still visible. `None` means the platform did not report that flag.
pub(crate) fn control_window_hidden(minimized: Option<bool>, occluded: Option<bool>) -> bool {
    minimized.unwrap_or(false) || occluded.unwrap_or(false)
}

/// What the last UI frame knew about the service.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FrameInfo {
    /// Audience windows, stage windows, playing visuals, or the phone remote.
    pub expect_progress: bool,
    /// Control window is minimised or covered, so `App::ui` may not run.
    pub minimized: bool,
    /// Short flags only: window counts and on/off state. No song names or paths.
    pub live: String,
    pub activity: String,
}

/// Why detection is paused. Combined as bits so overlapping pauses nest.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PauseReasons {
    pub file_dialog: bool,
    pub minimized: bool,
    pub debugger: bool,
}

impl PauseReasons {
    fn any(self) -> bool {
        self.file_dialog || self.minimized || self.debugger
    }
}

/// A recorded stall: how long, what was live, and the last UI activity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Stall {
    pub duration: Duration,
    pub live: String,
    pub activity: String,
    pub recovered: bool,
}

impl Stall {
    pub(crate) fn report_text(&self) -> String {
        let secs = self.duration.as_secs_f32();
        let outcome = if self.recovered {
            "The window started updating again."
        } else {
            "The window had not started updating again when this report was written."
        };
        format!(
            "Canticle {version} stopped updating the screen\n\n\
             How long: about {secs:.1} seconds\n\
             What was live: {live}\n\
             Last activity: {activity}\n\
             {outcome}\n\
             System: {os} {arch}\n",
            version = env!("CARGO_PKG_VERSION"),
            live = if self.live.is_empty() {
                "nothing marked live"
            } else {
                &self.live
            },
            activity = if self.activity.is_empty() {
                "unknown"
            } else {
                &self.activity
            },
            os = std::env::consts::OS,
            arch = std::env::consts::ARCH,
        )
    }

    pub(crate) fn notice(&self, path: Option<&Path>) -> String {
        let secs = self.duration.as_secs().max(1);
        let live = if self.live.is_empty() {
            String::new()
        } else {
            format!(" {}.", self.live)
        };
        let report = path
            .map(|p| {
                format!(
                    " A report was saved to {}; please attach it if you report the problem.",
                    p.display()
                )
            })
            .unwrap_or_default();
        if self.recovered {
            format!(
                "Canticle stopped updating the screen for about {secs} seconds.{live} The window is responding again.{report}"
            )
        } else {
            format!(
                "Canticle stopped updating the screen last time and did not recover before it closed.{live}{report}"
            )
        }
    }
}

/// Result of one monitor sample.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Sample {
    Quiet,
    SleepOrPause,
    Stall(Stall),
    Recovered(Stall),
}

/// One monitor reading of the heartbeat and the last UI frame.
pub(crate) struct Observation<'a> {
    pub now_mono: u64,
    pub now_wall: u64,
    pub last_beat_mono: u64,
    pub last_beat_wall: u64,
    pub frame_started_mono: Option<u64>,
    pub expect_progress: bool,
    pub pause: PauseReasons,
    pub live: &'a str,
    pub activity: &'a str,
}

/// Deterministic stall logic. The monitor thread and the unit tests share this.
pub(crate) struct Detector {
    stall_after_ms: u64,
    poll_ms: u64,
    sleep_slack_ms: u64,
    last_sample_mono: Option<u64>,
    open_stall: Option<Stall>,
    stall_started_mono: Option<u64>,
    /// Last sample was sleep or an expected pause.
    was_paused: bool,
    /// Stall clocks ignore heartbeat and frame times older than this.
    timing_floor_mono: u64,
}

impl Detector {
    pub(crate) fn new(stall_after: Duration, poll_every: Duration, sleep_slack: Duration) -> Self {
        Self {
            stall_after_ms: stall_after.as_millis() as u64,
            poll_ms: poll_every.as_millis() as u64,
            sleep_slack_ms: sleep_slack.as_millis() as u64,
            last_sample_mono: None,
            open_stall: None,
            stall_started_mono: None,
            was_paused: false,
            timing_floor_mono: 0,
        }
    }

    pub(crate) fn observe(&mut self, obs: Observation<'_>) -> Sample {
        let slept = self.monitor_overslept(obs.now_mono)
            || clocks_skewed(
                obs.now_mono,
                obs.now_wall,
                obs.last_beat_mono,
                obs.last_beat_wall,
                self.sleep_slack_ms,
            );
        self.last_sample_mono = Some(obs.now_mono);

        if slept || obs.pause.any() {
            // Sleep, a dialog, a minimised window, or a debugger is not a freeze.
            // Keep an already-open stall so recovery can still be noticed later.
            self.was_paused = true;
            return Sample::SleepOrPause;
        }

        if self.was_paused {
            // The dialog, hidden window, debugger, or sleep is over. Do not count
            // that interval against the frame that was in progress or the last beat.
            self.was_paused = false;
            self.timing_floor_mono = obs.now_mono;
        }

        let last_beat_mono = obs.last_beat_mono.max(self.timing_floor_mono);
        let frame_started_mono = obs
            .frame_started_mono
            .map(|started| started.max(self.timing_floor_mono));

        if let Some(started) = self.stall_started_mono {
            let beat_after_stall = obs.last_beat_mono > started;
            let frame_finished = obs.frame_started_mono.is_none();
            if beat_after_stall && frame_finished {
                let mut stall = self.open_stall.take().unwrap_or(Stall {
                    duration: Duration::from_millis(obs.now_mono.saturating_sub(started)),
                    live: obs.live.to_owned(),
                    activity: obs.activity.to_owned(),
                    recovered: true,
                });
                stall.duration = Duration::from_millis(obs.now_mono.saturating_sub(started));
                stall.recovered = true;
                self.stall_started_mono = None;
                return Sample::Recovered(stall);
            }
            return Sample::Quiet;
        }

        let stuck_in_frame = frame_started_mono
            .is_some_and(|started| obs.now_mono.saturating_sub(started) >= self.stall_after_ms);
        let missed_live_frames = obs.expect_progress
            && frame_started_mono.is_none()
            && obs.now_mono.saturating_sub(last_beat_mono) >= self.stall_after_ms;

        if stuck_in_frame || missed_live_frames {
            let started = frame_started_mono.unwrap_or(last_beat_mono);
            let stall = Stall {
                duration: Duration::from_millis(obs.now_mono.saturating_sub(started)),
                live: obs.live.to_owned(),
                activity: obs.activity.to_owned(),
                recovered: false,
            };
            self.stall_started_mono = Some(started);
            self.open_stall = Some(stall.clone());
            return Sample::Stall(stall);
        }

        Sample::Quiet
    }

    fn monitor_overslept(&self, now_mono: u64) -> bool {
        self.last_sample_mono.is_some_and(|prev| {
            now_mono.saturating_sub(prev) > self.poll_ms.saturating_add(self.sleep_slack_ms)
        })
    }
}

fn clocks_skewed(
    now_mono: u64,
    now_wall: u64,
    last_beat_mono: u64,
    last_beat_wall: u64,
    slack_ms: u64,
) -> bool {
    let mono = now_mono.saturating_sub(last_beat_mono);
    let wall = now_wall.saturating_sub(last_beat_wall);
    wall > mono.saturating_add(slack_ms)
}

/// Shared heartbeat the UI thread writes and the monitor thread reads.
struct Shared {
    last_beat_mono: AtomicU64,
    last_beat_wall: AtomicU64,
    frame_started_mono: AtomicU64,
    expect_progress: AtomicBool,
    minimized: AtomicBool,
    dialog_pauses: AtomicU32,
    live: Mutex<String>,
    activity: Mutex<String>,
    pending_notice: Mutex<Option<String>>,
    stall_path: Mutex<Option<PathBuf>>,
    stop: AtomicBool,
}

impl Shared {
    fn new() -> Self {
        Self {
            last_beat_mono: AtomicU64::new(0),
            last_beat_wall: AtomicU64::new(0),
            frame_started_mono: AtomicU64::new(0),
            expect_progress: AtomicBool::new(false),
            minimized: AtomicBool::new(false),
            dialog_pauses: AtomicU32::new(0),
            live: Mutex::new(String::new()),
            activity: Mutex::new(String::new()),
            pending_notice: Mutex::new(None),
            stall_path: Mutex::new(None),
            stop: AtomicBool::new(false),
        }
    }
}

struct Runtime {
    shared: Arc<Shared>,
    clock: Arc<SystemClock>,
}

static RUNTIME: OnceLock<Runtime> = OnceLock::new();

fn runtime() -> Option<&'static Runtime> {
    RUNTIME.get()
}

/// Start the monitor thread. Safe to call once; later calls are ignored.
pub(crate) fn start(ctx: &eframe::egui::Context) {
    let clock = Arc::new(SystemClock::new());
    let shared = Arc::new(Shared::new());
    let runtime = Runtime {
        shared: shared.clone(),
        clock: clock.clone(),
    };
    if RUNTIME.set(runtime).is_err() {
        return;
    }
    // First beat so a slow first frame is not treated as a stall from time zero.
    beat(&shared, &clock);
    let ctx = ctx.clone();
    let _ = std::thread::Builder::new()
        .name("freeze-watchdog".into())
        .spawn(move || monitor_loop(shared, clock, ctx));
}

fn monitor_loop(shared: Arc<Shared>, clock: Arc<SystemClock>, ctx: eframe::egui::Context) {
    let mut detector = Detector::new(STALL_AFTER, POLL_EVERY, SLEEP_SLACK);
    loop {
        std::thread::sleep(POLL_EVERY);
        if shared.stop.load(Ordering::Relaxed) {
            break;
        }
        let pause = PauseReasons {
            file_dialog: shared.dialog_pauses.load(Ordering::Relaxed) > 0,
            minimized: shared.minimized.load(Ordering::Relaxed),
            debugger: debugger_attached(),
        };
        let frame_started = match shared.frame_started_mono.load(Ordering::Relaxed) {
            0 => None,
            started => Some(started),
        };
        let live = shared
            .live
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let activity = shared
            .activity
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        match detector.observe(Observation {
            now_mono: clock.mono_ms(),
            now_wall: clock.wall_ms(),
            last_beat_mono: shared.last_beat_mono.load(Ordering::Relaxed),
            last_beat_wall: shared.last_beat_wall.load(Ordering::Relaxed),
            frame_started_mono: frame_started,
            expect_progress: shared.expect_progress.load(Ordering::Relaxed),
            pause,
            live: &live,
            activity: &activity,
        }) {
            Sample::Stall(stall) => {
                let path = write_stall_report(&stall);
                *shared
                    .stall_path
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = path;
                // Safe recovery: ask the event loop to draw. Do not kill the process.
                ctx.request_repaint();
            }
            Sample::Recovered(mut stall) => {
                stall.recovered = true;
                let path = shared
                    .stall_path
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone();
                if let Some(path) = path.as_ref() {
                    let _ = std::fs::write(path, redact(&stall.report_text()));
                    mark_stall_seen(path);
                }
                *shared
                    .pending_notice
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) =
                    Some(stall.notice(path.as_deref()));
                ctx.request_repaint();
            }
            Sample::Quiet | Sample::SleepOrPause => {}
        }
    }
}

fn beat(shared: &Shared, clock: &SystemClock) {
    shared
        .last_beat_mono
        .store(clock.mono_ms(), Ordering::Relaxed);
    shared
        .last_beat_wall
        .store(clock.wall_ms(), Ordering::Relaxed);
}

fn publish_frame_info(shared: &Shared, info: FrameInfo) {
    shared
        .expect_progress
        .store(info.expect_progress, Ordering::Relaxed);
    shared.minimized.store(info.minimized, Ordering::Relaxed);
    *shared
        .live
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = info.live;
    *shared
        .activity
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = info.activity;
}

/// Heartbeat from `App::logic`, which eframe still calls when the control window
/// is minimised or covered and `App::ui` is skipped.
pub(crate) fn note_logic(info: FrameInfo) {
    if let Some(runtime) = runtime() {
        publish_frame_info(&runtime.shared, info);
        beat(&runtime.shared, &runtime.clock);
    }
}

/// Marks the start of a UI frame. Drop the guard at the end of the frame.
pub(crate) fn begin_frame(info: FrameInfo) -> FrameGuard {
    if let Some(runtime) = runtime() {
        let shared = &runtime.shared;
        publish_frame_info(shared, info);
        shared
            .frame_started_mono
            .store(runtime.clock.mono_ms().max(1), Ordering::Relaxed);
        beat(shared, &runtime.clock);
    }
    FrameGuard
}

pub(crate) struct FrameGuard;

impl Drop for FrameGuard {
    fn drop(&mut self) {
        if let Some(runtime) = runtime() {
            runtime
                .shared
                .frame_started_mono
                .store(0, Ordering::Relaxed);
            beat(&runtime.shared, &runtime.clock);
        }
    }
}

/// Pause stall detection while a native file dialog is open.
pub(crate) fn file_dialog_guard() -> FileDialogGuard {
    if let Some(runtime) = runtime() {
        runtime.shared.dialog_pauses.fetch_add(1, Ordering::Relaxed);
    }
    FileDialogGuard
}

pub(crate) struct FileDialogGuard;

impl Drop for FileDialogGuard {
    fn drop(&mut self) {
        if let Some(runtime) = runtime() {
            runtime.shared.dialog_pauses.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

/// Notice to show after the UI recovered from a stall in this session.
pub(crate) fn take_recovery_notice() -> Option<String> {
    runtime().and_then(|runtime| {
        runtime
            .shared
            .pending_notice
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    })
}

/// Stall report from a previous run that never recovered.
pub(crate) fn take_launch_notice(dir: &Path) -> Option<String> {
    let newest = newest_stall(dir)?;
    let marker = dir.join("stall-last-seen");
    let seen = std::fs::read_to_string(&marker)
        .ok()
        .and_then(|s| s.trim().parse::<u128>().ok())
        .unwrap_or(0);
    let stamp = stall_stamp(&newest);
    if stamp <= seen {
        return None;
    }
    let _ = std::fs::write(&marker, stamp.to_string());
    let text = std::fs::read_to_string(&newest).ok()?;
    if text.contains("The window started updating again.") {
        return None;
    }
    let duration = parse_duration_secs(&text).unwrap_or(1);
    let live = text
        .lines()
        .find_map(|line| line.strip_prefix("What was live: "))
        .unwrap_or("")
        .to_owned();
    let stall = Stall {
        duration: Duration::from_secs(duration),
        live,
        activity: String::new(),
        recovered: false,
    };
    Some(stall.notice(Some(&newest)))
}

fn parse_duration_secs(text: &str) -> Option<u64> {
    let line = text
        .lines()
        .find_map(|line| line.strip_prefix("How long: about "))?;
    let secs = line.split_whitespace().next()?;
    secs.parse::<f32>().ok().map(|s| s.round() as u64)
}

fn write_stall_report(stall: &Stall) -> Option<PathBuf> {
    let dir = crate::crash_log::crash_dir()?;
    std::fs::create_dir_all(&dir).ok()?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = dir.join(format!("stall-{stamp}.log"));
    std::fs::write(&path, redact(&stall.report_text())).ok()?;
    Some(path)
}

fn mark_stall_seen(path: &Path) {
    let Some(dir) = path.parent() else { return };
    let _ = std::fs::write(dir.join("stall-last-seen"), stall_stamp(path).to_string());
}

fn newest_stall(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("stall-") && n.ends_with(".log"))
        })
        .max_by_key(|p| stall_stamp(p))
}

fn stall_stamp(path: &Path) -> u128 {
    path.file_stem()
        .and_then(|s| s.to_str())
        .and_then(|s| s.strip_prefix("stall-"))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

fn redact(text: &str) -> String {
    let home = canticle_store::paths::home_dir().map(|home| home.to_string_lossy().into_owned());
    crate::crash_log::redact_home(text, home.as_deref())
}

/// Best-effort: a debugger is attached to this process.
pub(crate) fn debugger_attached() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|status| {
                status
                    .lines()
                    .find_map(|line| line.strip_prefix("TracerPid:").map(|pid| pid.trim() != "0"))
            })
            .unwrap_or(false)
    }
    #[cfg(target_os = "macos")]
    {
        macos_traced()
    }
    #[cfg(windows)]
    {
        // SAFETY: `IsDebuggerPresent` takes no arguments and only reads process state.
        unsafe { IsDebuggerPresent() != 0 }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        false
    }
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn IsDebuggerPresent() -> i32;
}

#[cfg(target_os = "macos")]
fn macos_traced() -> bool {
    // `P_TRACED` in `kinfo_proc.kp_proc.p_flag`. Layout matches Darwin's sysctl.
    const CTL_KERN: i32 = 1;
    const KERN_PROC: i32 = 14;
    const KERN_PROC_PID: i32 = 1;
    const P_TRACED: i32 = 0x0000_0800;

    let mut mib = [
        CTL_KERN,
        KERN_PROC,
        KERN_PROC_PID,
        std::process::id() as i32,
    ];
    let mut info = [0u8; 4096];
    let mut size = info.len();
    // SAFETY: `mib` and `info` are valid for the duration of the call; a null
    // `newp` means this is a read-only sysctl.
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            4,
            info.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 || size < 36 {
        return false;
    }
    // On Darwin arm64/x86_64, `extern_proc.p_flag` sits at offset 32.
    let flag = i32::from_ne_bytes(info[32..36].try_into().unwrap_or([0; 4]));
    flag & P_TRACED != 0
}

/// Stop the monitor. Used when the process is shutting down.
#[allow(dead_code)]
pub(crate) fn stop() {
    if let Some(runtime) = runtime() {
        runtime.shared.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeClock {
        mono: AtomicU64,
        wall: AtomicU64,
    }

    impl FakeClock {
        fn new() -> Self {
            Self {
                mono: AtomicU64::new(1_000),
                wall: AtomicU64::new(10_000),
            }
        }

        fn advance(&self, ms: u64) {
            self.mono.fetch_add(ms, Ordering::Relaxed);
            self.wall.fetch_add(ms, Ordering::Relaxed);
        }

        fn sleep_wake(&self, slept_ms: u64) {
            // Instant paused; wall clock kept going.
            self.wall.fetch_add(slept_ms, Ordering::Relaxed);
        }
    }

    impl Clock for FakeClock {
        fn mono_ms(&self) -> u64 {
            self.mono.load(Ordering::Relaxed)
        }
        fn wall_ms(&self) -> u64 {
            self.wall.load(Ordering::Relaxed)
        }
    }

    fn detector() -> Detector {
        Detector::new(
            Duration::from_secs(5),
            Duration::from_millis(500),
            Duration::from_secs(2),
        )
    }

    fn observe(
        detector: &mut Detector,
        clock: &FakeClock,
        last_beat: (u64, u64),
        frame_started: Option<u64>,
        expect_progress: bool,
        pause: PauseReasons,
    ) -> Sample {
        detector.observe(Observation {
            now_mono: clock.mono_ms(),
            now_wall: clock.wall_ms(),
            last_beat_mono: last_beat.0,
            last_beat_wall: last_beat.1,
            frame_started_mono: frame_started,
            expect_progress,
            pause,
            live: "audience windows: 1",
            activity: "drawing the control window",
        })
    }

    #[test]
    fn idle_event_driven_app_is_not_a_stall() {
        let clock = FakeClock::new();
        let mut detector = detector();
        let beat = (clock.mono_ms(), clock.wall_ms());
        // First sample arms the monitor clock.
        assert_eq!(
            observe(
                &mut detector,
                &clock,
                beat,
                None,
                false,
                PauseReasons::default()
            ),
            Sample::Quiet
        );
        clock.advance(8_000);
        assert_eq!(
            observe(
                &mut detector,
                &clock,
                beat,
                None,
                false,
                PauseReasons::default()
            ),
            Sample::SleepOrPause,
            "an 8s jump looks like sleep; idle must still not stall"
        );
        // After sleep handling, a further idle gap with a timely monitor poll is quiet.
        clock.advance(500);
        let later_beat = beat;
        assert_eq!(
            observe(
                &mut detector,
                &clock,
                later_beat,
                None,
                false,
                PauseReasons::default()
            ),
            Sample::Quiet
        );
        clock.advance(500);
        assert_eq!(
            observe(
                &mut detector,
                &clock,
                later_beat,
                None,
                false,
                PauseReasons::default()
            ),
            Sample::Quiet
        );
    }

    #[test]
    fn live_service_stalls_when_frames_stop() {
        let clock = FakeClock::new();
        let mut detector = detector();
        let beat = (clock.mono_ms(), clock.wall_ms());
        assert_eq!(
            observe(
                &mut detector,
                &clock,
                beat,
                None,
                true,
                PauseReasons::default()
            ),
            Sample::Quiet
        );
        for _ in 0..12 {
            clock.advance(500);
            let sample = observe(
                &mut detector,
                &clock,
                beat,
                None,
                true,
                PauseReasons::default(),
            );
            if clock.mono_ms() - beat.0 < 5_000 {
                assert_eq!(sample, Sample::Quiet);
            } else {
                match sample {
                    Sample::Stall(stall) => {
                        assert!(stall.duration >= Duration::from_secs(5));
                        assert_eq!(stall.live, "audience windows: 1");
                        assert!(!stall.recovered);
                        return;
                    }
                    other => panic!("expected a stall, got {other:?}"),
                }
            }
        }
        panic!("live stall was not detected");
    }

    #[test]
    fn stuck_frame_is_a_stall_even_when_idle() {
        let clock = FakeClock::new();
        let mut detector = detector();
        let started = clock.mono_ms();
        let beat = (started, clock.wall_ms());
        observe(
            &mut detector,
            &clock,
            beat,
            Some(started),
            false,
            PauseReasons::default(),
        );
        for _ in 0..10 {
            clock.advance(500);
            let sample = observe(
                &mut detector,
                &clock,
                beat,
                Some(started),
                false,
                PauseReasons::default(),
            );
            if clock.mono_ms() - started >= 5_000 {
                assert!(matches!(sample, Sample::Stall(_)), "{sample:?}");
                return;
            }
        }
        panic!("stuck frame was not detected");
    }

    #[test]
    fn file_dialog_minimized_and_debugger_do_not_stall() {
        for pause in [
            PauseReasons {
                file_dialog: true,
                ..PauseReasons::default()
            },
            PauseReasons {
                minimized: true,
                ..PauseReasons::default()
            },
            PauseReasons {
                debugger: true,
                ..PauseReasons::default()
            },
        ] {
            let clock = FakeClock::new();
            let mut detector = detector();
            let beat = (clock.mono_ms(), clock.wall_ms());
            observe(
                &mut detector,
                &clock,
                beat,
                None,
                true,
                PauseReasons::default(),
            );
            for _ in 0..20 {
                clock.advance(500);
                let sample = observe(&mut detector, &clock, beat, Some(beat.0), true, pause);
                assert_eq!(sample, Sample::SleepOrPause, "{pause:?}");
            }
        }
    }

    #[test]
    fn sleep_wake_is_not_a_stall() {
        let clock = FakeClock::new();
        let mut detector = detector();
        let beat = (clock.mono_ms(), clock.wall_ms());
        observe(
            &mut detector,
            &clock,
            beat,
            None,
            true,
            PauseReasons::default(),
        );
        clock.advance(500);
        observe(
            &mut detector,
            &clock,
            beat,
            None,
            true,
            PauseReasons::default(),
        );
        // Machine slept: monotonic clock barely moved, wall clock jumped an hour.
        clock.sleep_wake(3_600_000);
        clock.advance(500);
        assert_eq!(
            observe(
                &mut detector,
                &clock,
                beat,
                None,
                true,
                PauseReasons::default()
            ),
            Sample::SleepOrPause
        );
        // Monitor thread itself was frozen for a long time (whole-process sleep).
        clock.advance(30_000);
        assert_eq!(
            observe(
                &mut detector,
                &clock,
                beat,
                None,
                true,
                PauseReasons::default()
            ),
            Sample::SleepOrPause
        );
    }

    #[test]
    fn recovery_after_stall_is_reported_once() {
        let clock = FakeClock::new();
        let mut detector = detector();
        let beat = (clock.mono_ms(), clock.wall_ms());
        observe(
            &mut detector,
            &clock,
            beat,
            None,
            true,
            PauseReasons::default(),
        );
        let mut stalled = false;
        for _ in 0..12 {
            clock.advance(500);
            if let Sample::Stall(_) = observe(
                &mut detector,
                &clock,
                beat,
                None,
                true,
                PauseReasons::default(),
            ) {
                stalled = true;
                break;
            }
        }
        assert!(stalled);
        clock.advance(500);
        let recovered_beat = (clock.mono_ms(), clock.wall_ms());
        match observe(
            &mut detector,
            &clock,
            recovered_beat,
            None,
            true,
            PauseReasons::default(),
        ) {
            Sample::Recovered(stall) => {
                assert!(stall.recovered);
                let notice = stall.notice(Some(Path::new("~/Library/Logs/ProWorship/stall-1.log")));
                assert!(notice.contains("responding again"), "{notice}");
                assert!(notice.contains("audience windows: 1"), "{notice}");
            }
            other => panic!("expected recovery, got {other:?}"),
        }
        clock.advance(500);
        assert_eq!(
            observe(
                &mut detector,
                &clock,
                recovered_beat,
                None,
                true,
                PauseReasons::default()
            ),
            Sample::Quiet
        );
    }

    #[test]
    fn stall_report_has_no_home_path_or_secret_fields() {
        let stall = Stall {
            duration: Duration::from_secs(7),
            live: "audience windows: 2; stage windows: 1; visuals playing: yes".into(),
            activity: "drawing the control window".into(),
            recovered: false,
        };
        let text = stall.report_text();
        assert!(text.contains("about 7.0 seconds"), "{text}");
        assert!(text.contains("audience windows: 2"), "{text}");
        assert!(text.contains("drawing the control window"), "{text}");
        assert!(!text.contains("api_key"), "{text}");
        assert!(!text.contains("Bearer "), "{text}");
        let redacted = crate::crash_log::redact_home(
            &format!("/Users/example-operator/Library/Logs/ProWorship {text}"),
            Some("/Users/example-operator"),
        );
        assert!(!redacted.contains("/Users/example-operator"), "{redacted}");
    }

    #[test]
    fn launch_notice_reads_an_unrecovered_stall_once() {
        let dir = std::env::temp_dir().join(format!("canticle-stall-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let stall = Stall {
            duration: Duration::from_secs(9),
            live: "audience windows: 1".into(),
            activity: "drawing the control window".into(),
            recovered: false,
        };
        std::fs::write(dir.join("stall-42.log"), stall.report_text()).unwrap();
        let notice = take_launch_notice(&dir).expect("unrecovered stall");
        assert!(notice.contains("did not recover"), "{notice}");
        assert!(take_launch_notice(&dir).is_none(), "shown once");
        let recovered = Stall {
            recovered: true,
            ..stall
        };
        std::thread::sleep(Duration::from_millis(2));
        std::fs::write(dir.join("stall-43.log"), recovered.report_text()).unwrap();
        assert!(
            take_launch_notice(&dir).is_none(),
            "a recovered stall was already shown in-session"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hidden_control_window_is_minimized_or_covered() {
        assert!(!control_window_hidden(None, None));
        assert!(!control_window_hidden(Some(false), Some(false)));
        assert!(control_window_hidden(Some(true), Some(false)));
        assert!(control_window_hidden(Some(false), Some(true)));
        assert!(control_window_hidden(Some(true), None));
    }

    #[test]
    fn hidden_window_without_ui_frames_does_not_stall() {
        // eframe skips `ui` while the control window is hidden, so only logic
        // heartbeats. Those beats record the hidden pause.
        let clock = FakeClock::new();
        let mut detector = detector();
        let mut beat = (clock.mono_ms(), clock.wall_ms());
        observe(
            &mut detector,
            &clock,
            beat,
            None,
            true,
            PauseReasons::default(),
        );
        let hidden = PauseReasons {
            minimized: true,
            ..PauseReasons::default()
        };
        for _ in 0..16 {
            clock.advance(500);
            beat = (clock.mono_ms(), clock.wall_ms());
            let sample = observe(&mut detector, &clock, beat, None, true, hidden);
            assert_eq!(sample, Sample::SleepOrPause);
        }
        // Window shown again: timing restarts, so a stale pre-hide beat is not a stall.
        clock.advance(500);
        assert_eq!(
            observe(
                &mut detector,
                &clock,
                beat,
                None,
                true,
                PauseReasons::default()
            ),
            Sample::Quiet
        );
        // If logic and ui stay silent after the window is shown, that is a stall.
        let shown_at = clock.mono_ms();
        for _ in 0..12 {
            clock.advance(500);
            let sample = observe(
                &mut detector,
                &clock,
                beat,
                None,
                true,
                PauseReasons::default(),
            );
            if clock.mono_ms() - shown_at < 5_000 {
                assert_eq!(sample, Sample::Quiet);
            } else {
                assert!(matches!(sample, Sample::Stall(_)), "{sample:?}");
                return;
            }
        }
        panic!("stall after a hidden window was shown again was not detected");
    }

    #[test]
    fn covered_idle_window_without_outputs_does_not_stall() {
        let clock = FakeClock::new();
        let mut detector = detector();
        let beat = (clock.mono_ms(), clock.wall_ms());
        observe(
            &mut detector,
            &clock,
            beat,
            None,
            false,
            PauseReasons::default(),
        );
        let hidden = PauseReasons {
            minimized: true,
            ..PauseReasons::default()
        };
        for _ in 0..16 {
            clock.advance(500);
            // Heartbeat may go stale if logic is throttled; hidden still pauses.
            let sample = observe(&mut detector, &clock, beat, None, false, hidden);
            assert_eq!(sample, Sample::SleepOrPause);
        }
        clock.advance(500);
        assert_eq!(
            observe(
                &mut detector,
                &clock,
                beat,
                None,
                false,
                PauseReasons::default()
            ),
            Sample::Quiet
        );
    }

    #[test]
    fn file_dialog_on_ui_thread_does_not_count_as_stall_when_it_closes() {
        let clock = FakeClock::new();
        let mut detector = detector();
        let started = clock.mono_ms();
        let beat = (started, clock.wall_ms());
        observe(
            &mut detector,
            &clock,
            beat,
            Some(started),
            true,
            PauseReasons::default(),
        );
        let dialog = PauseReasons {
            file_dialog: true,
            ..PauseReasons::default()
        };
        // Native picker blocks the UI thread for 30 s while the frame stays open.
        for _ in 0..60 {
            clock.advance(500);
            let sample = observe(&mut detector, &clock, beat, Some(started), true, dialog);
            assert_eq!(sample, Sample::SleepOrPause);
        }
        // Dialog closed; the same frame is still finishing.
        clock.advance(500);
        assert_eq!(
            observe(
                &mut detector,
                &clock,
                beat,
                Some(started),
                true,
                PauseReasons::default()
            ),
            Sample::Quiet,
            "the 30 s dialog must not be counted as a stall"
        );
        // Frame completes promptly after the picker returns.
        clock.advance(100);
        let finished = (clock.mono_ms(), clock.wall_ms());
        assert_eq!(
            observe(
                &mut detector,
                &clock,
                finished,
                None,
                true,
                PauseReasons::default()
            ),
            Sample::Quiet
        );
    }

    #[test]
    fn stall_after_dialog_uses_time_since_the_pause_ended() {
        let clock = FakeClock::new();
        let mut detector = detector();
        let started = clock.mono_ms();
        let beat = (started, clock.wall_ms());
        observe(
            &mut detector,
            &clock,
            beat,
            Some(started),
            false,
            PauseReasons::default(),
        );
        let dialog = PauseReasons {
            file_dialog: true,
            ..PauseReasons::default()
        };
        for _ in 0..60 {
            clock.advance(500);
            observe(&mut detector, &clock, beat, Some(started), false, dialog);
        }
        clock.advance(500);
        assert_eq!(
            observe(
                &mut detector,
                &clock,
                beat,
                Some(started),
                false,
                PauseReasons::default()
            ),
            Sample::Quiet
        );
        let pause_ended = clock.mono_ms();
        for _ in 0..12 {
            clock.advance(500);
            let sample = observe(
                &mut detector,
                &clock,
                beat,
                Some(started),
                false,
                PauseReasons::default(),
            );
            if clock.mono_ms() - pause_ended < 5_000 {
                assert_eq!(sample, Sample::Quiet, "grace after the dialog");
            } else {
                assert!(matches!(sample, Sample::Stall(_)), "{sample:?}");
                return;
            }
        }
        panic!("a frame stuck after the dialog was not detected");
    }

    #[test]
    fn injected_clock_is_deterministic() {
        let clock = FakeClock::new();
        assert_eq!(clock.mono_ms(), 1_000);
        assert_eq!(clock.wall_ms(), 10_000);
        clock.advance(250);
        assert_eq!(clock.mono_ms(), 1_250);
        assert_eq!(clock.wall_ms(), 10_250);
        clock.sleep_wake(5_000);
        assert_eq!(clock.mono_ms(), 1_250);
        assert_eq!(clock.wall_ms(), 15_250);
    }
}

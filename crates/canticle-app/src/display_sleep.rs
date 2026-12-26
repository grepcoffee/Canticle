//! Keep the display awake and the process out of App Nap while an output is open.
//!
//! Audience windows, stage windows (including virtual screens, which stay in those
//! lists), a live Syphon publisher and a running livestream lower-third server all
//! count as outputs. Saved NDI/Syphon/stream toggles alone do not: NDI only sends
//! while an audience output is open. The hold is taken when the first of those
//! opens and released when the last one closes, and again on exit.
//!
//! This module talks to the OS in-process. It does not start a helper such as
//! `caffeinate`. If a helper is ever added, it must be tied to this process
//! (`caffeinate -w <pid>`) so it dies with the app.
//!
//! eframe 0.38 skips [`eframe::App::ui`] while the control window is hidden, so the
//! app drives this from [`eframe::App::logic`], which still runs.
//!
//! Platform calls:
//! - macOS: `NSProcessInfo` activity (`UserInitiated` + idle display sleep disabled).
//!   Those Foundation calls are local and return immediately.
//! - Windows: `SetThreadExecutionState` on the UI thread. The kernel call does not wait.
//!   It does not stop a screensaver the user has already configured.
//! - Linux: a worker thread talks to D-Bus (`ScreenSaver`, then logind). Failures are
//!   ignored. The UI thread only posts the wanted state. While held, the worker
//!   re-acquires if the inhibit service has restarted.

#[cfg(all(unix, not(target_os = "macos")))]
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
#[cfg(all(unix, not(target_os = "macos")))]
use std::thread::{self, JoinHandle};
#[cfg(all(unix, not(target_os = "macos")))]
use std::time::Duration;

/// How often Linux retries a failed inhibit while an output is still open.
#[cfg(all(unix, not(target_os = "macos")))]
const LINUX_RETRY: Duration = Duration::from_secs(2);

#[cfg(any(target_os = "macos", all(unix, not(target_os = "macos"))))]
const REASON: &str = "Canticle is presenting on an output";
#[cfg(all(unix, not(target_os = "macos")))]
const APP_NAME: &str = "Canticle";

/// Which outputs are open right now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct OutputPresence {
    pub audience: bool,
    pub stage: bool,
    pub syphon: bool,
    pub stream: bool,
}

impl OutputPresence {
    pub(crate) fn any_open(self) -> bool {
        self.audience || self.stage || self.syphon || self.stream
    }
}

/// Next OS action after comparing wanted vs held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Idle,
    Acquire,
    Release,
}

/// Wanted/held state for the display-sleep assertion.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Hold {
    wanted: bool,
    held: bool,
}

impl Hold {
    pub(crate) fn set_wanted(&mut self, wanted: bool) -> Step {
        self.wanted = wanted;
        self.pending()
    }

    pub(crate) fn pending(&self) -> Step {
        match (self.wanted, self.held) {
            (true, false) => Step::Acquire,
            (false, true) => Step::Release,
            _ => Step::Idle,
        }
    }

    pub(crate) fn note_acquire_result(&mut self, ok: bool) {
        if ok {
            self.held = true;
        }
    }

    pub(crate) fn note_released(&mut self) {
        self.held = false;
    }

    #[cfg(any(test, all(unix, not(target_os = "macos"))))]
    pub(crate) fn held(self) -> bool {
        self.held
    }

    pub(crate) fn exit(&mut self) -> Step {
        self.set_wanted(false)
    }
}

/// Drive a backend from [`Hold`]. Tests inject a fake backend.
pub(crate) fn apply_step(hold: &mut Hold, step: Step, backend: &mut impl SleepBackend) {
    match step {
        Step::Idle => {}
        Step::Acquire => {
            let ok = backend.acquire();
            hold.note_acquire_result(ok);
        }
        Step::Release => {
            backend.release();
            hold.note_released();
        }
    }
}

pub(crate) trait SleepBackend {
    fn acquire(&mut self) -> bool;
    fn release(&mut self);
}

/// Process-wide hold used by the running app.
pub(crate) struct DisplaySleep {
    inner: Inner,
}

enum Inner {
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    Direct { hold: Hold, backend: OsBackend },
    #[cfg(all(unix, not(target_os = "macos")))]
    Linux {
        wanted: bool,
        tx: Option<Sender<LinuxMsg>>,
        worker: Option<JoinHandle<()>>,
    },
}

#[cfg(all(unix, not(target_os = "macos")))]
enum LinuxMsg {
    Wanted(bool),
    Stop,
}

impl Default for DisplaySleep {
    fn default() -> Self {
        Self::new()
    }
}

impl DisplaySleep {
    pub(crate) fn new() -> Self {
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            Self {
                inner: Inner::Linux {
                    wanted: false,
                    tx: None,
                    worker: None,
                },
            }
        }
        #[cfg(not(all(unix, not(target_os = "macos"))))]
        {
            Self {
                inner: Inner::Direct {
                    hold: Hold::default(),
                    backend: OsBackend::default(),
                },
            }
        }
    }

    /// Match the assertion to whether any output is open. Never blocks the UI thread.
    pub(crate) fn set_wanted(&mut self, wanted: bool) {
        match &mut self.inner {
            #[cfg(not(all(unix, not(target_os = "macos"))))]
            Inner::Direct { hold, backend } => {
                let step = hold.set_wanted(wanted);
                apply_step(hold, step, backend);
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            Inner::Linux {
                wanted: current,
                tx,
                worker,
            } => {
                if *current == wanted && tx.is_some() {
                    return;
                }
                *current = wanted;
                if tx.is_none() {
                    if !wanted {
                        return;
                    }
                    start_linux_worker(tx, worker);
                }
                if let Some(tx) = tx {
                    let _ = tx.send(LinuxMsg::Wanted(wanted));
                }
            }
        }
    }

    /// Drop the assertion if it is still held. Called on exit.
    pub(crate) fn release(&mut self) {
        match &mut self.inner {
            #[cfg(not(all(unix, not(target_os = "macos"))))]
            Inner::Direct { hold, backend } => {
                let step = hold.exit();
                apply_step(hold, step, backend);
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            Inner::Linux { wanted, tx, worker } => {
                *wanted = false;
                if let Some(tx) = tx.take() {
                    let _ = tx.send(LinuxMsg::Stop);
                }
                // Do not join: a stuck D-Bus call must not freeze quit.
                let _ = worker.take();
            }
        }
    }
}

impl Drop for DisplaySleep {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn start_linux_worker(tx: &mut Option<Sender<LinuxMsg>>, worker: &mut Option<JoinHandle<()>>) {
    let (sender, rx) = mpsc::channel();
    match thread::Builder::new()
        .name("canticle-display-sleep".into())
        .spawn(move || linux_worker(rx))
    {
        Ok(handle) => {
            *tx = Some(sender);
            *worker = Some(handle);
        }
        Err(_) => {
            // Best effort: without a worker the display may sleep, and the UI stays up.
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn linux_worker(rx: mpsc::Receiver<LinuxMsg>) {
    let mut hold = Hold::default();
    let mut backend = OsBackend::default();
    loop {
        match rx.recv_timeout(LINUX_RETRY) {
            Ok(LinuxMsg::Wanted(wanted)) => {
                let step = hold.set_wanted(wanted);
                apply_step(&mut hold, step, &mut backend);
            }
            Ok(LinuxMsg::Stop) | Err(RecvTimeoutError::Disconnected) => {
                let step = hold.exit();
                apply_step(&mut hold, step, &mut backend);
                break;
            }
            Err(RecvTimeoutError::Timeout) => {
                backend.refresh_linux_hold(&mut hold);
                let step = hold.pending();
                apply_step(&mut hold, step, &mut backend);
            }
        }
    }
}

#[derive(Default)]
struct OsBackend {
    #[cfg(target_os = "macos")]
    activity: Option<MacActivity>,
    #[cfg(all(unix, not(target_os = "macos")))]
    linux: Option<LinuxHold>,
}

impl SleepBackend for OsBackend {
    fn acquire(&mut self) -> bool {
        #[cfg(target_os = "macos")]
        {
            if self.activity.is_some() {
                return true;
            }
            self.activity = Some(MacActivity::begin());
            true
        }
        #[cfg(windows)]
        {
            windows_set_execution_state(true)
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            if self.linux.is_some() {
                return true;
            }
            self.linux = LinuxHold::acquire();
            self.linux.is_some()
        }
        #[cfg(not(any(target_os = "macos", windows, all(unix, not(target_os = "macos")))))]
        {
            false
        }
    }

    fn release(&mut self) {
        #[cfg(target_os = "macos")]
        {
            if let Some(activity) = self.activity.take() {
                activity.end();
            }
        }
        #[cfg(windows)]
        {
            let _ = windows_set_execution_state(false);
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            if let Some(hold) = self.linux.take() {
                hold.release();
            }
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
impl OsBackend {
    /// If a Linux inhibit service restarted, drop the stale hold so the next
    /// pending step acquires again. Cheap: one local D-Bus round trip.
    fn refresh_linux_hold(&mut self, hold: &mut Hold) {
        if hold.held() && self.linux.as_mut().is_some_and(|linux| !linux.refresh()) {
            self.linux = None;
            hold.note_released();
        }
    }
}

#[cfg(windows)]
fn windows_set_execution_state(keep_awake: bool) -> bool {
    use windows_sys::Win32::System::Power::{
        SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
    };
    let flags = if keep_awake {
        ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED
    } else {
        ES_CONTINUOUS
    };
    unsafe { SetThreadExecutionState(flags) != 0 }
}

#[cfg(target_os = "macos")]
struct MacActivity {
    token:
        objc2::rc::Retained<objc2::runtime::ProtocolObject<dyn objc2_foundation::NSObjectProtocol>>,
}

#[cfg(target_os = "macos")]
impl MacActivity {
    fn begin() -> Self {
        use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
        let info = NSProcessInfo::processInfo();
        let options =
            NSActivityOptions::UserInitiated | NSActivityOptions::IdleDisplaySleepDisabled;
        let reason = NSString::from_str(REASON);
        let token = info.beginActivityWithOptions_reason(options, &reason);
        Self { token }
    }

    fn end(self) {
        use objc2_foundation::NSProcessInfo;
        let info = NSProcessInfo::processInfo();
        unsafe { info.endActivity(&self.token) };
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
enum LinuxHold {
    ScreenSaver {
        conn: zbus::blocking::Connection,
        cookie: u32,
    },
    Login1 {
        _fd: zbus::zvariant::OwnedFd,
    },
}

#[cfg(all(unix, not(target_os = "macos")))]
impl LinuxHold {
    fn acquire() -> Option<Self> {
        Self::screensaver().or_else(Self::login1)
    }

    fn screensaver() -> Option<Self> {
        let conn = zbus::blocking::Connection::session().ok()?;
        for path in ["/org/freedesktop/ScreenSaver", "/ScreenSaver"] {
            let Ok(proxy) = zbus::blocking::Proxy::new(
                &conn,
                "org.freedesktop.ScreenSaver",
                path,
                "org.freedesktop.ScreenSaver",
            ) else {
                continue;
            };
            if let Ok(cookie) = proxy.call("Inhibit", &(APP_NAME, REASON)) {
                return Some(Self::ScreenSaver { conn, cookie });
            }
        }
        None
    }

    fn login1() -> Option<Self> {
        let conn = zbus::blocking::Connection::system().ok()?;
        let proxy = zbus::blocking::Proxy::new(
            &conn,
            "org.freedesktop.login1",
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
        )
        .ok()?;
        let fd = proxy
            .call("Inhibit", &("idle:sleep", APP_NAME, REASON, "block"))
            .ok()?;
        Some(Self::Login1 { _fd: fd })
    }

    fn release(self) {
        match self {
            Self::ScreenSaver { conn, cookie } => {
                for path in ["/org/freedesktop/ScreenSaver", "/ScreenSaver"] {
                    if let Ok(proxy) = zbus::blocking::Proxy::new(
                        &conn,
                        "org.freedesktop.ScreenSaver",
                        path,
                        "org.freedesktop.ScreenSaver",
                    ) {
                        let _: Result<(), _> = proxy.call("UnInhibit", &cookie);
                    }
                }
            }
            Self::Login1 { .. } => {
                // Dropping the fd releases the logind inhibit.
            }
        }
    }

    /// Re-Inhibit after a service restart. Returns false when the hold is gone.
    fn refresh(&mut self) -> bool {
        match self {
            Self::ScreenSaver { conn, cookie } => {
                for path in ["/org/freedesktop/ScreenSaver", "/ScreenSaver"] {
                    let Ok(proxy) = zbus::blocking::Proxy::new(
                        conn,
                        "org.freedesktop.ScreenSaver",
                        path,
                        "org.freedesktop.ScreenSaver",
                    ) else {
                        continue;
                    };
                    if let Ok(new_cookie) = proxy.call("Inhibit", &(APP_NAME, REASON)) {
                        let _: Result<(), _> = proxy.call("UnInhibit", &*cookie);
                        *cookie = new_cookie;
                        return true;
                    }
                }
                false
            }
            Self::Login1 { _fd } => {
                if let Some(Self::Login1 { _fd: new_fd }) = Self::login1() {
                    *_fd = new_fd;
                    true
                } else {
                    false
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Default)]
    struct FakeBackend {
        acquires: u32,
        releases: u32,
        fail_acquire: bool,
        held: bool,
    }

    impl SleepBackend for FakeBackend {
        fn acquire(&mut self) -> bool {
            self.acquires += 1;
            if self.fail_acquire {
                return false;
            }
            self.held = true;
            true
        }

        fn release(&mut self) {
            self.releases += 1;
            self.held = false;
        }
    }

    fn sync(hold: &mut Hold, backend: &mut FakeBackend, wanted: bool) {
        let step = hold.set_wanted(wanted);
        apply_step(hold, step, backend);
    }

    #[test]
    fn no_output_means_nothing_is_open() {
        assert!(!OutputPresence::default().any_open());
    }

    #[test]
    fn each_output_kind_counts_as_open() {
        let kinds = [
            OutputPresence {
                audience: true,
                ..Default::default()
            },
            OutputPresence {
                stage: true,
                ..Default::default()
            },
            OutputPresence {
                syphon: true,
                ..Default::default()
            },
            OutputPresence {
                stream: true,
                ..Default::default()
            },
        ];
        for presence in kinds {
            assert!(presence.any_open(), "{presence:?}");
        }
    }

    #[test]
    fn closing_one_output_while_another_stays_open_keeps_the_hold() {
        let mut presence = OutputPresence {
            audience: true,
            stage: true,
            ..Default::default()
        };
        assert!(presence.any_open());
        presence.audience = false;
        assert!(presence.any_open());
        presence.stage = false;
        assert!(!presence.any_open());
    }

    #[test]
    fn syphon_or_stream_alone_keeps_the_hold_until_closed() {
        for mut presence in [
            OutputPresence {
                syphon: true,
                ..Default::default()
            },
            OutputPresence {
                stream: true,
                ..Default::default()
            },
        ] {
            let mut hold = Hold::default();
            let mut backend = FakeBackend::default();
            sync(&mut hold, &mut backend, presence.any_open());
            assert!(hold.held(), "{presence:?}");
            let opened = presence;
            presence = OutputPresence::default();
            sync(&mut hold, &mut backend, presence.any_open());
            assert!(!hold.held(), "closing {opened:?} must release");
            assert_eq!(backend.releases, 1);
        }
    }

    #[test]
    fn first_open_acquires_once() {
        let mut hold = Hold::default();
        let mut backend = FakeBackend::default();
        sync(&mut hold, &mut backend, true);
        assert!(hold.held());
        assert_eq!(backend.acquires, 1);
        assert_eq!(backend.releases, 0);
        sync(&mut hold, &mut backend, true);
        assert_eq!(backend.acquires, 1, "already held");
        assert!(backend.held);
    }

    #[test]
    fn last_close_releases() {
        let mut hold = Hold::default();
        let mut backend = FakeBackend::default();
        sync(&mut hold, &mut backend, true);
        sync(&mut hold, &mut backend, false);
        assert!(!hold.held());
        assert_eq!(backend.releases, 1);
        assert!(!backend.held);
        sync(&mut hold, &mut backend, false);
        assert_eq!(backend.releases, 1, "already released");
    }

    #[test]
    fn reopen_after_close_acquires_again() {
        let mut hold = Hold::default();
        let mut backend = FakeBackend::default();
        sync(&mut hold, &mut backend, true);
        sync(&mut hold, &mut backend, false);
        sync(&mut hold, &mut backend, true);
        assert!(hold.held());
        assert_eq!(backend.acquires, 2);
        assert_eq!(backend.releases, 1);
    }

    #[test]
    fn failed_acquire_retries_while_outputs_stay_open() {
        let mut hold = Hold::default();
        let mut backend = FakeBackend {
            fail_acquire: true,
            ..Default::default()
        };
        sync(&mut hold, &mut backend, true);
        assert!(!hold.held());
        assert_eq!(backend.acquires, 1);
        backend.fail_acquire = false;
        sync(&mut hold, &mut backend, true);
        assert!(hold.held());
        assert_eq!(backend.acquires, 2);
    }

    #[test]
    fn failed_acquire_then_close_does_not_release() {
        let mut hold = Hold::default();
        let mut backend = FakeBackend {
            fail_acquire: true,
            ..Default::default()
        };
        sync(&mut hold, &mut backend, true);
        sync(&mut hold, &mut backend, false);
        assert!(!hold.held());
        assert_eq!(backend.releases, 0);
    }

    #[test]
    fn exit_releases_a_held_assertion() {
        let mut hold = Hold::default();
        let mut backend = FakeBackend::default();
        sync(&mut hold, &mut backend, true);
        let step = hold.exit();
        apply_step(&mut hold, step, &mut backend);
        assert!(!hold.held());
        assert_eq!(backend.releases, 1);
        let step = hold.exit();
        apply_step(&mut hold, step, &mut backend);
        assert_eq!(backend.releases, 1);
    }

    #[test]
    fn idle_app_never_touches_the_backend() {
        let mut hold = Hold::default();
        let mut backend = FakeBackend::default();
        sync(&mut hold, &mut backend, false);
        let step = hold.exit();
        apply_step(&mut hold, step, &mut backend);
        assert_eq!(backend.acquires, 0);
        assert_eq!(backend.releases, 0);
    }

    #[test]
    fn shared_fake_backend_records_the_same_sequence() {
        // Drive the same public helpers the app uses, without OS calls.
        let log = Rc::new(RefCell::new(Vec::new()));
        struct Rec(Rc<RefCell<Vec<&'static str>>>);
        impl SleepBackend for Rec {
            fn acquire(&mut self) -> bool {
                self.0.borrow_mut().push("acquire");
                true
            }
            fn release(&mut self) {
                self.0.borrow_mut().push("release");
            }
        }
        let mut hold = Hold::default();
        let mut backend = Rec(log.clone());
        let step = hold.set_wanted(true);
        apply_step(&mut hold, step, &mut backend);
        let step = hold.set_wanted(true);
        apply_step(&mut hold, step, &mut backend);
        let step = hold.set_wanted(false);
        apply_step(&mut hold, step, &mut backend);
        let step = hold.exit();
        apply_step(&mut hold, step, &mut backend);
        assert_eq!(&*log.borrow(), &["acquire", "release"]);
    }
}

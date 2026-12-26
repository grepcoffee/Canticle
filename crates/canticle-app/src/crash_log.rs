//! Crash reports. A panic anywhere in Canticle writes a report (what happened, where,
//! a backtrace, the version) to `~/Library/Logs/ProWorship/`, and the next launch says
//! where the report is so it can be sent along with a bug report. Nothing leaves the Mac.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// `--sample` writes crash and stall reports here instead of the real log folder.
static SAMPLE_CRASH_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Where crash reports go: `~/Library/Logs/ProWorship` on macOS (Console.app shows it
/// too), `Logs` inside the data folder elsewhere. Sample sessions use the throwaway
/// library's `Logs` folder so they neither consume nor write the operator's reports.
pub(crate) fn crash_dir() -> Option<PathBuf> {
    if let Some(dir) = SAMPLE_CRASH_DIR
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
    {
        return Some(dir);
    }
    default_crash_dir()
}

fn default_crash_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        canticle_store::paths::home_dir().map(|home| home.join("Library/Logs/ProWorship"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        canticle_store::paths::default_config_dir()
            .ok()
            .map(|dir| dir.join("Logs"))
    }
}

/// Keep sample-session crash and stall reports inside `config_dir`.
pub(crate) fn redirect_sample_crash_dir(config_dir: &Path) {
    *SAMPLE_CRASH_DIR
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(config_dir.join("Logs"));
}

/// Install the panic hook. The default hook still runs afterwards (stderr output).
/// Looks up [`crash_dir`] at panic time so `--sample` can redirect after parse.
pub(crate) fn install() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(dir) = crash_dir() {
            let _ = write_report(&dir, &report(info));
        }
        default_hook(info);
    }));
}

/// Replace the operator's home folder path with `~` so crash reports can be shared.
pub(crate) fn redact_home(text: &str, home: Option<&str>) -> String {
    let Some(home) = home.filter(|h| !h.is_empty() && *h != "/") else {
        return text.to_owned();
    };
    text.replace(home, "~")
}

fn report(info: &std::panic::PanicHookInfo<'_>) -> String {
    let message = info
        .payload()
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| info.payload().downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(no message)".into());
    let location = info
        .location()
        .map(|l| format!("{}:{}", l.file(), l.line()))
        .unwrap_or_else(|| "unknown".into());
    let thread = std::thread::current()
        .name()
        .unwrap_or("unnamed")
        .to_string();
    let backtrace = std::backtrace::Backtrace::force_capture();
    let raw = format!(
        "Canticle {version} crashed\n\nWhat happened: {message}\nWhere: {location}\nThread: {thread}\nSystem: {os} {arch}\n\nBacktrace:\n{backtrace}\n",
        version = env!("CARGO_PKG_VERSION"),
        os = std::env::consts::OS,
        arch = std::env::consts::ARCH,
    );
    let home = canticle_store::paths::home_dir().map(|home| home.to_string_lossy().into_owned());
    redact_home(&raw, home.as_deref())
}

fn write_report(dir: &Path, text: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = dir.join(format!("crash-{stamp}.log"));
    std::fs::write(&path, text)?;
    Ok(path)
}

/// A report not shown yet. `fatal` when the panic was on the main thread (the app
/// closed); a background thread's panic is survived (e.g. an import worker).
pub(crate) struct NewReport {
    pub path: PathBuf,
    pub fatal: bool,
}

/// The newest crash report written since the last launch, if any. Each report is
/// reported once: a `last-seen` marker remembers the newest one already shown.
pub(crate) fn take_new_report(dir: &Path) -> Option<NewReport> {
    let newest = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("crash-") && n.ends_with(".log"))
        })
        .max_by_key(|p| stamp_of(p))?;
    let marker = dir.join("last-seen");
    let seen = std::fs::read_to_string(&marker)
        .ok()
        .and_then(|s| s.trim().parse::<u128>().ok())
        .unwrap_or(0);
    let stamp = stamp_of(&newest);
    if stamp <= seen {
        return None;
    }
    let _ = std::fs::write(&marker, stamp.to_string());
    let fatal = std::fs::read_to_string(&newest)
        .is_ok_and(|text| text.lines().any(|l| l == "Thread: main"));
    Some(NewReport {
        path: newest,
        fatal,
    })
}

fn stamp_of(path: &Path) -> u128 {
    path.file_stem()
        .and_then(|s| s.to_str())
        .and_then(|s| s.strip_prefix("crash-"))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_report_is_announced_once() {
        let dir = std::env::temp_dir().join(format!("canticle-crash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(take_new_report(&dir).is_none(), "no folder yet");
        let first = write_report(&dir, "Thread: worker").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let second = write_report(&dir, "What happened: x\nThread: main\n").unwrap();
        assert_ne!(first, second);
        let report = take_new_report(&dir).unwrap();
        assert_eq!(report.path, second);
        assert!(report.fatal);
        assert!(take_new_report(&dir).is_none(), "shown once");
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        assert!(take_new_report(&dir).is_none(), "other files are ignored");
        std::thread::sleep(std::time::Duration::from_millis(2));
        write_report(&dir, "Thread: import").unwrap();
        assert!(
            !take_new_report(&dir).unwrap().fatal,
            "a background thread's panic is not a crash"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sample_crash_dir_stays_inside_the_throwaway_library() {
        struct Restore;
        impl Drop for Restore {
            fn drop(&mut self) {
                *SAMPLE_CRASH_DIR
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
            }
        }
        let dir =
            std::env::temp_dir().join(format!("canticle-sample-crash-{}", std::process::id()));
        let _restore = Restore;
        redirect_sample_crash_dir(&dir);
        assert_eq!(crash_dir().as_deref(), Some(dir.join("Logs").as_path()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn crash_reports_hide_the_home_folder() {
        let home = "/Users/example-operator";
        let text = format!("{home}/Library/Logs/ProWorship/crash.log and {home}/src/main.rs");
        let redacted = redact_home(&text, Some(home));
        assert!(!redacted.contains(home), "{redacted}");
        assert!(redacted.contains("~/Library/Logs/ProWorship/crash.log"));
        assert!(redacted.contains("~/src/main.rs"));
        assert_eq!(redact_home(home, Some("/")), home);
        assert_eq!(redact_home(home, Some("")), home);
        assert_eq!(redact_home(home, None), home);
    }

    #[test]
    fn a_panic_writes_a_report() {
        use std::sync::{Arc, Mutex};
        let dir = std::env::temp_dir().join(format!("canticle-crash-hook-{}", std::process::id()));
        let written: Arc<Mutex<Option<PathBuf>>> = Arc::default();
        let previous: Arc<dyn Fn(&std::panic::PanicHookInfo<'_>) + Send + Sync> =
            Arc::from(std::panic::take_hook());
        let (hook_dir, hook_written, hook_previous) =
            (dir.clone(), written.clone(), previous.clone());
        // Only this test's thread is reported here; other tests' panics go to the usual hook.
        std::panic::set_hook(Box::new(move |info| {
            if std::thread::current().name() == Some("crash-log-test") {
                *hook_written.lock().unwrap() = write_report(&hook_dir, &report(info)).ok();
            } else {
                hook_previous(info);
            }
        }));
        let _ = std::thread::Builder::new()
            .name("crash-log-test".into())
            .spawn(|| panic!("atlas is full"))
            .unwrap()
            .join();
        let _ = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| previous(info)));
        let path = written.lock().unwrap().clone().expect("report written");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("atlas is full")
                && text.contains("Thread: crash-log-test")
                && text.contains(env!("CARGO_PKG_VERSION")),
            "{text}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

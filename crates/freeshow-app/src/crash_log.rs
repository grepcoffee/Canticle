//! Crash reports. A panic anywhere in ProWorship writes a report (what happened, where,
//! a backtrace, the version) to `~/Library/Logs/ProWorship/`, and the next launch says
//! where the report is so it can be sent along with a bug report. Nothing leaves the Mac.

use std::path::{Path, PathBuf};

/// Where crash reports go: `~/Library/Logs/ProWorship` (Console.app shows it too).
pub(crate) fn crash_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Logs/ProWorship"))
}

/// Install the panic hook. The default hook still runs afterwards (stderr output).
pub(crate) fn install() {
    let Some(dir) = crash_dir() else { return };
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = write_report(&dir, &report(info));
        default_hook(info);
    }));
}

fn report(info: &std::panic::PanicHookInfo<'_>) -> String {
    let message = info.payload().downcast_ref::<&str>().map(|s| (*s).to_string())
        .or_else(|| info.payload().downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(no message)".into());
    let location = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_else(|| "unknown".into());
    let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
    let backtrace = std::backtrace::Backtrace::force_capture();
    format!(
        "ProWorship {version} crashed\n\nWhat happened: {message}\nWhere: {location}\nThread: {thread}\nSystem: {os} {arch}\n\nBacktrace:\n{backtrace}\n",
        version = env!("CARGO_PKG_VERSION"),
        os = std::env::consts::OS,
        arch = std::env::consts::ARCH,
    )
}

fn write_report(dir: &Path, text: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let path = dir.join(format!("crash-{stamp}.log"));
    std::fs::write(&path, text)?;
    Ok(path)
}

/// The newest crash report written since the last launch, if any. Each report is
/// reported once: a `last-seen` marker remembers the newest one already shown.
pub(crate) fn take_new_report(dir: &Path) -> Option<PathBuf> {
    let newest = std::fs::read_dir(dir).ok()?.flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("crash-") && n.ends_with(".log")))
        .max_by_key(|p| stamp_of(p))?;
    let marker = dir.join("last-seen");
    let seen = std::fs::read_to_string(&marker).ok().and_then(|s| s.trim().parse::<u128>().ok()).unwrap_or(0);
    let stamp = stamp_of(&newest);
    if stamp <= seen { return None }
    let _ = std::fs::write(&marker, stamp.to_string());
    Some(newest)
}

fn stamp_of(path: &Path) -> u128 {
    path.file_stem().and_then(|s| s.to_str()).and_then(|s| s.strip_prefix("crash-")).and_then(|s| s.parse().ok()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_report_is_announced_once() {
        let dir = std::env::temp_dir().join(format!("proworship-crash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(take_new_report(&dir).is_none(), "no folder yet");
        let first = write_report(&dir, "first").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let second = write_report(&dir, "second").unwrap();
        assert_ne!(first, second);
        assert_eq!(take_new_report(&dir).as_deref(), Some(second.as_path()));
        assert!(take_new_report(&dir).is_none(), "shown once");
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        assert!(take_new_report(&dir).is_none(), "other files are ignored");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_panic_writes_a_report() {
        let dir = std::env::temp_dir().join(format!("proworship-crash-hook-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let hook_dir = dir.clone();
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| { let _ = write_report(&hook_dir, &report(info)); }));
        let _ = std::thread::Builder::new().name("render".into()).spawn(|| panic!("atlas is full")).unwrap().join();
        std::panic::set_hook(previous);
        let path = take_new_report(&dir).expect("report written");
        let text = std::fs::read_to_string(path).unwrap();
        assert!(text.contains("atlas is full") && text.contains("Thread: render") && text.contains(env!("CARGO_PKG_VERSION")), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

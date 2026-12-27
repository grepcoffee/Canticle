//! Local flight recorder of live operator actions.
//!
//! Cue, next, previous and clear are written as typed events with no lyrics,
//! titles, paths or secrets. Writes run on a background thread so the UI never
//! waits on disk. The log stays on this computer and is never uploaded.
//! `--sample` sessions write inside the throwaway library.

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::Mutex;
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;

/// Current log file. The previous rotation is [`PREV_NAME`].
pub(crate) const LOG_NAME: &str = "flight.log";
/// Older half of the bounded pair.
pub(crate) const PREV_NAME: &str = "flight.prev.log";
/// Each of the two files stays at or under this size.
const MAX_BYTES: u64 = 256 * 1024;
/// UI-thread queue. A full queue drops the newest event rather than blocking.
const CHANNEL_CAP: usize = 256;
const FLUSH_WAIT: Duration = Duration::from_secs(2);

/// `--sample` writes the flight log here instead of the real log folder.
static SAMPLE_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);
static RECORDER: Mutex<Option<Recorder>> = Mutex::new(None);

/// A live operator action. Variants carry only numbers and enum tags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "e", rename_all = "snake_case")]
pub(crate) enum Event {
    SessionStart,
    SessionEnd,
    Cue { position: u32 },
    Next,
    Previous,
    ClearBackground,
    ClearEffect,
    ClearText,
    ClearLayers,
    ClearAll,
    PresentCued,
    ReturnToPlan,
}

#[derive(Serialize)]
struct Line {
    t: u64,
    #[serde(flatten)]
    event: Event,
}

enum Msg {
    Event(Event),
    Flush(SyncSender<()>),
    Stop,
}

struct Recorder {
    tx: SyncSender<Msg>,
    join: Option<JoinHandle<()>>,
}

/// Where the flight log goes: the same folder as crash reports, or the sample
/// library's `Logs` folder after [`redirect_sample_dir`].
pub(crate) fn log_dir() -> Option<PathBuf> {
    if let Some(dir) = SAMPLE_DIR
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
    {
        return Some(dir);
    }
    crate::crash_log::crash_dir()
}

/// Keep sample-session flight logs inside `config_dir`.
pub(crate) fn redirect_sample_dir(config_dir: &Path) {
    *SAMPLE_DIR
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(config_dir.join("Logs"));
}

/// Start the background writer. Safe to call once after sample redirection.
pub(crate) fn install() {
    let Some(dir) = log_dir() else {
        return;
    };
    let mut slot = RECORDER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if slot.is_some() {
        return;
    }
    *slot = Recorder::start(dir, MAX_BYTES, CHANNEL_CAP, None);
    drop(slot);
    record(Event::SessionStart);
}

/// Queue one event. Returns immediately; a full queue or a stopped recorder drops it.
pub(crate) fn record(event: Event) {
    let slot = RECORDER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(recorder) = slot.as_ref() {
        recorder.record(event);
    }
}

/// Write `session_end`, flush, and stop the worker. Called after the window closes.
pub(crate) fn shutdown() {
    record(Event::SessionEnd);
    let recorder = RECORDER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    if let Some(recorder) = recorder {
        recorder.flush();
        recorder.stop();
    }
}

impl Recorder {
    fn start(
        dir: PathBuf,
        max_bytes: u64,
        cap: usize,
        pause: Option<std::sync::Arc<(Mutex<bool>, std::sync::Condvar)>>,
    ) -> Option<Self> {
        let (tx, rx) = mpsc::sync_channel(cap);
        let join = thread::Builder::new()
            .name("canticle-flight-log".into())
            .spawn(move || writer_loop(dir, max_bytes, rx, pause))
            .ok()?;
        Some(Self {
            tx,
            join: Some(join),
        })
    }

    fn record(&self, event: Event) {
        match self.tx.try_send(Msg::Event(event)) {
            Ok(()) | Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {}
        }
    }

    fn flush(&self) {
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        if self.tx.try_send(Msg::Flush(ack_tx)).is_ok() {
            let _ = ack_rx.recv_timeout(FLUSH_WAIT);
        }
    }

    fn stop(mut self) {
        let _ = self.tx.send(Msg::Stop);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn writer_loop(
    dir: PathBuf,
    max_bytes: u64,
    rx: Receiver<Msg>,
    pause: Option<std::sync::Arc<(Mutex<bool>, std::sync::Condvar)>>,
) {
    let mut file = LogFile::open(&dir, max_bytes);
    loop {
        wait_if_paused(pause.as_ref());
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Msg::Event(event)) => {
                if let Some(log) = file.as_mut() {
                    let _ = log.write_event(event);
                } else {
                    file = LogFile::open(&dir, max_bytes);
                    if let Some(log) = file.as_mut() {
                        let _ = log.write_event(event);
                    }
                }
            }
            Ok(Msg::Flush(ack)) => {
                if let Some(log) = file.as_mut() {
                    let _ = log.flush();
                }
                let _ = ack.send(());
            }
            Ok(Msg::Stop) => {
                if let Some(log) = file.as_mut() {
                    let _ = log.flush();
                }
                break;
            }
            Err(RecvTimeoutError::Timeout) => {
                if let Some(log) = file.as_mut() {
                    let _ = log.flush();
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn wait_if_paused(pause: Option<&std::sync::Arc<(Mutex<bool>, std::sync::Condvar)>>) {
    let Some(pause) = pause else {
        return;
    };
    let (lock, cv) = pause.as_ref();
    let mut blocked = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    while *blocked {
        blocked = cv
            .wait(blocked)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
    }
}

struct LogFile {
    dir: PathBuf,
    max_bytes: u64,
    written: u64,
    writer: BufWriter<File>,
}

impl LogFile {
    fn open(dir: &Path, max_bytes: u64) -> Option<Self> {
        std::fs::create_dir_all(dir).ok()?;
        let path = dir.join(LOG_NAME);
        let written = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .ok()?;
        Some(Self {
            dir: dir.to_path_buf(),
            max_bytes,
            written,
            writer: BufWriter::new(file),
        })
    }

    fn write_event(&mut self, event: Event) -> std::io::Result<()> {
        let line = encode_line(now_ms(), event)?;
        let extra = u64::try_from(line.len()).unwrap_or(u64::MAX);
        if self.written > 0 && self.written.saturating_add(extra) > self.max_bytes {
            self.rotate()?;
        }
        self.writer.write_all(line.as_bytes())?;
        self.written = self.written.saturating_add(extra);
        Ok(())
    }

    fn rotate(&mut self) -> std::io::Result<()> {
        self.writer.flush()?;
        let current = self.dir.join(LOG_NAME);
        let prev = self.dir.join(PREV_NAME);
        let _ = std::fs::remove_file(&prev);
        std::fs::rename(&current, &prev)?;
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&current)?;
        self.writer = BufWriter::new(file);
        self.written = 0;
        Ok(())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.writer.flush()
    }
}

fn encode_line(t: u64, event: Event) -> std::io::Result<String> {
    let mut line = serde_json::to_string(&Line { t, event })
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    line.push('\n');
    Ok(line)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Test helper: every JSON key an event line may contain.
#[cfg(test)]
fn allowed_keys() -> &'static [&'static str] {
    &["t", "e", "position"]
}

#[cfg(test)]
fn parse_events(text: &str) -> Vec<serde_json::Value> {
    text.lines()
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_str(line).expect(line))
        .collect()
}

#[cfg(test)]
static TEST_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    use std::time::Instant;

    static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            let n = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("canticle-flight-{}-{}", std::process::id(), n));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn start_paused(
        dir: PathBuf,
        cap: usize,
    ) -> (Recorder, Arc<(Mutex<bool>, std::sync::Condvar)>) {
        let pause = Arc::new((Mutex::new(true), std::sync::Condvar::new()));
        let recorder = Recorder::start(dir, MAX_BYTES, cap, Some(pause.clone())).unwrap();
        (recorder, pause)
    }

    fn unpause(pause: &Arc<(Mutex<bool>, std::sync::Condvar)>) {
        let (lock, cv) = pause.as_ref();
        *lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = false;
        cv.notify_all();
    }

    #[test]
    fn encoded_events_have_no_free_form_strings() {
        let events = [
            Event::SessionStart,
            Event::SessionEnd,
            Event::Cue { position: 2 },
            Event::Next,
            Event::Previous,
            Event::ClearBackground,
            Event::ClearEffect,
            Event::ClearText,
            Event::ClearLayers,
            Event::ClearAll,
            Event::PresentCued,
            Event::ReturnToPlan,
        ];
        for event in events {
            let line = encode_line(1_700_000_000_000, event).unwrap();
            let value: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
            let obj = value.as_object().unwrap();
            for key in obj.keys() {
                assert!(
                    allowed_keys().contains(&key.as_str()),
                    "unexpected key {key} in {line}"
                );
            }
            assert!(obj["t"].is_u64(), "{line}");
            let tag = obj["e"].as_str().expect("enum tag");
            assert!(
                tag.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "{tag}"
            );
            if let Some(position) = obj.get("position") {
                assert!(position.is_u64(), "{line}");
            }
            for forbidden in [
                "Amazing", "Grace", "/Users", "Library", "secret", "token", ".show",
            ] {
                assert!(
                    !line.contains(forbidden),
                    "{line} must not contain {forbidden}"
                );
            }
        }
    }

    #[test]
    fn background_writes_land_in_the_log_file() {
        let scratch = Scratch::new();
        let recorder = Recorder::start(scratch.0.clone(), MAX_BYTES, CHANNEL_CAP, None).unwrap();
        recorder.record(Event::Cue { position: 1 });
        recorder.record(Event::Next);
        recorder.record(Event::ClearText);
        recorder.flush();
        recorder.stop();
        let text = std::fs::read_to_string(scratch.0.join(LOG_NAME)).unwrap();
        let events = parse_events(&text);
        assert_eq!(events.len(), 3, "{text}");
        assert_eq!(events[0]["e"], "cue");
        assert_eq!(events[0]["position"], 1);
        assert_eq!(events[1]["e"], "next");
        assert_eq!(events[2]["e"], "clear_text");
    }

    #[test]
    fn record_does_not_wait_for_a_blocked_writer() {
        let scratch = Scratch::new();
        let (recorder, pause) = start_paused(scratch.0.clone(), 2);
        let started = Instant::now();
        for _ in 0..32 {
            recorder.record(Event::Next);
        }
        assert!(
            started.elapsed() < Duration::from_millis(200),
            "recording blocked for {:?}",
            started.elapsed()
        );
        unpause(&pause);
        recorder.flush();
        recorder.stop();
        let text = std::fs::read_to_string(scratch.0.join(LOG_NAME)).unwrap_or_default();
        assert!(
            parse_events(&text).len() <= 2,
            "a full queue drops events instead of blocking: {text}"
        );
    }

    #[test]
    fn the_log_rotates_before_it_exceeds_the_size_bound() {
        let scratch = Scratch::new();
        let line_len = u64::try_from(encode_line(now_ms(), Event::Next).unwrap().len()).unwrap();
        let max_bytes = line_len * 3;
        let recorder = Recorder::start(scratch.0.clone(), max_bytes, CHANNEL_CAP, None).unwrap();
        for _ in 0..8 {
            recorder.record(Event::Next);
        }
        recorder.flush();
        recorder.stop();
        let current = scratch.0.join(LOG_NAME);
        let prev = scratch.0.join(PREV_NAME);
        let current_len = std::fs::metadata(&current).unwrap().len();
        let prev_len = std::fs::metadata(&prev).unwrap().len();
        assert!(current_len <= max_bytes, "{current_len} > {max_bytes}");
        assert!(prev_len <= max_bytes, "{prev_len} > {max_bytes}");
        assert!(prev_len > 0, "rotation kept the previous file");
        let total = parse_events(&std::fs::read_to_string(&current).unwrap()).len()
            + parse_events(&std::fs::read_to_string(&prev).unwrap()).len();
        assert!(total <= 6, "bounded pair kept {total} events");
        assert!(total >= 3, "rotation dropped too much: {total}");
    }

    #[test]
    fn sample_sessions_write_inside_the_sample_folder() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        struct Restore;
        impl Drop for Restore {
            fn drop(&mut self) {
                *SAMPLE_DIR
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
            }
        }
        let scratch = Scratch::new();
        let _restore = Restore;
        redirect_sample_dir(&scratch.0);
        assert_eq!(log_dir().as_deref(), Some(scratch.0.join("Logs").as_path()));
        let recorder = Recorder::start(log_dir().unwrap(), MAX_BYTES, CHANNEL_CAP, None).unwrap();
        recorder.record(Event::Previous);
        recorder.flush();
        recorder.stop();
        let path = scratch.0.join("Logs").join(LOG_NAME);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"e\":\"previous\""), "{text}");
        assert!(
            path.starts_with(&scratch.0),
            "sample log left the throwaway folder: {}",
            path.display()
        );
    }

    #[test]
    fn record_before_install_is_a_no_op() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        record(Event::ClearAll);
        assert!(RECORDER
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_none());
    }

    #[test]
    fn install_and_shutdown_stay_off_the_real_log_folder_when_redirected() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        struct Restore;
        impl Drop for Restore {
            fn drop(&mut self) {
                shutdown();
                *SAMPLE_DIR
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
            }
        }
        let scratch = Scratch::new();
        let _restore = Restore;
        redirect_sample_dir(&scratch.0);
        install();
        record(Event::Cue { position: 0 });
        shutdown();
        let path = scratch.0.join("Logs").join(LOG_NAME);
        let text = std::fs::read_to_string(&path).unwrap();
        let events = parse_events(&text);
        assert!(
            events.iter().any(|event| event["e"] == "session_start"),
            "{text}"
        );
        assert!(events.iter().any(|event| event["e"] == "cue"), "{text}");
        assert!(
            events.iter().any(|event| event["e"] == "session_end"),
            "{text}"
        );
        assert!(
            path.starts_with(&scratch.0),
            "sample install left the throwaway folder: {}",
            path.display()
        );
    }
}

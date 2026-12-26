//! Video decode health: FFmpeg availability, a bounded clip probe, and live decoder
//! status the control window can poll. Audience paint never reads this module.

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Neutral fallback when a live decoder dies before any frame arrived.
/// Dark gray matching the control-window chrome, not a status colour.
pub const FALLBACK_RGBA: [u8; 4] = [0x1c, 0x1c, 0x1e, 255];

/// How long a one-shot clip probe may run before it is killed.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(8);

/// Most FFmpeg children this process will keep alive at once.
pub const MAX_LIVE_DECODERS: usize = 32;

/// Bytes of FFmpeg stderr kept for a failed decoder.
pub const STDERR_KEEP: usize = 2048;

static NEXT_DECODER_ID: AtomicU64 = AtomicU64::new(1);

/// Why a video clip cannot play.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipProblem {
    /// `ffmpeg` or `ffprobe` is not installed where Canticle looks.
    MissingTools,
    /// The file is present but FFmpeg could not decode a frame.
    WillNotDecode,
}

/// Snapshot of one live decoder, for the operator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveVideoFailure {
    pub path: String,
    pub filename: String,
    pub had_frame: bool,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DecoderPhase {
    Starting,
    Playing,
    Failed { reason: String },
}

#[derive(Debug, Clone)]
struct LiveDecoder {
    path: String,
    phase: DecoderPhase,
    had_frame: bool,
}

fn live_decoders() -> &'static Mutex<HashMap<u64, LiveDecoder>> {
    static LIVE: OnceLock<Mutex<HashMap<u64, LiveDecoder>>> = OnceLock::new();
    LIVE.get_or_init(Default::default)
}

fn lock_live() -> std::sync::MutexGuard<'static, HashMap<u64, LiveDecoder>> {
    live_decoders()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// True when both `ffmpeg` and `ffprobe` resolve through [`crate::background_paint::video_tool`].
pub fn video_tools_ready() -> bool {
    crate::background_paint::video_tool("ffmpeg").is_some()
        && crate::background_paint::video_tool("ffprobe").is_some()
}

pub fn filename_of(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.to_string())
}

/// Register a decoder that is about to probe or spawn. Returns `None` when the
/// process is already at [`MAX_LIVE_DECODERS`].
pub(crate) fn register_decoder(path: &str) -> Option<u64> {
    let mut live = lock_live();
    if live.len() >= MAX_LIVE_DECODERS {
        return None;
    }
    let id = NEXT_DECODER_ID.fetch_add(1, Ordering::Relaxed);
    live.insert(
        id,
        LiveDecoder {
            path: path.to_owned(),
            phase: DecoderPhase::Starting,
            had_frame: false,
        },
    );
    Some(id)
}

pub(crate) fn note_decoder_frame(id: u64) {
    if let Some(decoder) = lock_live().get_mut(&id) {
        decoder.had_frame = true;
        if !matches!(decoder.phase, DecoderPhase::Failed { .. }) {
            decoder.phase = DecoderPhase::Playing;
        }
    }
}

pub(crate) fn note_decoder_failed(id: u64, reason: impl Into<String>) {
    if let Some(decoder) = lock_live().get_mut(&id) {
        decoder.phase = DecoderPhase::Failed {
            reason: reason.into(),
        };
    }
}

pub(crate) fn unregister_decoder(id: u64) {
    lock_live().remove(&id);
}

pub(crate) fn decoder_failed(id: u64) -> bool {
    lock_live()
        .get(&id)
        .is_some_and(|decoder| matches!(decoder.phase, DecoderPhase::Failed { .. }))
}

/// Failed live videos, one entry per file. Preview, audience and stage can each
/// run a decoder for the same clip; the operator still sees that file once.
pub fn live_video_failures() -> Vec<LiveVideoFailure> {
    let live = lock_live();
    let mut ids: Vec<u64> = live.keys().copied().collect();
    ids.sort_unstable();
    let mut by_path: HashMap<String, LiveVideoFailure> = HashMap::new();
    let mut order = Vec::new();
    for id in ids {
        let Some(decoder) = live.get(&id) else {
            continue;
        };
        let DecoderPhase::Failed { reason } = &decoder.phase else {
            continue;
        };
        match by_path.get_mut(&decoder.path) {
            Some(existing) => {
                existing.had_frame |= decoder.had_frame;
            }
            None => {
                order.push(decoder.path.clone());
                by_path.insert(
                    decoder.path.clone(),
                    LiveVideoFailure {
                        path: decoder.path.clone(),
                        filename: filename_of(&decoder.path),
                        had_frame: decoder.had_frame,
                        reason: reason.clone(),
                    },
                );
            }
        }
    }
    order
        .into_iter()
        .filter_map(|path| by_path.remove(&path))
        .collect()
}

/// True while any registered decoder is still probing or waiting for a first frame.
pub fn live_video_starting() -> bool {
    lock_live()
        .values()
        .any(|decoder| decoder.phase == DecoderPhase::Starting)
}

/// Operator-facing sentence for live decoder failures. Never drawn on outputs.
pub fn live_failure_warning(failures: &[LiveVideoFailure]) -> String {
    if failures.is_empty() {
        return String::new();
    }
    let held = failures.iter().any(|failure| failure.had_frame);
    let blank = failures.iter().any(|failure| !failure.had_frame);
    let mut names = Vec::new();
    for failure in failures {
        if !names.contains(&failure.filename.as_str()) {
            names.push(failure.filename.as_str());
        }
    }
    let list = names.join(", ");
    let unique = names.len();
    match (unique, held, blank) {
        (1, true, _) => format!("{list} stopped. The last frame is held on the output."),
        (1, false, _) => {
            format!("{list} could not start. The output shows a neutral background.")
        }
        (_, true, false) => {
            format!("These videos stopped: {list}. The last frame of each is held on the output.")
        }
        (_, false, true) => format!(
            "These videos could not start: {list}. The output shows a neutral background."
        ),
        _ => format!(
            "These videos failed: {list}. Last frames are held where they exist; otherwise the output shows a neutral background."
        ),
    }
}

/// Probe whether `path` can decode. Runs off the UI thread. Does not need a
/// looping decoder and never leaves a child running.
pub fn check_video_clip(path: &str) -> Result<(), ClipProblem> {
    check_video_clip_with(
        path,
        crate::background_paint::video_tool("ffmpeg").as_deref(),
        crate::background_paint::video_tool("ffprobe").as_deref(),
        PROBE_TIMEOUT,
    )
}

pub fn check_video_clip_with(
    path: &str,
    ffmpeg: Option<&Path>,
    ffprobe: Option<&Path>,
    timeout: Duration,
) -> Result<(), ClipProblem> {
    let (Some(ffmpeg), Some(ffprobe)) = (ffmpeg, ffprobe) else {
        return Err(ClipProblem::MissingTools);
    };
    if !Path::new(path).is_file() {
        return Err(ClipProblem::WillNotDecode);
    }
    if !probe_has_video_stream(ffprobe, path, timeout) {
        return Err(ClipProblem::WillNotDecode);
    }
    if decode_one_frame(ffmpeg, path, timeout) {
        Ok(())
    } else {
        Err(ClipProblem::WillNotDecode)
    }
}

fn probe_has_video_stream(ffprobe: &Path, path: &str, timeout: Duration) -> bool {
    let Some(output) = run_captured(
        Command::new(ffprobe).args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=p=0:s=x",
            path,
        ]),
        timeout,
    ) else {
        return false;
    };
    if !output.status_ok {
        return false;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let Some((w, h)) = text.trim().split_once('x') else {
        return false;
    };
    matches!(
        (w.trim().parse::<u32>(), h.trim().parse::<u32>()),
        (Ok(width), Ok(height)) if width > 0 && height > 0
    )
}

fn decode_one_frame(ffmpeg: &Path, path: &str, timeout: Duration) -> bool {
    let Some(output) = run_captured(
        Command::new(ffmpeg).args([
            "-v",
            "error",
            "-i",
            path,
            "-an",
            "-frames:v",
            "1",
            "-vf",
            "scale=32:32",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "pipe:1",
        ]),
        timeout,
    ) else {
        return false;
    };
    output.status_ok && output.stdout.len() >= 32 * 32 * 3
}

struct Captured {
    status_ok: bool,
    stdout: Vec<u8>,
}

fn run_captured(command: &mut Command, timeout: Duration) -> Option<Captured> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take();
    let reader = stdout.map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });
    let status = wait_or_kill(&mut child, timeout);
    let stdout = reader
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    Some(Captured {
        status_ok: status.is_some_and(|status| status.success()),
        stdout,
    })
}

fn wait_or_kill(child: &mut Child, timeout: Duration) -> Option<std::process::ExitStatus> {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Keep the last [`STDERR_KEEP`] bytes of a decoder's stderr without blocking it.
/// The drain runs on its own thread so a full stderr pipe cannot stall playback
/// or the UI.
pub(crate) fn drain_stderr_bounded(
    mut stderr: impl Read + Send + 'static,
) -> std::thread::JoinHandle<Vec<u8>> {
    let drain = move || {
        let mut kept = Vec::new();
        let mut buf = [0u8; 512];
        loop {
            match stderr.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    kept.extend_from_slice(&buf[..n]);
                    if kept.len() > STDERR_KEEP {
                        let extra = kept.len() - STDERR_KEEP;
                        kept.drain(..extra);
                    }
                }
            }
        }
        kept
    };
    std::thread::spawn(drain)
}

pub(crate) fn stderr_reason(bytes: &[u8], fallback: &str) -> String {
    let text = String::from_utf8_lossy(bytes);
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or(fallback);
    if line.len() > 160 {
        let mut end = 160;
        while end > 0 && !line.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}…", &line[..end])
    } else {
        line.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn missing_tools_fail_the_clip_check_without_spawning() {
        assert_eq!(
            check_video_clip_with("/no/such/clip.mp4", None, None, Duration::from_millis(50)),
            Err(ClipProblem::MissingTools)
        );
        assert_eq!(
            check_video_clip_with(
                "/no/such/clip.mp4",
                Some(Path::new("/no/ffmpeg")),
                None,
                Duration::from_millis(50)
            ),
            Err(ClipProblem::MissingTools)
        );
    }

    #[test]
    fn a_missing_file_will_not_decode_even_when_tool_paths_are_set() {
        let ffmpeg = PathBuf::from("/no/ffmpeg");
        let ffprobe = PathBuf::from("/no/ffprobe");
        assert_eq!(
            check_video_clip_with(
                "/no/such/amazing-grace-loop.mp4",
                Some(&ffmpeg),
                Some(&ffprobe),
                Duration::from_millis(50)
            ),
            Err(ClipProblem::WillNotDecode)
        );
    }

    #[test]
    fn fake_tools_that_cannot_run_count_as_undecodable() {
        let dir =
            std::env::temp_dir().join(format!("canticle-video-health-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let clip = dir.join("amazing-grace-loop.mp4");
        std::fs::write(&clip, b"not a real video").unwrap();
        let problem = check_video_clip_with(
            clip.to_str().unwrap(),
            Some(Path::new("/no/ffmpeg")),
            Some(Path::new("/no/ffprobe")),
            Duration::from_millis(80),
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(problem, Err(ClipProblem::WillNotDecode));
    }

    #[test]
    fn live_failures_are_listed_and_cleared_without_ffmpeg() {
        let id = register_decoder("/media/amazing-grace-loop.mp4").expect("slot");
        assert!(live_video_starting());
        note_decoder_frame(id);
        assert!(!live_video_failures()
            .iter()
            .any(|failure| failure.path == "/media/amazing-grace-loop.mp4"));
        note_decoder_failed(id, "decoder ended");
        let failures = live_video_failures();
        let ours = failures
            .iter()
            .find(|failure| failure.path == "/media/amazing-grace-loop.mp4")
            .expect("failed clip is listed");
        assert_eq!(ours.filename, "amazing-grace-loop.mp4");
        assert!(ours.had_frame);
        assert_eq!(
            live_failure_warning(std::slice::from_ref(ours)),
            "amazing-grace-loop.mp4 stopped. The last frame is held on the output."
        );
        unregister_decoder(id);
        assert!(!live_video_failures()
            .iter()
            .any(|failure| failure.path == "/media/amazing-grace-loop.mp4"));
    }

    #[test]
    fn the_same_file_is_reported_once_even_with_two_failed_decoders() {
        let first = register_decoder("/media/amazing-grace-loop.mp4").expect("slot");
        let second = register_decoder("/media/amazing-grace-loop.mp4").expect("slot");
        note_decoder_frame(first);
        note_decoder_failed(first, "decoder ended");
        note_decoder_failed(second, "decoder ended");
        let matches: Vec<_> = live_video_failures()
            .into_iter()
            .filter(|failure| failure.path == "/media/amazing-grace-loop.mp4")
            .collect();
        unregister_decoder(first);
        unregister_decoder(second);
        assert_eq!(matches.len(), 1);
        assert!(matches[0].had_frame);
        assert_eq!(
            live_failure_warning(&matches),
            "amazing-grace-loop.mp4 stopped. The last frame is held on the output."
        );
    }

    #[test]
    fn a_decoder_that_never_produced_a_frame_asks_for_the_fallback() {
        let id = register_decoder("/media/holy-holy-holy.mp4").expect("slot");
        note_decoder_failed(id, "FFmpeg is missing");
        let failures = live_video_failures();
        let ours = failures
            .iter()
            .find(|failure| failure.path == "/media/holy-holy-holy.mp4")
            .expect("failed clip is listed");
        assert!(!ours.had_frame);
        assert_eq!(
            live_failure_warning(std::slice::from_ref(ours)),
            "holy-holy-holy.mp4 could not start. The output shows a neutral background."
        );
        unregister_decoder(id);
    }

    #[test]
    fn decoder_slots_are_bounded() {
        const { assert!(MAX_LIVE_DECODERS >= 8) };
        let id = register_decoder("/media/bounded-slot.mp4").expect("slot");
        unregister_decoder(id);
        assert!(
            register_decoder("/media/bounded-slot.mp4").is_some_and(|id| {
                unregister_decoder(id);
                true
            })
        );
    }

    #[test]
    fn stderr_keep_is_bounded_and_picks_the_last_bytes() {
        let mut data = vec![b'a'; STDERR_KEEP + 40];
        data.extend_from_slice(b"decode failed");
        let handle = drain_stderr_bounded(std::io::Cursor::new(data));
        let kept = handle.join().unwrap();
        assert!(kept.len() <= STDERR_KEEP);
        assert!(kept.ends_with(b"decode failed"));
        assert_eq!(
            stderr_reason(b"\nfirst line\nsecond\n", "fallback"),
            "first line"
        );
    }

    #[test]
    fn fallback_colour_is_neutral_gray() {
        assert_eq!(FALLBACK_RGBA, [0x1c, 0x1c, 0x1e, 255]);
        assert_eq!(FALLBACK_RGBA[0], FALLBACK_RGBA[1]);
    }
}

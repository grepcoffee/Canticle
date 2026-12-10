//! Resolume Arena, driven from ProWorship.
//!
//! Simple visuals play natively in ProWorship (the Visuals deck). For the bigger jobs
//! (LED wall mapping, Arena effects, live inputs) a church can run Resolume Arena hidden
//! in the background and ProWorship drives it:
//!
//! - [`setup`]: find Arena, switch on its webserver for this Mac only (127.0.0.1) and its
//!   OSC input by editing Arena's Preferences XML *while Arena is closed* (Arena rewrites
//!   those files when it quits), then launch it hidden (`open -g -j`).
//! - [`Client`]: blocking REST calls to Arena's webserver (`/api/v1/...`), with stable
//!   `by-id` routes so cues survive deck edits. OSC (UDP 7000) is the fallback for
//!   triggers when REST is unreachable.
//! - [`Connection`]: a background worker that polls the composition (what's playing,
//!   names, thumbnails) and runs commands off the UI thread.

mod client;
mod connection;
pub mod setup;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::{atomic::AtomicBool, mpsc, Arc, Mutex};
use std::thread::JoinHandle;

#[derive(Debug, Clone, PartialEq)]
pub struct ResolumeConfig {
    /// Host running Arena. Local-only by design: "127.0.0.1".
    pub host: String,
    /// Arena webserver port (Preferences › Webserver), default 8080.
    pub rest_port: u16,
    /// Arena OSC input port (Preferences › OSC), default 7000.
    pub osc_port: u16,
}

impl Default for ResolumeConfig {
    fn default() -> Self {
        ResolumeConfig {
            host: "127.0.0.1".into(),
            rest_port: 8080,
            osc_port: 7000,
        }
    }
}

/// Arena's composition, as much as ProWorship needs. Ids are Arena's stable ids.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Composition {
    pub name: String,
    /// Bottom layer first (Arena's order).
    pub layers: Vec<Layer>,
    pub columns: Vec<Column>,
    pub decks: Vec<Deck>,
    pub bpm: Option<f32>,
    /// Composition master, 0.0–1.0.
    pub master: Option<f32>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Layer {
    pub id: i64,
    pub name: String,
    /// 0.0–1.0.
    pub opacity: f32,
    /// One entry per column, in column order.
    pub clips: Vec<Clip>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Clip {
    pub id: i64,
    pub name: String,
    /// False for an empty slot.
    pub has_media: bool,
    /// Playing now.
    pub connected: bool,
    /// Its video source has a text parameter (e.g. Arena's Text Block generator), so
    /// [`Command::SetClipText`] can write to it.
    pub has_text: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Column {
    pub id: i64,
    pub name: String,
    pub connected: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Deck {
    pub id: i64,
    pub name: String,
    pub selected: bool,
}

/// Something ProWorship asks Arena to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    ConnectClip(i64),
    ConnectColumn(i64),
    ClearLayer(i64),
    DisconnectAll,
    SelectDeck(i64),
    SetLayerOpacity(i64, f32),
    SetMaster(f32),
    TapTempo,
    /// Set the composition tempo, in BPM.
    SetTempo(f32),
    /// Nudge the beat phase: `true` pushes it ahead, `false` pulls it back.
    NudgeTempo(bool),
    /// Restart the bar now: this moment becomes its first beat.
    ResyncTempo,
    /// Set the text of a clip's text source (e.g. Arena's Text Block generator), by clip
    /// id. An empty string clears it. REST only.
    SetClipText(i64, String),
    /// Re-read the composition now (after the operator edits Arena).
    Refresh,
}

/// Blocking REST client. Call from a worker thread, never the UI thread.
pub struct Client {
    pub config: ResolumeConfig,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LinkState {
    /// Not started, or stopped.
    Off,
    /// Arena isn't reachable (closed, starting, or webserver off).
    Offline(String),
    /// Connected; `product` is Arena's name and version.
    Online { product: String },
}

/// What the UI reads each frame.
#[derive(Debug, Clone)]
pub struct Status {
    pub state: LinkState,
    pub composition: Option<Composition>,
    /// Clip id → thumbnail image bytes. Each connection requests up to 128 media clips.
    pub thumbnails: HashMap<i64, Arc<Vec<u8>>>,
    /// Last command error, shown briefly in the UI.
    pub last_error: Option<String>,
}

impl Default for Status {
    fn default() -> Self {
        Status {
            state: LinkState::Off,
            composition: None,
            thumbnails: HashMap::new(),
            last_error: None,
        }
    }
}

/// What Arena made of one [`Command::SetClipText`], reported back by the [`Connection`]
/// so the caller knows the words actually reached the clip.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipTextOutcome {
    pub clip: i64,
    pub text: String,
    /// `None` when Arena accepted the text.
    pub error: Option<String>,
}

/// Background worker: polls Arena about once a second and runs commands in order.
/// Dropping it stops the thread.
pub struct Connection {
    status: Arc<Mutex<Status>>,
    commands: Option<mpsc::Sender<Command>>,
    clip_text_outcomes: Arc<Mutex<Vec<ClipTextOutcome>>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

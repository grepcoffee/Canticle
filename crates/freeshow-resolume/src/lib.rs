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
//!
//! (resolume: agent R1 implements; this file is the contract.)

pub mod setup;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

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
        ResolumeConfig { host: "127.0.0.1".into(), rest_port: 8080, osc_port: 7000 }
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
    /// Re-read the composition now (after the operator edits Arena).
    Refresh,
}

/// Blocking REST client. Call from a worker thread, never the UI thread.
pub struct Client {
    pub config: ResolumeConfig,
}

impl Client {
    pub fn new(config: ResolumeConfig) -> Self {
        Client { config }
    }

    /// `GET /api/v1/product`: Arena's name and version, or an error if unreachable.
    pub fn product(&self) -> anyhow::Result<String> {
        anyhow::bail!("not implemented")
    }

    pub fn composition(&self) -> anyhow::Result<Composition> {
        anyhow::bail!("not implemented")
    }

    /// PNG/JPEG bytes of a clip's thumbnail.
    pub fn thumbnail(&self, _clip_id: i64) -> anyhow::Result<Vec<u8>> {
        anyhow::bail!("not implemented")
    }

    /// Run a command over REST; on connection failure fall back to OSC where possible
    /// (`composition` gives the index the OSC address needs).
    pub fn run(&self, _command: &Command, _composition: Option<&Composition>) -> anyhow::Result<()> {
        anyhow::bail!("not implemented")
    }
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
    /// Clip id → thumbnail image bytes, fetched once per clip.
    pub thumbnails: HashMap<i64, Arc<Vec<u8>>>,
    /// Last command error, shown briefly in the UI.
    pub last_error: Option<String>,
}

impl Default for Status {
    fn default() -> Self {
        Status { state: LinkState::Off, composition: None, thumbnails: HashMap::new(), last_error: None }
    }
}

/// Background worker: polls Arena about once a second and runs commands in order.
/// Dropping it stops the thread.
pub struct Connection {
    status: Arc<Mutex<Status>>,
}

impl Connection {
    /// `repaint` is called whenever `status` changes so the UI can redraw.
    pub fn start(_config: ResolumeConfig, _repaint: Box<dyn Fn() + Send + Sync>) -> Self {
        Connection { status: Arc::new(Mutex::new(Status::default())) }
    }

    pub fn send(&self, _command: Command) {}

    pub fn status(&self) -> Status {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

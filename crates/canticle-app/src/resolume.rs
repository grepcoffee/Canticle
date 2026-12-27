//! Resolume settings, background setup, and composition controls.

use super::{settings_window, theme, CanticleApp, SettingsTab};
use crate::visuals::VisualsAction;
use canticle_model::ArenaRef;
use canticle_resolume::{
    setup::{self, Readiness},
    ClipTextOutcome, Command, Composition, Connection, LinkState, Look, ProbeResult,
    ResolumeConfig, Status,
};
use eframe::egui;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::Path,
    sync::{mpsc, Arc},
    time::{Duration, Instant},
};

const PREFS_FILE: &str = "proworship-resolume.json";
const PROBE_INTERVAL: Duration = Duration::from_secs(2);

/// Where Arena runs.
#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) enum ArenaLocation {
    /// On this Mac: Canticle sets Arena up and launches it hidden.
    #[default]
    ThisMac,
    /// On another computer (Mac or Windows) on the same network, set up by hand there.
    AnotherComputer,
}

#[derive(Clone, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Preferences {
    pub(super) enabled: bool,
    /// Absent in settings files from before remote Arena: this Mac.
    pub(super) location: ArenaLocation,
    /// IP address or hostname of the Arena computer, used with `AnotherComputer`.
    pub(super) remote_host: String,
    rest_port: u16,
    osc_port: u16,
    /// Push the live slide's text into an Arena Text Block clip (see `lyrics_feeds`).
    pub(super) text_block: bool,
    /// Arena clip id of that Text Block; 0 = none chosen.
    pub(super) text_block_clip: i64,
    /// Saved Arena looks: dashboard and effect values (see `arena_controls`).
    pub(super) looks: Vec<Look>,
    /// Show id → look id, recalled when that show's first slide goes live.
    pub(super) song_looks: std::collections::BTreeMap<String, String>,
}

impl Default for Preferences {
    fn default() -> Self {
        let config = ResolumeConfig::default();
        Self {
            enabled: false,
            location: ArenaLocation::ThisMac,
            remote_host: String::new(),
            rest_port: config.rest_port,
            osc_port: config.osc_port,
            text_block: false,
            text_block_clip: 0,
            looks: Vec::new(),
            song_looks: Default::default(),
        }
    }
}

impl Preferences {
    fn load(dir: &Path) -> Self {
        let (prefs, warning) = canticle_store::load_with_backup::<Self>(&dir.join(PREFS_FILE));
        if let Some(warning) = warning {
            eprintln!("{warning}");
        }
        let Some(mut prefs) = prefs else {
            return Self::default();
        };
        let defaults = Self::default();
        if prefs.rest_port == 0 {
            prefs.rest_port = defaults.rest_port;
        }
        if prefs.osc_port == 0 {
            prefs.osc_port = defaults.osc_port;
        }
        prefs.remote_host = match parse_address(&prefs.remote_host) {
            Ok(address) => {
                if let Some(port) = address.port {
                    prefs.rest_port = port;
                }
                address.host
            }
            Err(_) => prefs.remote_host.trim().to_owned(),
        };
        prefs
    }

    fn save(&self, dir: &Path) -> anyhow::Result<()> {
        canticle_store::save_prefs(&dir.join(PREFS_FILE), self)
    }

    pub(super) fn is_remote(&self) -> bool {
        self.location == ArenaLocation::AnotherComputer
    }

    /// The Arena computer's address in remote mode; `None` on this Mac.
    fn remote_host(&self) -> Option<&str> {
        self.is_remote().then_some(self.remote_host.as_str())
    }

    fn config(&self) -> ResolumeConfig {
        let defaults = ResolumeConfig::default();
        ResolumeConfig {
            host: self.remote_host().map_or(defaults.host, str::to_owned),
            rest_port: self.rest_port,
            osc_port: self.osc_port,
            remote: self.is_remote(),
        }
    }

    /// Whether a connection can be attempted: on, and (remotely) an address entered.
    fn can_connect(&self) -> bool {
        self.enabled && self.remote_host().is_none_or(|host| !host.is_empty())
    }

    fn connection_key(&self) -> (bool, ResolumeConfig) {
        (self.can_connect(), self.config())
    }
}

/// An Arena address as typed, tidied up.
#[derive(Debug, PartialEq, Eq)]
struct Address {
    /// Host name or IP address, IPv6 without brackets.
    host: String,
    /// A port typed after the host (`arena-pc.local:8081`).
    port: Option<u16>,
}

/// Accept what people paste: drop `http(s)://`, any path, and IPv6 `[]` brackets, and
/// split off a `host:port`. The error says, for an amber hint, why it can't be used.
fn parse_address(input: &str) -> Result<Address, String> {
    let mut text = input.trim();
    for scheme in ["http://", "https://"] {
        if text.len() >= scheme.len() && text[..scheme.len()].eq_ignore_ascii_case(scheme) {
            text = &text[scheme.len()..];
        }
    }
    let text = text
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .trim();
    let zone = || {
        Err("IPv6 zone suffixes (%en0) aren't supported: use the computer's name or its IPv4 address.".to_owned())
    };
    let port = |text: &str| {
        text.parse::<u16>()
            .ok()
            .filter(|port| *port > 0)
            .ok_or_else(|| format!("\"{text}\" isn't a port number."))
    };
    let ipv6 = |host: &str| {
        host.parse::<std::net::Ipv6Addr>()
            .map(|_| host.to_owned())
            .map_err(|_| format!("\"{host}\" isn't an IPv6 address."))
    };
    if text.contains('%') {
        return zone();
    }
    if text.chars().any(char::is_whitespace) {
        return Err("An address can't contain spaces.".into());
    }
    if let Some(bracketed) = text.strip_prefix('[') {
        let Some((host, rest)) = bracketed.split_once(']') else {
            return Err("Missing \"]\" after the IPv6 address.".into());
        };
        let port = match rest {
            "" => None,
            rest => match rest.strip_prefix(':') {
                Some(text) => Some(port(text)?),
                None => return Err(format!("Unexpected \"{rest}\" after the address.")),
            },
        };
        return Ok(Address {
            host: ipv6(host)?,
            port,
        });
    }
    match text.matches(':').count() {
        0 => Ok(Address {
            host: text.to_owned(),
            port: None,
        }),
        1 => {
            let (host, text) = text.split_once(':').unwrap_or_default();
            if host.is_empty() {
                return Err("Enter the address before the port.".into());
            }
            Ok(Address {
                host: host.to_owned(),
                port: Some(port(text)?),
            })
        }
        _ => Ok(Address {
            host: ipv6(text)?,
            port: None,
        }),
    }
}

struct ArenaEnvironment {
    readiness: Readiness,
    running: bool,
}

impl ArenaEnvironment {
    fn detect(prefs: &Preferences) -> Self {
        let app = Path::new(setup::ARENA_APP);
        if !setup::arena_installed(app) {
            return Self {
                readiness: Readiness::NotInstalled,
                running: false,
            };
        }
        let readiness = setup::prefs_dir().map_or(Readiness::NeedsSetup, |dir| {
            setup::readiness(app, &dir, prefs.rest_port, prefs.osc_port)
        });
        Self {
            readiness,
            running: setup::arena_running(),
        }
    }

    fn setup_action(&self) -> Option<SetupAction> {
        match (&self.readiness, self.running) {
            (Readiness::NotInstalled, _) | (Readiness::Ready, true) => None,
            (Readiness::NeedsSetup, true) => Some(SetupAction::ConfirmRestart),
            (_, false) => Some(SetupAction::Launch),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SetupAction {
    Launch,
    ConfirmRestart,
}

fn status_text(
    environment: Option<&ArenaEnvironment>,
    state: &LinkState,
    enabled: bool,
    remote_host: Option<&str>,
) -> String {
    if let Some(host) = remote_host {
        return remote_status_text(state, enabled, host);
    }
    if let LinkState::Online { product } = state {
        return format!("Connected ({product})");
    }
    if let LinkState::Reconnecting(_) = state {
        return "Reconnecting…".into();
    }
    match environment {
        Some(env) if env.readiness == Readiness::NotInstalled => "Not installed".into(),
        Some(env) if env.readiness == Readiness::NeedsSetup => "Needs setup".into(),
        Some(env) if !env.running => "Arena closed".into(),
        _ => match state {
            LinkState::Offline(reason) => format!("Offline ({reason})"),
            _ if !enabled => "Link off".into(),
            _ => "Connecting…".into(),
        },
    }
}

/// Status for Arena on another computer: always names the host.
fn remote_status_text(state: &LinkState, enabled: bool, host: &str) -> String {
    if !enabled {
        return "Link off".into();
    }
    if host.is_empty() {
        return "Enter the Arena computer's address".into();
    }
    match state {
        LinkState::Online { product } => format!("Connected to {host} ({product})"),
        LinkState::Reconnecting(_) => format!("Reconnecting to {host}…"),
        LinkState::Offline(reason) => format!("Can't reach {host} ({reason})"),
        LinkState::Off => format!("Connecting to {host}…"),
    }
}

/// "Test connection" result: the message, and whether it is good news.
fn probe_text(result: &ProbeResult, host: &str, rest_port: u16) -> (String, bool) {
    match result {
        ProbeResult::Reachable { product } => (
            format!("Reachable: {product} answered at {host}:{rest_port}."),
            true,
        ),
        ProbeResult::HostNotFound(detail) => (
            format!(
                "Couldn't find “{host}” ({detail}). Check the address; an IP address such as \
                 192.168.1.20 is the most reliable."
            ),
            false,
        ),
        ProbeResult::WebserverOff => (
            format!(
                "Webserver off: {host} is on the network but nothing answers on port \
                 {rest_port}. Open Arena there and turn on its webserver, or check the port."
            ),
            false,
        ),
        ProbeResult::WrongPort(detail) => (
            format!(
                "Wrong port: something on {host}:{rest_port} answered, but it isn't Arena \
                 ({detail}). Use the port shown in Arena's webserver preferences."
            ),
            false,
        ),
        ProbeResult::Timeout => (
            format!(
                "Timed out: no answer from {host}. Check the address, that the computer is \
                 awake and on this network, and that its firewall allows Arena."
            ),
            false,
        ),
        ProbeResult::Unreachable(detail) => (format!("Can't reach {host}: {detail}."), false),
    }
}

/// What the Arena computer needs, in plain words (Arena's own preference names).
fn remote_instructions(rest_port: u16, osc_port: u16) -> String {
    format!(
        "On the Arena computer (Mac or Windows):\n\
         1. In Arena, open Preferences › Webserver and turn on the webserver and REST API, \
         listening on port {rest_port}. If it asks which address to listen on, choose that \
         computer's network address, not 127.0.0.1 (which only allows that computer itself).\n\
         2. In Preferences › OSC, turn on OSC input, incoming port {osc_port}.\n\
         3. When the computer asks, let Arena through its firewall (on Windows, for Private \
         networks only).\n\
         4. Enter that computer's IP address above (it's in its network settings) and choose \
         Test connection."
    )
}

/// One line, shown in amber whenever Arena is on another computer.
const REMOTE_SECURITY_WARNING: &str = "Arena's webserver has no password: turn it on only on \
     a trusted church network, never on public or guest Wi-Fi.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SetupControls {
    setup: Option<SetupAction>,
    download: bool,
    open: bool,
    test: bool,
}

fn setup_controls(environment: Option<&ArenaEnvironment>, enabled: bool) -> SetupControls {
    SetupControls {
        setup: environment.and_then(ArenaEnvironment::setup_action),
        download: environment.is_some_and(|env| env.readiness == Readiness::NotInstalled),
        open: environment.is_some_and(|env| env.readiness != Readiness::NotInstalled),
        test: enabled,
    }
}

enum TaskUpdate {
    Progress(&'static str),
    Done(anyhow::Result<()>),
}

#[derive(Default)]
pub(super) struct ResolumeLink {
    pub(super) prefs: Preferences,
    connection: Option<Connection>,
    demo: Option<Status>,
    environment: Option<ArenaEnvironment>,
    probe: Option<mpsc::Receiver<ArenaEnvironment>>,
    last_probe: Option<Instant>,
    task: Option<mpsc::Receiver<TaskUpdate>>,
    /// "Test connection" running on a worker thread; it answers with the host and port
    /// it tested.
    connection_test: Option<mpsc::Receiver<(String, u16, ProbeResult)>>,
    /// Last test, with the host and port it was run against.
    connection_test_result: Option<(String, u16, ProbeResult)>,
    /// The address field while it is being edited; committed on Enter or focus loss so
    /// the link doesn't reconnect on every keystroke.
    host_draft: String,
    /// Amber note about the last address committed (a port moved, or why it was refused).
    host_hint: Option<String>,
    progress: Option<&'static str>,
    error: Option<String>,
    confirm_restart: bool,
    textures: RefCell<HashMap<i64, CachedThumbnail>>,
    /// Text Block outcomes not from a live connection: the demo accepts every write,
    /// and tests stage Arena's answers here.
    pub(super) local_clip_text_outcomes: RefCell<Vec<ClipTextOutcome>>,
    /// Dashboard and effect controls, and look recall.
    pub(super) controls: crate::arena_controls::ArenaControls,
    #[cfg(test)]
    pub(crate) sent_commands: RefCell<Vec<Command>>,
    /// Practice holds every Arena command at this boundary.
    practice_block: Cell<bool>,
}

struct CachedThumbnail {
    bytes: Arc<Vec<u8>>,
    texture: Option<egui::TextureHandle>,
}

impl ResolumeLink {
    pub(super) fn initialize(&mut self, dir: Option<&Path>, ctx: &egui::Context, demo: bool) {
        if demo {
            self.prefs.enabled = true;
            // The demo's Lyrics › Text Block clip (layer 4, first column).
            self.prefs.text_block = true;
            self.prefs.text_block_clip = 112;
            self.demo = Some(demo_status());
            return;
        }
        self.prefs = dir.map(Preferences::load).unwrap_or_default();
        self.host_draft = self.prefs.remote_host.clone();
        self.restart_connection(ctx);
        // Arena on another computer is started there; only a local Arena is launched.
        if self.prefs.enabled && !self.prefs.is_remote() && setup::AUTOMATED_SETUP {
            self.start_task(ctx, |prefs, progress| {
                let env = ArenaEnvironment::detect(&prefs);
                if env.readiness == Readiness::Ready && !env.running {
                    progress("Launching Arena…");
                    setup::launch_hidden(Path::new(setup::ARENA_APP), prefs.rest_port)?;
                }
                Ok(())
            });
        }
    }

    /// Capture aid (`--resolume-demo-remote`): show the demo as Arena on another computer.
    pub(super) fn use_demo_remote(&mut self, host: &str) {
        self.prefs.enabled = true;
        self.prefs.location = ArenaLocation::AnotherComputer;
        self.prefs.remote_host = host.to_owned();
        self.host_draft = host.to_owned();
        let product = match &self.demo {
            Some(Status {
                state: LinkState::Online { product },
                ..
            }) => product.clone(),
            _ => "Resolume Arena".into(),
        };
        self.connection_test_result = Some((
            host.to_owned(),
            self.prefs.rest_port,
            ProbeResult::Reachable { product },
        ));
    }

    /// Capture aid (`--resolume-demo-controls`) and tests: the demo, showing
    /// `composition` (with its dashboards and effects) and the Controls view.
    pub(super) fn use_demo_composition(&mut self, composition: Composition) {
        let mut status = demo_status();
        status.composition = Some(composition);
        self.prefs.enabled = true;
        self.demo = Some(status);
        self.controls.show_controls = true;
    }

    pub(super) fn is_demo(&self) -> bool {
        self.demo.is_some()
    }

    pub(crate) fn set_practice_block(&self, block: bool) {
        self.practice_block.set(block);
    }

    pub(super) fn reload_prefs(&mut self, dir: &Path) {
        self.prefs = Preferences::load(dir);
        self.host_draft = self.prefs.remote_host.clone();
    }

    pub(crate) fn enabled(&self) -> bool {
        self.prefs.enabled
    }

    pub(crate) fn send(&self, command: Command) {
        if self.practice_block.get() {
            return;
        }
        #[cfg(test)]
        self.sent_commands.borrow_mut().push(command.clone());
        if let (Some(_), Command::SetClipText(clip, text)) = (&self.demo, &command) {
            self.local_clip_text_outcomes
                .borrow_mut()
                .push(ClipTextOutcome {
                    clip: *clip,
                    text: text.clone(),
                    error: None,
                });
        }
        if let Some(connection) = &self.connection {
            connection.send(command);
        }
    }

    /// What Arena made of each `SetClipText` since the last call, oldest first.
    pub(super) fn take_clip_text_outcomes(&self) -> Vec<ClipTextOutcome> {
        let mut outcomes = std::mem::take(&mut *self.local_clip_text_outcomes.borrow_mut());
        if let Some(connection) = &self.connection {
            outcomes.extend(connection.take_clip_text_outcomes());
        }
        outcomes
    }

    /// Send only while Arena is connected, so features that merely follow along with
    /// Arena (like the deck tempo) stay quiet when it is closed or the link is off.
    pub(crate) fn send_if_online(&self, command: Command) {
        if self.practice_block.get() {
            return;
        }
        if self.demo.is_some() {
            #[cfg(test)]
            self.sent_commands.borrow_mut().push(command);
            return;
        }
        let online = self.connection.as_ref().is_some_and(|connection| {
            matches!(connection.status().state, LinkState::Online { .. })
        });
        if online {
            self.send(command);
        }
    }

    pub(super) fn status(&self) -> Status {
        if let Some(demo) = &self.demo {
            return demo.clone();
        }
        self.connection
            .as_ref()
            .map(Connection::status)
            .unwrap_or_default()
    }

    fn restart_connection(&mut self, ctx: &egui::Context) {
        if let Some(connection) = self.connection.take() {
            // Dropping the connection can wait for an in-flight request to finish.
            std::thread::spawn(move || drop(connection));
        }
        self.textures.get_mut().clear();
        self.controls.reset(self.prefs.is_remote());
        if self.prefs.can_connect() {
            let ctx = ctx.clone();
            self.connection = Some(Connection::start(
                self.prefs.config(),
                Box::new(move || ctx.request_repaint()),
            ));
        }
    }

    /// True while Arena answers. Cheap enough to ask every frame.
    pub(crate) fn is_online(&self) -> bool {
        self.demo.is_some() || self.connection.as_ref().is_some_and(Connection::is_online)
    }

    pub(super) fn apply_preferences(
        &mut self,
        prefs: Preferences,
        dir: Option<&Path>,
        ctx: &egui::Context,
    ) {
        if prefs == self.prefs {
            return;
        }
        if self.is_demo() {
            // The demo composition has no saved settings; let the lyrics-feed controls
            // still respond for UI captures.
            self.prefs.text_block = prefs.text_block;
            self.prefs.text_block_clip = prefs.text_block_clip;
            self.prefs.looks = prefs.looks;
            self.prefs.song_looks = prefs.song_looks;
            return;
        }
        let reconnect = prefs.connection_key() != self.prefs.connection_key();
        if prefs.location != self.prefs.location
            || prefs.remote_host != self.prefs.remote_host
            || prefs.rest_port != self.prefs.rest_port
        {
            // A result, or a test still running, is about the old address.
            self.connection_test_result = None;
            self.connection_test = None;
        }
        if let Some(dir) = dir {
            if let Err(error) = prefs.save(dir) {
                self.error = Some(format!("Could not save Resolume settings: {error}"));
                return;
            }
        }
        self.prefs = prefs;
        self.error = None;
        if !reconnect {
            return;
        }
        self.environment = None;
        self.last_probe = None;
        self.probe = None;
        self.restart_connection(ctx);
    }

    fn update_setup(&mut self, ctx: &egui::Context) {
        if self.is_demo() {
            return;
        }
        self.receive_connection_test();
        if let Some(task) = &self.task {
            let result = loop {
                match task.try_recv() {
                    Ok(TaskUpdate::Progress(text)) => self.progress = Some(text),
                    Ok(TaskUpdate::Done(result)) => break result,
                    Err(mpsc::TryRecvError::Empty) => return,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        break Err(anyhow::anyhow!("Arena setup stopped unexpectedly."));
                    }
                }
            };
            self.error = result.err().map(|error| format!("{error:#}"));
            self.task = None;
            self.progress = None;
            self.environment = None;
        }
        // Arena on another computer can't be inspected from here: no install or
        // Preferences checks, just the link status and Test connection.
        // Nor can Arena here, outside macOS: the operator sets it up by hand.
        if self.prefs.is_remote() || !setup::AUTOMATED_SETUP {
            self.environment = None;
            self.probe = None;
            return;
        }
        if let Some(env) = self.probe.as_ref().and_then(|probe| probe.try_recv().ok()) {
            self.environment = Some(env);
            self.probe = None;
            self.last_probe = Some(Instant::now());
        }
        let until_probe = self.last_probe.map_or(Duration::ZERO, |last| {
            PROBE_INTERVAL.saturating_sub(last.elapsed())
        });
        if self.probe.is_none() {
            if until_probe.is_zero() {
                let (send, receive) = mpsc::channel();
                let prefs = self.prefs.clone();
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let _ = send.send(ArenaEnvironment::detect(&prefs));
                    ctx.request_repaint();
                });
                self.probe = Some(receive);
            } else {
                ctx.request_repaint_after(until_probe);
            }
        }
    }

    /// Pick up a finished "Test connection", unless the address changed meanwhile.
    fn receive_connection_test(&mut self) {
        let Some(test) = &self.connection_test else {
            return;
        };
        match test.try_recv() {
            Ok((host, port, result)) => {
                self.connection_test = None;
                if self.prefs.is_remote()
                    && host == self.prefs.remote_host
                    && port == self.prefs.rest_port
                {
                    self.connection_test_result = Some((host, port, result));
                }
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => self.connection_test = None,
        }
    }

    /// Commit the address field into `prefs`, tidied; a refused address leaves `prefs`
    /// alone. Returns whether `prefs` now holds what was typed.
    fn commit_address(&mut self, prefs: &mut Preferences) -> bool {
        match parse_address(&self.host_draft) {
            Ok(address) => {
                self.host_hint = None;
                if let Some(port) = address.port {
                    if port != prefs.rest_port {
                        self.host_hint = Some(format!("Port {port} moved to REST port."));
                    }
                    prefs.rest_port = port;
                }
                self.host_draft.clone_from(&address.host);
                prefs.remote_host = address.host;
                true
            }
            Err(hint) => {
                self.host_hint = Some(hint);
                false
            }
        }
    }

    fn start_task<F>(&mut self, ctx: &egui::Context, work: F)
    where
        F: FnOnce(Preferences, &dyn Fn(&'static str)) -> anyhow::Result<()> + Send + 'static,
    {
        let (send, receive) = mpsc::channel();
        let ctx = ctx.clone();
        let prefs = self.prefs.clone();
        self.task = Some(receive);
        self.progress = Some("Checking Arena…");
        self.error = None;
        self.last_probe = None;
        self.probe = None;
        std::thread::spawn(move || {
            let result = work(prefs, &|text| {
                let _ = send.send(TaskUpdate::Progress(text));
                ctx.request_repaint();
            });
            let _ = send.send(TaskUpdate::Done(result));
            ctx.request_repaint();
        });
    }

    fn set_up(&mut self, ctx: &egui::Context, restart_confirmed: bool) {
        self.start_task(ctx, move |prefs, progress| {
            let app = Path::new(setup::ARENA_APP);
            let env = ArenaEnvironment::detect(&prefs);
            if env.readiness == Readiness::NotInstalled {
                anyhow::bail!("Resolume Arena is no longer installed.");
            }
            if env.running {
                if env.readiness == Readiness::Ready {
                    return Ok(());
                }
                if !restart_confirmed {
                    anyhow::bail!("Arena started while setup was pending. Select Set Up & Launch Arena again to confirm the restart.");
                }
                progress("Waiting for Arena to quit…");
                setup::quit_arena()?;
                let started = Instant::now();
                let deadline = started + Duration::from_secs(120);
                let mut prompted = false;
                while setup::arena_running() {
                    if Instant::now() >= deadline {
                        anyhow::bail!("Arena did not quit. Answer Arena's quit dialog, then try again.");
                    }
                    // Arena asks "Do you really want to quit?" before it goes.
                    if !prompted && started.elapsed() > Duration::from_secs(2) {
                        progress("In Arena, choose Save & Quit (or Quit) to continue…");
                        prompted = true;
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
            }
            let dir = setup::prefs_dir().ok_or_else(|| {
                anyhow::anyhow!("Open Arena once to create its Preferences, then run setup again.")
            })?;
            progress("Enabling local REST and OSC control…");
            setup::enable_local_control(&dir, prefs.rest_port, prefs.osc_port)?;
            progress("Launching Arena…");
            setup::launch_hidden(app, prefs.rest_port)
        });
    }

    /// Probe the Arena computer on a worker thread; the result shows under the button.
    fn test_connection(&mut self, ctx: &egui::Context) {
        if self.is_demo() {
            return;
        }
        let (send, receive) = mpsc::channel();
        let client = canticle_resolume::Client::new(self.prefs.config());
        let tested = (self.prefs.remote_host.clone(), self.prefs.rest_port);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send((tested.0, tested.1, client.probe()));
            ctx.request_repaint();
        });
        self.connection_test = Some(receive);
        self.connection_test_result = None;
        // Also re-read the composition at once if the link is up.
        self.send(Command::Refresh);
    }

    fn status_line(&self, state: &LinkState) -> String {
        status_text(
            self.environment.as_ref(),
            state,
            self.prefs.enabled,
            self.prefs.remote_host(),
        )
    }

    pub(super) fn paint_thumbnail(
        &self,
        ui: &egui::Ui,
        rect: egui::Rect,
        status: &Status,
        id: i64,
    ) -> bool {
        let Some(bytes) = status.thumbnails.get(&id) else {
            return false;
        };
        let mut textures = self.textures.borrow_mut();
        if textures
            .get(&id)
            .is_some_and(|cached| !Arc::ptr_eq(bytes, &cached.bytes))
        {
            textures.remove(&id);
        }
        let cached = textures.entry(id).or_insert_with(|| CachedThumbnail {
            bytes: Arc::clone(bytes),
            texture: image::load_from_memory(bytes).ok().map(|image| {
                let image = image.thumbnail(320, 180).into_rgba8();
                let size = [image.width() as usize, image.height() as usize];
                ui.ctx().load_texture(
                    format!("arena-clip-{id}"),
                    egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw()),
                    egui::TextureOptions::LINEAR,
                )
            }),
        });
        let Some(texture) = &cached.texture else {
            return false;
        };
        let size = texture.resolution_vec2();
        let scale = (rect.width() / size.x).min(rect.height() / size.y);
        egui::Image::new(texture).paint_at(
            ui,
            egui::Rect::from_center_size(rect.center(), size * scale),
        );
        true
    }
}

pub(super) fn online_composition(status: &Status) -> Option<&Composition> {
    match &status.state {
        LinkState::Online { .. } => status.composition.as_ref(),
        _ => None,
    }
}

impl CanticleApp {
    pub(super) fn resolume_settings_page(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let link = &mut self.resolume;
        link.update_setup(&ctx);
        let mut prefs = link.prefs.clone();
        let busy = link.task.is_some();
        let demo = link.is_demo();
        let mut test_clicked = false;
        // The demo's form stays lit for captures; `apply_preferences` ignores its edits.
        ui.add_enabled_ui(!busy, |ui| {
            settings_window::group(ui, |form| {
                form.toggle("Enable Resolume Arena link", &mut prefs.enabled);
                form.row("Arena runs on", |ui| {
                    egui::ComboBox::from_id_salt("arena_location")
                        .selected_text(location_label(prefs.location))
                        .show_ui(ui, |ui| {
                            for location in [ArenaLocation::ThisMac, ArenaLocation::AnotherComputer]
                            {
                                ui.selectable_value(
                                    &mut prefs.location,
                                    location,
                                    location_label(location),
                                );
                            }
                        });
                });
                if prefs.is_remote() {
                    form.row("Address", |ui| {
                        let response = ui.add(
                            egui::TextEdit::singleline(&mut link.host_draft)
                                .hint_text("192.168.1.20 or arena-pc.local")
                                .desired_width(220.0),
                        );
                        if response.changed() {
                            link.host_hint = None;
                        }
                        if response.lost_focus() {
                            link.commit_address(&mut prefs);
                        } else if !response.has_focus() {
                            link.host_draft.clone_from(&prefs.remote_host);
                        }
                    });
                }
                form.row("REST port", |ui| {
                    ui.add(
                        egui::DragValue::new(&mut prefs.rest_port)
                            .range(1..=u16::MAX)
                            .update_while_editing(false),
                    );
                });
                form.row("OSC port", |ui| {
                    ui.add(
                        egui::DragValue::new(&mut prefs.osc_port)
                            .range(1..=u16::MAX)
                            .update_while_editing(false),
                    );
                });
                if prefs.is_remote() {
                    form.custom(|ui| {
                        let testing = link.connection_test.is_some();
                        let label = if testing {
                            "Testing…"
                        } else {
                            "Test connection"
                        };
                        let ready = !demo && !link.host_draft.trim().is_empty();
                        if ui
                            .add_enabled(ready && !testing, egui::Button::new(label))
                            .clicked()
                        {
                            test_clicked = link.commit_address(&mut prefs);
                        }
                        if testing {
                            ui.spinner();
                        }
                    });
                }
            });
        });
        let config_dir = self
            .paths
            .as_ref()
            .ok()
            .map(|paths| paths.config_dir.as_path());
        link.apply_preferences(prefs, config_dir, &ctx);
        if test_clicked {
            link.test_connection(&ctx);
        }
        let status = link.status();

        if link.prefs.is_remote() {
            if let Some(hint) = &link.host_hint {
                ui.add_space(5.0);
                ui.label(
                    egui::RichText::new(hint)
                        .size(12.0)
                        .color(theme::SYS_ORANGE),
                );
            }
            if let Some((host, port, result)) = &link.connection_test_result {
                let (text, ok) = probe_text(result, host, *port);
                let color = if ok {
                    theme::SYS_GREEN
                } else {
                    theme::SYS_ORANGE
                };
                ui.add_space(5.0);
                ui.label(egui::RichText::new(text).size(12.0).color(color));
            }
            ui.add_space(5.0);
            ui.label(
                egui::RichText::new(REMOTE_SECURITY_WARNING)
                    .size(11.0)
                    .color(theme::SYS_ORANGE),
            );
            settings_window::footnote(
                ui,
                &remote_instructions(link.prefs.rest_port, link.prefs.osc_port),
            );
            settings_window::heading(ui, "Arena status");
            settings_window::group(ui, |form| {
                form.custom(|ui| {
                    ui.label(link.status_line(&status.state));
                });
            });
            if let Some(error) = link.error.as_deref().or(status.last_error.as_deref()) {
                settings_window::footnote(ui, error);
            }
            return;
        }

        if !setup::AUTOMATED_SETUP {
            settings_window::footnote(
                ui,
                &setup::manual_setup_steps(link.prefs.rest_port, link.prefs.osc_port),
            );
            settings_window::heading(ui, "Arena status");
            settings_window::group(ui, |form| {
                form.custom(|ui| {
                    ui.label(link.status_line(&status.state));
                });
                form.custom(|ui| {
                    if ui
                        .add_enabled(
                            link.prefs.enabled && !busy && !demo,
                            egui::Button::new("Test"),
                        )
                        .clicked()
                    {
                        link.send(Command::Refresh);
                        link.last_probe = None;
                    }
                });
            });
            if let Some(error) = link.error.as_deref().or(status.last_error.as_deref()) {
                settings_window::footnote(ui, error);
            }
            return;
        }

        settings_window::heading(ui, "Arena status");
        let controls = setup_controls(link.environment.as_ref(), link.prefs.enabled);
        settings_window::group(ui, |form| {
            form.custom(|ui| {
                ui.label(link.status_line(&status.state));
                if controls.download {
                    ui.hyperlink_to("Download Resolume Arena", "https://resolume.com/download");
                }
            });
            form.custom(|ui| {
                if ui
                    .add_enabled(
                        controls.setup.is_some() && !busy && !demo,
                        egui::Button::new("Set Up & Launch Arena"),
                    )
                    .clicked()
                {
                    if controls.setup == Some(SetupAction::ConfirmRestart) {
                        link.confirm_restart = true;
                    } else {
                        link.set_up(&ctx, false);
                    }
                }
                if ui
                    .add_enabled(
                        controls.open && !busy && !demo,
                        egui::Button::new("Open Arena"),
                    )
                    .clicked()
                {
                    link.start_task(&ctx, |_, progress| {
                        progress("Opening Arena…");
                        let status = std::process::Command::new("open")
                            .args(["-a", setup::ARENA_APP])
                            .status()?;
                        anyhow::ensure!(status.success(), "Could not open Arena ({status}).");
                        Ok(())
                    });
                }
                if ui
                    .add_enabled(controls.test && !busy && !demo, egui::Button::new("Test"))
                    .clicked()
                {
                    link.send(Command::Refresh);
                    link.last_probe = None;
                }
            });
        });
        if let Some(progress) = link.progress {
            settings_window::footnote(ui, progress);
        }
        if let Some(error) = link.error.as_deref().or(status.last_error.as_deref()) {
            settings_window::footnote(ui, error);
        }
        if link.confirm_restart {
            let modal =
                egui::Modal::new(egui::Id::unique("confirm_arena_restart")).show(&ctx, |ui| {
                    ui.heading("Restart Resolume Arena?");
                    ui.label("Arena will quit and reopen hidden.");
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() {
                            link.confirm_restart = false;
                        }
                        if ui.button("Set Up & Launch Arena").clicked() {
                            link.confirm_restart = false;
                            link.set_up(&ctx, true);
                        }
                    });
                });
            if modal.should_close() {
                link.confirm_restart = false;
            }
        }
    }

    pub(super) fn show_resolume_tab(&mut self, ui: &mut egui::Ui) {
        let status = self.resolume.status();
        let Some(composition) = online_composition(&status) else {
            self.resolume.update_setup(ui.ctx());
            ui.label(self.resolume.status_line(&status.state));
            if let Some(progress) = self.resolume.progress {
                ui.weak(progress);
            }
            if let Some(error) = self
                .resolume
                .error
                .as_deref()
                .or(status.last_error.as_deref())
            {
                ui.weak(error);
            }
            self.lyrics_feed_indicator(ui);
            if ui.button("Open Resolume Settings").clicked() {
                self.settings_search.clear();
                self.open_settings(SettingsTab::Resolume);
            }
            return;
        };

        ui.horizontal_wrapped(|ui| {
            if !composition.name.is_empty() {
                ui.strong(&composition.name);
            }
            if !composition.decks.is_empty() {
                let active = composition.decks.iter().find(|deck| deck.selected);
                egui::ComboBox::from_id_salt("arena_deck")
                    .selected_text(active.map_or("Select deck", |deck| &deck.name))
                    .show_ui(ui, |ui| {
                        for deck in &composition.decks {
                            if ui.selectable_label(deck.selected, &deck.name).clicked()
                                && !deck.selected
                            {
                                self.resolume.send(Command::SelectDeck(deck.id));
                            }
                        }
                    });
            }
            if let Some(master) = composition.master {
                ui.label("Master");
                if let Some(value) = percentage_slider(ui, master) {
                    self.resolume.send(Command::SetMaster(value));
                }
            }
            ui.label(
                composition
                    .bpm
                    .map_or_else(|| "— BPM".into(), |bpm| format!("{bpm:.1} BPM")),
            );
            if ui.button("Tap").on_hover_text("Tap tempo").clicked() {
                self.resolume.send(Command::TapTempo);
            }
            if ui.button("Stop All").clicked() {
                self.resolume.send(Command::DisconnectAll);
            }
            ui.separator();
            let controls = &mut self.resolume.controls.show_controls;
            ui.selectable_value(controls, false, "Clips");
            ui.selectable_value(controls, true, "Controls")
                .on_hover_text("Arena dashboards, video effects and saved looks");
        });
        self.lyrics_feed_indicator(ui);
        self.arena_song_picker(ui, composition);
        if let Some(error) = &status.last_error {
            ui.weak(error);
        }
        if self.resolume.controls.show_controls {
            self.show_arena_controls(ui, composition);
            return;
        }
        egui::ScrollArea::both()
            .id_salt("arena_grid")
            .show(ui, |ui| {
                draw_composition(ui, &self.resolume, composition, &status);
            });
    }

    fn arena_song_picker(&mut self, ui: &mut egui::Ui, composition: &Composition) {
        let Some(show) = self.selected.and_then(|index| self.listings.get(index)) else {
            return;
        };
        let current = self.visuals_deck.song_arena_columns.get(&show.id);
        let mut chosen = current.cloned();
        ui.horizontal(|ui| {
            ui.label(format!("Song cue for ‘{}’", show.name));
            let name = current.map(|reference| {
                composition
                    .columns
                    .iter()
                    .find(|column| column.id == reference.id)
                    .map_or(reference.name.as_str(), |column| &column.name)
            });
            egui::ComboBox::from_id_salt("arena_song_column")
                .selected_text(name.unwrap_or("None"))
                .show_ui(ui, |ui| {
                    if ui.selectable_label(current.is_none(), "None").clicked() {
                        chosen = None;
                    }
                    for column in &composition.columns {
                        if ui
                            .selectable_label(
                                current.is_some_and(|current| current.id == column.id),
                                &column.name,
                            )
                            .clicked()
                        {
                            chosen = Some(ArenaRef {
                                id: column.id,
                                name: column.name.clone(),
                            });
                        }
                    }
                });
        });
        if chosen.as_ref() != current {
            self.apply_visuals_action(VisualsAction::SetSongArenaColumn {
                show_id: show.id.clone(),
                column: chosen,
            });
        }
    }
}

fn location_label(location: ArenaLocation) -> &'static str {
    match location {
        ArenaLocation::ThisMac if cfg!(target_os = "macos") => "This Mac",
        ArenaLocation::ThisMac => "This computer",
        ArenaLocation::AnotherComputer => "Another computer",
    }
}

fn percentage_slider(ui: &mut egui::Ui, value: f32) -> Option<f32> {
    let mut percent = value * 100.0;
    ui.add(
        egui::Slider::new(&mut percent, 0.0..=100.0)
            .suffix("%")
            .max_decimals(0),
    )
    .changed()
    .then_some(percent / 100.0)
}

fn draw_composition(
    ui: &mut egui::Ui,
    link: &ResolumeLink,
    composition: &Composition,
    status: &Status,
) {
    const LAYER_WIDTH: f32 = 156.0;
    const CLIP_WIDTH: f32 = 132.0;
    const CLIP_HEIGHT: f32 = 70.0;
    ui.horizontal(|ui| {
        ui.allocate_space(egui::vec2(LAYER_WIDTH, 24.0));
        for column in &composition.columns {
            let response = ui.add_sized(
                [CLIP_WIDTH, 24.0],
                egui::Button::new(&column.name)
                    .selected(column.connected)
                    .truncate(),
            );
            if response.on_hover_text(&column.name).clicked() {
                link.send(Command::ConnectColumn(column.id));
            }
        }
    });
    for layer in composition.layers.iter().rev() {
        ui.push_id(layer.id, |ui| {
            ui.horizontal(|ui| {
                let (header, _) = ui.allocate_exact_size(
                    egui::vec2(LAYER_WIDTH, CLIP_HEIGHT),
                    egui::Sense::hover(),
                );
                let mut controls = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(header)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                controls.set_clip_rect(ui.clip_rect().intersect(header));
                controls
                    .add(egui::Label::new(egui::RichText::new(&layer.name).strong()).truncate())
                    .on_hover_text(&layer.name);
                controls.spacing_mut().slider_width = 76.0;
                if let Some(value) = percentage_slider(&mut controls, layer.opacity) {
                    link.send(Command::SetLayerOpacity(layer.id, value));
                }
                if controls.small_button("Clear").clicked() {
                    link.send(Command::ClearLayer(layer.id));
                }
                for (index, _) in composition.columns.iter().enumerate() {
                    let clip = layer.clips.get(index).filter(|clip| clip.has_media);
                    let sense = if clip.is_some() {
                        egui::Sense::click()
                    } else {
                        egui::Sense::hover()
                    };
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(CLIP_WIDTH, CLIP_HEIGHT), sense);
                    if !ui.is_rect_visible(rect) {
                        continue;
                    }
                    let fill = if response.hovered() && clip.is_some() {
                        theme::PRIMARY_LIGHTER
                    } else {
                        theme::FIELD_BG
                    };
                    ui.painter().rect_filled(rect, 4.0, fill);
                    let Some(clip) = clip else { continue };
                    let band = egui::Rect::from_min_max(
                        egui::pos2(rect.left(), rect.bottom() - 20.0),
                        rect.max,
                    );
                    let thumbnail =
                        egui::Rect::from_min_max(rect.min, egui::pos2(rect.right(), band.top()));
                    if !link.paint_thumbnail(ui, thumbnail.shrink(3.0), status, clip.id) {
                        egui::Image::new(egui::include_image!(
                            "../assets/icons/fs_visuals_film.svg"
                        ))
                        .tint(theme::TEXT_SECONDARY)
                        .paint_at(
                            ui,
                            egui::Rect::from_center_size(
                                thumbnail.center(),
                                egui::Vec2::splat(18.0),
                            ),
                        );
                    }
                    ui.painter()
                        .rect_filled(band.shrink(1.0), 3.0, theme::PRIMARY_DARKEST);
                    let mut label = egui::text::LayoutJob::simple_singleline(
                        clip.name.clone(),
                        egui::FontId::proportional(11.0),
                        theme::TEXT_PRIMARY,
                    );
                    label.wrap = egui::text::TextWrapping::truncate_at_width(band.width() - 12.0);
                    let galley = ui.painter().layout_job(label);
                    ui.painter().galley(
                        band.left_center() + egui::vec2(6.0, -galley.size().y * 0.5),
                        galley,
                        theme::TEXT_PRIMARY,
                    );
                    if clip.connected {
                        ui.painter().rect_stroke(
                            rect,
                            4.0,
                            egui::Stroke::new(2.0, theme::ACCENT),
                            egui::StrokeKind::Inside,
                        );
                        let badge = egui::Rect::from_min_size(
                            rect.min + egui::vec2(5.0, 5.0),
                            egui::vec2(18.0, 16.0),
                        );
                        ui.painter().rect_filled(badge, 3.0, theme::ACCENT);
                        egui::Image::new(egui::include_image!("../assets/icons/fs_play.svg"))
                            .tint(egui::Color32::WHITE)
                            .paint_at(ui, badge.shrink(2.0));
                    }
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &clip.name)
                    });
                    if response.on_hover_text(&clip.name).clicked() {
                        link.send(Command::ConnectClip(clip.id));
                    }
                }
            });
        });
    }
}

fn demo_status() -> Status {
    use canticle_resolume::{Clip, Column, Deck, Layer};
    let columns = ["Walk In", "Opening", "Worship", "Closing"]
        .into_iter()
        .enumerate()
        .map(|(index, name)| Column {
            id: index as i64 + 1,
            name: name.into(),
            connected: index == 2,
        })
        .collect();
    let layers = [
        (
            "Backgrounds",
            1.0,
            ["Soft Blue", "Dawn", "Ocean Light", "Night Sky"],
        ),
        ("Textures", 0.7, ["", "Dust", "Prism", ""]),
        ("Overlays", 0.85, ["Welcome", "", "", "See You Sunday"]),
        ("Lyrics", 1.0, ["Text Block", "", "", ""]),
    ]
    .into_iter()
    .enumerate()
    .map(|(row, (name, opacity, clips))| Layer {
        id: row as i64 + 10,
        name: name.into(),
        opacity,
        clips: clips
            .into_iter()
            .enumerate()
            .map(|(column, name)| Clip {
                id: 100 + row as i64 * 4 + column as i64,
                name: name.into(),
                has_media: !name.is_empty(),
                connected: row < 2 && column == 2,
                has_text: name == "Text Block",
            })
            .collect(),
        ..Layer::default()
    })
    .collect();
    Status {
        state: LinkState::Online {
            product: "Resolume Arena 7.22".into(),
        },
        composition: Some(Composition {
            name: "Sunday Service".into(),
            layers,
            columns,
            decks: vec![
                Deck {
                    id: 20,
                    name: "Sunday".into(),
                    selected: true,
                },
                Deck {
                    id: 21,
                    name: "Midweek".into(),
                    selected: false,
                },
            ],
            bpm: Some(112.0),
            master: Some(0.9),
            ..Composition::default()
        }),
        ..Status::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(host: &str, port: Option<u16>) -> Result<Address, String> {
        Ok(Address {
            host: host.into(),
            port,
        })
    }

    #[test]
    fn pasted_addresses_are_tidied() {
        assert_eq!(
            parse_address(" 192.168.1.20 "),
            address("192.168.1.20", None)
        );
        assert_eq!(
            parse_address("http://arena-pc.local/"),
            address("arena-pc.local", None)
        );
        assert_eq!(
            parse_address("HTTPS://arena-pc.local:8081/api/v1/product"),
            address("arena-pc.local", Some(8081))
        );
        assert_eq!(
            parse_address("10.0.0.5:8090"),
            address("10.0.0.5", Some(8090))
        );
        assert_eq!(parse_address("[fe80::1]"), address("fe80::1", None));
        assert_eq!(
            parse_address("[fe80::1]:8081"),
            address("fe80::1", Some(8081))
        );
        assert_eq!(
            parse_address("http://[::1]:9000/"),
            address("::1", Some(9000))
        );
        assert_eq!(parse_address("fe80::1"), address("fe80::1", None));
        assert_eq!(parse_address(""), address("", None));
    }

    #[test]
    fn unusable_addresses_are_refused_with_a_reason() {
        for bad in [
            "fe80::1%en0",
            "[fe80::1%25en0]:8080",
            "arena-pc.local:http",
            "arena-pc.local:0",
            "arena-pc.local:70000",
            ":8080",
            "[fe80::1",
            "[arena-pc]",
            "[::1]8080",
            "arena pc",
            "fe80::zz::1",
        ] {
            assert!(parse_address(bad).is_err(), "{bad} accepted");
        }
        assert!(parse_address("fe80::1%en0").unwrap_err().contains("zone"));
    }

    #[test]
    fn committing_an_address_moves_its_port_and_keeps_a_refused_one_out() {
        let mut link = ResolumeLink::default();
        let mut prefs = Preferences::default();
        link.host_draft = "http://arena-pc.local:8081/".into();
        assert!(link.commit_address(&mut prefs));
        assert_eq!(prefs.remote_host, "arena-pc.local");
        assert_eq!(prefs.rest_port, 8081);
        assert_eq!(link.host_draft, "arena-pc.local");
        assert!(link
            .host_hint
            .as_deref()
            .is_some_and(|hint| hint.contains("8081")));

        link.host_draft = "fe80::1%en0".into();
        assert!(!link.commit_address(&mut prefs));
        assert_eq!(
            prefs.remote_host, "arena-pc.local",
            "refused address not committed"
        );
        assert!(link
            .host_hint
            .as_deref()
            .is_some_and(|hint| hint.contains("zone")));
    }

    #[test]
    fn a_connection_test_result_only_counts_for_the_address_it_tested() {
        let reachable = || ProbeResult::Reachable {
            product: "Arena 7.29.0".into(),
        };
        let mut link = ResolumeLink::default();
        link.prefs.location = ArenaLocation::AnotherComputer;
        link.prefs.remote_host = "arena-b.local".into();

        // Started against arena-a, finished after the address changed to arena-b.
        let (send, receive) = mpsc::channel();
        link.connection_test = Some(receive);
        send.send(("arena-a.local".into(), link.prefs.rest_port, reachable()))
            .unwrap();
        link.receive_connection_test();
        assert!(link.connection_test.is_none());
        assert!(link.connection_test_result.is_none());

        // Same host, different port: also stale.
        let (send, receive) = mpsc::channel();
        link.connection_test = Some(receive);
        send.send(("arena-b.local".into(), 9999, reachable()))
            .unwrap();
        link.receive_connection_test();
        assert!(link.connection_test_result.is_none());

        let (send, receive) = mpsc::channel();
        link.connection_test = Some(receive);
        send.send(("arena-b.local".into(), link.prefs.rest_port, reachable()))
            .unwrap();
        link.receive_connection_test();
        assert_eq!(
            link.connection_test_result,
            Some(("arena-b.local".into(), link.prefs.rest_port, reachable()))
        );

        // Changing the address forgets the result and abandons a running test.
        let (_send, receive) = mpsc::channel();
        link.connection_test = Some(receive);
        let mut prefs = link.prefs.clone();
        prefs.remote_host = "arena-c.local".into();
        link.apply_preferences(prefs, None, &egui::Context::default());
        assert!(link.connection_test.is_none());
        assert!(link.connection_test_result.is_none());
    }

    #[test]
    fn setup_actions_follow_installation_preferences_and_running_state() {
        for (readiness, running, action, open, download) in [
            (Readiness::NotInstalled, false, None, false, true),
            (
                Readiness::NeedsSetup,
                false,
                Some(SetupAction::Launch),
                true,
                false,
            ),
            (
                Readiness::NeedsSetup,
                true,
                Some(SetupAction::ConfirmRestart),
                true,
                false,
            ),
            (
                Readiness::Ready,
                false,
                Some(SetupAction::Launch),
                true,
                false,
            ),
            (Readiness::Ready, true, None, true, false),
        ] {
            let env = ArenaEnvironment { readiness, running };
            for enabled in [false, true] {
                assert_eq!(
                    setup_controls(Some(&env), enabled),
                    SetupControls {
                        setup: action,
                        download,
                        open,
                        test: enabled
                    }
                );
            }
        }
    }

    #[test]
    fn status_names_the_setup_state_or_connection_result() {
        let offline = LinkState::Offline("connection refused".into());
        for (readiness, running, expected) in [
            (Readiness::NotInstalled, false, "Not installed"),
            (Readiness::NeedsSetup, true, "Needs setup"),
            (Readiness::Ready, false, "Arena closed"),
            (Readiness::Ready, true, "Offline (connection refused)"),
        ] {
            let env = ArenaEnvironment { readiness, running };
            assert_eq!(status_text(Some(&env), &offline, true, None), expected);
        }
        assert_eq!(status_text(None, &LinkState::Off, false, None), "Link off");
        assert_eq!(
            status_text(None, &LinkState::Off, true, None),
            "Connecting…"
        );
        let env = ArenaEnvironment {
            readiness: Readiness::Ready,
            running: true,
        };
        assert_eq!(
            status_text(
                Some(&env),
                &LinkState::Reconnecting("timed out".into()),
                true,
                None
            ),
            "Reconnecting…"
        );
        let connected = LinkState::Online {
            product: "Arena 7.22".into(),
        };
        assert_eq!(
            status_text(None, &connected, true, None),
            "Connected (Arena 7.22)"
        );
    }

    #[test]
    fn remote_status_always_names_the_host() {
        let host = Some("192.168.1.20");
        let online = LinkState::Online {
            product: "Arena 7.22".into(),
        };
        assert_eq!(
            status_text(None, &online, true, host),
            "Connected to 192.168.1.20 (Arena 7.22)"
        );
        assert_eq!(
            status_text(
                None,
                &LinkState::Reconnecting("timed out".into()),
                true,
                host
            ),
            "Reconnecting to 192.168.1.20…"
        );
        assert_eq!(
            status_text(None, &LinkState::Offline("timed out".into()), true, host),
            "Can't reach 192.168.1.20 (timed out)"
        );
        assert_eq!(
            status_text(None, &LinkState::Off, true, host),
            "Connecting to 192.168.1.20…"
        );
        assert_eq!(status_text(None, &LinkState::Off, false, host), "Link off");
        assert_eq!(
            status_text(None, &LinkState::Off, true, Some("")),
            "Enter the Arena computer's address"
        );
        // A local environment (e.g. "Arena closed") never masks a remote status.
        let env = ArenaEnvironment {
            readiness: Readiness::Ready,
            running: false,
        };
        assert_eq!(
            status_text(Some(&env), &online, true, host),
            "Connected to 192.168.1.20 (Arena 7.22)"
        );
    }

    #[test]
    fn old_settings_files_load_as_this_mac() {
        let dir =
            std::env::temp_dir().join(format!("canticle-resolume-prefs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(PREFS_FILE),
            r#"{"enabled": true, "restPort": 8081, "oscPort": 7001, "textBlock": true, "textBlockClip": 5}"#,
        )
        .unwrap();
        let prefs = Preferences::load(&dir);
        assert_eq!(prefs.location, ArenaLocation::ThisMac);
        assert!(prefs.remote_host.is_empty());
        assert!(prefs.enabled && prefs.text_block && prefs.text_block_clip == 5);
        let config = prefs.config();
        assert_eq!(
            (
                config.host.as_str(),
                config.rest_port,
                config.osc_port,
                config.remote
            ),
            ("127.0.0.1", 8081, 7001, false)
        );

        let remote = Preferences {
            location: ArenaLocation::AnotherComputer,
            remote_host: "arena-pc.local".into(),
            ..prefs.clone()
        };
        remote.save(&dir).unwrap();
        let loaded = Preferences::load(&dir);
        assert!(loaded == remote, "remote settings round-trip");
        let config = loaded.config();
        assert_eq!(
            (config.host.as_str(), config.remote),
            ("arena-pc.local", true)
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn remote_needs_an_address_before_connecting() {
        let mut prefs = Preferences {
            enabled: true,
            location: ArenaLocation::AnotherComputer,
            ..Preferences::default()
        };
        assert!(!prefs.can_connect());
        prefs.remote_host = "10.0.0.5".into();
        assert!(prefs.can_connect());
        prefs.location = ArenaLocation::ThisMac;
        prefs.remote_host.clear();
        assert!(prefs.can_connect(), "this Mac needs no address");
    }

    #[test]
    fn connection_test_results_say_what_to_fix() {
        let cases = [
            (
                ProbeResult::Reachable {
                    product: "Arena 7.22".into(),
                },
                "Reachable",
                true,
            ),
            (ProbeResult::WebserverOff, "Webserver off", false),
            (
                ProbeResult::WrongPort("answered HTTP 404".into()),
                "Wrong port",
                false,
            ),
            (ProbeResult::Timeout, "Timed out", false),
            (
                ProbeResult::HostNotFound("unknown host".into()),
                "Couldn't find",
                false,
            ),
            (
                ProbeResult::Unreachable("no route to host".into()),
                "Can't reach",
                false,
            ),
        ];
        for (result, start, good) in cases {
            let (text, ok) = probe_text(&result, "10.0.0.5", 8080);
            assert!(text.starts_with(start), "{text}");
            assert_eq!(ok, good, "{text}");
        }
        let steps = remote_instructions(8081, 7001);
        assert!(steps.contains("port 8081") && steps.contains("incoming port 7001"));
        assert!(REMOTE_SECURITY_WARNING.contains("trusted church network"));
    }
}

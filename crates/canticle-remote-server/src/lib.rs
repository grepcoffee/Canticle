//! LAN phone remote: an axum HTTP server with a live-push WebSocket channel, replacing
//! FreeShow's Express + Socket.IO remote server (`src/electron/servers.ts`). It uses
//! axum's native WebSocket support rather than the Socket.IO wire protocol. `mdns`
//! advertises the server on the local network.
//!
//! Access control: the app starts this server only when the operator turns on remote
//! control in Settings. Everything but the page itself needs the pairing PIN shown there
//! (`PIN_HEADER` or `?pin=`); wrong PINs get 401, and a client that sends
//! `MAX_FAILED_ATTEMPTS` wrong PINs is locked out for `LOCKOUT`. Wrong PINs from all
//! clients together are also budgeted: `GLOBAL_MAX_FAILED_ATTEMPTS` within
//! `GLOBAL_WINDOW` locks the whole remote for `GLOBAL_LOCKOUT` (even the right PIN is
//! refused), so guessing from many addresses at once does not get around the per-client
//! limit. The trade-off: someone on the network can lock the operator's phone out for a
//! few minutes; turning the remote off and on again clears it.
//! Browser `Origin` must match the remote's `Host` on protected routes, so a random
//! website cannot drive the remote with a PIN.

pub mod draw;
pub mod lan;
pub mod lower_third;
pub mod mdns;
pub mod team;

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        ConnectInfo, Request, State,
    },
    http::StatusCode,
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc, watch, RwLock};

/// Header the Remote page sends its PIN in. `/ws` also accepts `?pin=`, since a browser
/// can't set headers on a WebSocket handshake.
pub const PIN_HEADER: &str = "x-proworship-pin";
/// Wrong PINs one client may send within `LOCKOUT` before it is locked out for `LOCKOUT`.
pub const MAX_FAILED_ATTEMPTS: u32 = 5;
pub const LOCKOUT: Duration = Duration::from_secs(60);
/// Wrong PINs from all clients together within `GLOBAL_WINDOW` before everyone is locked
/// out for `GLOBAL_LOCKOUT`.
pub const GLOBAL_MAX_FAILED_ATTEMPTS: u32 = 30;
pub const GLOBAL_WINDOW: Duration = Duration::from_secs(10 * 60);
pub const GLOBAL_LOCKOUT: Duration = Duration::from_secs(5 * 60);
/// Past this many tracked clients, entries whose window has expired are dropped.
const MAX_TRACKED_CLIENTS: usize = 256;

/// A fresh 6-digit pairing PIN from OS randomness (rejection-sampled, so every PIN is
/// equally likely).
pub fn generate_pin() -> String {
    const LIMIT: u32 = u32::MAX - (u32::MAX % 1_000_000);
    loop {
        let mut bytes = [0u8; 4];
        let n = if getrandom::getrandom(&mut bytes).is_ok() {
            u32::from_le_bytes(bytes)
        } else {
            // Not expected on macOS; still never hand out a fixed PIN.
            use std::hash::BuildHasher;
            std::collections::hash_map::RandomState::new().hash_one(Instant::now()) as u32
        };
        if n < LIMIT {
            return format!("{:06}", n % 1_000_000);
        }
    }
}

/// A usable pairing PIN: exactly 6 ASCII digits.
pub fn is_valid_pin(pin: &str) -> bool {
    pin.len() == 6 && pin.bytes().all(|b| b.is_ascii_digit())
}

/// Compares without an early exit on the first differing byte.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        diff |= usize::from(a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0));
    }
    diff == 0
}

/// What a connected Remote client sees - deliberately minimal (current slide text +
/// position), not the real app's full per-surface state shape, since the real Socket.IO
/// payloads vary per server and are themselves a large, separate porting project.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RemoteState {
    pub slide_text: String,
    pub slide_index: usize,
    pub slide_count: usize,
    /// Plan position for stage/remote (ProPresenter's Current Header/Item text):
    /// "Worship › Amazing Grace".
    #[serde(default)]
    pub now: Option<String>,
    /// Next plan item ("Message").
    #[serde(default)]
    pub next: Option<String>,
    /// Next section header ("Sermon").
    #[serde(default)]
    pub next_section: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAction {
    Next,
    Previous,
}

/// The mutation hook: given the current state and an incoming action, returns the new
/// state to broadcast to every connected client. Supplied by the caller so this crate
/// owns only HTTP/WebSocket plumbing, not show-navigation logic.
pub type ActionHandler = Box<dyn Fn(RemoteAction, &RemoteState) -> RemoteState + Send + Sync>;

/// A handler that only queues each action for the caller to apply (on the egui thread)
/// and leaves the state alone. The queue holds at most `capacity` actions; actions that
/// arrive while it is full are dropped, so a flood of taps can't pile up unbounded work.
pub fn queued_actions(capacity: usize) -> (ActionHandler, mpsc::Receiver<RemoteAction>) {
    let (tx, rx) = mpsc::channel(capacity.max(1));
    let handler: ActionHandler = Box::new(move |action, state| {
        let _ = tx.try_send(action);
        state.clone()
    });
    (handler, rx)
}

/// Wrong-PIN bookkeeping for one client address.
struct Failures {
    count: u32,
    window_start: Instant,
    locked_until: Option<Instant>,
}

pub struct Hub {
    state: RwLock<RemoteState>,
    tx: broadcast::Sender<RemoteState>,
    on_action: ActionHandler,
    pin: std::sync::RwLock<String>,
    failures: Mutex<HashMap<Option<IpAddr>, Failures>>,
    /// Wrong PINs from every client together (never reset by a right PIN).
    global: Mutex<Failures>,
    /// Bumped when the PIN changes or the server shuts down; open WebSockets close on it.
    session: watch::Sender<u64>,
    closed: AtomicBool,
    /// Drawing from phones (`draw`): off until the app turns it on.
    draw: draw::DrawHub,
    /// Team messenger: phones to booth and booth to phones (`team`).
    team: team::Inbox,
}

impl Hub {
    /// `pin` gates every route except the page itself; an empty or invalid PIN admits no one.
    pub fn new(initial: RemoteState, pin: String, on_action: ActionHandler) -> Arc<Self> {
        let (tx, _) = broadcast::channel(32);
        Arc::new(Self {
            state: RwLock::new(initial),
            tx,
            on_action,
            pin: std::sync::RwLock::new(pin),
            failures: Mutex::new(HashMap::new()),
            global: Mutex::new(Failures {
                count: 0,
                window_start: Instant::now(),
                locked_until: None,
            }),
            session: watch::Sender::new(0),
            closed: AtomicBool::new(false),
            draw: draw::DrawHub::default(),
            team: team::Inbox::default(),
        })
    }

    /// Pushes a freshly computed state and broadcasts it to every connected client -
    /// the integration point for a caller (e.g. `canticle-app`) whose real navigation
    /// logic lives outside this crate and outside the tokio runtime that's serving HTTP
    /// requests (a synchronous egui frame loop, in practice). Uses `blocking_write`
    /// specifically because of that: it's meant to be called from ordinary sync code,
    /// not from inside an async task.
    pub fn push_state(&self, state: RemoteState) {
        *self.state.blocking_write() = state.clone();
        let _ = self.tx.send(state);
    }

    pub fn current_state(&self) -> RemoteState {
        self.state.blocking_read().clone()
    }

    /// Replaces the PIN. Open WebSockets are closed, so every client must pair again, and
    /// the team message log is cleared so the new pairing starts with no history.
    pub fn set_pin(&self, pin: String) {
        *self.pin.write().unwrap_or_else(|e| e.into_inner()) = pin;
        self.team.clear();
        self.session.send_modify(|n| *n += 1);
    }

    /// Stops accepting requests, closes open WebSockets, and ends `serve`/`serve_listener`.
    pub fn shutdown(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.session.send_modify(|n| *n += 1);
    }

    /// Phone messages that arrived since the last call, oldest first.
    pub fn take_team_messages(&self) -> Vec<team::TeamMessage> {
        self.team.take_for_app()
    }

    /// A booth reply every paired phone sees on its Messages page.
    pub fn send_booth_message(&self, text: &str) -> Result<team::TeamMessage, team::TextError> {
        self.team.post_from_booth(text)
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    async fn wait_closed(&self) {
        let mut session = self.session.subscribe();
        while !self.is_closed() {
            if session.changed().await.is_err() {
                return;
            }
        }
    }

    fn pin_matches(&self, candidate: &str) -> bool {
        let pin = self.pin.read().unwrap_or_else(|e| e.into_inner());
        is_valid_pin(&pin)
            && candidate.len() <= 16
            && constant_time_eq(pin.as_bytes(), candidate.as_bytes())
    }

    fn locked_out(&self, client: Option<IpAddr>, now: Instant) -> bool {
        let failures = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        failures
            .get(&client)
            .and_then(|f| f.locked_until)
            .is_some_and(|until| now < until)
    }

    fn record_failure(&self, client: Option<IpAddr>, now: Instant) {
        let mut failures = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        if failures.len() >= MAX_TRACKED_CLIENTS {
            failures.retain(|_, f| {
                f.locked_until.is_some_and(|until| now < until)
                    || now.duration_since(f.window_start) < LOCKOUT
            });
        }
        let entry = failures.entry(client).or_insert(Failures {
            count: 0,
            window_start: now,
            locked_until: None,
        });
        if now.duration_since(entry.window_start) >= LOCKOUT {
            *entry = Failures {
                count: 0,
                window_start: now,
                locked_until: None,
            };
        }
        entry.count += 1;
        if entry.count >= MAX_FAILED_ATTEMPTS {
            *entry = Failures {
                count: 0,
                window_start: now,
                locked_until: Some(now + LOCKOUT),
            };
        }
    }

    fn globally_locked_out(&self, now: Instant) -> bool {
        let global = self.global.lock().unwrap_or_else(|e| e.into_inner());
        global.locked_until.is_some_and(|until| now < until)
    }

    fn record_global_failure(&self, now: Instant) {
        let mut global = self.global.lock().unwrap_or_else(|e| e.into_inner());
        if now.duration_since(global.window_start) >= GLOBAL_WINDOW {
            *global = Failures {
                count: 0,
                window_start: now,
                locked_until: global.locked_until,
            };
        }
        global.count += 1;
        if global.count >= GLOBAL_MAX_FAILED_ATTEMPTS {
            *global = Failures {
                count: 0,
                window_start: now,
                locked_until: Some(now + GLOBAL_LOCKOUT),
            };
        }
    }

    fn record_success(&self, client: Option<IpAddr>) {
        self.failures
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&client);
    }

    /// A self-contained demo/test handler: a plain `slide_index` counter clamped to
    /// `slide_count`, with no real show behind it.
    pub fn demo(slide_count: usize, pin: &str) -> Arc<Self> {
        Self::new(
            RemoteState {
                slide_text: "Slide 1".to_string(),
                slide_index: 0,
                slide_count,
                ..Default::default()
            },
            pin.to_string(),
            Box::new(|action, state| {
                let mut index = state.slide_index;
                match action {
                    RemoteAction::Next => {
                        index = (index + 1).min(state.slide_count.saturating_sub(1))
                    }
                    RemoteAction::Previous => index = index.saturating_sub(1),
                }
                RemoteState {
                    slide_text: format!("Slide {}", index + 1),
                    slide_index: index,
                    slide_count: state.slide_count,
                    ..Default::default()
                }
            }),
        )
    }
}

/// `/` and `/draw` (the pages, which ask for the PIN) are public; `/state`, `/action`,
/// `/ws`, `/draw/state` and `/draw/ops` need the PIN (`PIN_HEADER`, or `?pin=`).
pub fn router(hub: Arc<Hub>) -> Router {
    let protected = Router::new()
        .route("/state", get(get_state))
        .route("/action", post(post_action))
        .route("/ws", get(ws_upgrade))
        .route("/team", get(get_team).post(post_team))
        .merge(draw::protected_routes())
        .route_layer(middleware::from_fn_with_state(hub.clone(), require_pin));
    Router::new()
        .route("/", get(index_page))
        .route("/messages", get(messages_page))
        .route("/draw", get(draw::page))
        .merge(protected)
        .with_state(hub)
}

fn pin_from(req: &Request) -> Option<&str> {
    if let Some(value) = req.headers().get(PIN_HEADER) {
        return value.to_str().ok();
    }
    req.uri()
        .query()?
        .split('&')
        .find_map(|pair| pair.strip_prefix("pin="))
}

/// Browser pages from another site must not drive the remote with a stolen PIN. Requests
/// with no `Origin` (curl, native clients, some WebSocket handshakes) are allowed. When
/// `Origin` is set, its host must match this request's `Host` (the page we served).
fn origin_host_allowed(req: &Request) -> bool {
    let Some(origin) = req
        .headers()
        .get(axum::http::header::ORIGIN)
        .and_then(|v| v.to_str().ok())
    else {
        return true;
    };
    let Some(host_hdr) = req
        .headers()
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    let Some(origin_host) = origin_host(origin) else {
        return false;
    };
    let request_host = host_hdr.split(':').next().unwrap_or(host_hdr);
    origin_host.eq_ignore_ascii_case(request_host)
}

fn origin_host(origin: &str) -> Option<&str> {
    let rest = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"))?;
    let hostport = rest.split('/').next()?;
    Some(hostport.split(':').next().unwrap_or(hostport)).filter(|h| !h.is_empty())
}

async fn require_pin(State(hub): State<Arc<Hub>>, req: Request, next: Next) -> Response {
    if hub.is_closed() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if !origin_host_allowed(&req) {
        return (
            StatusCode::FORBIDDEN,
            "This page cannot control Canticle. Open the Remote address shown in Settings.",
        )
            .into_response();
    }
    let client = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0.ip());
    let now = Instant::now();
    // Checked before the PIN is compared, so a locked remote gives no right/wrong answer.
    if hub.globally_locked_out(now) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            "Too many wrong PINs from the network. Try again in a few minutes.",
        )
            .into_response();
    }
    if hub.locked_out(client, now) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            "Too many wrong PINs. Try again in a minute.",
        )
            .into_response();
    }
    if !pin_from(&req).is_some_and(|candidate| hub.pin_matches(candidate)) {
        hub.record_failure(client, now);
        hub.record_global_failure(now);
        return (StatusCode::UNAUTHORIZED, "PIN required").into_response();
    }
    hub.record_success(client);
    next.run(req).await
}

/// Binds and serves `router(hub)` on `addr` until `hub.shutdown()` - `0.0.0.0:5510` for
/// the real `REMOTE` port makes this LAN-reachable, not just localhost-reachable.
pub async fn serve(addr: SocketAddr, hub: Arc<Hub>) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    serve_listener(listener, hub).await
}

/// `serve` on an already-bound listener (so a caller can report a bind error at once).
pub async fn serve_listener(
    listener: tokio::net::TcpListener,
    hub: Arc<Hub>,
) -> std::io::Result<()> {
    let shutdown_hub = hub.clone();
    axum::serve(
        listener,
        router(hub).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move { shutdown_hub.wait_closed().await })
    .await
}

/// FreeShow/ProPresenter "fusion" look: FreeShow's actual default-theme colors (ported
/// from the real `src/frontend/components/settings/tabs/defaultThemes.ts` - `#1e1e21`/
/// `#2c2c31`/`#161618`/`#0f0f11` neutral graphite backgrounds, soft-white accent, `#ececef` text) laid
/// out the way a ProPresenter-style remote reads: a header bar with a live-connection
/// pulse + slide counter, one big centered current-slide display, and a bottom control
/// bar with large, thumb-friendly tap targets. Keyboard arrows and swipe gestures both
/// drive the same two real actions this page has always had - no new functionality here,
/// just the visual design task #21's remote control page was missing.
async fn index_page() -> Html<&'static str> {
    Html(
        r#"<!doctype html>
<html>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, maximum-scale=1, user-scalable=no">
<title>Canticle Remote</title>
<style>
  :root {
    --primary: #1e1e21;
    --primary-lighter: #2c2c31;
    --primary-darker: #161618;
    --primary-darkest: #0f0f11;
    --secondary: #e6e6ea;
    --secondary-text: #ececef;
  }
  * { box-sizing: border-box; -webkit-tap-highlight-color: transparent; }
  html, body { margin: 0; height: 100%; background: var(--primary-darkest); color: var(--secondary-text); font-family: -apple-system, "Segoe UI", Roboto, sans-serif; overflow: hidden; }
  body { display: flex; flex-direction: column; height: 100vh; }

  header { display: flex; align-items: center; justify-content: space-between; padding: 0.9rem 1.2rem; background: var(--primary); border-bottom: 1px solid var(--primary-lighter); flex-shrink: 0; }
  .brand { display: flex; align-items: center; gap: 0.6rem; font-weight: 600; letter-spacing: 0.02em; }
  .brand .dot { width: 10px; height: 10px; border-radius: 50%; background: var(--secondary); box-shadow: 0 0 8px rgba(255,255,255,0.35); }
  .status { display: flex; align-items: center; gap: 0.5rem; font-size: 0.8rem; color: #9aa0b0; }
  .status .pulse { width: 8px; height: 8px; border-radius: 50%; background: #3ddc84; animation: pulse 1.6s ease-in-out infinite; }
  .status .pulse.offline { background: #555; animation: none; }
  @keyframes pulse { 0%, 100% { opacity: 1; } 50% { opacity: 0.35; } }
  .counter { font-size: 0.8rem; color: #9aa0b0; font-variant-numeric: tabular-nums; min-width: 3.5rem; text-align: right; }

  .plan { display: flex; flex-wrap: wrap; gap: 0.4rem 1.4rem; padding: 0.6rem 1.2rem; background: var(--primary-darker); border-bottom: 1px solid var(--primary-lighter); font-size: 0.85rem; color: #c8cbd6; }
  .plan[hidden] { display: none; }
  .plan b { color: var(--secondary); font-weight: 600; margin-right: 0.3rem; text-transform: uppercase; font-size: 0.72rem; letter-spacing: 0.06em; }
  main { flex: 1; display: flex; align-items: center; justify-content: center; padding: 2rem 1.5rem; text-align: center; overflow-y: auto; }
  #slide { font-size: clamp(1.4rem, 5vw, 2.6rem); line-height: 1.35; font-weight: 600; white-space: pre-wrap; max-width: 46rem; transition: opacity 0.15s ease; }
  #slide.empty { color: #5c6170; font-weight: 400; font-style: italic; font-size: 1.2rem; }

  footer { display: flex; gap: 0.8rem; padding: 1rem 1.2rem calc(1rem + env(safe-area-inset-bottom)); background: var(--primary); border-top: 1px solid var(--primary-lighter); flex-shrink: 0; }
  button { flex: 1; border: none; border-radius: 14px; padding: 1.1rem 0; font-size: 1.6rem; background: var(--primary-lighter); color: var(--secondary-text); cursor: pointer; transition: transform 0.08s ease, background 0.15s ease; user-select: none; }
  button:active { transform: scale(0.96); background: #3a3a41; }
  button.next { background: var(--secondary); color: #111113; }
  button.next:active { background: #c8c8ce; }

  .gate { position: fixed; inset: 0; display: flex; align-items: center; justify-content: center; padding: 1.5rem; background: rgba(15,15,17,0.97); z-index: 10; }
  .gate[hidden] { display: none; }
  .gate form { width: 100%; max-width: 20rem; display: flex; flex-direction: column; gap: 0.8rem; text-align: center; }
  .gate-title { font-size: 1.3rem; font-weight: 600; }
  .gate-hint { font-size: 0.85rem; color: #9aa0b0; line-height: 1.4; }
  .gate input { font-size: 2rem; letter-spacing: 0.4em; text-align: center; padding: 0.7rem 0 0.7rem 0.4em; border-radius: 12px; border: 1px solid var(--primary-lighter); background: var(--primary); color: var(--secondary-text); width: 100%; }
  .gate-error { min-height: 1.2em; font-size: 0.85rem; color: #ff6b6b; }
  .gate button { flex: none; font-size: 1.1rem; }
</style>
</head>
<body>
<header>
  <div class="brand"><span class="dot"></span>Canticle Remote</div>
  <div class="status"><span class="pulse" id="pulse"></span><span id="status-text">connecting…</span></div>
  <a class="counter" href="/messages" style="color:#a1a1a6;text-decoration:none">Messages</a>
  <div class="counter" id="counter"></div>
</header>
<div id="plan" class="plan" hidden><span><b>Now</b> <span id="now"></span></span><span><b>Next</b> <span id="next"></span></span></div>
<main><div id="slide" class="empty">...</div></main>
<footer>
  <button onclick="act('previous')" aria-label="Previous slide">⟵</button>
  <button class="next" onclick="act('next')" aria-label="Next slide">⟶</button>
</footer>
<div id="pin-gate" class="gate" hidden>
  <form id="pin-form" autocomplete="off">
    <div class="gate-title">Enter the Remote PIN</div>
    <div class="gate-hint">On the presentation computer: Canticle › Settings › Remote Control.</div>
    <input id="pin-input" type="password" inputmode="numeric" pattern="[0-9]*" maxlength="6" aria-label="PIN">
    <div id="pin-error" class="gate-error"></div>
    <button type="submit" class="next">Connect</button>
  </form>
</div>
<script>
  const PIN_KEY = 'proworship-remote-pin';
  const slideEl = document.getElementById('slide');
  const pulseEl = document.getElementById('pulse');
  const statusEl = document.getElementById('status-text');
  const counterEl = document.getElementById('counter');
  const gateEl = document.getElementById('pin-gate');
  const pinInput = document.getElementById('pin-input');
  const pinError = document.getElementById('pin-error');
  let pin = null;
  try { pin = localStorage.getItem(PIN_KEY); } catch (e) {}
  let ws = null;
  let retryTimer = null;

  function savePin(value) {
    pin = value;
    try { if (value) localStorage.setItem(PIN_KEY, value); else localStorage.removeItem(PIN_KEY); } catch (e) {}
  }

  function setStatus(text, online) {
    statusEl.textContent = text;
    pulseEl.classList.toggle('offline', !online);
  }

  function closeWs() {
    if (ws) { ws.onclose = null; ws.close(); ws = null; }
  }

  function askForPin(message) {
    savePin(null);
    closeWs();
    clearTimeout(retryTimer);
    setStatus('not paired', false);
    pinError.textContent = message || '';
    pinInput.value = '';
    gateEl.hidden = false;
    pinInput.focus();
  }

  function render(state) {
    const hasText = state.slide_text && state.slide_text.trim().length > 0;
    slideEl.textContent = hasText ? state.slide_text : '(blank slide)';
    slideEl.classList.toggle('empty', !hasText);
    counterEl.textContent = state.slide_count ? (state.slide_index + 1) + ' / ' + state.slide_count : '';
    const plan = document.getElementById('plan');
    plan.hidden = !(state.now || state.next);
    document.getElementById('now').textContent = state.now || '—';
    const next = state.next ? state.next + (state.next_section ? '  ·  then ' + state.next_section : '') : (state.next_section || 'End of plan');
    document.getElementById('next').textContent = next;
  }

  function retry(ms) {
    clearTimeout(retryTimer);
    retryTimer = setTimeout(connect, ms);
  }

  // Checks the PIN with /state first: a refused WebSocket handshake doesn't say why.
  async function connect() {
    clearTimeout(retryTimer);
    if (!pin) { askForPin(''); return; }
    let resp;
    try {
      resp = await fetch('/state', { headers: { 'X-ProWorship-Pin': pin }, cache: 'no-store' });
    } catch (e) {
      setStatus('reconnecting…', false);
      retry(2000);
      return;
    }
    if (resp.status === 401) { askForPin('That PIN didn’t work. Check Settings › Remote Control.'); return; }
    if (resp.status === 429) {
      gateEl.hidden = false;
      pinError.textContent = 'Too many wrong PINs. Wait a minute, then try again.';
      setStatus('locked', false);
      return;
    }
    if (!resp.ok) { setStatus('reconnecting…', false); retry(2000); return; }
    gateEl.hidden = true;
    render(await resp.json());
    openWs();
  }

  function openWs() {
    closeWs();
    const scheme = location.protocol === 'https:' ? 'wss://' : 'ws://';
    const socket = new WebSocket(scheme + location.host + '/ws?pin=' + encodeURIComponent(pin));
    ws = socket;
    socket.onopen = () => setStatus('connected', true);
    socket.onmessage = (e) => render(JSON.parse(e.data));
    socket.onclose = () => { ws = null; setStatus('reconnecting…', false); retry(1000); };
    socket.onerror = () => socket.close();
  }

  document.getElementById('pin-form').addEventListener('submit', (e) => {
    e.preventDefault();
    const value = pinInput.value.trim();
    if (!/^[0-9]{6}$/.test(value)) { pinError.textContent = 'Enter the 6-digit PIN.'; return; }
    savePin(value);
    connect();
  });

  async function act(action) {
    if (!pin) { askForPin(''); return; }
    try {
      const resp = await fetch('/action', { method: 'POST', headers: { 'Content-Type': 'application/json', 'X-ProWorship-Pin': pin }, body: JSON.stringify({ action }) });
      if (resp.status === 401) askForPin('The PIN changed. Enter the new one.');
    } catch (e) {}
  }

  connect();

  document.addEventListener('keydown', (e) => {
    if (!gateEl.hidden) return;
    if (e.key === 'ArrowRight' || e.key === ' ') act('next');
    if (e.key === 'ArrowLeft') act('previous');
  });

  let touchStartX = null;
  document.addEventListener('touchstart', (e) => { touchStartX = gateEl.hidden ? e.touches[0].clientX : null; });
  document.addEventListener('touchend', (e) => {
    if (touchStartX === null) return;
    const dx = e.changedTouches[0].clientX - touchStartX;
    if (Math.abs(dx) > 60) act(dx < 0 ? 'next' : 'previous');
    touchStartX = null;
  });
</script>
</body>
</html>"#,
    )
}

async fn messages_page() -> Html<&'static str> {
    Html(team::PAGE)
}

#[derive(Deserialize)]
struct TeamQuery {
    #[serde(default)]
    after: u64,
}

async fn get_team(
    State(hub): State<Arc<Hub>>,
    axum::extract::Query(query): axum::extract::Query<TeamQuery>,
) -> Json<Vec<team::TeamMessage>> {
    Json(hub.team.after(query.after))
}

#[derive(Deserialize)]
struct TeamPost {
    #[serde(default)]
    from: String,
    text: String,
}

async fn post_team(
    State(hub): State<Arc<Hub>>,
    connect: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    Json(post): Json<TeamPost>,
) -> Response {
    let client = connect.map(|info| info.0 .0.ip());
    match hub
        .team
        .post_from_phone(client, &post.from, &post.text, Instant::now())
    {
        Ok(message) => Json(message).into_response(),
        Err(e @ team::PostError::TooMany) => {
            (StatusCode::TOO_MANY_REQUESTS, e.to_string()).into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

async fn get_state(State(hub): State<Arc<Hub>>) -> Json<RemoteState> {
    Json(hub.state.read().await.clone())
}

#[derive(Deserialize)]
struct ActionRequest {
    action: RemoteAction,
}

async fn post_action(
    State(hub): State<Arc<Hub>>,
    Json(req): Json<ActionRequest>,
) -> Json<RemoteState> {
    let mut state = hub.state.write().await;
    *state = (hub.on_action)(req.action, &state);
    let _ = hub.tx.send(state.clone());
    Json(state.clone())
}

async fn ws_upgrade(ws: WebSocketUpgrade, State(hub): State<Arc<Hub>>) -> impl IntoResponse {
    // Subscribed before the upgrade, so a PIN change in between still closes this socket.
    let session = hub.session.subscribe();
    ws.on_upgrade(move |socket| handle_socket(socket, hub, session))
}

async fn handle_socket(mut socket: WebSocket, hub: Arc<Hub>, mut session: watch::Receiver<u64>) {
    let mut rx = hub.tx.subscribe();
    let initial = hub.state.read().await.clone();
    if hub.is_closed()
        || socket
            .send(Message::Text(
                serde_json::to_string(&initial).unwrap_or_default().into(),
            ))
            .await
            .is_err()
    {
        return;
    }

    loop {
        tokio::select! {
            _ = session.changed() => break,
            update = rx.recv() => match update {
                Ok(state) => {
                    if socket.send(Message::Text(serde_json::to_string(&state).unwrap_or_default().into())).await.is_err() {
                        return;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            },
        }
    }
    let _ = socket.send(Message::Close(None)).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{header, Method};
    use futures_util::{SinkExt, StreamExt};
    use tower::ServiceExt;

    const PIN: &str = "482916";

    fn request(
        method: Method,
        uri: &str,
        pin: Option<&str>,
        body: Option<&str>,
    ) -> axum::http::Request<Body> {
        let mut builder = axum::http::Request::builder().method(method).uri(uri);
        if let Some(pin) = pin {
            builder = builder.header(PIN_HEADER, pin);
        }
        match body {
            Some(body) => builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
            None => builder.body(Body::empty()).unwrap(),
        }
    }

    fn from_client(mut req: axum::http::Request<Body>, ip: [u8; 4]) -> axum::http::Request<Body> {
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from((ip, 50000))));
        req
    }

    fn next_action(pin: Option<&str>) -> axum::http::Request<Body> {
        request(Method::POST, "/action", pin, Some(r#"{"action":"next"}"#))
    }

    async fn status(hub: &Arc<Hub>, req: axum::http::Request<Body>) -> StatusCode {
        router(hub.clone()).oneshot(req).await.unwrap().status()
    }

    async fn body_text(hub: &Arc<Hub>, req: axum::http::Request<Body>) -> (StatusCode, String) {
        let resp = router(hub.clone()).oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    #[tokio::test]
    async fn the_page_asks_for_exactly_six_digits() {
        let hub = Hub::demo(5, PIN);
        let (_, page) = body_text(&hub, request(Method::GET, "/", None, None)).await;
        assert!(page.contains("{6}$/") && page.contains("6-digit PIN"));
        assert!(!page.contains("{4,6}") && !page.contains("4–6"));
    }

    #[test]
    fn a_new_pin_clears_the_team_messages() {
        let hub = Hub::demo(5, PIN);
        hub.send_booth_message("Soundcheck at 9").unwrap();
        assert_eq!(hub.team.after(0).len(), 1);
        hub.set_pin("193746".into());
        assert!(hub.team.after(0).is_empty());
    }

    #[tokio::test]
    async fn the_page_itself_is_public_and_asks_for_the_pin() {
        let hub = Hub::demo(5, PIN);
        let (code, page) = body_text(&hub, request(Method::GET, "/", None, None)).await;
        assert_eq!(code, StatusCode::OK);
        assert!(page.contains("pin-gate") && page.contains("localStorage"));
        assert!(!page.contains(PIN), "the page must never embed the PIN");
    }

    #[tokio::test]
    async fn state_and_action_without_a_pin_are_401_and_change_nothing() {
        let hub = Hub::demo(5, PIN);
        assert_eq!(
            status(&hub, request(Method::GET, "/state", None, None)).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            status(&hub, next_action(None)).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(hub.state.read().await.slide_index, 0);
    }

    #[tokio::test]
    async fn a_wrong_pin_is_401_in_the_header_or_the_query() {
        let hub = Hub::demo(5, PIN);
        assert_eq!(
            status(&hub, request(Method::GET, "/state", Some("000000"), None)).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            status(&hub, next_action(Some("48291"))).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            status(&hub, next_action(Some("4829160"))).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            status(&hub, request(Method::GET, "/state?pin=111111", None, None)).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(hub.state.read().await.slide_index, 0);
    }

    #[tokio::test]
    async fn the_right_pin_reads_state_and_moves_slides() {
        let hub = Hub::demo(5, PIN);
        let (code, body) = body_text(&hub, request(Method::GET, "/state", Some(PIN), None)).await;
        assert_eq!(code, StatusCode::OK);
        let state: RemoteState = serde_json::from_str(&body).unwrap();
        assert_eq!((state.slide_index, state.slide_count), (0, 5));

        assert_eq!(status(&hub, next_action(Some(PIN))).await, StatusCode::OK);
        assert_eq!(hub.state.read().await.slide_index, 1);
        assert_eq!(
            status(
                &hub,
                request(
                    Method::POST,
                    "/action",
                    Some(PIN),
                    Some(r#"{"action":"previous"}"#)
                )
            )
            .await,
            StatusCode::OK
        );
        assert_eq!(
            status(
                &hub,
                request(
                    Method::POST,
                    "/action",
                    Some(PIN),
                    Some(r#"{"action":"previous"}"#)
                )
            )
            .await,
            StatusCode::OK
        );
        assert_eq!(
            hub.state.read().await.slide_index,
            0,
            "previous does not go below zero"
        );

        assert_eq!(
            status(
                &hub,
                request(Method::GET, &format!("/state?pin={PIN}"), None, None)
            )
            .await,
            StatusCode::OK
        );
    }

    #[tokio::test]
    async fn the_websocket_upgrade_is_checked_for_the_pin() {
        let hub = Hub::demo(5, PIN);
        let upgrade = |uri: &str| {
            axum::http::Request::builder()
                .uri(uri)
                .header(header::CONNECTION, "upgrade")
                .header(header::UPGRADE, "websocket")
                .header(header::SEC_WEBSOCKET_VERSION, "13")
                .header(header::SEC_WEBSOCKET_KEY, "dGhlIHNhbXBsZSBub25jZQ==")
                .body(Body::empty())
                .unwrap()
        };
        assert_eq!(status(&hub, upgrade("/ws")).await, StatusCode::UNAUTHORIZED);
        assert_eq!(
            status(&hub, upgrade("/ws?pin=123456")).await,
            StatusCode::UNAUTHORIZED
        );
        // With the right PIN the request gets past the check (oneshot has no real
        // connection to upgrade, so axum refuses the upgrade itself instead).
        assert_ne!(
            status(&hub, upgrade(&format!("/ws?pin={PIN}"))).await,
            StatusCode::UNAUTHORIZED
        );
    }

    #[tokio::test]
    async fn an_empty_or_malformed_pin_admits_no_one() {
        for pin in ["", "12", "abcdef"] {
            let hub = Hub::demo(5, pin);
            assert_eq!(
                status(&hub, request(Method::GET, "/state", Some(pin), None)).await,
                StatusCode::UNAUTHORIZED,
                "pin {pin:?}"
            );
        }
    }

    #[tokio::test]
    async fn repeated_wrong_pins_lock_out_that_client_only() {
        let hub = Hub::demo(5, PIN);
        let attacker = [192, 168, 1, 50];
        for _ in 0..MAX_FAILED_ATTEMPTS {
            assert_eq!(
                status(&hub, from_client(next_action(Some("999999")), attacker)).await,
                StatusCode::UNAUTHORIZED
            );
        }
        // Locked out: even the right PIN is refused for now.
        assert_eq!(
            status(&hub, from_client(next_action(Some(PIN)), attacker)).await,
            StatusCode::TOO_MANY_REQUESTS
        );
        assert_eq!(hub.state.read().await.slide_index, 0);
        // Another device on the LAN is unaffected.
        assert_eq!(
            status(&hub, from_client(next_action(Some(PIN)), [192, 168, 1, 20])).await,
            StatusCode::OK
        );
    }

    #[test]
    fn a_lockout_expires_and_a_success_resets_the_count() {
        let hub = Hub::demo(5, PIN);
        let client = Some(IpAddr::from([10, 0, 0, 2]));
        let start = Instant::now();
        for _ in 0..MAX_FAILED_ATTEMPTS {
            hub.record_failure(client, start);
        }
        assert!(hub.locked_out(client, start));
        assert!(!hub.locked_out(client, start + LOCKOUT));

        let other = Some(IpAddr::from([10, 0, 0, 3]));
        for _ in 0..MAX_FAILED_ATTEMPTS - 1 {
            hub.record_failure(other, start);
        }
        hub.record_success(other);
        hub.record_failure(other, start);
        assert!(!hub.locked_out(other, start));
    }

    #[tokio::test]
    async fn many_clients_together_exhaust_the_global_budget() {
        let hub = Hub::demo(5, PIN);
        // One wrong PIN each from many addresses: none is locked out on its own.
        for n in 0..GLOBAL_MAX_FAILED_ATTEMPTS {
            let ip = [10, 1, (n / 200) as u8, (n % 200) as u8 + 1];
            assert_eq!(
                status(&hub, from_client(next_action(Some("999999")), ip)).await,
                StatusCode::UNAUTHORIZED
            );
        }
        // Now even a fresh address with the right PIN is refused, and nothing moved.
        assert_eq!(
            status(&hub, from_client(next_action(Some(PIN)), [172, 16, 0, 9])).await,
            StatusCode::TOO_MANY_REQUESTS
        );
        assert_eq!(
            status(
                &hub,
                from_client(next_action(Some("999999")), [172, 16, 0, 10])
            )
            .await,
            StatusCode::TOO_MANY_REQUESTS
        );
        assert_eq!(hub.state.read().await.slide_index, 0);
    }

    #[test]
    fn a_global_lockout_expires_and_a_right_pin_does_not_reset_the_budget() {
        let hub = Hub::demo(5, PIN);
        let start = Instant::now();
        for _ in 0..GLOBAL_MAX_FAILED_ATTEMPTS - 1 {
            hub.record_global_failure(start);
        }
        // A successful login by one client does not wipe the shared count.
        hub.record_success(Some(IpAddr::from([10, 0, 0, 2])));
        assert!(!hub.globally_locked_out(start));
        hub.record_global_failure(start);
        assert!(hub.globally_locked_out(start));
        assert!(hub.globally_locked_out(start + GLOBAL_LOCKOUT - Duration::from_secs(1)));
        assert!(!hub.globally_locked_out(start + GLOBAL_LOCKOUT));

        // Failures spread over more than the window never add up to a lockout.
        let slow = Hub::demo(5, PIN);
        for i in 0..GLOBAL_MAX_FAILED_ATTEMPTS * 2 {
            slow.record_global_failure(start + GLOBAL_WINDOW * i);
        }
        assert!(!slow.globally_locked_out(start + GLOBAL_WINDOW * GLOBAL_MAX_FAILED_ATTEMPTS * 2));
    }

    #[tokio::test]
    async fn a_foreign_origin_cannot_drive_the_remote() {
        let hub = Hub::demo(5, PIN);
        use axum::http::{header, Method, Request};
        let evil = Request::builder()
            .method(Method::POST)
            .uri("/action")
            .header(PIN_HEADER, PIN)
            .header(header::HOST, "192.168.1.10:5510")
            .header(header::ORIGIN, "https://evil.example")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"action":"next"}"#))
            .unwrap();
        assert_eq!(status(&hub, evil).await, StatusCode::FORBIDDEN);
        assert_eq!(hub.state.read().await.slide_index, 0);

        let same = Request::builder()
            .method(Method::POST)
            .uri("/action")
            .header(PIN_HEADER, PIN)
            .header(header::HOST, "192.168.1.10:5510")
            .header(header::ORIGIN, "http://192.168.1.10:5510")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"action":"next"}"#))
            .unwrap();
        assert_eq!(status(&hub, same).await, StatusCode::OK);
        assert_eq!(hub.state.read().await.slide_index, 1);
    }

    #[test]
    fn origin_host_parses_scheme_host_and_port() {
        assert_eq!(
            super::origin_host("http://192.168.1.10:5510/"),
            Some("192.168.1.10")
        );
        assert_eq!(
            super::origin_host("https://evil.example"),
            Some("evil.example")
        );
        assert_eq!(super::origin_host("not-a-url"), None);
    }

    #[tokio::test]
    async fn a_new_pin_replaces_the_old_one() {
        let hub = Hub::demo(5, PIN);
        hub.set_pin("246810".to_string());
        assert_eq!(
            status(&hub, request(Method::GET, "/state", Some(PIN), None)).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            status(&hub, request(Method::GET, "/state", Some("246810"), None)).await,
            StatusCode::OK
        );
    }

    #[tokio::test]
    async fn a_shut_down_hub_refuses_everything() {
        let hub = Hub::demo(5, PIN);
        hub.shutdown();
        assert_eq!(
            status(&hub, next_action(Some(PIN))).await,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(hub.state.read().await.slide_index, 0);
    }

    #[tokio::test]
    async fn the_action_queue_holds_at_most_its_capacity() {
        let (handler, mut rx) = queued_actions(4);
        let hub = Hub::new(RemoteState::default(), PIN.to_string(), handler);
        for _ in 0..20 {
            assert_eq!(status(&hub, next_action(Some(PIN))).await, StatusCode::OK);
        }
        let mut queued = 0;
        while rx.try_recv().is_ok() {
            queued += 1;
        }
        assert_eq!(queued, 4, "extra actions are dropped, not queued");
    }

    fn team_post(pin: Option<&str>, body: &str) -> axum::http::Request<Body> {
        request(Method::POST, "/team", pin, Some(body))
    }

    #[tokio::test]
    async fn team_messages_need_the_pin() {
        let hub = Hub::demo(5, PIN);
        assert_eq!(
            status(&hub, request(Method::GET, "/team", None, None)).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            status(
                &hub,
                team_post(Some("000000"), r#"{"from":"Bass","text":"Ready"}"#)
            )
            .await,
            StatusCode::UNAUTHORIZED
        );
        assert!(hub.take_team_messages().is_empty());
        // The page itself is public, like `/`.
        let (code, page) = body_text(&hub, request(Method::GET, "/messages", None, None)).await;
        assert_eq!(code, StatusCode::OK);
        assert!(page.contains("Messages to the booth") && !page.contains(PIN));
    }

    #[tokio::test]
    async fn phones_and_the_booth_share_one_message_list() {
        let hub = Hub::demo(5, PIN);
        let (code, body) = body_text(
            &hub,
            from_client(
                team_post(
                    Some(PIN),
                    r#"{"from":"Pastor","text":"  Two more minutes "}"#,
                ),
                [192, 168, 1, 30],
            ),
        )
        .await;
        assert_eq!(code, StatusCode::OK);
        let sent: team::TeamMessage = serde_json::from_str(&body).unwrap();
        assert_eq!(
            (sent.from.as_str(), sent.text.as_str()),
            ("Pastor", "Two more minutes")
        );
        let taken = hub.take_team_messages();
        assert_eq!(taken, vec![sent.clone()]);

        let reply = hub.send_booth_message("Got it").unwrap();
        let (_, body) = body_text(
            &hub,
            request(
                Method::GET,
                &format!("/team?after={}", sent.id),
                Some(PIN),
                None,
            ),
        )
        .await;
        let newer: Vec<team::TeamMessage> = serde_json::from_str(&body).unwrap();
        assert_eq!(newer, vec![reply]);
        let (_, body) = body_text(&hub, request(Method::GET, "/team", Some(PIN), None)).await;
        let all: Vec<team::TeamMessage> = serde_json::from_str(&body).unwrap();
        assert_eq!(all.len(), 2);
    }

    #[tokio::test]
    async fn bad_or_too_many_team_messages_are_refused() {
        let hub = Hub::demo(5, PIN);
        let phone = [192, 168, 1, 31];
        let long = format!(r#"{{"text":"{}"}}"#, "x".repeat(team::MAX_TEXT_CHARS + 1));
        let (code, text) = body_text(&hub, from_client(team_post(Some(PIN), &long), phone)).await;
        assert_eq!(code, StatusCode::BAD_REQUEST);
        assert!(text.contains("140"));
        assert_eq!(
            status(
                &hub,
                from_client(team_post(Some(PIN), r#"{"text":"  "}"#), phone)
            )
            .await,
            StatusCode::BAD_REQUEST
        );
        for _ in 2..team::CLIENT_BURST {
            assert_eq!(
                status(
                    &hub,
                    from_client(team_post(Some(PIN), r#"{"text":"hi"}"#), phone)
                )
                .await,
                StatusCode::OK
            );
        }
        assert_eq!(
            status(
                &hub,
                from_client(team_post(Some(PIN), r#"{"text":"hi"}"#), phone)
            )
            .await,
            StatusCode::TOO_MANY_REQUESTS
        );
        assert_eq!(hub.take_team_messages().len(), team::CLIENT_BURST - 2);
        assert!(hub.send_booth_message(" ").is_err());
    }

    #[test]
    fn generated_pins_are_six_random_digits() {
        let pins: std::collections::HashSet<_> = (0..20).map(|_| generate_pin()).collect();
        assert!(pins.iter().all(|p| p.len() == 6 && is_valid_pin(p)));
        assert!(pins.len() > 1, "PINs should differ");
        assert!(
            is_valid_pin("004213")
                && !is_valid_pin("0042")
                && !is_valid_pin("123")
                && !is_valid_pin("1234567")
                && !is_valid_pin("12a4")
        );
    }

    #[test]
    fn constant_time_eq_compares_whole_values() {
        assert!(constant_time_eq(b"482916", b"482916"));
        assert!(!constant_time_eq(b"482916", b"482917"));
        assert!(!constant_time_eq(b"482916", b"48291"));
        assert!(!constant_time_eq(b"", b"0"));
    }

    /// Live push over a loopback-only socket (127.0.0.1, ephemeral port): a real
    /// WebSocket client with the PIN gets pushes, and is disconnected when the PIN changes.
    #[tokio::test]
    async fn a_paired_websocket_client_receives_live_pushes_until_the_pin_changes() {
        let hub = Hub::demo(5, PIN);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(serve_listener(listener, hub.clone()));

        let (ws_stream, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws?pin={PIN}"))
            .await
            .expect("websocket handshake");
        let (mut write, mut read) = ws_stream.split();
        let first = read
            .next()
            .await
            .expect("initial push")
            .expect("valid ws message");
        let initial: RemoteState = serde_json::from_str(first.to_text().unwrap()).unwrap();
        assert_eq!(initial.slide_index, 0);

        assert_eq!(status(&hub, next_action(Some(PIN))).await, StatusCode::OK);
        let pushed = read
            .next()
            .await
            .expect("pushed update")
            .expect("valid ws message");
        let pushed: RemoteState = serde_json::from_str(pushed.to_text().unwrap()).unwrap();
        assert_eq!(pushed.slide_index, 1);

        hub.set_pin(generate_pin());
        let closed = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match read.next().await {
                    None
                    | Some(Err(_))
                    | Some(Ok(tokio_tungstenite::tungstenite::Message::Close(_))) => return true,
                    Some(Ok(_)) => continue,
                }
            }
        })
        .await
        .unwrap_or(false);
        assert!(closed, "changing the PIN must disconnect paired sockets");
        let _ = write.close().await;

        let rejected = tokio_tungstenite::connect_async(format!("ws://{addr}/ws")).await;
        assert!(
            rejected.is_err(),
            "a handshake without the PIN must be refused"
        );
        hub.shutdown();
    }
}

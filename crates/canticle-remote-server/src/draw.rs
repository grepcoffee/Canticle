//! Draw from a phone or tablet: a page at `/draw` that sends pen, highlighter, shape,
//! word, spotlight and laser operations to the app.
//!
//! This crate only carries them. `POST /draw/ops` queues each batch (raw JSON, at most
//! `MAX_OPS_PER_BATCH` operations) for the app, which validates every field before
//! applying it. `GET /draw/state` returns whatever the app last pushed with
//! `Hub::push_draw_view` (the slide's word boxes and current marks). Both need the PIN,
//! like every other protected route, and both refuse while drawing is turned off.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::{
    extract::{ConnectInfo, DefaultBodyLimit, Extension, State},
    http::{header, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use tokio::sync::mpsc;

use crate::sessions::Access;
use crate::Hub;

/// Operations in one request; a larger batch is refused whole.
pub const MAX_OPS_PER_BATCH: usize = 200;
/// Largest request body `/draw/ops` reads.
pub const MAX_BODY_BYTES: usize = 256 * 1024;
/// Batches accepted per second from all phones together; more get 429.
pub const MAX_BATCHES_PER_SECOND: u32 = 60;
/// Batches accepted per second from one phone (the page sends at most 25).
pub const MAX_BATCHES_PER_CLIENT_SECOND: u32 = 30;
/// `/draw/state` reads per second from one phone (the page polls about once a second).
pub const MAX_STATE_READS_PER_CLIENT_SECOND: u32 = 5;
/// Past this many tracked phones, entries from earlier seconds are dropped.
const MAX_TRACKED_CLIENTS: usize = 256;

/// Called when a batch is queued, so the app can pick it up now instead of on its next
/// idle repaint.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Requests counted per client address in one-second windows.
#[derive(Default)]
struct PerClient(HashMap<Option<IpAddr>, (Instant, u32)>);

impl PerClient {
    fn allow(&mut self, client: Option<IpAddr>, now: Instant, limit: u32) -> bool {
        let second = Duration::from_secs(1);
        if self.0.len() >= MAX_TRACKED_CLIENTS {
            self.0
                .retain(|_, (start, _)| now.duration_since(*start) < second);
            if self.0.len() >= MAX_TRACKED_CLIENTS {
                // Hundreds of addresses in one second: forget them rather than grow.
                self.0.clear();
            }
        }
        let entry = self.0.entry(client).or_insert((now, 0));
        if now.duration_since(entry.0) >= second {
            *entry = (now, 0);
        }
        entry.1 += 1;
        entry.1 <= limit
    }
}

/// One request's operations, numbered so a phone can tell when the app has applied it.
#[derive(Debug, Clone, PartialEq)]
pub struct DrawBatch {
    pub seq: u64,
    pub ops: Vec<serde_json::Value>,
    /// Speaker session scope that sent this batch. Rechecked when the app applies it.
    pub item_scope: Option<String>,
}

pub(crate) struct DrawHub {
    enabled: AtomicBool,
    /// JSON pushed by the app; `null` until then.
    view: std::sync::RwLock<Arc<str>>,
    tx: Mutex<Option<mpsc::Sender<DrawBatch>>>,
    seq: AtomicU64,
    rate: Mutex<(Instant, u32)>,
    batches_per_client: Mutex<PerClient>,
    reads_per_client: Mutex<PerClient>,
    wake: Mutex<Option<Waker>>,
}

impl Default for DrawHub {
    fn default() -> Self {
        Self {
            enabled: AtomicBool::new(false),
            view: std::sync::RwLock::new(Arc::from("null")),
            tx: Mutex::new(None),
            seq: AtomicU64::new(0),
            rate: Mutex::new((Instant::now(), 0)),
            batches_per_client: Mutex::default(),
            reads_per_client: Mutex::default(),
            wake: Mutex::new(None),
        }
    }
}

impl DrawHub {
    fn client_may_send(&self, client: Option<IpAddr>, now: Instant) -> bool {
        self.batches_per_client
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .allow(client, now, MAX_BATCHES_PER_CLIENT_SECOND)
    }

    fn client_may_read(&self, client: Option<IpAddr>, now: Instant) -> bool {
        self.reads_per_client
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .allow(client, now, MAX_STATE_READS_PER_CLIENT_SECOND)
    }

    fn within_rate(&self, now: Instant) -> bool {
        let mut rate = self.rate.lock().unwrap_or_else(|e| e.into_inner());
        if now.duration_since(rate.0) >= Duration::from_secs(1) {
            *rate = (now, 0);
        }
        rate.1 += 1;
        rate.1 <= MAX_BATCHES_PER_SECOND
    }
}

impl Hub {
    /// Turns drawing from phones on or off. Off refuses `/draw/state` and `/draw/ops`.
    pub fn set_draw_enabled(&self, enabled: bool) {
        self.draw.enabled.store(enabled, Ordering::SeqCst);
    }

    pub fn draw_enabled(&self) -> bool {
        self.draw.enabled.load(Ordering::SeqCst)
    }

    /// What phones see: a JSON value the app builds (word boxes, marks, last applied
    /// batch). Not checked here; the app is trusted, phones are not.
    pub fn push_draw_view(&self, json: String) {
        *self.draw.view.write().unwrap_or_else(|e| e.into_inner()) = Arc::from(json);
    }

    /// Runs `wake` each time a phone batch is queued (the app passes a repaint request,
    /// so strokes show without waiting for the next idle frame).
    pub fn set_draw_waker(&self, wake: Waker) {
        *self.draw.wake.lock().unwrap_or_else(|e| e.into_inner()) = Some(wake);
    }

    /// A fresh queue of phone batches, holding at most `capacity`; replaces any earlier
    /// queue. A batch that arrives while it is full is refused (503).
    pub fn draw_batches(&self, capacity: usize) -> mpsc::Receiver<DrawBatch> {
        let (tx, rx) = mpsc::channel(capacity.max(1));
        *self.draw.tx.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        rx
    }
}

pub(crate) fn protected_routes() -> Router<Arc<Hub>> {
    Router::new().route("/draw/state", get(get_state)).route(
        "/draw/ops",
        post(post_ops).layer(DefaultBodyLimit::max(MAX_BODY_BYTES)),
    )
}

const OFF: &str = "Drawing from phones is off. Turn it on in Canticle › Settings › Remote Control.";

const TOO_FAST: &str = "Drawing too fast. Slow down.";

fn client_of(connect: Option<axum::Extension<ConnectInfo<SocketAddr>>>) -> Option<IpAddr> {
    connect.map(|info| info.0 .0.ip())
}

async fn get_state(
    State(hub): State<Arc<Hub>>,
    Extension(access): Extension<Access>,
    connect: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
) -> Response {
    if !hub.draw_enabled() {
        return (StatusCode::FORBIDDEN, OFF).into_response();
    }
    if let Some(scope) = access.item_scope() {
        let live = hub.state.read().await;
        if live.item_id.as_deref() != Some(scope) {
            return (
                StatusCode::FORBIDDEN,
                "Drawing is only available while this item is live.",
            )
                .into_response();
        }
    }
    if !hub.draw.client_may_read(client_of(connect), Instant::now()) {
        return (StatusCode::TOO_MANY_REQUESTS, TOO_FAST).into_response();
    }
    let view = hub
        .draw
        .view
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if let Some(scope) = access.item_scope() {
        if !draw_view_matches_scope(&view, scope) {
            return (
                StatusCode::FORBIDDEN,
                "Drawing is only available while this item is live.",
            )
                .into_response();
        }
    }
    (
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        view.to_string(),
    )
        .into_response()
}

fn draw_view_matches_scope(view: &str, scope: &str) -> bool {
    if view == "null" {
        return true;
    }
    serde_json::from_str::<serde_json::Value>(view)
        .ok()
        .and_then(|value| {
            value
                .get("item")
                .and_then(|item| item.as_str())
                .map(str::to_string)
        })
        .as_deref()
        == Some(scope)
}

#[derive(Deserialize)]
struct OpsRequest {
    ops: Vec<serde_json::Value>,
}

async fn post_ops(
    State(hub): State<Arc<Hub>>,
    Extension(access): Extension<Access>,
    connect: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    Json(req): Json<OpsRequest>,
) -> Response {
    if !access.can_control() {
        return (
            StatusCode::FORBIDDEN,
            "This session can only watch. Ask the operator for control.",
        )
            .into_response();
    }
    if let Some(scope) = access.item_scope() {
        let live = hub.state.read().await;
        if live.item_id.as_deref() != Some(scope) {
            return (
                StatusCode::FORBIDDEN,
                "Drawing is only available while this item is live.",
            )
                .into_response();
        }
    }
    if !hub.draw_enabled() {
        return (StatusCode::FORBIDDEN, OFF).into_response();
    }
    if req.ops.len() > MAX_OPS_PER_BATCH {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            "Too many operations at once.",
        )
            .into_response();
    }
    let now = Instant::now();
    // Per phone first, so one phone over its budget does not use up everyone's.
    if !hub.draw.client_may_send(client_of(connect), now) || !hub.draw.within_rate(now) {
        return (StatusCode::TOO_MANY_REQUESTS, TOO_FAST).into_response();
    }
    let seq = hub.draw.seq.fetch_add(1, Ordering::SeqCst) + 1;
    let tx = hub
        .draw
        .tx
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let Some(tx) = tx else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "Canticle isn't ready to draw.",
        )
            .into_response();
    };
    if tx
        .try_send(DrawBatch {
            seq,
            ops: req.ops,
            item_scope: access.item_scope().map(str::to_string),
        })
        .is_err()
    {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "Canticle is busy. Try again.",
        )
            .into_response();
    }
    let wake = hub
        .draw
        .wake
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if let Some(wake) = wake {
        wake();
    }
    Json(serde_json::json!({ "seq": seq })).into_response()
}

pub(crate) async fn page() -> Html<&'static str> {
    Html(PAGE)
}

const PAGE: &str = r##"<!doctype html>
<html>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, maximum-scale=1, user-scalable=no">
<title>Canticle Draw</title>
<style>
  :root { --bg: #0f0f11; --bar: #1e1e21; --raised: #2c2c31; --text: #ececef; --muted: #9a9aa0; --accent: #A1A1A6; }
  * { box-sizing: border-box; -webkit-tap-highlight-color: transparent; }
  html, body { margin: 0; height: 100%; background: var(--bg); color: var(--text); font-family: -apple-system, "Segoe UI", Roboto, sans-serif; overflow: hidden; overscroll-behavior: none; }
  body { display: flex; flex-direction: column; height: 100vh; height: 100dvh; }
  .bar { display: flex; flex-wrap: wrap; align-items: center; gap: 0.4rem; padding: 0.5rem 0.7rem; background: var(--bar); border-bottom: 1px solid var(--raised); flex-shrink: 0; }
  .bar.bottom { border-top: 1px solid var(--raised); border-bottom: none; padding-bottom: calc(0.5rem + env(safe-area-inset-bottom)); }
  .bar .gap { flex: 1; }
  button { border: 1px solid transparent; border-radius: 10px; padding: 0.55rem 0.8rem; font-size: 0.95rem; background: var(--raised); color: var(--text); cursor: pointer; user-select: none; }
  button.on { background: #48484d; border-color: var(--accent); }
  button:active { transform: scale(0.96); }
  .swatch { width: 2.3rem; height: 2.3rem; padding: 0; border-radius: 50%; border: 2px solid #3a3a40; }
  .swatch.on { border-color: var(--text); box-shadow: 0 0 0 2px var(--accent); }
  #more { display: none; gap: 0.4rem; flex-wrap: wrap; }
  #more.open { display: flex; }
  main { flex: 1; display: flex; align-items: center; justify-content: center; padding: 0.5rem; min-height: 0; }
  canvas { background: #000; touch-action: none; border-radius: 4px; box-shadow: 0 0 0 1px var(--raised); }
  .note { font-size: 0.8rem; color: var(--muted); }
  .gate { position: fixed; inset: 0; display: flex; align-items: center; justify-content: center; padding: 1.5rem; background: rgba(15,15,17,0.97); z-index: 10; }
  .gate[hidden] { display: none; }
  .gate form { width: 100%; max-width: 20rem; display: flex; flex-direction: column; gap: 0.8rem; text-align: center; }
  .gate input { font-size: 2rem; letter-spacing: 0.4em; text-align: center; padding: 0.7rem 0 0.7rem 0.4em; border-radius: 12px; border: 1px solid var(--raised); background: var(--bar); color: var(--text); width: 100%; }
  .gate .error { min-height: 1.2em; font-size: 0.85rem; color: #ff6b6b; }
</style>
</head>
<body>
<div class="bar" id="tools">
  <button data-tool="pen" class="on">Pen</button>
  <button data-tool="highlighter">Highlight</button>
  <button data-tool="word">Word</button>
  <button data-tool="spotlight">Spotlight</button>
  <button id="more-toggle">More</button>
  <span id="more">
    <button data-tool="line">Line</button>
    <button data-tool="arrow">Arrow</button>
    <button data-tool="box">Box</button>
    <button data-tool="ellipse">Circle</button>
    <button data-tool="laser">Laser</button>
  </span>
  <span class="gap"></span>
  <span class="note" id="status">connecting…</span>
</div>
<main><canvas id="canvas"></canvas></main>
<div class="bar bottom">
  <span id="colors"></span>
  <span id="widths"></span>
  <span id="sizes" hidden></span>
  <span class="gap"></span>
  <button id="undo">Undo</button>
  <button id="clear">Clear</button>
</div>
<div id="gate" class="gate" hidden>
  <form id="pin-form" autocomplete="off">
    <div style="font-size:1.3rem;font-weight:600">Enter the Remote PIN</div>
    <div class="note">On the presentation computer: Canticle › Settings › Remote Control.</div>
    <input id="pin-input" type="password" inputmode="numeric" pattern="[0-9]*" maxlength="6" aria-label="PIN">
    <div id="pin-error" class="error"></div>
    <button type="submit" class="on">Connect</button>
  </form>
</div>
<script>
  const PIN_KEY = 'proworship-remote-pin';
  const SESSION_KEY = 'canticle-remote-session';
  const COLORS = { yellow: '#FFD60A', red: '#FF453A', green: '#32D74B', blue: '#2F8CFF', white: '#FFFFFF' };
  const WIDTHS = [['Thin', 3], ['Medium', 6], ['Thick', 11]];
  const SIZES = [['Small', 'small', 0.07], ['Medium', 'medium', 0.12], ['Large', 'large', 0.20]];
  const MAX_POINTS = 400, MAX_BATCH = 200, LASER_MS = 900;
  const canvas = document.getElementById('canvas');
  const ctx = canvas.getContext('2d');
  const statusEl = document.getElementById('status');
  const gate = document.getElementById('gate');
  let pin = null;
  let session = null;
  try { pin = localStorage.getItem(PIN_KEY); } catch (e) {}
  try { session = sessionStorage.getItem(SESSION_KEY); } catch (e) {}
  function authHeaders() {
    if (session) return { 'X-Canticle-Session': session };
    if (pin) return { 'X-ProWorship-Pin': pin };
    return {};
  }
  function paired() { return !!(session || pin); }
  let tool = 'pen', color = 'yellow', width = 6, spotSize = 'medium';
  let view = null, viewKey = null;
  let pending = [], local = [], lasers = [], active = null, sending = false, paused = false, lastSeq = null;
  // Ids of this phone's strokes and shapes, oldest first: Undo removes the newest by id,
  // so it never takes back a mark someone else made.
  let mine = [];

  function hex(c) { return COLORS[c] || c; }
  function rgb(a) { return 'rgb(' + a[0] + ',' + a[1] + ',' + a[2] + ')'; }
  function rgba(a, al) { return 'rgba(' + a[0] + ',' + a[1] + ',' + a[2] + ',' + al + ')'; }
  function hexRgb(h) { h = hex(h).slice(1); return [0, 2, 4].map(i => parseInt(h.slice(i, i + 2), 16)); }
  function newId() { return Math.floor(Math.random() * 2 ** 48); }

  function button(label, on, click, cls) {
    const b = document.createElement('button');
    b.textContent = label; if (cls) b.className = cls; b.onclick = click; return b;
  }
  function buildBars() {
    const colors = document.getElementById('colors');
    for (const name of Object.keys(COLORS)) {
      const b = button('', false, () => { color = name; refreshBars(); }, 'swatch');
      b.style.background = COLORS[name]; b.dataset.color = name; b.setAttribute('aria-label', name);
      colors.appendChild(b);
    }
    const widths = document.getElementById('widths');
    for (const [label, w] of WIDTHS) { const b = button(label, false, () => { width = w; refreshBars(); }); b.dataset.width = w; widths.appendChild(b); }
    const sizes = document.getElementById('sizes');
    for (const [label, s] of SIZES) { const b = button(label, false, () => { spotSize = s; refreshBars(); }); b.dataset.size = s; sizes.appendChild(b); }
    for (const b of document.querySelectorAll('[data-tool]')) b.onclick = () => { tool = b.dataset.tool; refreshBars(); };
    document.getElementById('more-toggle').onclick = () => document.getElementById('more').classList.toggle('open');
    document.getElementById('undo').onclick = () => {
      const id = mine.pop();
      if (id === undefined) return;
      if (active && active.id === id) active = null;
      local = local.filter(l => l.id !== id);
      pending = pending.filter(op => op.id !== id);
      queue({ op: 'remove', id });
      render();
    };
    document.getElementById('clear').onclick = () => { local = []; lasers = []; mine = []; queue({ op: 'clear' }); };
    refreshBars();
  }
  function refreshBars() {
    for (const b of document.querySelectorAll('[data-tool]')) b.classList.toggle('on', b.dataset.tool === tool);
    for (const b of document.querySelectorAll('[data-color]')) b.classList.toggle('on', b.dataset.color === color);
    for (const b of document.querySelectorAll('[data-width]')) b.classList.toggle('on', +b.dataset.width === width);
    for (const b of document.querySelectorAll('[data-size]')) b.classList.toggle('on', b.dataset.size === spotSize);
    document.getElementById('sizes').hidden = tool !== 'spotlight';
    document.getElementById('widths').hidden = tool === 'spotlight' || tool === 'word' || tool === 'laser';
    document.getElementById('colors').hidden = tool === 'spotlight';
    render();
  }

  function fit() {
    const main = canvas.parentElement;
    const w = main.clientWidth - 16, h = main.clientHeight - 16;
    const s = Math.max(1, Math.min(w / 16, h / 9));
    const dpr = window.devicePixelRatio || 1;
    canvas.style.width = (16 * s) + 'px'; canvas.style.height = (9 * s) + 'px';
    canvas.width = Math.round(16 * s * dpr); canvas.height = Math.round(9 * s * dpr);
    render();
  }

  // Marks are drawn the way the app draws them: spotlight first, then everything else.
  function drawMark(m, W, H) {
    const px = H / 720;
    if (m.kind === 'word') {
      const [x, y, w, h] = m.rect;
      ctx.fillStyle = rgba(m.color, 0.5);
      ctx.fillRect((x - 0.004) * W, y * H, (w + 0.008) * W, h * H);
    } else if (m.kind === 'stroke') {
      const hl = m.highlighter;
      ctx.strokeStyle = hl ? rgba(m.color, 0.4) : rgb(m.color);
      ctx.fillStyle = ctx.strokeStyle;
      ctx.lineWidth = m.width * px * (hl ? 3.5 : 1);
      ctx.lineCap = hl ? 'butt' : 'round'; ctx.lineJoin = 'round';
      if (m.points.length === 1) {
        ctx.beginPath(); ctx.arc(m.points[0][0] * W, m.points[0][1] * H, ctx.lineWidth / 2, 0, 7); ctx.fill();
      } else {
        ctx.beginPath();
        m.points.forEach((p, i) => i ? ctx.lineTo(p[0] * W, p[1] * H) : ctx.moveTo(p[0] * W, p[1] * H));
        ctx.stroke();
      }
    } else if (m.kind === 'shape') {
      ctx.strokeStyle = rgb(m.color); ctx.lineWidth = m.width * px; ctx.lineCap = 'butt';
      const ax = m.from[0] * W, ay = m.from[1] * H, bx = m.to[0] * W, by = m.to[1] * H;
      ctx.beginPath();
      if (m.shape === 'box') ctx.rect(Math.min(ax, bx), Math.min(ay, by), Math.abs(bx - ax), Math.abs(by - ay));
      else if (m.shape === 'ellipse') ctx.ellipse((ax + bx) / 2, (ay + by) / 2, Math.abs(bx - ax) / 2, Math.abs(by - ay) / 2, 0, 0, 7);
      else {
        ctx.moveTo(ax, ay); ctx.lineTo(bx, by);
        const len = Math.hypot(bx - ax, by - ay);
        if (m.shape === 'arrow' && len >= 1) {
          const head = Math.min(Math.max(ctx.lineWidth * 4, 12), len * 0.6), ang = Math.atan2(ay - by, ax - bx);
          for (const d of [0.45, -0.45]) { ctx.moveTo(bx, by); ctx.lineTo(bx + Math.cos(ang + d) * head, by + Math.sin(ang + d) * head); }
        }
      }
      ctx.stroke();
    }
  }
  function render() {
    const W = canvas.width, H = canvas.height;
    ctx.clearRect(0, 0, W, H);
    ctx.fillStyle = '#000'; ctx.fillRect(0, 0, W, H);
    const words = (view && view.words) || [];
    ctx.textBaseline = 'middle'; ctx.fillStyle = '#d8d8dc';
    for (const w of words) {
      const [x, y, ww, hh] = w.r;
      ctx.font = '600 ' + Math.max(6, hh * H * 0.62) + 'px -apple-system, sans-serif';
      ctx.fillText(w.t, x * W, (y + hh / 2) * H, ww * W * 1.15);
    }
    if (!words.length && view && view.text) {
      ctx.textAlign = 'center'; ctx.fillStyle = '#8a8a90'; ctx.font = (H * 0.05) + 'px -apple-system, sans-serif';
      view.text.split('\n').slice(0, 8).forEach((line, i, all) => ctx.fillText(line, W / 2, H / 2 + (i - (all.length - 1) / 2) * H * 0.075, W * 0.9));
      ctx.textAlign = 'start';
    }
    const marks = ((view && view.marks) || []).concat(local.map(l => l.mark));
    const spot = marks.filter(m => m.kind === 'spot').pop();
    if (spot) {
      ctx.save(); ctx.fillStyle = 'rgba(0,0,0,0.72)'; ctx.beginPath(); ctx.rect(0, 0, W, H);
      ctx.arc(spot.center[0] * W, spot.center[1] * H, spot.radius * W, 0, 7, true); ctx.fill('evenodd'); ctx.restore();
    }
    for (const m of marks) drawMark(m, W, H);
    const now = performance.now();
    lasers = lasers.filter(l => now - l.t < LASER_MS);
    for (const l of lasers) {
      const a = 1 - (now - l.t) / LASER_MS, r = H * 0.012;
      ctx.fillStyle = rgba(l.c, a * 0.25); ctx.beginPath(); ctx.arc(l.x * W, l.y * H, r * 2.2, 0, 7); ctx.fill();
      ctx.fillStyle = rgba(l.c, a); ctx.beginPath(); ctx.arc(l.x * W, l.y * H, r, 0, 7); ctx.fill();
    }
    if (lasers.length) requestAnimationFrame(render);
  }

  function point(e) {
    const r = canvas.getBoundingClientRect();
    const c = v => Math.min(1, Math.max(0, v));
    return [c((e.clientX - r.left) / r.width), c((e.clientY - r.top) / r.height)];
  }
  // Consecutive operations on the same stroke, shape, spotlight or laser are merged, so
  // a fast finger doesn't flood the computer.
  function queue(op) {
    const last = pending[pending.length - 1];
    if (last && last.op === op.op) {
      if (op.op === 'stroke' && last.id === op.id && last.points.length + op.points.length <= MAX_POINTS) { last.points.push(...op.points); return; }
      if ((op.op === 'shape' && last.id === op.id) || op.op === 'spot' || op.op === 'laser') { pending[pending.length - 1] = op; return; }
    }
    pending.push(op);
  }
  async function flush() {
    if (sending || paused || !paired()) return;
    if (!pending.length) {
      // Everything sent has been answered: marks finished since then went in `lastSeq`.
      if (lastSeq !== null) for (const l of local) if (l.seq === null && l !== active) l.seq = lastSeq;
      return;
    }
    sending = true;
    const ops = pending.splice(0, MAX_BATCH);
    const mine = local.filter(l => l.seq === null);
    try {
      const headers = Object.assign({ 'Content-Type': 'application/json' }, authHeaders());
      const resp = await fetch('/draw/ops', { method: 'POST', headers, body: JSON.stringify({ ops }) });
      if (resp.ok) { const seq = (await resp.json()).seq; lastSeq = seq; for (const l of mine) if (l !== active) l.seq = seq; }
      else if (resp.status === 401) askForPin('The PIN changed. Enter the new one.');
      else if (resp.status === 403) { statusEl.textContent = 'drawing is off'; }
      else if (resp.status === 429 || resp.status === 503) { pending = ops.concat(pending).slice(0, MAX_BATCH * 2); }
    } catch (e) { pending = ops.concat(pending).slice(0, MAX_BATCH * 2); }
    sending = false;
  }
  setInterval(flush, 40);

  canvas.addEventListener('pointerdown', e => {
    if (!view) return;
    canvas.setPointerCapture(e.pointerId);
    const p = point(e), c = hexRgb(color);
    if (tool === 'pen' || tool === 'highlighter') {
      const id = newId();
      active = { seq: null, id, mark: { kind: 'stroke', highlighter: tool === 'highlighter', color: c, width, points: [p] } };
      local.push(active); mine.push(id); if (mine.length > 512) mine.shift();
      queue({ op: 'stroke', id, tool, color, width, points: [p] });
    } else if (['line', 'arrow', 'box', 'ellipse'].includes(tool)) {
      const id = newId();
      active = { seq: null, id, mark: { kind: 'shape', shape: tool, color: c, width, from: p, to: p } };
      local.push(active); mine.push(id); if (mine.length > 512) mine.shift();
    } else if (tool === 'spotlight') {
      queue({ op: 'spot', x: p[0], y: p[1], size: spotSize });
      local = local.filter(l => l.mark.kind !== 'spot');
      local.push({ seq: null, mark: { kind: 'spot', center: p, radius: SIZES.find(s => s[1] === spotSize)[2] } });
    } else if (tool === 'laser') {
      lasers.push({ x: p[0], y: p[1], c, t: performance.now() });
      queue({ op: 'laser', x: p[0], y: p[1], color });
    } else if (tool === 'word') {
      queue({ op: 'word', x: p[0], y: p[1], color });
    }
    render();
    flush(); // the first point goes now, not on the next tick
  });
  canvas.addEventListener('pointermove', e => {
    if (!canvas.hasPointerCapture(e.pointerId)) return;
    const events = e.getCoalescedEvents ? e.getCoalescedEvents() : [e];
    for (const ev of events.length ? events : [e]) {
      const p = point(ev);
      if (active && active.mark.kind === 'stroke') {
        const pts = active.mark.points, last = pts[pts.length - 1];
        if (pts.length >= MAX_POINTS || Math.hypot(p[0] - last[0], p[1] - last[1]) < 0.002) continue;
        pts.push(p);
        queue({ op: 'stroke', id: active.id, tool: active.mark.highlighter ? 'highlighter' : 'pen', color, width, points: [p] });
      } else if (active && active.mark.kind === 'shape') {
        active.mark.to = p;
        queue({ op: 'shape', id: active.id, shape: active.mark.shape, color, width, from: active.mark.from, to: p });
      } else if (tool === 'spotlight') {
        const spot = local.find(l => l.mark.kind === 'spot');
        if (spot) { spot.mark.center = p; spot.seq = null; }
        queue({ op: 'spot', x: p[0], y: p[1], size: spotSize });
      } else if (tool === 'laser') {
        lasers.push({ x: p[0], y: p[1], c: hexRgb(color), t: performance.now() });
        queue({ op: 'laser', x: p[0], y: p[1], color });
      }
    }
    render();
  });
  function end() { active = null; flush(); }
  canvas.addEventListener('pointerup', end);
  canvas.addEventListener('pointercancel', end);

  function askForPin(message) {
    pin = null; session = null; try { localStorage.removeItem(PIN_KEY); sessionStorage.removeItem(SESSION_KEY); } catch (e) {}
    document.getElementById('pin-error').textContent = message || '';
    gate.hidden = false; document.getElementById('pin-input').focus();
  }
  document.getElementById('pin-form').addEventListener('submit', e => {
    e.preventDefault();
    const value = document.getElementById('pin-input').value.trim();
    if (!/^[0-9]{6}$/.test(value)) { document.getElementById('pin-error').textContent = 'Enter the 6-digit PIN.'; return; }
    pin = value; try { localStorage.setItem(PIN_KEY, value); } catch (e) {}
    gate.hidden = true; poll();
  });

  // The computer's view of the slide, every 800 ms: word boxes and every kept mark.
  async function poll() {
    if (!paired()) { askForPin(''); return; }
    let resp;
    try { resp = await fetch('/draw/state', { headers: authHeaders(), cache: 'no-store' }); }
    catch (e) { statusEl.textContent = 'reconnecting…'; return; }
    if (resp.status === 401) { askForPin('That PIN didn’t work. Check Settings › Remote Control.'); return; }
    if (resp.status === 429) { statusEl.textContent = 'too many wrong PINs, wait a minute'; return; }
    if (resp.status === 403) { paused = true; statusEl.textContent = 'drawing is off on the computer'; view = null; render(); return; }
    if (!resp.ok) { statusEl.textContent = 'reconnecting…'; return; }
    paused = false;
    const next = await resp.json();
    if (!next) { statusEl.textContent = 'waiting for Canticle…'; return; }
    if (viewKey !== null && next.key !== viewKey) { local = []; lasers = []; pending = []; mine = []; active = null; }
    viewKey = next.key;
    local = local.filter(l => l === active || l.seq === null || l.seq > next.seq);
    view = next;
    statusEl.textContent = 'connected';
    render();
  }
  setInterval(() => { if (paired()) poll(); }, 800);
  window.addEventListener('resize', fit);
  buildBars(); fit(); poll();
</script>
</body>
</html>
"##;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{router, PIN_HEADER};
    use axum::body::Body;
    use axum::http::{Method, Request};
    use tower::ServiceExt;

    const PIN: &str = "482916";

    fn req(method: Method, uri: &str, pin: Option<&str>, body: Option<String>) -> Request<Body> {
        let mut builder = Request::builder().method(method).uri(uri);
        if let Some(pin) = pin {
            builder = builder.header(PIN_HEADER, pin);
        }
        match body {
            Some(body) => builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body))
                .unwrap(),
            None => builder.body(Body::empty()).unwrap(),
        }
    }

    async fn send(hub: &Arc<Hub>, r: Request<Body>) -> (StatusCode, String) {
        let resp = router(hub.clone()).oneshot(r).await.unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    fn ops(n: usize) -> String {
        let one = r#"{"op":"laser","x":0.5,"y":0.5,"color":"red"}"#;
        format!(r#"{{"ops":[{}]}}"#, vec![one; n].join(","))
    }

    #[tokio::test]
    async fn the_draw_page_is_public_and_the_rest_needs_the_pin() {
        let hub = Hub::demo(3, PIN);
        hub.set_draw_enabled(true);
        let (status, page) = send(&hub, req(Method::GET, "/draw", None, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(page.contains("pointerdown") && page.contains("6-digit PIN"));
        let (status, _) = send(&hub, req(Method::GET, "/draw/state", None, None)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _) = send(
            &hub,
            req(Method::POST, "/draw/ops", Some("000000"), Some(ops(1))),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn drawing_is_refused_while_it_is_off() {
        let hub = Hub::demo(3, PIN);
        let mut rx = hub.draw_batches(4);
        let (status, _) = send(&hub, req(Method::GET, "/draw/state", Some(PIN), None)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = send(
            &hub,
            req(Method::POST, "/draw/ops", Some(PIN), Some(ops(1))),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn batches_are_numbered_queued_and_the_view_is_served() {
        let hub = Hub::demo(3, PIN);
        hub.set_draw_enabled(true);
        let mut rx = hub.draw_batches(4);
        let (_, state) = send(&hub, req(Method::GET, "/draw/state", Some(PIN), None)).await;
        assert_eq!(state, "null");
        hub.push_draw_view(r#"{"seq":0,"key":"a","words":[],"marks":[]}"#.into());
        let (_, state) = send(&hub, req(Method::GET, "/draw/state", Some(PIN), None)).await;
        assert!(state.contains(r#""key":"a""#));

        let (status, body) = send(
            &hub,
            req(Method::POST, "/draw/ops", Some(PIN), Some(ops(2))),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, r#"{"seq":1}"#);
        let batch = rx.try_recv().unwrap();
        assert_eq!((batch.seq, batch.ops.len()), (1, 2));
        assert_eq!(batch.ops[0]["op"], "laser");
    }

    #[tokio::test]
    async fn oversized_and_too_fast_batches_are_refused() {
        let hub = Hub::demo(3, PIN);
        hub.set_draw_enabled(true);
        let mut rx = hub.draw_batches(MAX_BATCHES_PER_SECOND as usize + 10);
        let (status, _) = send(
            &hub,
            req(
                Method::POST,
                "/draw/ops",
                Some(PIN),
                Some(ops(MAX_OPS_PER_BATCH + 1)),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        let huge = format!(r#"{{"ops":["{}"]}}"#, "x".repeat(MAX_BODY_BYTES));
        let (status, _) = send(&hub, req(Method::POST, "/draw/ops", Some(PIN), Some(huge))).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        assert!(rx.try_recv().is_err());

        let mut refused = 0;
        for _ in 0..MAX_BATCHES_PER_SECOND + 5 {
            let (status, _) = send(
                &hub,
                req(Method::POST, "/draw/ops", Some(PIN), Some(ops(1))),
            )
            .await;
            if status == StatusCode::TOO_MANY_REQUESTS {
                refused += 1;
            }
        }
        assert!(refused >= 5, "{refused}");
    }

    fn from(ip: [u8; 4], mut r: Request<Body>) -> Request<Body> {
        r.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from((ip, 50000))));
        r
    }

    #[tokio::test]
    async fn one_phone_is_limited_without_blocking_the_others() {
        let hub = Hub::demo(3, PIN);
        hub.set_draw_enabled(true);
        let _rx = hub.draw_batches(MAX_BATCHES_PER_SECOND as usize + 10);
        let post = |ip| from(ip, req(Method::POST, "/draw/ops", Some(PIN), Some(ops(1))));
        let mut refused = 0;
        for _ in 0..MAX_BATCHES_PER_CLIENT_SECOND + 3 {
            if send(&hub, post([10, 0, 0, 2])).await.0 == StatusCode::TOO_MANY_REQUESTS {
                refused += 1;
            }
        }
        // Only the extra batches are refused (unless the second rolled over mid-loop).
        assert!((1..=3).contains(&refused), "{refused}");
        assert_eq!(send(&hub, post([10, 0, 0, 3])).await.0, StatusCode::OK);

        let read = |ip| from(ip, req(Method::GET, "/draw/state", Some(PIN), None));
        let mut refused = 0;
        for _ in 0..MAX_STATE_READS_PER_CLIENT_SECOND + 3 {
            if send(&hub, read([10, 0, 0, 4])).await.0 == StatusCode::TOO_MANY_REQUESTS {
                refused += 1;
            }
        }
        assert!(refused >= 1, "{refused}");
        assert_eq!(send(&hub, read([10, 0, 0, 5])).await.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn a_queued_batch_wakes_the_app() {
        let hub = Hub::demo(3, PIN);
        hub.set_draw_enabled(true);
        let _rx = hub.draw_batches(4);
        let woken = Arc::new(AtomicU64::new(0));
        let counter = woken.clone();
        hub.set_draw_waker(Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }));
        let (status, _) = send(
            &hub,
            req(Method::POST, "/draw/ops", Some(PIN), Some(ops(1))),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(woken.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn per_client_windows_reset_and_stay_bounded() {
        let mut limits = PerClient::default();
        let t = Instant::now();
        let ip = Some(IpAddr::from([10, 0, 0, 9]));
        assert!(limits.allow(ip, t, 1));
        assert!(!limits.allow(ip, t, 1));
        assert!(limits.allow(ip, t + Duration::from_secs(1), 1));
        for n in 0..MAX_TRACKED_CLIENTS as u32 * 3 {
            limits.allow(Some(IpAddr::from(n.to_be_bytes())), t, 1);
            assert!(limits.0.len() <= MAX_TRACKED_CLIENTS);
        }
    }

    #[tokio::test]
    async fn a_full_queue_refuses_instead_of_growing() {
        let hub = Hub::demo(3, PIN);
        hub.set_draw_enabled(true);
        let _rx = hub.draw_batches(1);
        let (first, _) = send(
            &hub,
            req(Method::POST, "/draw/ops", Some(PIN), Some(ops(1))),
        )
        .await;
        let (second, _) = send(
            &hub,
            req(Method::POST, "/draw/ops", Some(PIN), Some(ops(1))),
        )
        .await;
        assert_eq!(first, StatusCode::OK);
        assert_eq!(second, StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn a_scoped_session_cannot_read_another_items_cached_draw_view() {
        let hub = Hub::demo(3, PIN);
        hub.set_draw_enabled(true);
        {
            let hub = hub.clone();
            std::thread::spawn(move || {
                hub.push_state(crate::RemoteState {
                    item_id: Some("entry:plan:a".into()),
                    slide_text: "For God so loved the world".into(),
                    ..Default::default()
                });
            })
            .join()
            .unwrap();
        }
        hub.push_draw_view(
            r#"{"seq":0,"key":"b","item":"entry:plan:b","text":"Amazing grace","words":[],"marks":[]}"#
                .into(),
        );
        let issued = hub
            .create_session(crate::sessions::NewSession {
                label: "Speaker".into(),
                role: crate::sessions::SessionRole::Control,
                ttl: crate::sessions::DEFAULT_TTL,
                scope: crate::sessions::SessionScope::Item {
                    id: "entry:plan:a".into(),
                    title: "Message".into(),
                },
            })
            .unwrap();
        let req = Request::builder()
            .method(Method::GET)
            .uri("/draw/state")
            .header(crate::sessions::SESSION_HEADER, issued.token)
            .body(Body::empty())
            .unwrap();
        let status = router(hub.clone()).oneshot(req).await.unwrap().status();
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn a_scoped_draw_batch_carries_the_session_scope() {
        let hub = Hub::demo(3, PIN);
        hub.set_draw_enabled(true);
        {
            let hub = hub.clone();
            std::thread::spawn(move || {
                hub.push_state(crate::RemoteState {
                    item_id: Some("entry:plan:a".into()),
                    ..Default::default()
                });
            })
            .join()
            .unwrap();
        }
        let mut rx = hub.draw_batches(4);
        let issued = hub
            .create_session(crate::sessions::NewSession {
                label: "Speaker".into(),
                role: crate::sessions::SessionRole::Control,
                ttl: crate::sessions::DEFAULT_TTL,
                scope: crate::sessions::SessionScope::Item {
                    id: "entry:plan:a".into(),
                    title: "Message".into(),
                },
            })
            .unwrap();
        let req = Request::builder()
            .method(Method::POST)
            .uri("/draw/ops")
            .header(crate::sessions::SESSION_HEADER, issued.token)
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(Body::from(ops(1)))
            .unwrap();
        assert_eq!(
            router(hub.clone()).oneshot(req).await.unwrap().status(),
            StatusCode::OK
        );
        let batch = rx.try_recv().unwrap();
        assert_eq!(batch.item_scope.as_deref(), Some("entry:plan:a"));
    }
}

//! Task #21: axum + WebSocket replacement for the real Express+Socket.IO Remote/Stage/
//! Controller/OutputStream servers (`src/electron/servers.ts`). Confirmed against the
//! real source: it's one HTTP+Socket.IO server per surface, on fixed ports (`REMOTE:
//! 5510`, `STAGE: 5511`, `CONTROLLER: 5512`, `OUTPUT_STREAM: 5513` - matching this
//! session's real `settings.json`'s `ports` key exactly). This crate ports the
//! *mechanism* - a real LAN-reachable HTTP server with a live-push WebSocket channel -
//! using axum's native WebSocket support rather than the Socket.IO wire protocol itself
//! (porting socket.io-client's framing to Rust, so the existing `web/` Svelte bundles
//! could connect unmodified, is extra scope the plan's own crate description doesn't
//! actually require: "axum + tokio-tungstenite *replacement*" names different
//! technology, not a protocol-compatible shim).
//!
//! Real mDNS discovery (see `mdns`) is now wired in; re-serving the real Svelte web
//! bundles (`web/` isn't populated in this rewrite yet) is still not done - see this
//! task's verification note.

pub mod mdns;

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State,
    },
    response::{Html, IntoResponse},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::sync::{broadcast, RwLock};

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

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAction {
    Next,
    Previous,
}

/// The mutation hook: given the current state and an incoming action, returns the new
/// state to broadcast to every connected client. Supplied by the caller so this crate
/// owns only HTTP/WebSocket plumbing, not show-navigation logic (that's
/// `freeshow_model::LayoutCursor`, already driving task #17's Functions tab) - wiring a
/// real handler here that calls into a live `freeshow-app` session is the natural next
/// integration step, not yet done (see verification note).
pub type ActionHandler = Box<dyn Fn(RemoteAction, &RemoteState) -> RemoteState + Send + Sync>;

pub struct Hub {
    state: RwLock<RemoteState>,
    tx: broadcast::Sender<RemoteState>,
    on_action: ActionHandler,
}

impl Hub {
    pub fn new(initial: RemoteState, on_action: ActionHandler) -> Arc<Self> {
        let (tx, _) = broadcast::channel(32);
        Arc::new(Self { state: RwLock::new(initial), tx, on_action })
    }

    /// Pushes a freshly computed state and broadcasts it to every connected client -
    /// the integration point for a caller (e.g. `freeshow-app`) whose real navigation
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

    /// A self-contained demo/test handler: a plain `slide_index` counter clamped to
    /// `slide_count`, with no real show behind it.
    pub fn demo(slide_count: usize) -> Arc<Self> {
        Self::new(
            RemoteState { slide_text: "Slide 1".to_string(), slide_index: 0, slide_count, ..Default::default() },
            Box::new(|action, state| {
                let mut index = state.slide_index;
                match action {
                    RemoteAction::Next => index = (index + 1).min(state.slide_count.saturating_sub(1)),
                    RemoteAction::Previous => index = index.saturating_sub(1),
                }
                RemoteState { slide_text: format!("Slide {}", index + 1), slide_index: index, slide_count: state.slide_count, ..Default::default() }
            }),
        )
    }
}

pub fn router(hub: Arc<Hub>) -> Router {
    Router::new().route("/", get(index_page)).route("/state", get(get_state)).route("/action", post(post_action)).route("/ws", get(ws_upgrade)).with_state(hub)
}

/// Binds and serves `router(hub)` on `addr` - `0.0.0.0:5510` for the real `REMOTE` port
/// makes this genuinely LAN-reachable, not just localhost-reachable.
pub async fn serve(addr: SocketAddr, hub: Arc<Hub>) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, router(hub)).await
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
<title>ProWorship Remote</title>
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
</style>
</head>
<body>
<header>
  <div class="brand"><span class="dot"></span>ProWorship Remote</div>
  <div class="status"><span class="pulse" id="pulse"></span><span id="status-text">connecting…</span></div>
  <div class="counter" id="counter"></div>
</header>
<div id="plan" class="plan" hidden><span><b>Now</b> <span id="now"></span></span><span><b>Next</b> <span id="next"></span></span></div>
<main><div id="slide" class="empty">...</div></main>
<footer>
  <button onclick="act('previous')" aria-label="Previous slide">⟵</button>
  <button class="next" onclick="act('next')" aria-label="Next slide">⟶</button>
</footer>
<script>
  const slideEl = document.getElementById('slide');
  const pulseEl = document.getElementById('pulse');
  const statusEl = document.getElementById('status-text');
  const counterEl = document.getElementById('counter');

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

  function connectWs() {
    const ws = new WebSocket('ws://' + location.host + '/ws');
    ws.onopen = () => { pulseEl.classList.remove('offline'); statusEl.textContent = 'connected'; };
    ws.onmessage = (e) => render(JSON.parse(e.data));
    ws.onclose = () => { pulseEl.classList.add('offline'); statusEl.textContent = 'reconnecting…'; setTimeout(connectWs, 1000); };
    ws.onerror = () => ws.close();
  }
  connectWs();

  function act(action) {
    fetch('/action', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ action }) });
  }

  document.addEventListener('keydown', (e) => {
    if (e.key === 'ArrowRight' || e.key === ' ') act('next');
    if (e.key === 'ArrowLeft') act('previous');
  });

  let touchStartX = null;
  document.addEventListener('touchstart', (e) => { touchStartX = e.touches[0].clientX; });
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

async fn get_state(State(hub): State<Arc<Hub>>) -> Json<RemoteState> {
    Json(hub.state.read().await.clone())
}

#[derive(Deserialize)]
struct ActionRequest {
    action: RemoteAction,
}

async fn post_action(State(hub): State<Arc<Hub>>, Json(req): Json<ActionRequest>) -> Json<RemoteState> {
    let mut state = hub.state.write().await;
    *state = (hub.on_action)(req.action, &state);
    let _ = hub.tx.send(state.clone());
    Json(state.clone())
}

async fn ws_upgrade(ws: WebSocketUpgrade, State(hub): State<Arc<Hub>>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_socket(socket, hub))
}

async fn handle_socket(mut socket: WebSocket, hub: Arc<Hub>) {
    let initial = hub.state.read().await.clone();
    if socket.send(Message::Text(serde_json::to_string(&initial).unwrap_or_default().into())).await.is_err() {
        return;
    }

    let mut rx = hub.tx.subscribe();
    while let Ok(state) = rx.recv().await {
        if socket.send(Message::Text(serde_json::to_string(&state).unwrap_or_default().into())).await.is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};

    async fn spawn_demo_server() -> (SocketAddr, Arc<Hub>) {
        let hub = Hub::demo(5);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = router(hub.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (addr, hub)
    }

    #[tokio::test]
    async fn get_state_returns_the_real_initial_state_over_a_real_http_connection() {
        let (addr, _hub) = spawn_demo_server().await;
        let resp = reqwest_like_get(addr, "/state").await;
        let state: RemoteState = serde_json::from_str(&resp).unwrap();
        assert_eq!(state.slide_index, 0);
        assert_eq!(state.slide_count, 5);
    }

    #[tokio::test]
    async fn next_action_advances_the_real_shared_state() {
        let (addr, hub) = spawn_demo_server().await;
        post_action_over_http(addr, "next").await;
        assert_eq!(hub.state.read().await.slide_index, 1);
    }

    #[tokio::test]
    async fn previous_action_does_not_go_below_zero() {
        let (addr, hub) = spawn_demo_server().await;
        post_action_over_http(addr, "previous").await;
        assert_eq!(hub.state.read().await.slide_index, 0);
    }

    #[tokio::test]
    async fn a_real_websocket_client_receives_a_live_push_when_another_client_acts() {
        let (addr, _hub) = spawn_demo_server().await;

        let (ws_stream, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws")).await.expect("real websocket handshake");
        let (mut write, mut read) = ws_stream.split();

        // the server pushes the current state immediately on connect
        let first = read.next().await.expect("initial push").expect("valid ws message");
        let initial_state: RemoteState = serde_json::from_str(first.to_text().unwrap()).unwrap();
        assert_eq!(initial_state.slide_index, 0);

        // a second, independent client (plain HTTP POST) triggers the action...
        post_action_over_http(addr, "next").await;

        // ...and the open websocket receives the resulting push without polling
        let pushed = read.next().await.expect("pushed update").expect("valid ws message");
        let pushed_state: RemoteState = serde_json::from_str(pushed.to_text().unwrap()).unwrap();
        assert_eq!(pushed_state.slide_index, 1);

        let _ = write.close().await;
    }

    async fn reqwest_like_get(addr: SocketAddr, path: &str) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        stream.write_all(format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await.unwrap();
        let text = String::from_utf8_lossy(&buf);
        text.split("\r\n\r\n").nth(1).unwrap_or("").to_string()
    }

    async fn post_action_over_http(addr: SocketAddr, action: &str) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let body = format!(r#"{{"action":"{action}"}}"#);
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let req = format!("POST /action HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await.unwrap();
    }
}

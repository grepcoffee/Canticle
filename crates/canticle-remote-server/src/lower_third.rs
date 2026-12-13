//! Lower-third feed for livestreams: a transparent web page that shows the live slide's
//! words as a lower-third band, for OBS or vMix to add as a Browser Source.
//!
//! It runs on its own port ([`LOWER_THIRD_PORT`]), apart from the phone remote, so it
//! works with remote control off and never needs or reveals the remote PIN. Every route
//! is read-only and needs the feed's own random link token (`?token=`): OBS cannot type a
//! PIN, and the server is reachable from the whole network, so the token keeps the words
//! (which may be unreleased sermon notes or scripture picks) to people who were given the
//! link. A wrong token gets 401. A new token closes every open page on the old one.
//!
//! Routes: `/lower-third` (the page), `/lower-third/events` (Server-Sent Events, one
//! JSON [`LowerThirdFrame`] per change) and `/lower-third/state` (the current frame as
//! JSON, for polling). No route can change anything in the app.

use axum::{
    extract::{Request, State},
    http::{header, StatusCode},
    middleware::{self, Next},
    response::{
        sse::{Event, KeepAlive, Sse},
        Html, IntoResponse, Response,
    },
    routing::get,
    Json, Router,
};
use futures_util::stream::Stream;
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{watch, Semaphore};

/// The lower-third feed's port, next to the remote's 5510.
pub const LOWER_THIRD_PORT: u16 = 5511;
/// Path of the page OBS loads.
pub const LOWER_THIRD_PATH: &str = "/lower-third";
/// Random bytes in a link token (hex-encoded, so twice this many characters).
const TOKEN_BYTES: usize = 16;

/// How the band is drawn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LowerThirdLook {
    /// Words on a dark translucent band with a graphite edge.
    #[default]
    Band,
    /// White words with a strong shadow, no background.
    Shadow,
    /// Smaller words with a light shadow.
    Minimal,
}

/// Where the band sits on the frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LowerThirdPosition {
    #[default]
    Bottom,
    Top,
}

/// What the page shows: the formatted lines plus how to draw them. Empty `lines` hide
/// the band (a cleared slide). Styles travel with every frame, so a settings change
/// reaches pages already open in OBS without reloading them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LowerThirdFrame {
    pub lines: Vec<String>,
    /// Scripture reference ("John 3:16"), shown under the words.
    pub reference: Option<String>,
    pub look: LowerThirdLook,
    pub position: LowerThirdPosition,
    /// Text size in pixels on a 1080-pixel-high frame; the page scales it to its height.
    pub font_size: u32,
    /// The page shrinks the text (down to half size) to keep it within this many lines.
    pub max_lines: u32,
}

impl Default for LowerThirdFrame {
    fn default() -> Self {
        Self {
            lines: Vec::new(),
            reference: None,
            look: LowerThirdLook::default(),
            position: LowerThirdPosition::default(),
            font_size: 48,
            max_lines: 2,
        }
    }
}

/// A fresh link token: 32 lowercase hex characters from OS randomness.
pub fn generate_token() -> String {
    let mut bytes = [0u8; TOKEN_BYTES];
    if getrandom::getrandom(&mut bytes).is_err() {
        // Not expected on macOS; still never hand out a fixed token.
        use std::hash::BuildHasher;
        for (i, chunk) in bytes.chunks_mut(8).enumerate() {
            let n = std::collections::hash_map::RandomState::new()
                .hash_one((std::time::Instant::now(), i));
            chunk.copy_from_slice(&n.to_le_bytes()[..chunk.len()]);
        }
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A usable link token: exactly 32 lowercase hex characters.
pub fn is_valid_token(token: &str) -> bool {
    token.len() == TOKEN_BYTES * 2
        && token
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The live lower-third state shared between the app (which pushes frames) and the
/// HTTP server (which streams them).
pub struct LowerThirdFeed {
    token: std::sync::RwLock<String>,
    frame: watch::Sender<LowerThirdFrame>,
    /// Bumped when the token changes or the feed shuts down; open streams end on it.
    session: watch::Sender<u64>,
    closed: AtomicBool,
}

impl LowerThirdFeed {
    /// `token` gates every route; an invalid token admits no one.
    pub fn new(token: String, initial: LowerThirdFrame) -> Arc<Self> {
        Arc::new(Self {
            token: std::sync::RwLock::new(token),
            frame: watch::Sender::new(initial),
            session: watch::Sender::new(0),
            closed: AtomicBool::new(false),
        })
    }

    /// Publishes `frame` to every open page, if it differs from the last one. Plain sync
    /// code may call it (the egui frame loop does, every frame).
    pub fn push(&self, frame: LowerThirdFrame) {
        self.frame.send_if_modified(|current| {
            if *current == frame {
                false
            } else {
                *current = frame;
                true
            }
        });
    }

    pub fn current(&self) -> LowerThirdFrame {
        self.frame.borrow().clone()
    }

    /// Replaces the link token. Pages open on the old link stop updating.
    pub fn set_token(&self, token: String) {
        *self.token.write().unwrap_or_else(|e| e.into_inner()) = token;
        self.session.send_modify(|n| *n += 1);
    }

    /// Refuses requests, ends open streams, and stops [`serve_listener`].
    pub fn shutdown(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.session.send_modify(|n| *n += 1);
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    fn token_matches(&self, candidate: &str) -> bool {
        let token = self.token.read().unwrap_or_else(|e| e.into_inner());
        is_valid_token(&token)
            && candidate.len() <= 64
            && super::constant_time_eq(token.as_bytes(), candidate.as_bytes())
    }

    async fn wait_closed(&self) {
        let mut session = self.session.subscribe();
        while !self.is_closed() {
            if session.changed().await.is_err() {
                return;
            }
        }
    }
}

/// The feed's routes; all need `?token=`.
pub fn router(feed: Arc<LowerThirdFeed>) -> Router {
    Router::new()
        .route(LOWER_THIRD_PATH, get(page))
        .route("/lower-third/events", get(events))
        .route("/lower-third/state", get(state))
        .route_layer(middleware::from_fn_with_state(feed.clone(), require_token))
        .with_state(feed)
}

/// Most connections open at once. Each OBS or vMix Browser Source holds one event
/// stream; past this, new connections wait in the OS backlog until one closes.
pub const MAX_CONNECTIONS: usize = 32;
/// A client has this long to send each request's headers, so a connection that opens
/// and then trickles bytes cannot hold a slot forever.
pub const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
/// On shutdown, how long open connections get to finish.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

/// Serves [`router`] on an already-bound listener until `feed.shutdown()`, with at most
/// [`MAX_CONNECTIONS`] open connections and a [`HEADER_READ_TIMEOUT`] on each request.
pub async fn serve_listener(
    listener: tokio::net::TcpListener,
    feed: Arc<LowerThirdFeed>,
) -> std::io::Result<()> {
    let app = router(feed.clone());
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        let slot = tokio::select! {
            slot = slots.clone().acquire_owned() => match slot {
                Ok(slot) => slot,
                Err(_) => break,
            },
            _ = feed.wait_closed() => break,
        };
        let stream = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => stream,
                // Usually a client that hung up mid-handshake, or out of file handles:
                // pause briefly rather than spin.
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            },
            _ = feed.wait_closed() => break,
        };
        let service = TowerToHyperService::new(app.clone());
        let feed = feed.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let mut builder = http1::Builder::new();
            builder
                .timer(TokioTimer::new())
                .header_read_timeout(HEADER_READ_TIMEOUT);
            let conn = builder.serve_connection(TokioIo::new(stream), service);
            let mut conn = std::pin::pin!(conn);
            tokio::select! {
                _ = conn.as_mut() => return,
                _ = feed.wait_closed() => conn.as_mut().graceful_shutdown(),
            }
            let _ = tokio::time::timeout(SHUTDOWN_GRACE, conn).await;
        });
    }
    // Waits for open connections to finish (each gives its slot back).
    let _ = tokio::time::timeout(
        SHUTDOWN_GRACE + Duration::from_secs(1),
        slots.acquire_many(MAX_CONNECTIONS as u32),
    )
    .await;
    Ok(())
}

fn token_from(req: &Request) -> Option<&str> {
    req.uri()
        .query()?
        .split('&')
        .find_map(|pair| pair.strip_prefix("token="))
}

async fn require_token(
    State(feed): State<Arc<LowerThirdFeed>>,
    req: Request,
    next: Next,
) -> Response {
    if feed.is_closed() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if !token_from(&req).is_some_and(|t| feed.token_matches(t)) {
        return (
            StatusCode::UNAUTHORIZED,
            "This lower-third link is out of date. Copy the link again from Canticle's Settings.",
        )
            .into_response();
    }
    let mut response = next.run(req).await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

async fn state(State(feed): State<Arc<LowerThirdFeed>>) -> Json<LowerThirdFrame> {
    Json(feed.current())
}

fn frame_event(frame: &LowerThirdFrame) -> Event {
    Event::default().data(serde_json::to_string(frame).unwrap_or_default())
}

async fn events(
    State(feed): State<Arc<LowerThirdFeed>>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let frames = feed.frame.subscribe();
    let session = feed.session.subscribe();
    // First the current frame, then one per change, until the token changes or the
    // feed shuts down.
    let stream = futures_util::stream::unfold(
        (frames, session, true),
        |(mut frames, mut session, first)| async move {
            if !first {
                tokio::select! {
                    changed = frames.changed() => changed.ok()?,
                    _ = session.changed() => return None,
                }
            }
            let event = frame_event(&frames.borrow_and_update());
            Some((Ok(event), (frames, session, false)))
        },
    );
    Sse::new(stream).keep_alive(KeepAlive::default())
}

async fn page() -> Html<&'static str> {
    Html(PAGE)
}

/// The Browser Source page. Transparent everywhere but the band; words are inserted
/// with `textContent`, never as HTML.
const PAGE: &str = r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Canticle Lower Third</title>
<style>
  html, body { margin: 0; padding: 0; width: 100%; height: 100%; overflow: hidden;
    background: transparent; }
  body { font-family: -apple-system, "Helvetica Neue", Helvetica, Arial, sans-serif;
    color: #ffffff; }
  #wrap { position: absolute; left: 6vw; right: 6vw; display: flex;
    justify-content: center; }
  #wrap.bottom { bottom: 6vh; }
  #wrap.top { top: 6vh; }
  #band { max-width: 100%; opacity: 0; transition: opacity 250ms ease; box-sizing: border-box; }
  #band.on { opacity: 1; }
  #text { line-height: 1.2; font-weight: 600; text-align: center; }
  #ref { margin-top: 0.35em; font-size: 0.6em; font-weight: 500; opacity: 0.85;
    text-align: center; letter-spacing: 0.02em; }
  #ref:empty { display: none; }
  .band #band { background: rgba(22, 22, 24, 0.84); border-left: 0.5vh solid #A1A1A6;
    border-radius: 0.6vh; padding: 1.6vh 3vh; }
  .band #text, .band #ref { text-align: left; }
  .shadow #text, .shadow #ref { text-shadow: 0 0.25vh 0.5vh rgba(0,0,0,0.95),
    0 0 1.6vh rgba(0,0,0,0.85); }
  .minimal #text { font-weight: 500; }
  .minimal #text, .minimal #ref { text-shadow: 0 0.15vh 0.4vh rgba(0,0,0,0.8); }
</style>
</head>
<body>
<div id="wrap" class="bottom"><div id="band"><div id="text"></div><div id="ref"></div></div></div>
<script>
(function () {
  var wrap = document.getElementById('wrap');
  var band = document.getElementById('band');
  var text = document.getElementById('text');
  var ref = document.getElementById('ref');
  var token = new URLSearchParams(location.search).get('token') || '';
  var last = null;

  function render(f) {
    var key = JSON.stringify(f);
    if (key === last) return;
    last = key;
    document.body.className = f.look || 'band';
    wrap.className = f.position === 'top' ? 'top' : 'bottom';
    var size = Math.max(12, Math.min(160, f.fontSize || 48));
    if (f.look === 'minimal') size = size * 0.8;
    var lines = f.lines || [];
    if (!lines.length) { band.className = ''; return; }
    text.textContent = '';
    lines.forEach(function (line, i) {
      if (i) text.appendChild(document.createElement('br'));
      text.appendChild(document.createTextNode(line));
    });
    ref.textContent = f.reference || '';
    // Shrink (to half size at most) until the words fit in maxLines lines.
    var maxLines = Math.max(1, f.maxLines || 2);
    for (var step = 20; step >= 10; step--) {
      var scale = step / 20;
      text.style.fontSize = (size * scale / 10.8) + 'vh';
      ref.style.fontSize = (size * scale * 0.6 / 10.8) + 'vh';
      var lineHeight = parseFloat(getComputedStyle(text).fontSize) * 1.2;
      if (text.scrollHeight <= lineHeight * maxLines + 1) break;
    }
    band.className = 'on';
  }

  function hide() { last = null; band.className = ''; }

  function poll() {
    fetch('/lower-third/state?token=' + encodeURIComponent(token), { cache: 'no-store' })
      .then(function (r) { if (!r.ok) throw r; return r.json(); })
      .then(render)
      .catch(hide)
      .then(function () { setTimeout(poll, 1000); });
  }

  if (window.EventSource) {
    var es = new EventSource('/lower-third/events?token=' + encodeURIComponent(token));
    es.onmessage = function (e) { try { render(JSON.parse(e.data)); } catch (_) {} };
    es.onerror = function () { hide(); };
  } else {
    poll();
  }
})();
</script>
</body>
</html>"#;

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use futures_util::StreamExt;
    use tower::ServiceExt;

    fn feed() -> (Arc<LowerThirdFeed>, String) {
        let token = generate_token();
        (
            LowerThirdFeed::new(token.clone(), LowerThirdFrame::default()),
            token,
        )
    }

    fn get(path: &str) -> axum::http::Request<Body> {
        axum::http::Request::get(path).body(Body::empty()).unwrap()
    }

    async fn status(feed: &Arc<LowerThirdFeed>, path: &str) -> StatusCode {
        router(feed.clone())
            .oneshot(get(path))
            .await
            .unwrap()
            .status()
    }

    fn amazing_grace() -> LowerThirdFrame {
        LowerThirdFrame {
            lines: vec!["Amazing grace, how sweet the sound".into()],
            ..Default::default()
        }
    }

    async fn serving() -> (Arc<LowerThirdFeed>, String, std::net::SocketAddr) {
        let (feed, token) = feed();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(serve_listener(listener, feed.clone()));
        (feed, token, addr)
    }

    async fn http_get(addr: std::net::SocketAddr, path: &str) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let request = format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).await.unwrap();
        reply
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_that_never_finishes_its_headers_is_dropped() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (_feed, _token, addr) = serving().await;
        let mut slow = tokio::net::TcpStream::connect(addr).await.unwrap();
        slow.write_all(b"GET /lower-third/state HTTP/1.1\r\nHost: x\r\n")
            .await
            .unwrap();
        let mut buf = Vec::new();
        // With the clock paused, the timeout fires as soon as everything else is idle.
        let read = tokio::time::timeout(
            HEADER_READ_TIMEOUT + Duration::from_secs(5),
            slow.read_to_end(&mut buf),
        )
        .await;
        assert!(read.is_ok(), "the server should close the connection");
    }

    #[tokio::test]
    async fn connections_past_the_limit_wait_for_a_free_slot() {
        let (feed, token, addr) = serving().await;
        feed.push(amazing_grace());
        // Fill every slot with a connection that has sent nothing yet.
        let mut held = Vec::new();
        for _ in 0..MAX_CONNECTIONS {
            held.push(tokio::net::TcpStream::connect(addr).await.unwrap());
        }
        let path = format!("/lower-third/state?token={token}");
        let waiting = tokio::spawn(async move { http_get(addr, &path).await });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!waiting.is_finished(), "no slot is free yet");
        held.pop();
        let reply = tokio::time::timeout(Duration::from_secs(5), waiting)
            .await
            .expect("served once a slot frees up")
            .unwrap();
        assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
        assert!(reply.contains("Amazing grace"));
        feed.shutdown();
    }

    #[test]
    fn tokens_are_32_random_hex_characters() {
        let a = generate_token();
        let b = generate_token();
        assert!(is_valid_token(&a) && is_valid_token(&b));
        assert_ne!(a, b);
        assert!(!is_valid_token(""));
        assert!(!is_valid_token(&a.to_uppercase()));
        assert!(!is_valid_token(&a[..31]));
    }

    #[tokio::test]
    async fn every_route_needs_the_token() {
        let (feed, token) = feed();
        for path in ["/lower-third", "/lower-third/state", "/lower-third/events"] {
            assert_eq!(
                status(&feed, path).await,
                StatusCode::UNAUTHORIZED,
                "{path}"
            );
            assert_eq!(
                status(&feed, &format!("{path}?token={}", generate_token())).await,
                StatusCode::UNAUTHORIZED,
                "{path} with a wrong token"
            );
        }
        assert_eq!(
            status(&feed, &format!("/lower-third?token={token}")).await,
            StatusCode::OK
        );
    }

    #[tokio::test]
    async fn an_invalid_stored_token_admits_no_one() {
        let feed = LowerThirdFeed::new(String::new(), LowerThirdFrame::default());
        assert_eq!(
            status(&feed, "/lower-third?token=").await,
            StatusCode::UNAUTHORIZED
        );
    }

    #[tokio::test]
    async fn the_page_is_transparent_html_that_is_never_cached() {
        let (feed, token) = feed();
        let resp = router(feed)
            .oneshot(get(&format!("/lower-third?token={token}")))
            .await
            .unwrap();
        assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store");
        assert!(resp.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/html"));
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let html = String::from_utf8(body.to_vec()).unwrap();
        assert!(html.contains("background: transparent"));
        assert!(
            html.contains("textContent"),
            "words are inserted as text, not HTML"
        );
        assert!(!html.contains("innerHTML"));
    }

    #[tokio::test]
    async fn state_returns_the_pushed_frame() {
        let (feed, token) = feed();
        feed.push(amazing_grace());
        let resp = router(feed)
            .oneshot(get(&format!("/lower-third/state?token={token}")))
            .await
            .unwrap();
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let frame: LowerThirdFrame = serde_json::from_slice(&body).unwrap();
        assert_eq!(frame, amazing_grace());
    }

    #[tokio::test]
    async fn events_stream_the_current_frame_then_each_change() {
        let (feed, token) = feed();
        feed.push(amazing_grace());
        let resp = router(feed.clone())
            .oneshot(get(&format!("/lower-third/events?token={token}")))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let mut body = resp.into_body().into_data_stream();
        let first = String::from_utf8(body.next().await.unwrap().unwrap().to_vec()).unwrap();
        assert!(first.starts_with("data: "), "{first}");
        assert!(first.contains("Amazing grace"), "{first}");

        let next = LowerThirdFrame {
            lines: vec!["I once was lost, but now am found".into()],
            ..Default::default()
        };
        feed.push(next);
        let second = String::from_utf8(body.next().await.unwrap().unwrap().to_vec()).unwrap();
        assert!(second.contains("now am found"), "{second}");
    }

    #[tokio::test]
    async fn a_new_token_ends_open_streams_and_refuses_the_old_link() {
        let (feed, old) = feed();
        let resp = router(feed.clone())
            .oneshot(get(&format!("/lower-third/events?token={old}")))
            .await
            .unwrap();
        let mut body = resp.into_body().into_data_stream();
        assert!(body.next().await.is_some(), "first frame");
        let new = generate_token();
        feed.set_token(new.clone());
        assert!(body.next().await.is_none(), "the old stream ends");
        assert_eq!(
            status(&feed, &format!("/lower-third?token={old}")).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            status(&feed, &format!("/lower-third?token={new}")).await,
            StatusCode::OK
        );
    }

    #[tokio::test]
    async fn a_shut_down_feed_refuses_everything() {
        let (feed, token) = feed();
        feed.shutdown();
        assert_eq!(
            status(&feed, &format!("/lower-third?token={token}")).await,
            StatusCode::SERVICE_UNAVAILABLE
        );
    }

    #[test]
    fn pushing_the_same_frame_wakes_no_one() {
        let (feed, _) = feed();
        let mut rx = feed.frame.subscribe();
        rx.borrow_and_update();
        feed.push(LowerThirdFrame::default());
        assert!(!rx.has_changed().unwrap());
        feed.push(amazing_grace());
        assert!(rx.has_changed().unwrap());
    }

    #[test]
    fn frames_serialize_in_camel_case_for_the_page() {
        let json = serde_json::to_value(LowerThirdFrame {
            look: LowerThirdLook::Shadow,
            position: LowerThirdPosition::Top,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(json["look"], "shadow");
        assert_eq!(json["position"], "top");
        assert_eq!(json["fontSize"], 48);
        assert_eq!(json["maxLines"], 2);
    }
}

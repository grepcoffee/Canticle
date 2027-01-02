//! iPad control page: the app pushes a snapshot of the service plan with every slide's
//! words, and the page sends back "put this slide on screen" or "clear".
//!
//! The PIN, or a control session that is not limited to one item, may read and drive.
//! View, planner and single-item sessions are refused. A tap carries a fingerprint of the
//! card's words, so the app can refuse one whose slide has changed since it was drawn.

use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use axum::{
    extract::{Extension, Query, State},
    http::StatusCode,
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};

use crate::planner::APPLY_TIMEOUT;
use crate::sessions::Access;
use crate::Hub;

/// Taps waiting for the app thread.
const QUEUE_CAPACITY: usize = 8;
/// How long after a state fetch the app keeps refreshing the snapshot.
const WATCH_WINDOW: Duration = Duration::from_secs(10);

/// One slide card.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControlSlide {
    pub position: usize,
    pub section: Option<String>,
    /// Section colour, `#rrggbb`.
    pub color: String,
    pub text: String,
    pub fingerprint: String,
}

/// One plan row. `kind` is `song`, `header` or `unavailable`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControlItem {
    pub entry_id: String,
    pub title: String,
    pub kind: String,
    pub slides: Vec<ControlSlide>,
}

/// The slide on screen, when it is one of the plan's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControlLive {
    pub entry_id: String,
    pub position: usize,
}

/// What the page draws.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ControlState {
    pub plan_id: Option<String>,
    pub plan_name: Option<String>,
    pub items: Vec<ControlItem>,
    pub live: Option<ControlLive>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ControlCommand {
    GoLive {
        plan_id: String,
        entry_id: String,
        position: usize,
        fingerprint: String,
    },
    Clear,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ControlReply {
    Ok,
    /// The slide is no longer what the page showed.
    Stale,
    Denied(String),
}

/// Queued for the app thread. The HTTP handler waits on `reply`.
pub struct ControlRequest {
    pub command: ControlCommand,
    pub reply: oneshot::Sender<ControlReply>,
}

/// Queue iPad taps for the caller to apply on the egui thread.
pub fn queued_control() -> (mpsc::Sender<ControlRequest>, mpsc::Receiver<ControlRequest>) {
    mpsc::channel(QUEUE_CAPACITY)
}

/// A short digest of one card's words. Only compared within one run of the app.
pub fn fingerprint(section: Option<&str>, text: &str) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    section.hash(&mut hasher);
    text.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// The hub's side of the page: latest snapshot, tap queue, and who is looking.
#[derive(Default)]
pub(crate) struct ControlHub {
    /// Revision and snapshot; revision 0 means the app has not published yet.
    state: RwLock<(u64, ControlState)>,
    tx: Mutex<Option<mpsc::Sender<ControlRequest>>>,
    seen: Mutex<Option<Instant>>,
}

impl Hub {
    pub fn push_control_state(&self, state: ControlState) {
        let mut current = self
            .control
            .state
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if current.0 == 0 || current.1 != state {
            *current = (current.0 + 1, state);
        }
    }

    pub fn attach_control_queue(&self, tx: mpsc::Sender<ControlRequest>) {
        *self.control.tx.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    }

    /// An allowed page fetched the state in the last few seconds.
    pub fn control_watched(&self) -> bool {
        self.control
            .seen
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some_and(|at| at.elapsed() < WATCH_WINDOW)
    }
}

pub(crate) fn public_routes() -> Router<Arc<Hub>> {
    Router::new().route("/control", get(page))
}

pub(crate) fn protected_routes() -> Router<Arc<Hub>> {
    Router::new()
        .route("/control/state", get(get_state))
        .route("/control/command", post(post_command))
}

async fn page() -> Html<&'static str> {
    Html(include_str!("control.html"))
}

fn refusal(access: &Access) -> Option<Response> {
    (!(access.can_control() && access.item_scope().is_none())).then(|| {
        (
            StatusCode::FORBIDDEN,
            "This link cannot run the service. Use the Remote PIN or a control link for the whole service.",
        )
            .into_response()
    })
}

#[derive(Deserialize)]
struct Since {
    since: Option<u64>,
}

#[derive(Serialize)]
struct StateView<'a> {
    revision: u64,
    state: &'a ControlState,
}

async fn get_state(
    State(hub): State<Arc<Hub>>,
    Extension(access): Extension<Access>,
    Query(query): Query<Since>,
) -> Response {
    if let Some(refused) = refusal(&access) {
        return refused;
    }
    *hub.control.seen.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    let current = hub.control.state.read().unwrap_or_else(|e| e.into_inner());
    if query.since == Some(current.0) {
        return StatusCode::NO_CONTENT.into_response();
    }
    Json(StateView {
        revision: current.0,
        state: &current.1,
    })
    .into_response()
}

async fn post_command(
    State(hub): State<Arc<Hub>>,
    Extension(access): Extension<Access>,
    Json(command): Json<ControlCommand>,
) -> Response {
    if let Some(refused) = refusal(&access) {
        return refused;
    }
    let unavailable = || {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "The computer is not ready for control.",
        )
            .into_response()
    };
    let tx = hub
        .control
        .tx
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let Some(tx) = tx else {
        return unavailable();
    };
    let (reply, answer) = oneshot::channel();
    if tx.try_send(ControlRequest { command, reply }).is_err() {
        return unavailable();
    }
    match tokio::time::timeout(APPLY_TIMEOUT, answer).await {
        Ok(Ok(ControlReply::Ok)) => StatusCode::OK.into_response(),
        Ok(Ok(ControlReply::Stale)) => {
            (StatusCode::CONFLICT, "That slide changed.").into_response()
        }
        Ok(Ok(ControlReply::Denied(reason))) => (StatusCode::FORBIDDEN, reason).into_response(),
        Ok(Err(_)) => unavailable(),
        Err(_) => (
            StatusCode::GATEWAY_TIMEOUT,
            "The computer did not answer in time.",
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::{NewSession, SessionRole, SessionScope, DEFAULT_TTL};
    use crate::Hub;
    use axum::body::Body;
    use axum::http::{header, Method, Request, StatusCode};
    use std::sync::Arc;
    use tower::ServiceExt;

    const PIN: &str = "482916";
    const GO_LIVE: &str = r#"{"op":"go_live","plan_id":"sunday","entry_id":"row-a","position":0,"fingerprint":"abc"}"#;

    fn get(uri: &str, pin: Option<&str>, token: Option<&str>) -> Request<Body> {
        let mut builder = Request::builder().method(Method::GET).uri(uri);
        if let Some(pin) = pin {
            builder = builder.header(crate::PIN_HEADER, pin);
        }
        if let Some(token) = token {
            builder = builder.header(crate::sessions::SESSION_HEADER, token);
        }
        builder.body(Body::empty()).unwrap()
    }

    fn command(body: &str, pin: Option<&str>, token: Option<&str>) -> Request<Body> {
        let mut builder = Request::builder()
            .method(Method::POST)
            .uri("/control/command")
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(pin) = pin {
            builder = builder.header(crate::PIN_HEADER, pin);
        }
        if let Some(token) = token {
            builder = builder.header(crate::sessions::SESSION_HEADER, token);
        }
        builder.body(Body::from(body.to_string())).unwrap()
    }

    async fn send(hub: &Arc<Hub>, req: Request<Body>) -> (StatusCode, String) {
        let response = crate::router(hub.clone()).oneshot(req).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    fn issue(hub: &Arc<Hub>, role: SessionRole, scope: SessionScope) -> String {
        hub.create_session(NewSession {
            label: "Guest".into(),
            role,
            ttl: DEFAULT_TTL,
            scope,
        })
        .unwrap()
        .token
    }

    fn sample_state() -> ControlState {
        ControlState {
            plan_id: Some("sunday".into()),
            plan_name: Some("Sunday".into()),
            items: vec![ControlItem {
                entry_id: "row-a".into(),
                title: "Amazing Grace".into(),
                kind: "song".into(),
                slides: vec![ControlSlide {
                    position: 0,
                    section: Some("Verse 1".into()),
                    color: "#5a7bd8".into(),
                    text: "Amazing grace".into(),
                    fingerprint: fingerprint(Some("Verse 1"), "Amazing grace"),
                }],
            }],
            live: None,
        }
    }

    /// Answers every queued command with `reply`.
    fn answer(hub: &Arc<Hub>, reply: ControlReply) {
        let (tx, mut rx) = queued_control();
        hub.attach_control_queue(tx);
        tokio::spawn(async move {
            while let Some(request) = rx.recv().await {
                let _ = request.reply.send(reply.clone());
            }
        });
    }

    #[test]
    fn fingerprint_follows_the_words_and_the_section() {
        let base = fingerprint(Some("Verse 1"), "Amazing grace");
        assert_eq!(base, fingerprint(Some("Verse 1"), "Amazing grace"));
        assert_ne!(base, fingerprint(Some("Verse 2"), "Amazing grace"));
        assert_ne!(base, fingerprint(Some("Verse 1"), "Amazing Grace"));
        assert_ne!(fingerprint(None, "ab"), fingerprint(Some("a"), "b"));
    }

    #[tokio::test]
    async fn state_needs_pin() {
        let hub = Hub::demo(3, PIN);
        let (status, _) = send(&hub, get("/control/state", None, None)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _) = send(&hub, command(GO_LIVE, Some("000000"), None)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(!hub.control_watched());
    }

    #[tokio::test]
    async fn view_and_scoped_sessions_are_refused() {
        let hub = Hub::demo(3, PIN);
        answer(&hub, ControlReply::Ok);
        let item = SessionScope::Item {
            id: "row-a".into(),
            title: "Amazing Grace".into(),
        };
        for token in [
            issue(&hub, SessionRole::View, SessionScope::Service),
            issue(&hub, SessionRole::Edit, SessionScope::Service),
            issue(&hub, SessionRole::Control, item),
        ] {
            let (status, _) = send(&hub, get("/control/state", None, Some(&token))).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            let (status, _) = send(&hub, command(GO_LIVE, None, Some(&token))).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
        }
        assert!(!hub.control_watched());
    }

    #[tokio::test]
    async fn control_session_and_pin_get_state() {
        let hub = Hub::demo(3, PIN);
        hub.push_control_state(sample_state());
        assert!(!hub.control_watched());
        let token = issue(&hub, SessionRole::Control, SessionScope::Service);
        for req in [
            get("/control/state", Some(PIN), None),
            get("/control/state", None, Some(&token)),
        ] {
            let (status, body) = send(&hub, req).await;
            assert_eq!(status, StatusCode::OK);
            let body: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(body["revision"], 1);
            assert_eq!(body["state"]["plan_name"], "Sunday");
            assert_eq!(
                body["state"]["items"][0]["slides"][0]["text"],
                "Amazing grace"
            );
        }
        assert!(hub.control_watched());
    }

    #[tokio::test]
    async fn unchanged_state_is_204() {
        let hub = Hub::demo(3, PIN);
        hub.push_control_state(sample_state());
        let (status, body) = send(&hub, get("/control/state?since=1", Some(PIN), None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(body.is_empty());
        assert!(hub.control_watched());
        let (status, _) = send(&hub, get("/control/state?since=0", Some(PIN), None)).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn revision_rises_only_on_change() {
        let hub = Hub::demo(3, PIN);
        hub.push_control_state(sample_state());
        hub.push_control_state(sample_state());
        let (status, _) = send(&hub, get("/control/state?since=1", Some(PIN), None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let mut changed = sample_state();
        changed.live = Some(ControlLive {
            entry_id: "row-a".into(),
            position: 0,
        });
        hub.push_control_state(changed);
        let (status, body) = send(&hub, get("/control/state?since=1", Some(PIN), None)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains("\"revision\":2"), "{body}");
    }

    #[tokio::test]
    async fn command_returns_409_on_stale_and_200_on_ok() {
        let hub = Hub::demo(3, PIN);
        answer(&hub, ControlReply::Stale);
        let (status, _) = send(&hub, command(GO_LIVE, Some(PIN), None)).await;
        assert_eq!(status, StatusCode::CONFLICT);
        answer(&hub, ControlReply::Ok);
        let (status, _) = send(&hub, command(GO_LIVE, Some(PIN), None)).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = send(&hub, command(r#"{"op":"clear"}"#, Some(PIN), None)).await;
        assert_eq!(status, StatusCode::OK);
        answer(&hub, ControlReply::Denied("Finish the edit first.".into()));
        let (status, body) = send(&hub, command(GO_LIVE, Some(PIN), None)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body, "Finish the edit first.");
    }

    #[tokio::test]
    async fn command_without_queue_is_503() {
        let hub = Hub::demo(3, PIN);
        let (status, _) = send(&hub, command(GO_LIVE, Some(PIN), None)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test(start_paused = true)]
    async fn an_unanswered_command_times_out() {
        let hub = Hub::demo(3, PIN);
        let (tx, _rx) = queued_control();
        hub.attach_control_queue(tx);
        let (status, _) = send(&hub, command(GO_LIVE, Some(PIN), None)).await;
        assert_eq!(status, StatusCode::GATEWAY_TIMEOUT);
    }

    #[tokio::test]
    async fn page_is_public_and_self_contained() {
        let hub = Hub::demo(3, PIN);
        let (status, body) = send(&hub, get("/control", None, None)).await;
        assert_eq!(status, StatusCode::OK);
        for needed in [
            "pin-gate",
            "apple-mobile-web-app-capable",
            "/control/state",
            "visibilitychange",
        ] {
            assert!(body.contains(needed), "page lacks {needed}");
        }
        assert!(!body.contains("innerHTML"), "plan text must be textContent");
        assert!(!body.contains("http://"), "no outside resources");
    }
}

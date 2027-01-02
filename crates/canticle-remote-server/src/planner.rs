//! LAN phone planner: reorder, add a library song, or remove a plan item.
//!
//! Only an Edit session may read or change the plan. View, control, scoped and PIN
//! callers are refused. The page never cues a slide. Edits carry the plan version
//! the phone last saw; a stale version is rejected so a booth change is not overwritten.

use std::sync::Arc;
use std::time::Duration;

use axum::{
    extract::{Extension, State},
    http::StatusCode,
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};

use crate::sessions::Access;
use crate::Hub;

/// How long the HTTP handler waits for the app to apply an edit.
pub const APPLY_TIMEOUT: Duration = Duration::from_secs(5);
/// Planner edits waiting for the egui thread.
pub const QUEUE_CAPACITY: usize = 8;

/// One row on the open service plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannerItem {
    pub entry_id: String,
    pub title: String,
    pub kind: String,
}

/// A library song the editor may add.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibrarySong {
    pub id: String,
    pub name: String,
}

/// Plan snapshot the planner page draws.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannerState {
    pub plan_id: Option<String>,
    pub plan_name: Option<String>,
    pub version: u64,
    pub items: Vec<PlannerItem>,
    pub library: Vec<LibrarySong>,
}

/// One phone edit. `plan_id` and `version` must match the plan the booth currently has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum PlannerEdit {
    Move {
        plan_id: String,
        version: u64,
        entry_id: String,
        to: usize,
    },
    Remove {
        plan_id: String,
        version: u64,
        entry_id: String,
    },
    Add {
        plan_id: String,
        version: u64,
        show_id: String,
        after_id: Option<String>,
    },
}

impl PlannerEdit {
    pub fn version(&self) -> u64 {
        match self {
            Self::Move { version, .. }
            | Self::Remove { version, .. }
            | Self::Add { version, .. } => *version,
        }
    }

    pub fn plan_id(&self) -> &str {
        match self {
            Self::Move { plan_id, .. }
            | Self::Remove { plan_id, .. }
            | Self::Add { plan_id, .. } => plan_id,
        }
    }
}

/// Result of applying (or refusing) one phone edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlannerReply {
    Ok(PlannerState),
    Stale { version: u64 },
    Denied(String),
}

/// Queued for the app thread. The HTTP handler waits on `reply`.
pub struct PlannerRequest {
    pub edit: PlannerEdit,
    pub reply: oneshot::Sender<PlannerReply>,
}

pub(crate) fn public_routes() -> Router<Arc<Hub>> {
    Router::new().route("/planner", get(page))
}

pub(crate) fn protected_routes() -> Router<Arc<Hub>> {
    Router::new()
        .route("/planner/state", get(get_state))
        .route("/planner/edit", post(post_edit))
}

async fn page() -> Html<&'static str> {
    Html(PAGE)
}

async fn get_state(State(hub): State<Arc<Hub>>, Extension(access): Extension<Access>) -> Response {
    if !access.can_edit() {
        return (
            StatusCode::FORBIDDEN,
            "This session cannot edit the plan. Ask the operator for a planner link.",
        )
            .into_response();
    }
    Json(hub.planner_state()).into_response()
}

async fn post_edit(
    State(hub): State<Arc<Hub>>,
    Extension(access): Extension<Access>,
    Json(edit): Json<PlannerEdit>,
) -> Response {
    if !access.can_edit() {
        return (
            StatusCode::FORBIDDEN,
            "This session cannot edit the plan. Ask the operator for a planner link.",
        )
            .into_response();
    }
    let state = hub.planner_state();
    if state.plan_id.as_deref() != Some(edit.plan_id()) || state.version != edit.version() {
        return (
            StatusCode::CONFLICT,
            "The plan changed. Reload and try again.",
        )
            .into_response();
    }
    match hub.submit_planner_edit(edit).await {
        Ok(PlannerReply::Ok(state)) => Json(state).into_response(),
        Ok(PlannerReply::Stale { .. }) => (
            StatusCode::CONFLICT,
            "The plan changed. Reload and try again.",
        )
            .into_response(),
        Ok(PlannerReply::Denied(reason)) => (StatusCode::FORBIDDEN, reason).into_response(),
        Err(PlannerSubmitError::Unavailable) => (
            StatusCode::SERVICE_UNAVAILABLE,
            "The planner is not available.",
        )
            .into_response(),
        Err(PlannerSubmitError::Timeout) => (
            StatusCode::GATEWAY_TIMEOUT,
            "The booth did not apply that edit in time.",
        )
            .into_response(),
    }
}

#[derive(Debug)]
pub(crate) enum PlannerSubmitError {
    Unavailable,
    Timeout,
}

impl Hub {
    pub fn planner_state(&self) -> PlannerState {
        self.planner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn push_planner_state(&self, state: PlannerState) {
        *self.planner.write().unwrap_or_else(|e| e.into_inner()) = state;
    }

    pub fn attach_planner_queue(&self, tx: mpsc::Sender<PlannerRequest>) {
        *self.planner_tx.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    }

    pub(crate) async fn submit_planner_edit(
        &self,
        edit: PlannerEdit,
    ) -> Result<PlannerReply, PlannerSubmitError> {
        let tx = self
            .planner_tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or(PlannerSubmitError::Unavailable)?;
        let (reply_tx, reply_rx) = oneshot::channel();
        tx.try_send(PlannerRequest {
            edit,
            reply: reply_tx,
        })
        .map_err(|_| PlannerSubmitError::Unavailable)?;
        match tokio::time::timeout(APPLY_TIMEOUT, reply_rx).await {
            Ok(Ok(reply)) => Ok(reply),
            Ok(Err(_)) => Err(PlannerSubmitError::Unavailable),
            Err(_) => Err(PlannerSubmitError::Timeout),
        }
    }
}

/// Queue planner edits for the caller to apply on the egui thread.
pub fn queued_planner() -> (mpsc::Sender<PlannerRequest>, mpsc::Receiver<PlannerRequest>) {
    mpsc::channel(QUEUE_CAPACITY)
}

const PAGE: &str = r##"<!doctype html>
<html>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, maximum-scale=1, user-scalable=no">
<title>Canticle Planner</title>
<style>
  :root {
    --bg: #0f0f11;
    --panel: #1e1e21;
    --line: #2c2c31;
    --text: #ececef;
    --muted: #A1A1A6;
    --accent: #A1A1A6;
  }
  * { box-sizing: border-box; -webkit-tap-highlight-color: transparent; }
  html, body { margin: 0; background: var(--bg); color: var(--text); font-family: -apple-system, "Segoe UI", Roboto, sans-serif; }
  header { display: flex; align-items: center; justify-content: space-between; padding: 0.9rem 1.1rem; background: var(--panel); border-bottom: 1px solid var(--line); }
  .brand { display: flex; align-items: center; gap: 0.55rem; font-weight: 600; }
  .brand svg { width: 18px; height: 18px; stroke: var(--accent); fill: none; stroke-width: 1.7; }
  .status { font-size: 0.8rem; color: var(--muted); }
  main { padding: 0.9rem 1.1rem 2rem; }
  h2 { font-size: 0.78rem; letter-spacing: 0.06em; text-transform: uppercase; color: var(--muted); margin: 1.1rem 0 0.5rem; }
  .note { color: var(--muted); font-size: 0.9rem; line-height: 1.4; }
  .banner { display: none; margin: 0.8rem 1.1rem 0; padding: 0.7rem 0.8rem; border: 1px solid var(--line); color: var(--text); background: var(--panel); }
  .row { display: flex; align-items: center; gap: 0.45rem; padding: 0.55rem 0; border-bottom: 1px solid var(--line); }
  .row .name { flex: 1; min-width: 0; }
  .row .kind { display: block; font-size: 0.72rem; color: var(--muted); }
  button { border: 1px solid var(--line); background: var(--panel); color: var(--text); border-radius: 10px; min-width: 2.4rem; min-height: 2.4rem; }
  button svg { width: 16px; height: 16px; stroke: var(--accent); fill: none; stroke-width: 1.8; vertical-align: middle; }
  button:disabled { opacity: 0.35; }
  .gate { position: fixed; inset: 0; display: flex; align-items: center; justify-content: center; padding: 1.5rem; background: rgba(15,15,17,0.97); }
  .gate[hidden] { display: none; }
  .gate p { max-width: 20rem; text-align: center; color: var(--muted); line-height: 1.45; }
</style>
</head>
<body>
<header>
  <div class="brand">
    <svg viewBox="0 0 24 24" aria-hidden="true"><rect x="4" y="5" width="16" height="14" rx="2"/><path d="M8 9h8M8 12h8M8 15h5"/></svg>
    Canticle Planner
  </div>
  <div class="status" id="status">connecting…</div>
</header>
<div class="banner" id="banner"></div>
<main>
  <p class="note" id="plan-name">Open a plan on the presentation computer.</p>
  <h2>Service plan</h2>
  <div id="items"></div>
  <h2>Library songs</h2>
  <div id="library"></div>
</main>
<div id="gate" class="gate">
  <p>Open the planner link the operator created in Settings › Remote Control. This page can reorder, add a library song, or remove an item. It cannot change the live slide.</p>
</div>
<script>
  const SESSION_KEY = 'canticle-planner-session';
  const ICON = {
    up: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 14l6-6 6 6"/></svg>',
    down: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 10l6 6 6-6"/></svg>',
    remove: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6l12 12M18 6L6 18"/></svg>',
    add: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 5v14M5 12h14"/></svg>'
  };
  let session = null;
  let state = null;
  let linkLost = false;
  // A session link's token leaves the address bar even when this browser cannot store it.
  const fromUrl = new URLSearchParams(location.search).get('session');
  if (fromUrl) {
    session = fromUrl;
    let kept = false;
    try { sessionStorage.setItem(SESSION_KEY, fromUrl); kept = true; } catch (e) {}
    history.replaceState(kept ? null : 'link-not-kept', '', location.pathname);
  } else if (history.state === 'link-not-kept') {
    linkLost = true; // reloaded: the token was only in memory
  } else {
    try { session = sessionStorage.getItem(SESSION_KEY); } catch (e) {}
  }

  function headers() {
    return session ? { 'X-Canticle-Session': session, 'Content-Type': 'application/json' } : { 'Content-Type': 'application/json' };
  }

  function showGate(message) {
    document.getElementById('gate').hidden = false;
    if (message) document.querySelector('#gate p').textContent = message;
  }

  function banner(text) {
    const el = document.getElementById('banner');
    el.style.display = text ? 'block' : 'none';
    el.textContent = text || '';
  }

  function render() {
    document.getElementById('gate').hidden = true;
    document.getElementById('status').textContent = state && state.plan_name ? ('v' + state.version) : 'no plan';
    document.getElementById('plan-name').textContent = (state && state.plan_name) ? state.plan_name : 'Open a plan on the presentation computer.';
    const items = document.getElementById('items');
    items.innerHTML = '';
    (state && state.items || []).forEach((item, index, all) => {
      const row = document.createElement('div');
      row.className = 'row';
      row.innerHTML = '<div class="name">' + escapeHtml(item.title) + '<span class="kind">' + escapeHtml(item.kind) + '</span></div>';
      row.appendChild(iconButton(ICON.up, 'Move up', index === 0, () => edit({ op: 'move', plan_id: state.plan_id, version: state.version, entry_id: item.entry_id, to: index - 1 })));
      row.appendChild(iconButton(ICON.down, 'Move down', index === all.length - 1, () => edit({ op: 'move', plan_id: state.plan_id, version: state.version, entry_id: item.entry_id, to: index + 1 })));
      row.appendChild(iconButton(ICON.remove, 'Remove', false, () => edit({ op: 'remove', plan_id: state.plan_id, version: state.version, entry_id: item.entry_id })));
      items.appendChild(row);
    });
    const library = document.getElementById('library');
    library.innerHTML = '';
    (state && state.library || []).forEach((song) => {
      const row = document.createElement('div');
      row.className = 'row';
      row.innerHTML = '<div class="name">' + escapeHtml(song.name) + '</div>';
      row.appendChild(iconButton(ICON.add, 'Add', !state.plan_id, () => edit({ op: 'add', plan_id: state.plan_id, version: state.version, show_id: song.id, after_id: null })));
      library.appendChild(row);
    });
  }

  function iconButton(svg, label, disabled, onClick) {
    const button = document.createElement('button');
    button.type = 'button';
    button.setAttribute('aria-label', label);
    button.innerHTML = svg;
    button.disabled = !!disabled;
    button.onclick = onClick;
    return button;
  }

  function escapeHtml(value) {
    return String(value || '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
  }

  async function load() {
    if (!session) { showGate(linkLost ? 'This browser could not keep your link, so reloading lost it. Open the link again.' : ''); return; }
    let resp;
    try { resp = await fetch('/planner/state', { headers: headers(), cache: 'no-store' }); }
    catch (e) { document.getElementById('status').textContent = 'reconnecting…'; setTimeout(load, 2000); return; }
    if (resp.status === 401) { showGate('This session ended. Ask the operator for a new planner link.'); return; }
    if (resp.status === 403) { showGate('This session cannot edit the plan. Ask the operator for a planner link.'); return; }
    if (!resp.ok) { document.getElementById('status').textContent = 'reconnecting…'; setTimeout(load, 2000); return; }
    state = await resp.json();
    banner('');
    render();
  }

  async function edit(body) {
    banner('');
    let resp;
    try { resp = await fetch('/planner/edit', { method: 'POST', headers: headers(), body: JSON.stringify(body) }); }
    catch (e) { banner('Could not reach Canticle.'); return; }
    if (resp.status === 401) { showGate('This session ended. Ask the operator for a new planner link.'); return; }
    if (resp.status === 409) { banner('The plan changed at the booth. Reloading.'); await load(); return; }
    if (resp.status === 403) { banner(await resp.text()); return; }
    if (!resp.ok) { banner('That edit was not applied.'); return; }
    state = await resp.json();
    render();
  }

  load();
  setInterval(() => { if (session && document.getElementById('gate').hidden) load(); }, 4000);
</script>
</body>
</html>"##;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::{NewSession, SessionRole, SessionScope, DEFAULT_TTL};
    use crate::Hub;
    use axum::body::Body;
    use axum::http::{header, Method, Request, StatusCode};
    use tower::ServiceExt;

    const PIN: &str = "482916";

    fn request(
        method: Method,
        uri: &str,
        pin: Option<&str>,
        session: Option<&str>,
        body: Option<&str>,
    ) -> Request<Body> {
        let mut builder = Request::builder().method(method).uri(uri);
        if let Some(pin) = pin {
            builder = builder.header(crate::PIN_HEADER, pin);
        }
        if let Some(token) = session {
            builder = builder.header(crate::sessions::SESSION_HEADER, token);
        }
        match body {
            Some(body) => builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
            None => builder.body(Body::empty()).unwrap(),
        }
    }

    async fn status(hub: &Arc<Hub>, req: Request<Body>) -> StatusCode {
        crate::router(hub.clone())
            .oneshot(req)
            .await
            .unwrap()
            .status()
    }

    fn sample_state() -> PlannerState {
        PlannerState {
            plan_id: Some("sunday".into()),
            plan_name: Some("Sunday".into()),
            version: 1,
            items: vec![
                PlannerItem {
                    entry_id: "row-a".into(),
                    title: "Amazing Grace".into(),
                    kind: "song".into(),
                },
                PlannerItem {
                    entry_id: "row-b".into(),
                    title: "Holy Holy Holy".into(),
                    kind: "song".into(),
                },
            ],
            library: vec![LibrarySong {
                id: "song-c".into(),
                name: "Be Thou My Vision".into(),
            }],
        }
    }

    fn attach_memory_planner(hub: &Arc<Hub>) {
        let (tx, mut rx) = queued_planner();
        hub.attach_planner_queue(tx);
        hub.push_planner_state(sample_state());
        let hub = hub.clone();
        tokio::spawn(async move {
            while let Some(request) = rx.recv().await {
                let mut state = hub.planner_state();
                if state.plan_id.as_deref() != Some(request.edit.plan_id())
                    || state.version != request.edit.version()
                {
                    let _ = request.reply.send(PlannerReply::Stale {
                        version: state.version,
                    });
                    continue;
                }
                match request.edit {
                    PlannerEdit::Move { entry_id, to, .. } => {
                        if let Some(from) = state
                            .items
                            .iter()
                            .position(|item| item.entry_id == entry_id)
                        {
                            if to < state.items.len() {
                                let item = state.items.remove(from);
                                state.items.insert(to, item);
                                state.version += 1;
                            }
                        }
                    }
                    PlannerEdit::Remove { entry_id, .. } => {
                        state.items.retain(|item| item.entry_id != entry_id);
                        state.version += 1;
                    }
                    PlannerEdit::Add { show_id, .. } => {
                        if let Some(song) = state.library.iter().find(|song| song.id == show_id) {
                            state.items.push(PlannerItem {
                                entry_id: format!("row-{}", song.id),
                                title: song.name.clone(),
                                kind: "song".into(),
                            });
                            state.version += 1;
                        }
                    }
                }
                hub.push_planner_state(state.clone());
                let _ = request.reply.send(PlannerReply::Ok(state));
            }
        });
    }

    fn issue(hub: &Arc<Hub>, role: SessionRole) -> crate::sessions::IssuedSession {
        hub.create_session(NewSession {
            label: "Guest".into(),
            role,
            ttl: DEFAULT_TTL,
            scope: SessionScope::Service,
        })
        .unwrap()
    }

    #[tokio::test]
    async fn view_control_and_pin_cannot_edit_the_plan() {
        let hub = Hub::demo(3, PIN);
        attach_memory_planner(&hub);
        let view = issue(&hub, SessionRole::View);
        let control = issue(&hub, SessionRole::Control);
        let body = r#"{"op":"remove","plan_id":"sunday","version":1,"entry_id":"row-a"}"#;
        for req in [
            request(Method::GET, "/planner/state", Some(PIN), None, None),
            request(Method::POST, "/planner/edit", Some(PIN), None, Some(body)),
            request(Method::GET, "/planner/state", None, Some(&view.token), None),
            request(
                Method::POST,
                "/planner/edit",
                None,
                Some(&control.token),
                Some(body),
            ),
        ] {
            assert_eq!(status(&hub, req).await, StatusCode::FORBIDDEN);
        }
        assert_eq!(hub.planner_state().items.len(), 2);
    }

    #[tokio::test]
    async fn an_edit_session_reorders_adds_and_removes_without_moving_slides() {
        let hub = Hub::demo(3, PIN);
        attach_memory_planner(&hub);
        let edit = issue(&hub, SessionRole::Edit);
        assert_eq!(
            status(
                &hub,
                request(
                    Method::POST,
                    "/action",
                    None,
                    Some(&edit.token),
                    Some(r#"{"action":"next"}"#)
                )
            )
            .await,
            StatusCode::FORBIDDEN
        );

        let moved = crate::router(hub.clone())
            .oneshot(request(
                Method::POST,
                "/planner/edit",
                None,
                Some(&edit.token),
                Some(r#"{"op":"move","plan_id":"sunday","version":1,"entry_id":"row-b","to":0}"#),
            ))
            .await
            .unwrap();
        assert_eq!(moved.status(), StatusCode::OK);
        assert_eq!(hub.planner_state().items[0].title, "Holy Holy Holy");

        let added = crate::router(hub.clone())
            .oneshot(request(
                Method::POST,
                "/planner/edit",
                None,
                Some(&edit.token),
                Some(r#"{"op":"add","plan_id":"sunday","version":2,"show_id":"song-c","after_id":null}"#),
            ))
            .await
            .unwrap();
        assert_eq!(added.status(), StatusCode::OK);
        assert_eq!(hub.planner_state().items.len(), 3);

        let removed = crate::router(hub.clone())
            .oneshot(request(
                Method::POST,
                "/planner/edit",
                None,
                Some(&edit.token),
                Some(r#"{"op":"remove","plan_id":"sunday","version":3,"entry_id":"row-a"}"#),
            ))
            .await
            .unwrap();
        assert_eq!(removed.status(), StatusCode::OK);
        assert_eq!(hub.planner_state().items.len(), 2);
        let live = crate::router(hub.clone())
            .oneshot(request(Method::GET, "/state", Some(PIN), None, None))
            .await
            .unwrap();
        assert_eq!(live.status(), StatusCode::OK);
        let body = axum::body::to_bytes(live.into_body(), 64 * 1024)
            .await
            .unwrap();
        let state: crate::RemoteState = serde_json::from_slice(&body).unwrap();
        assert_eq!(state.slide_index, 0);
    }

    #[tokio::test]
    async fn a_stale_planner_edit_is_rejected() {
        let hub = Hub::demo(3, PIN);
        attach_memory_planner(&hub);
        let edit = issue(&hub, SessionRole::Edit);
        hub.push_planner_state(PlannerState {
            version: 4,
            ..sample_state()
        });
        assert_eq!(
            status(
                &hub,
                request(
                    Method::POST,
                    "/planner/edit",
                    None,
                    Some(&edit.token),
                    Some(r#"{"op":"remove","plan_id":"sunday","version":1,"entry_id":"row-a"}"#)
                )
            )
            .await,
            StatusCode::CONFLICT
        );
        assert_eq!(hub.planner_state().items.len(), 2);
    }

    #[tokio::test]
    async fn a_phone_edit_for_another_plan_is_rejected() {
        let hub = Hub::demo(3, PIN);
        attach_memory_planner(&hub);
        let edit = issue(&hub, SessionRole::Edit);
        hub.push_planner_state(PlannerState {
            plan_id: Some("evening".into()),
            plan_name: Some("Evening".into()),
            version: 1,
            ..sample_state()
        });
        assert_eq!(
            status(
                &hub,
                request(
                    Method::POST,
                    "/planner/edit",
                    None,
                    Some(&edit.token),
                    Some(r#"{"op":"remove","plan_id":"sunday","version":1,"entry_id":"row-a"}"#)
                )
            )
            .await,
            StatusCode::CONFLICT
        );
        assert_eq!(hub.planner_state().items.len(), 2);
        assert_eq!(hub.planner_state().plan_id.as_deref(), Some("evening"));
    }

    #[tokio::test]
    async fn a_revoked_edit_session_cannot_read_the_plan() {
        let hub = Hub::demo(3, PIN);
        attach_memory_planner(&hub);
        let edit = issue(&hub, SessionRole::Edit);
        assert_eq!(
            status(
                &hub,
                request(Method::GET, "/planner/state", None, Some(&edit.token), None)
            )
            .await,
            StatusCode::OK
        );
        hub.revoke_session(&edit.info.id);
        assert_eq!(
            status(
                &hub,
                request(Method::GET, "/planner/state", None, Some(&edit.token), None)
            )
            .await,
            StatusCode::UNAUTHORIZED
        );
    }

    #[test]
    fn the_planner_page_uses_graphite_and_no_third_party_marks() {
        assert!(PAGE.contains("#A1A1A6"));
        assert!(!PAGE.to_lowercase().contains("pink"));
        assert!(!PAGE.contains("#0a84ff"));
        assert!(!PAGE.contains("#007aff"));
        assert!(PAGE.contains("viewBox"));
    }
}

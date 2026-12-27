//! Phone remote sessions: short-lived view or control grants the operator issues
//! from Settings, without handing out the pairing PIN.
//!
//! There are no accounts. A session is a random token kept only in memory: it is
//! never written to a settings file, and restarting the remote (or changing the
//! PIN) drops every session. The operator can revoke one session at once; already
//! open sockets close on the next check. A speaker session can be limited to one
//! plan item, so Next on the last slide of that item does not walk into the rest
//! of the service.
//!
//! This is still plain HTTP on the LAN. A session token is as readable on the
//! network as the PIN.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// Header a phone sends its session token in. `/ws` also accepts `?session=`.
pub const SESSION_HEADER: &str = "x-canticle-session";
/// Random bytes in a session token (hex-encoded, so twice this many characters).
const TOKEN_BYTES: usize = 16;
/// Public id shown in Settings so the operator can revoke without seeing the token.
const ID_BYTES: usize = 4;
/// Longest label kept for a session.
pub const MAX_LABEL_CHARS: usize = 40;
/// Sessions the hub will hold at once. Older expired ones are dropped first.
pub const MAX_SESSIONS: usize = 32;
/// Default lifetime when Settings does not pick another.
pub const DEFAULT_TTL: Duration = Duration::from_secs(4 * 60 * 60);
/// Shortest lifetime Settings may issue.
pub const MIN_TTL: Duration = Duration::from_secs(60);
/// Longest lifetime Settings may issue.
pub const MAX_TTL: Duration = Duration::from_secs(12 * 60 * 60);

/// What a session may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionRole {
    /// See the live slide. Cannot change slides, draw, or send team messages.
    View,
    /// Next/previous, and drawing or team messages when those are otherwise allowed.
    Control,
    /// Reorder, add library songs, and remove plan items. Cannot change the live slide.
    Edit,
}

/// How far a session may navigate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionScope {
    /// The whole service, same as a phone paired with the PIN, except for the role.
    Service,
    /// One plan item (or the open show). Next/previous stay inside it.
    Item { id: String, title: String },
}

impl SessionScope {
    pub fn item_id(&self) -> Option<&str> {
        match self {
            SessionScope::Service => None,
            SessionScope::Item { id, .. } => Some(id.as_str()),
        }
    }

    pub fn item_title(&self) -> Option<&str> {
        match self {
            SessionScope::Service => None,
            SessionScope::Item { title, .. } => Some(title.as_str()),
        }
    }
}

/// What Settings asks the hub to issue.
#[derive(Debug, Clone)]
pub struct NewSession {
    pub label: String,
    pub role: SessionRole,
    pub ttl: Duration,
    pub scope: SessionScope,
}

/// A session as Settings lists it. The secret token is not included.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: String,
    pub label: String,
    pub role: SessionRole,
    pub scope: SessionScope,
    /// Seconds left before this session expires.
    pub expires_in_secs: u64,
}

/// Returned once, when the session is created. The token is shown to the operator
/// and then kept only in the hub's memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuedSession {
    pub info: SessionInfo,
    pub token: String,
}

/// Why a session could not be issued.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueError {
    EmptyLabel,
    BadTtl,
    TooMany,
    NeedItem,
    EditNeedsService,
}

impl std::fmt::Display for IssueError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IssueError::EmptyLabel => f.write_str("Give the session a name."),
            IssueError::BadTtl => f.write_str("Choose how long the session lasts."),
            IssueError::TooMany => f.write_str("Revoke a session before adding another."),
            IssueError::NeedItem => {
                f.write_str("Present the speaker's item first, then limit the session to it.")
            }
            IssueError::EditNeedsService => {
                f.write_str("A planner session covers the whole service.")
            }
        }
    }
}

/// Who is calling a protected route.
#[derive(Debug, Clone)]
pub enum Access {
    /// Paired with the Remote PIN: full control of the service.
    Pin,
    /// A live session. Role and scope are copied at check time.
    Session(SessionInfo),
}

impl Access {
    pub fn can_control(&self) -> bool {
        match self {
            Access::Pin => true,
            Access::Session(info) => info.role == SessionRole::Control,
        }
    }

    /// Plan edits are a separate role. PIN, view, control and scoped sessions cannot edit.
    pub fn can_edit(&self) -> bool {
        match self {
            Access::Pin => false,
            Access::Session(info) => {
                info.role == SessionRole::Edit && info.scope.item_id().is_none()
            }
        }
    }

    pub fn item_scope(&self) -> Option<&str> {
        match self {
            Access::Pin => None,
            Access::Session(info) => info.scope.item_id(),
        }
    }
}

struct Stored {
    info: SessionInfo,
    token: String,
    expires_at: Instant,
}

/// In-memory sessions. Dropped when the hub shuts down.
pub(crate) struct SessionStore {
    inner: Mutex<HashMap<String, Stored>>,
    /// Bumped on create, revoke, expiry sweep, PIN change and shutdown so open
    /// sockets re-check whether they are still allowed.
    pub epoch: watch::Sender<u64>,
}

impl Default for SessionStore {
    fn default() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
            epoch: watch::Sender::new(0),
        }
    }
}

impl SessionStore {
    fn bump(&self) {
        self.epoch.send_modify(|n| *n += 1);
    }

    fn sweep_locked(map: &mut HashMap<String, Stored>, now: Instant) -> bool {
        let before = map.len();
        map.retain(|_, stored| stored.expires_at > now);
        map.len() != before
    }

    pub fn issue(&self, new: NewSession, now: Instant) -> Result<IssuedSession, IssueError> {
        let label = clean_label(&new.label).ok_or(IssueError::EmptyLabel)?;
        if new.ttl < MIN_TTL || new.ttl > MAX_TTL {
            return Err(IssueError::BadTtl);
        }
        if new.role == SessionRole::Edit && !matches!(new.scope, SessionScope::Service) {
            return Err(IssueError::EditNeedsService);
        }
        if let SessionScope::Item { id, title } = &new.scope {
            if id.trim().is_empty() || title.trim().is_empty() {
                return Err(IssueError::NeedItem);
            }
        }
        let mut map = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Self::sweep_locked(&mut map, now);
        if map.len() >= MAX_SESSIONS {
            return Err(IssueError::TooMany);
        }
        let token = generate_token();
        let id = unique_id(&map);
        let info = SessionInfo {
            id: id.clone(),
            label,
            role: new.role,
            scope: new.scope,
            expires_in_secs: new.ttl.as_secs(),
        };
        map.insert(
            id,
            Stored {
                info: info.clone(),
                token: token.clone(),
                expires_at: now + new.ttl,
            },
        );
        drop(map);
        self.bump();
        Ok(IssuedSession { info, token })
    }

    pub fn lookup(&self, token: &str, now: Instant) -> Option<SessionInfo> {
        if !is_valid_token(token) {
            return None;
        }
        let mut map = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let expired = Self::sweep_locked(&mut map, now);
        let found = map.values().find(|stored| {
            stored.expires_at > now && constant_time_eq(stored.token.as_bytes(), token.as_bytes())
        });
        let info = found.map(|stored| {
            let mut info = stored.info.clone();
            info.expires_in_secs = stored.expires_at.saturating_duration_since(now).as_secs();
            info
        });
        drop(map);
        if expired {
            self.bump();
        }
        info
    }

    pub fn get(&self, id: &str, now: Instant) -> Option<SessionInfo> {
        let mut map = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let expired = Self::sweep_locked(&mut map, now);
        let info = map.get(id).map(|stored| {
            let mut info = stored.info.clone();
            info.expires_in_secs = stored.expires_at.saturating_duration_since(now).as_secs();
            info
        });
        drop(map);
        if expired {
            self.bump();
        }
        info
    }

    pub fn list(&self, now: Instant) -> Vec<SessionInfo> {
        let mut map = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let expired = Self::sweep_locked(&mut map, now);
        let mut list: Vec<SessionInfo> = map
            .values()
            .map(|stored| {
                let mut info = stored.info.clone();
                info.expires_in_secs = stored.expires_at.saturating_duration_since(now).as_secs();
                info
            })
            .collect();
        drop(map);
        if expired {
            self.bump();
        }
        list.sort_by(|a, b| a.label.cmp(&b.label).then(a.id.cmp(&b.id)));
        list
    }

    pub fn revoke(&self, id: &str) -> bool {
        let mut map = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let removed = map.remove(id).is_some();
        drop(map);
        if removed {
            self.bump();
        }
        removed
    }

    pub fn revoke_all(&self) {
        let mut map = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let had = !map.is_empty();
        map.clear();
        drop(map);
        if had {
            self.bump();
        }
    }

    /// Drops expired sessions and returns whether any were removed.
    pub fn sweep(&self, now: Instant) -> bool {
        let mut map = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let expired = Self::sweep_locked(&mut map, now);
        drop(map);
        if expired {
            self.bump();
        }
        expired
    }

    /// Instant this session expires, if it is still live.
    pub fn expires_at(&self, id: &str, now: Instant) -> Option<Instant> {
        let map = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        map.get(id)
            .filter(|stored| stored.expires_at > now)
            .map(|stored| stored.expires_at)
    }
}

/// A fresh session token: 32 lowercase hex characters from OS randomness.
pub fn generate_token() -> String {
    hex_random(TOKEN_BYTES)
}

/// A usable session token: exactly 32 lowercase hex characters.
pub fn is_valid_token(token: &str) -> bool {
    token.len() == TOKEN_BYTES * 2
        && token
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn unique_id(map: &HashMap<String, Stored>) -> String {
    loop {
        let id = hex_random(ID_BYTES);
        if !map.contains_key(&id) {
            return id;
        }
    }
}

fn hex_random(nbytes: usize) -> String {
    let mut bytes = vec![0u8; nbytes];
    if getrandom::getrandom(&mut bytes).is_err() {
        use std::hash::BuildHasher;
        for (i, chunk) in bytes.chunks_mut(8).enumerate() {
            let n = std::collections::hash_map::RandomState::new().hash_one((
                Instant::now(),
                i,
                nbytes,
            ));
            let le = n.to_le_bytes();
            let take = chunk.len();
            chunk.copy_from_slice(&le[..take]);
        }
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn clean_label(raw: &str) -> Option<String> {
    let mut out = String::new();
    let mut pending_space = false;
    for c in raw.chars() {
        if c.is_control() {
            continue;
        }
        if c.is_whitespace() {
            pending_space = !out.is_empty();
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(c);
        if out.chars().count() >= MAX_LABEL_CHARS {
            break;
        }
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        diff |= usize::from(a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0));
    }
    diff == 0
}

/// Whether `access` may apply `action` against the live remote state.
pub fn action_allowed(
    access: &Access,
    action: crate::RemoteAction,
    state: &crate::RemoteState,
) -> bool {
    if !access.can_control() {
        return false;
    }
    let Some(scope) = access.item_scope() else {
        return true;
    };
    if state.item_id.as_deref() != Some(scope) {
        return false;
    }
    match action {
        crate::RemoteAction::Next => !state.at_item_end,
        crate::RemoteAction::Previous => !state.at_item_start,
    }
}

/// State a session is allowed to see. PIN callers get the live state unchanged.
pub fn state_for(access: &Access, state: &crate::RemoteState) -> crate::RemoteState {
    let Access::Session(info) = access else {
        return state.clone();
    };
    if let Some(scope) = info.scope.item_id() {
        if state.item_id.as_deref() != Some(scope) {
            return crate::RemoteState {
                slide_text: "Waiting for this item.".to_string(),
                slide_index: 0,
                slide_count: 0,
                now: info.scope.item_title().map(str::to_string),
                next: None,
                next_section: None,
                item_id: Some(scope.to_string()),
                item_title: info.scope.item_title().map(str::to_string),
                at_item_start: true,
                at_item_end: true,
            };
        }
        let mut visible = state.clone();
        visible.next = None;
        visible.next_section = None;
        return visible;
    }
    state.clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RemoteAction, RemoteState};

    fn now() -> Instant {
        Instant::now()
    }

    fn control_service() -> NewSession {
        NewSession {
            label: "Booth tablet".into(),
            role: SessionRole::Control,
            ttl: DEFAULT_TTL,
            scope: SessionScope::Service,
        }
    }

    #[test]
    fn tokens_are_hex_and_not_reused() {
        let a = generate_token();
        let b = generate_token();
        assert!(is_valid_token(&a) && is_valid_token(&b));
        assert_ne!(a, b);
        assert!(!is_valid_token("short"));
        assert!(!is_valid_token(&a.to_uppercase()));
    }

    #[test]
    fn issue_lookup_and_revoke() {
        let store = SessionStore::default();
        let issued = store.issue(control_service(), now()).unwrap();
        assert_eq!(issued.info.label, "Booth tablet");
        let found = store.lookup(&issued.token, now()).unwrap();
        assert_eq!(found.id, issued.info.id);
        assert!(store.revoke(&issued.info.id));
        assert!(store.lookup(&issued.token, now()).is_none());
        assert!(!store.revoke(&issued.info.id));
    }

    #[test]
    fn expired_sessions_are_refused() {
        let store = SessionStore::default();
        let start = now();
        let issued = store
            .issue(
                NewSession {
                    ttl: MIN_TTL,
                    ..control_service()
                },
                start,
            )
            .unwrap();
        assert!(store.lookup(&issued.token, start).is_some());
        assert!(store
            .lookup(&issued.token, start + MIN_TTL + Duration::from_secs(1))
            .is_none());
        assert!(store
            .list(start + MIN_TTL + Duration::from_secs(1))
            .is_empty());
    }

    #[test]
    fn labels_are_cleaned_and_empty_ones_refused() {
        let store = SessionStore::default();
        assert_eq!(
            store.issue(
                NewSession {
                    label: "   ".into(),
                    ..control_service()
                },
                now()
            ),
            Err(IssueError::EmptyLabel)
        );
        let issued = store
            .issue(
                NewSession {
                    label: "  Guest   preacher  ".into(),
                    ..control_service()
                },
                now(),
            )
            .unwrap();
        assert_eq!(issued.info.label, "Guest preacher");
    }

    #[test]
    fn view_cannot_control_and_speaker_scope_stays_on_the_item() {
        let view = Access::Session(SessionInfo {
            id: "abcd1234".into(),
            label: "Floor".into(),
            role: SessionRole::View,
            scope: SessionScope::Service,
            expires_in_secs: 60,
        });
        let speaker = Access::Session(SessionInfo {
            id: "abcd1235".into(),
            label: "Speaker".into(),
            role: SessionRole::Control,
            scope: SessionScope::Item {
                id: "plan:2".into(),
                title: "Message".into(),
            },
            expires_in_secs: 60,
        });
        let live = RemoteState {
            slide_text: "For God so loved the world".into(),
            slide_index: 0,
            slide_count: 3,
            item_id: Some("plan:2".into()),
            item_title: Some("Message".into()),
            at_item_start: true,
            at_item_end: false,
            ..Default::default()
        };
        assert!(!action_allowed(&view, RemoteAction::Next, &live));
        assert!(!action_allowed(&speaker, RemoteAction::Previous, &live));
        assert!(action_allowed(&speaker, RemoteAction::Next, &live));

        let last = RemoteState {
            at_item_start: false,
            at_item_end: true,
            slide_index: 2,
            ..live.clone()
        };
        assert!(!action_allowed(&speaker, RemoteAction::Next, &last));

        let other = RemoteState {
            item_id: Some("plan:3".into()),
            slide_text: "Amazing grace".into(),
            ..live.clone()
        };
        assert!(!action_allowed(&speaker, RemoteAction::Next, &other));
        let hidden = state_for(&speaker, &other);
        assert_eq!(hidden.slide_text, "Waiting for this item.");
        assert!(!hidden.slide_text.contains("Amazing"));
        assert!(action_allowed(&Access::Pin, RemoteAction::Next, &other));

        let with_next = RemoteState {
            next: Some("Amazing Grace".into()),
            next_section: Some("Closing".into()),
            ..live
        };
        let scoped = state_for(&speaker, &with_next);
        assert_eq!(scoped.slide_text, "For God so loved the world");
        assert_eq!(scoped.next, None);
        assert_eq!(scoped.next_section, None);
        let pin = state_for(&Access::Pin, &with_next);
        assert_eq!(pin.next.as_deref(), Some("Amazing Grace"));
    }

    #[test]
    fn only_an_edit_session_may_change_the_plan() {
        let edit = Access::Session(SessionInfo {
            id: "edit0001".into(),
            label: "Planner".into(),
            role: SessionRole::Edit,
            scope: SessionScope::Service,
            expires_in_secs: 60,
        });
        let view = Access::Session(SessionInfo {
            id: "view0001".into(),
            label: "Floor".into(),
            role: SessionRole::View,
            scope: SessionScope::Service,
            expires_in_secs: 60,
        });
        let control = Access::Session(SessionInfo {
            id: "ctrl0001".into(),
            label: "Booth".into(),
            role: SessionRole::Control,
            scope: SessionScope::Service,
            expires_in_secs: 60,
        });
        assert!(edit.can_edit());
        assert!(!edit.can_control());
        assert!(!view.can_edit());
        assert!(!control.can_edit());
        assert!(!Access::Pin.can_edit());
        assert!(Access::Pin.can_control());
    }

    #[test]
    fn an_edit_session_cannot_be_limited_to_one_item() {
        let store = SessionStore::default();
        assert_eq!(
            store.issue(
                NewSession {
                    label: "Planner".into(),
                    role: SessionRole::Edit,
                    ttl: DEFAULT_TTL,
                    scope: SessionScope::Item {
                        id: "plan:0".into(),
                        title: "Amazing Grace".into(),
                    },
                },
                now()
            ),
            Err(IssueError::EditNeedsService)
        );
    }
}

//! Optional online Bible: YouVersion Platform (Settings › Bible › YouVersion and the
//! "Online" versions in the Bible drawer).
//!
//! * Release builds ship Canticle's YouVersion App Key as a public client id (same
//!   idea as the Planning Center Client ID). Operators do not need to register.
//! * A system credential-store override is optional for churches that want their own portal app.
//! * With the feature off, the drawer behaves as before.
//! * `youversion.json` holds non-secrets: enabled, language, enabled versions.
//! * Online text is never saved: no `.fsb`, no show is registered. "Present" is
//!   session-only, with the version's attribution on the output.

use super::{theme, CanticleApp};
use crate::secret_store::Persistence;
use canticle_cloud::youversion::{self, BibleSummary, Client, ResponseCache, YouVersionError};
use canticle_model::verse_split::{part_reference, split_verse};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
#[cfg(test)]
use std::sync::Mutex;

const FILE: &str = "youversion.json";
/// Chunks of a long passage stay about this long so they fit one slide.
const SLIDE_CHARS: usize = 330;

/// Bundled YouVersion App Key (public client id). Set at compile time from
/// `PROWORSHIP_YOUVERSION_APP_KEY` or the gitignored `youversion.appkey` file.
/// Unit tests leave this empty so credential-store override behavior can be checked alone.
#[cfg(test)]
pub(super) const BUNDLED_APP_KEY: &str = "";
#[cfg(not(test))]
pub(super) const BUNDLED_APP_KEY: &str = match option_env!("PROWORSHIP_YOUVERSION_APP_KEY") {
    Some(key) if !key.is_empty() => key,
    _ => "",
};

// ─── App Key storage ────────────────────────────────────────────────────────────────

/// The platform credential store, or an in-process store in
/// unit tests. The same shape as the AI provider key store.
#[derive(Clone)]
#[cfg_attr(not(test), derive(Default))]
pub(super) enum KeyStore {
    #[cfg(not(test))]
    #[default]
    Keychain,
    #[cfg(test)]
    Memory(Arc<Mutex<Option<(String, Persistence)>>>),
}

#[cfg(test)]
impl Default for KeyStore {
    fn default() -> Self {
        Self::Memory(Default::default())
    }
}

#[cfg(not(test))]
const KEYCHAIN_SERVICE: &str = "ProWorship YouVersion";
#[cfg(not(test))]
const KEYCHAIN_ACCOUNT: &str = "app-key";

impl KeyStore {
    #[cfg(test)]
    pub(super) fn get(&self) -> Result<Option<String>, String> {
        self.get_with_persistence().map(|(key, _)| key)
    }

    fn get_with_persistence(&self) -> Result<(Option<String>, Persistence), String> {
        match self {
            #[cfg(not(test))]
            Self::Keychain => {
                match crate::secret_store::get_with_persistence(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT)
                    .map_err(|error| error.to_string())?
                {
                    (Some(bytes), persistence) => String::from_utf8(bytes)
                        .map(|key| (Some(key), persistence))
                        .map_err(|_| "The saved App Key is not valid UTF-8.".to_owned()),
                    (None, persistence) => Ok((None, persistence)),
                }
            }
            #[cfg(test)]
            Self::Memory(key) => Ok(key
                .lock()
                .map_err(|_| "App Key store unavailable.".to_owned())?
                .clone()
                .map_or((None, Persistence::Saved), |(key, persistence)| {
                    (Some(key), persistence)
                })),
        }
    }

    /// Saves or removes the key. `SessionOnly` when the credential store is unavailable.
    pub(super) fn set(&self, key: Option<&str>) -> Result<Persistence, String> {
        match self {
            #[cfg(not(test))]
            Self::Keychain => match key {
                Some(key) => {
                    crate::secret_store::set(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT, key.as_bytes())
                }
                None => crate::secret_store::delete(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT),
            }
            .map_err(|error| error.to_string()),
            #[cfg(test)]
            Self::Memory(slot) => {
                *slot
                    .lock()
                    .map_err(|_| "App Key store unavailable.".to_owned())? =
                    key.map(|key| (key.to_owned(), Persistence::Saved));
                Ok(Persistence::Saved)
            }
        }
    }
}

// ─── Settings (no secrets) ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct EnabledBible {
    pub id: u32,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Settings {
    pub enabled: bool,
    /// BCP 47 language range used when listing versions.
    pub language: String,
    /// Versions the operator turned on; only these appear in the Bible drawer.
    pub bibles: Vec<EnabledBible>,
}

impl Default for Settings {
    fn default() -> Self {
        // With a bundled key, online Bibles are ready without setup.
        Settings {
            enabled: !BUNDLED_APP_KEY.is_empty(),
            language: "en".into(),
            bibles: Vec::new(),
        }
    }
}

// ─── Passage helpers ────────────────────────────────────────────────────────────────

/// USFM passage id for the API: `JHN.3.16` or `JHN.3.16-18`.
/// Whether a screen still has this passage text up, and hasn't been given other content.
fn still_showing(output: &super::OutputWindow, shown: &str) -> bool {
    output.source.is_none() && !output.cleared_text && output.text == shown
}

pub(super) fn usfm_passage(book: &str, chapter: i64, first: i64, last: i64) -> String {
    let (first, last) = (first.min(last), first.max(last));
    if first == last {
        format!("{book}.{chapter}.{first}")
    } else {
        format!("{book}.{chapter}.{first}-{last}")
    }
}

/// The passage ids for a range, one per chapter: YouVersion does not cross chapters.
pub(super) fn usfm_segments(
    book: &str,
    chapter: i64,
    start: i64,
    last_chapter: i64,
    end: i64,
) -> Vec<String> {
    let first_end = (last_chapter > chapter)
        .then(|| canticle_model::bible_stories::first_chapter_verses(book, chapter))
        .flatten();
    let Some(first_end) = first_end else {
        return vec![usfm_passage(book, chapter, start, end)];
    };
    let mut ids = vec![usfm_passage(book, chapter, start.min(first_end), first_end)];
    ids.extend((chapter + 1..last_chapter).map(|c| format!("{book}.{c}")));
    ids.push(usfm_passage(book, last_chapter, 1, end));
    ids
}

/// "Genesis 6:9 – 9:17" from the first chapter's reference (which has the version's own
/// book name) and the ids asked for.
fn whole_reference(first: &str, ids: &[String]) -> String {
    let (Some(from), Some(to), Some((book, _))) = (ids.first(), ids.last(), first.rsplit_once(' '))
    else {
        return first.to_owned();
    };
    if ids.len() == 1 {
        return first.to_owned();
    }
    let chapter_verse = |id: &str, last: bool| {
        let mut parts = id.split('.').skip(1);
        let chapter = parts.next().unwrap_or_default();
        let verses = parts.next().unwrap_or_default();
        let mut verses = verses.split('-');
        let verse = if last {
            verses.next_back()
        } else {
            verses.next()
        };
        format!("{chapter}:{}", verse.unwrap_or_default())
    };
    format!(
        "{book} {} – {}",
        chapter_verse(from, false),
        chapter_verse(to, true)
    )
}

/// Collapses runs of spaces and blank lines; keeps paragraph breaks as single newlines.
pub(super) fn tidy_text(text: &str) -> String {
    text.lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Splits a passage into slide-sized pieces on word boundaries, preferring sentence ends.
pub(super) fn split_slides(text: &str, max_chars: usize) -> Vec<String> {
    let mut slides = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if !current.is_empty() && current.len() + 1 + word.len() > max_chars {
            slides.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
        let soft_limit = max_chars * 2 / 3;
        if current.len() >= soft_limit && word.ends_with(['.', '!', '?', '”', '"']) {
            slides.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        slides.push(current);
    }
    slides
}

/// A fetched passage ready to preview. `attribution` is `None` when YouVersion did not
/// give complete licence text, in which case it must not be presented.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct LoadedPassage {
    pub bible_id: u32,
    pub passage_id: String,
    pub bible_label: String,
    pub reference: String,
    pub text: String,
    pub attribution: Option<String>,
}

impl LoadedPassage {
    pub(super) fn presentable(&self) -> bool {
        !self.text.trim().is_empty()
            && self
                .attribution
                .as_ref()
                .is_some_and(|a| !a.trim().is_empty())
    }
}

/// What is on the outputs from an online Present, for stepping through long passages.
#[derive(Debug, Clone)]
pub(super) struct Session {
    pub passage: LoadedPassage,
    pub slides: Vec<String>,
    /// Whether parts are labelled 1/2 and answer Next and Previous.
    pub marked: bool,
    pub index: usize,
}

impl Session {
    /// The output text for the current slide, which is also how we know it is still showing.
    fn shown(&self) -> Option<String> {
        self.shown_at(self.index)
    }

    fn shown_at(&self, index: usize) -> Option<String> {
        let text = self.slides.get(index)?;
        Some(format!("{text}\n{}", self.reference_at(index)))
    }

    /// The reference line under a slide.
    fn reference_at(&self, index: usize) -> String {
        let passage = format!("{} ({})", self.passage.reference, self.passage.bible_label);
        if self.marked {
            part_reference(&passage, index, self.slides.len())
        } else {
            passage
        }
    }
}

// ─── Async plumbing ─────────────────────────────────────────────────────────────────

enum Event {
    Bibles {
        test: bool,
        result: Result<Vec<BibleSummary>, YouVersionError>,
    },
    Passage {
        request: u64,
        result: Result<LoadedPassage, YouVersionError>,
    },
}

/// Runs `future` on its own short-lived runtime so the UI thread never blocks, then
/// wakes the UI. Calls are user-initiated and infrequent.
fn spawn<F>(ctx: Option<egui::Context>, future: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    std::thread::spawn(move || {
        if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            runtime.block_on(future);
        }
        if let Some(ctx) = ctx {
            ctx.request_repaint();
        }
    });
}

pub(super) struct StatusLine {
    pub text: String,
    pub error: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeySource {
    Override,
    OverrideSession,
    Bundled,
    Missing,
}

fn resolve_key_value(
    stored: Result<(Option<String>, Persistence), String>,
    bundled: &str,
) -> (KeySource, Option<String>, Option<String>) {
    match stored {
        Ok((Some(key), persistence)) if !key.trim().is_empty() => {
            let source = match persistence {
                Persistence::Saved => KeySource::Override,
                Persistence::SessionOnly => KeySource::OverrideSession,
            };
            (source, Some(key.trim().to_owned()), None)
        }
        Ok((_, _)) if !bundled.is_empty() => (KeySource::Bundled, None, None),
        Ok((_, _)) => (KeySource::Missing, None, None),
        Err(error) if !bundled.is_empty() => (KeySource::Bundled, None, Some(error)),
        Err(error) => (KeySource::Missing, None, Some(error)),
    }
}

pub(super) struct YouVersion {
    pub settings: Settings,
    saved: Settings,
    pub config_error: Option<String>,
    keys: KeyStore,
    /// `None` until first needed; only ever resolved while the feature is on.
    key_present: Option<bool>,
    key_source: Option<KeySource>,
    /// The key and any store error from the same resolution as `key_source`.
    /// Keeping them together prevents the settings label and API client from disagreeing.
    resolved_key: Option<String>,
    key_error: Option<String>,
    key_delete_failed: bool,
    pub key_draft: String,
    pub status: Option<StatusLine>,
    pub bibles: Vec<BibleSummary>,
    bibles_loading: bool,
    bibles_requested: bool,
    cache: Arc<ResponseCache>,
    base_url: String,
    tx: Sender<Event>,
    rx: Receiver<Event>,
    ctx: Option<egui::Context>,
    /// The online version chosen in the Bible drawer, if any.
    pub selected: Option<u32>,
    next_request: u64,
    pending: Option<u64>,
    pub passage: Option<LoadedPassage>,
    pub lookup_error: Option<String>,
    pub session: Option<Session>,
    pub filter: String,
}

impl Default for YouVersion {
    fn default() -> Self {
        let (tx, rx) = channel();
        YouVersion {
            settings: Settings::default(),
            saved: Settings::default(),
            config_error: None,
            keys: KeyStore::default(),
            key_present: None,
            key_source: None,
            resolved_key: None,
            key_error: None,
            key_delete_failed: false,
            key_draft: String::new(),
            status: None,
            bibles: Vec::new(),
            bibles_loading: false,
            bibles_requested: false,
            cache: Arc::default(),
            base_url: youversion::API_BASE.to_owned(),
            tx,
            rx,
            ctx: None,
            selected: None,
            next_request: 0,
            pending: None,
            passage: None,
            lookup_error: None,
            session: None,
            filter: String::new(),
        }
    }
}

impl YouVersion {
    pub(super) fn load(config_dir: &std::path::Path) -> Self {
        let (settings, config_error) =
            canticle_store::load_with_backup::<Settings>(&config_dir.join(FILE));
        let settings = settings.unwrap_or_default();
        YouVersion {
            saved: settings.clone(),
            settings,
            config_error,
            ..Self::default()
        }
    }

    pub(super) fn reload_persisted(&mut self, config_dir: &std::path::Path) {
        let loaded = Self::load(config_dir);
        self.settings = loaded.settings;
        self.saved = loaded.saved;
        self.config_error = loaded.config_error;
    }

    pub(super) fn save_if_changed(&mut self, config_dir: &std::path::Path) {
        if self.settings == self.saved {
            return;
        }
        let result = canticle_store::save_prefs(&config_dir.join(FILE), &self.settings);
        match result {
            Ok(()) => {
                self.saved = self.settings.clone();
                self.config_error = None;
            }
            Err(error) => {
                self.config_error = Some(format!("Could not save YouVersion settings: {error}"))
            }
        }
    }

    pub(super) fn remember_ctx(&mut self, ctx: &egui::Context) {
        if self.ctx.is_none() {
            self.ctx = Some(ctx.clone());
        }
    }

    /// Whether an App Key is available (credential-store override or bundled). Skips the store
    /// while the feature is off.
    pub(super) fn has_key(&mut self) -> bool {
        if !self.settings.enabled {
            return false;
        }
        let _ = self.resolve_key();
        self.key_present == Some(true)
    }

    /// Resolve the key once, caching the source and exact value used by the client.
    fn resolve_key(&mut self) -> Result<Option<String>, String> {
        if self.key_present.is_none() {
            self.resolved_key = None;
            let previous_error = self.key_error.clone();
            let previous_delete_failed = self.key_delete_failed;
            let stored = self.keys.get_with_persistence();
            let session_tombstone = matches!(stored, Ok((None, Persistence::SessionOnly)));
            let (source, key, error) = resolve_key_value(stored, BUNDLED_APP_KEY);
            self.key_source = Some(source);
            self.resolved_key = key;
            self.key_error = error.or_else(|| {
                (session_tombstone && previous_delete_failed)
                    .then_some(previous_error)
                    .flatten()
            });
            if !session_tombstone {
                self.key_delete_failed = false;
            }
            self.key_present = Some(source != KeySource::Missing);
            if let Some(error) = &self.key_error {
                self.status = Some(StatusLine {
                    text: error.clone(),
                    error: true,
                });
            } else if self.status.as_ref().is_some_and(|status| status.error) {
                self.status = None;
            }
        }
        if let Some(key) = &self.resolved_key {
            return Ok(Some(key.clone()));
        }
        match self.key_source {
            Some(KeySource::Bundled) => Ok(Some(BUNDLED_APP_KEY.to_owned())),
            Some(KeySource::Missing) => self.key_error.clone().map_or(Ok(None), Err),
            Some(KeySource::Override) | Some(KeySource::OverrideSession) | None => Ok(None),
        }
    }

    fn using_bundled_key(&self) -> bool {
        self.key_source == Some(KeySource::Bundled)
    }

    /// Online versions appear in the drawer only when the feature is on, a key exists and
    /// at least one version is enabled.
    pub(super) fn drawer_versions(&mut self) -> Vec<EnabledBible> {
        if self.has_key() {
            self.settings.bibles.clone()
        } else {
            Vec::new()
        }
    }

    pub(super) fn selected_label(&self) -> Option<String> {
        let id = self.selected?;
        self.settings
            .bibles
            .iter()
            .find(|b| b.id == id)
            .map(|b| b.label.clone())
    }

    /// Drops an online selection that is no longer offered (feature off, key removed,
    /// version unchecked).
    fn sanitize_selection(&mut self) {
        if let Some(id) = self.selected {
            let offered = self.settings.enabled
                && self.key_present == Some(true)
                && self.settings.bibles.iter().any(|b| b.id == id);
            if !offered {
                self.selected = None;
                self.passage = None;
                self.lookup_error = None;
            }
        }
    }

    fn client(&mut self) -> Result<Client, YouVersionError> {
        let key = self
            .resolve_key()
            .map_err(YouVersionError::Offline)?
            .ok_or(YouVersionError::MissingKey)?;
        Ok(Client::new(self.base_url.clone(), key).with_cache(self.cache.clone()))
    }

    pub(super) fn save_key(&mut self) {
        let key = self.key_draft.trim().to_owned();
        if key.is_empty() {
            return;
        }
        match self.keys.set(Some(&key)) {
            Ok(persistence) => {
                self.key_draft.clear();
                self.key_present = Some(true);
                self.key_source = Some(match persistence {
                    Persistence::Saved => KeySource::Override,
                    Persistence::SessionOnly => KeySource::OverrideSession,
                });
                self.resolved_key = Some(key);
                self.key_error = None;
                self.key_delete_failed = false;
                self.cache.clear();
                self.bibles.clear();
                self.bibles_requested = false;
                self.status = Some(StatusLine {
                    text: match persistence {
                        Persistence::Saved => format!(
                            "App Key saved to {}.",
                            crate::secret_store::CREDENTIAL_STORE_NAME
                        ),
                        Persistence::SessionOnly => format!(
                            "App Key kept for this session only. {}",
                            crate::secret_store::CREDENTIAL_STORE_NEEDED
                        ),
                    },
                    error: false,
                });
            }
            Err(error) => {
                self.status = Some(StatusLine {
                    text: format!("Could not save the App Key: {error}"),
                    error: true,
                })
            }
        }
    }

    pub(super) fn remove_key(&mut self) {
        match self.keys.set(None) {
            Ok(persistence) => {
                self.key_draft.clear();
                self.key_present = Some(!BUNDLED_APP_KEY.is_empty());
                self.key_source = Some(if BUNDLED_APP_KEY.is_empty() {
                    KeySource::Missing
                } else {
                    KeySource::Bundled
                });
                self.resolved_key = None;
                let warning = match persistence {
                    Persistence::Saved => {
                        self.key_error = None;
                        self.key_delete_failed = false;
                        None
                    }
                    Persistence::SessionOnly => {
                        let warning = format!(
                            "App Key removed for this session. {} was unavailable, so a key saved there may return next launch. {}",
                            crate::secret_store::CREDENTIAL_STORE_NAME,
                            crate::secret_store::CREDENTIAL_STORE_NEEDED
                        );
                        self.key_error = Some(warning.clone());
                        self.key_delete_failed = true;
                        Some(warning)
                    }
                };
                self.cache.clear();
                self.bibles.clear();
                self.bibles_requested = false;
                self.status = Some(StatusLine {
                    text: warning.unwrap_or_else(|| "App Key removed.".into()),
                    error: false,
                });
                self.sanitize_selection();
            }
            Err(error) => {
                // secret_store installs a session tombstone even when persistent
                // deletion fails. Reflect that local removal immediately while
                // clearly reporting that the native item may still exist.
                self.key_draft.clear();
                self.key_present = Some(!BUNDLED_APP_KEY.is_empty());
                self.key_source = Some(if BUNDLED_APP_KEY.is_empty() {
                    KeySource::Missing
                } else {
                    KeySource::Bundled
                });
                self.resolved_key = None;
                self.key_error = Some(format!(
                    "App Key removed for this session, but could not be removed from {}: {error}",
                    crate::secret_store::CREDENTIAL_STORE_NAME
                ));
                self.key_delete_failed = true;
                self.cache.clear();
                self.bibles.clear();
                self.bibles_requested = false;
                self.status = Some(StatusLine {
                    text: self.key_error.clone().unwrap_or_else(|| error.to_string()),
                    error: true,
                });
                self.sanitize_selection();
            }
        }
    }

    /// Lists the versions the key can see. `test` also reports the outcome as a status line.
    pub(super) fn fetch_bibles(&mut self, test: bool) {
        if self.bibles_loading {
            return;
        }
        let client = match self.client() {
            Ok(client) => client,
            Err(error) => {
                if test {
                    self.status = Some(StatusLine {
                        text: error.user_message(),
                        error: true,
                    });
                }
                return;
            }
        };
        self.bibles_loading = true;
        self.bibles_requested = true;
        if test {
            self.status = Some(StatusLine {
                text: "Testing the connection…".into(),
                error: false,
            });
        }
        let language = Some(self.settings.language.clone());
        let tx = self.tx.clone();
        spawn(self.ctx.clone(), async move {
            let _ = tx.send(Event::Bibles {
                test,
                result: client.list_bibles(language.as_deref()).await,
            });
        });
    }

    /// Loads the list once when the Settings page opens with the feature ready.
    pub(super) fn ensure_bibles(&mut self) {
        if self.has_key() && !self.bibles_requested && self.bibles.is_empty() {
            self.fetch_bibles(false);
        }
    }

    pub(super) fn look_up(&mut self, bible_id: u32, passage_id: String) {
        let Some(label) = self
            .settings
            .bibles
            .iter()
            .find(|b| b.id == bible_id)
            .map(|b| b.label.clone())
        else {
            return;
        };
        let client = match self.client() {
            Ok(client) => client,
            Err(error) => {
                self.lookup_error = Some(error.user_message());
                return;
            }
        };
        self.next_request += 1;
        let request = self.next_request;
        self.pending = Some(request);
        self.lookup_error = None;
        self.passage = None;
        let tx = self.tx.clone();
        spawn(self.ctx.clone(), async move {
            // A range over chapters arrives as one id per chapter, joined by commas.
            let result = async {
                let ids: Vec<String> = passage_id.split(',').map(str::to_owned).collect();
                let mut reference = String::new();
                let mut texts = Vec::new();
                let mut attribution = None;
                for (i, id) in ids.iter().enumerate() {
                    let (passage, credit) = client.passage_with_attribution(bible_id, id).await?;
                    if i == 0 {
                        reference = whole_reference(passage.reference.trim(), &ids);
                        attribution = credit;
                    } else if credit.is_none() {
                        attribution = None;
                    }
                    texts.push(tidy_text(&passage.content));
                }
                Ok(LoadedPassage {
                    bible_id,
                    passage_id: passage_id.clone(),
                    bible_label: label,
                    reference,
                    text: texts.join("\n"),
                    attribution,
                })
            }
            .await;
            let _ = tx.send(Event::Passage { request, result });
        });
    }

    pub(super) fn loading_passage(&self) -> bool {
        self.pending.is_some()
    }

    /// Applies finished background work. Returns true when anything changed.
    pub(super) fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(event) = self.rx.try_recv() {
            changed = true;
            match event {
                Event::Bibles { test, result } => {
                    self.bibles_loading = false;
                    match result {
                        Ok(list) => {
                            if test {
                                let n = list.len();
                                self.status = Some(StatusLine {
                                    text: format!(
                                        "Connected. {n} Bible version{} available.",
                                        if n == 1 { "" } else { "s" }
                                    ),
                                    error: false,
                                });
                            }
                            self.refresh_labels(&list);
                            self.bibles = list;
                        }
                        Err(error) => {
                            self.status = Some(StatusLine {
                                text: error.user_message(),
                                error: true,
                            });
                        }
                    }
                }
                Event::Passage { request, result } => {
                    if self.pending != Some(request) {
                        continue; // superseded by a newer lookup
                    }
                    self.pending = None;
                    match result {
                        Ok(passage) => {
                            self.lookup_error = (!passage.presentable()).then(|| {
                                if passage.text.trim().is_empty() {
                                    "YouVersion returned no text for that passage.".to_owned()
                                } else {
                                    "YouVersion did not supply this version's copyright text, so it can't be presented. Use a local Bible.".to_owned()
                                }
                            });
                            self.passage = Some(passage);
                        }
                        Err(error) => self.lookup_error = Some(error.user_message()),
                    }
                }
            }
        }
        changed
    }

    /// Keeps stored labels current with what the list says.
    fn refresh_labels(&mut self, list: &[BibleSummary]) {
        for enabled in &mut self.settings.bibles {
            if let Some(found) = list.iter().find(|b| b.id == enabled.id) {
                enabled.label = found.label();
            }
        }
    }

    fn set_version_enabled(&mut self, bible: &BibleSummary, on: bool) {
        self.settings.bibles.retain(|b| b.id != bible.id);
        if on {
            self.settings.bibles.push(EnabledBible {
                id: bible.id,
                label: bible.label(),
            });
            self.settings.bibles.sort_by_key(|a| a.label.to_lowercase());
        }
        self.sanitize_selection();
    }
}

// ─── Settings › Bible ───────────────────────────────────────────────────────────────

impl CanticleApp {
    /// Settings › Bible › YouVersion.
    pub(super) fn bible_settings_page(&mut self, ui: &mut egui::Ui) {
        use super::settings_window::{footnote, group, heading};
        self.youversion.remember_ctx(ui.ctx());
        self.split_verses_settings(ui);
        heading(ui, "YouVersion");
        let mut enabled = self.youversion.settings.enabled;
        group(ui, |f| {
            f.toggle("Use YouVersion online Bibles", &mut enabled);
        });
        if enabled != self.youversion.settings.enabled {
            self.youversion.settings.enabled = enabled;
            self.youversion.key_present = None;
            self.youversion.sanitize_selection();
            if enabled {
                self.youversion.ensure_bibles();
            }
        }
        footnote(ui, "Optional online Bibles via YouVersion. Needs internet. Local Bibles keep working offline, and Smart still uses local Bibles only. Online passages are shown for this session and never saved to your library.");
        if !self.youversion.settings.enabled {
            self.save_youversion();
            return;
        }

        heading(ui, "App Key");
        let has_key = self.youversion.has_key();
        let bundled = self.youversion.using_bundled_key();
        let (mut save, mut remove, mut test) = (false, false, false);
        group(ui, |f| {
            f.row("App Key", |ui| {
                let (label, color) = if !has_key {
                    ("Not set", theme::TEXT_SECONDARY)
                } else if bundled {
                    ("Using Canticle’s bundled key", theme::SYS_GREEN)
                } else if self.youversion.key_source == Some(KeySource::OverrideSession) {
                    ("Custom key kept for this session only", theme::SYS_GREEN)
                } else {
                    (crate::secret_store::CREDENTIAL_STORE_NAME, theme::SYS_GREEN)
                };
                ui.label(egui::RichText::new(label).color(color));
            });
            f.custom(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.youversion.key_draft)
                        .password(true)
                        .hint_text("Optional: paste your own App Key")
                        .desired_width(ui.available_width() - 150.0),
                );
                save = ui
                    .add_enabled(
                        !self.youversion.key_draft.trim().is_empty(),
                        egui::Button::new("Save override"),
                    )
                    .clicked();
                remove = ui
                    .add_enabled(
                        (!bundled && has_key) || self.youversion.key_delete_failed,
                        egui::Button::new("Remove override"),
                    )
                    .clicked();
            });
            f.row("Connection", |ui| {
                test = ui
                    .add_enabled(has_key, egui::Button::new("Test connection"))
                    .clicked();
            });
        });
        if let Some(status) = &self.youversion.status {
            let color = if status.error {
                theme::SYS_RED
            } else {
                theme::TEXT_SECONDARY
            };
            ui.add_space(4.0);
            ui.label(egui::RichText::new(&status.text).size(11.0).color(color));
        }
        let credential_footnote = format!(
            "Canticle ships with its own YouVersion App Key so churches don’t need to register. You can optionally replace it with your own key from the YouVersion Platform portal; that override stays in {}.",
            crate::secret_store::CREDENTIAL_STORE_NAME
        );
        footnote(ui, &credential_footnote);
        ui.hyperlink_to("YouVersion Platform portal", youversion::PORTAL_URL);
        if save {
            self.youversion.save_key();
            self.youversion.ensure_bibles();
        }
        if remove {
            self.youversion.remove_key();
        }
        if test {
            self.youversion.fetch_bibles(true);
        }

        if has_key {
            heading(ui, "Versions");
            self.youversion_versions_ui(ui);
        }
        if let Some(error) = &self.youversion.config_error {
            ui.colored_label(theme::SYS_RED, error);
        }
        self.save_youversion();
    }

    fn youversion_versions_ui(&mut self, ui: &mut egui::Ui) {
        use super::settings_window::footnote;
        self.youversion.ensure_bibles();
        if self.youversion.bibles.is_empty() {
            footnote(
                ui,
                if self.youversion.bibles_loading {
                    "Loading versions…"
                } else {
                    "Use Test connection to load the versions your App Key can use."
                },
            );
        } else {
            ui.add(
                egui::TextEdit::singleline(&mut self.youversion.filter)
                    .hint_text("Filter versions")
                    .desired_width(240.0),
            );
            let needle = self.youversion.filter.trim().to_lowercase();
            let rows: Vec<BibleSummary> = self
                .youversion
                .bibles
                .iter()
                .filter(|b| {
                    needle.is_empty()
                        || b.label().to_lowercase().contains(&needle)
                        || b.full_title().to_lowercase().contains(&needle)
                })
                .cloned()
                .collect();
            let mut toggles = Vec::new();
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .id_salt("youversion_versions")
                .show(ui, |ui| {
                    for bible in &rows {
                        let mut on = self
                            .youversion
                            .settings
                            .bibles
                            .iter()
                            .any(|b| b.id == bible.id);
                        let before = on;
                        ui.checkbox(
                            &mut on,
                            format!("{}  —  {}", bible.label(), bible.full_title()),
                        );
                        if on != before {
                            toggles.push((bible.clone(), on));
                        }
                    }
                });
            for (bible, on) in toggles {
                self.youversion.set_version_enabled(&bible, on);
            }
            footnote(ui, "Checked versions appear in the Bible drawer with an Online badge. A version missing from this list may still be pending approval from its publisher.");
            ui.hyperlink_to(
                "Request or check licences in the portal",
                youversion::PORTAL_URL,
            );
        }
    }

    pub(super) fn save_youversion(&mut self) {
        if let Ok(paths) = &self.paths {
            let dir = paths.config_dir.clone();
            self.youversion.save_if_changed(&dir);
        }
    }

    /// Called every frame.
    pub(super) fn poll_youversion(&mut self, ctx: &egui::Context) {
        self.youversion.remember_ctx(ctx);
        if self.youversion.poll() {
            ctx.request_repaint();
            self.save_youversion();
        }
    }
}

// ─── Bible drawer ───────────────────────────────────────────────────────────────────

/// The small "Online" tag shown next to a version in the picker.
pub(super) fn online_label(label: &str, color: egui::Color32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        label,
        0.0,
        egui::TextFormat {
            color: egui::Color32::from_gray(0xd8),
            ..Default::default()
        },
    );
    job.append(
        "  ONLINE",
        0.0,
        egui::TextFormat {
            font_id: egui::FontId::proportional(9.0),
            color,
            ..Default::default()
        },
    );
    job
}

impl CanticleApp {
    /// The Bible drawer body for a selected online version: reference pickers, preview
    /// with attribution, and Present.
    pub(super) fn show_online_scripture(&mut self, ui: &mut egui::Ui) {
        self.youversion.remember_ctx(ui.ctx());
        let Some(bible_id) = self.youversion.selected else {
            return;
        };
        let label = self.youversion.selected_label().unwrap_or_default();

        if !self.show_bible_find(ui) {
            egui::ScrollArea::vertical()
                .max_height(120.0)
                .id_salt("online_books")
                .show(ui, |ui| {
                    egui::Grid::new("online_books_grid")
                        .num_columns(6)
                        .show(ui, |ui| {
                            for (i, (id, _, name)) in
                                canticle_import::xml_bible::BOOKS.iter().enumerate()
                            {
                                if ui
                                    .selectable_label(self.scripture_book == *id, *name)
                                    .clicked()
                                {
                                    self.scripture_book = (*id).to_owned();
                                }
                                if (i + 1) % 6 == 0 {
                                    ui.end_row();
                                }
                            }
                        });
                });
        }

        let (mut look_up, mut present) = (false, false);
        ui.horizontal(|ui| {
            self.scripture_range_row(ui);
            look_up = ui
                .add_enabled(
                    !self.youversion.loading_passage(),
                    egui::Button::new("Look up"),
                )
                .clicked();
        });
        // After the pickers, so Look up and Present use what they show now.
        let passage_id = usfm_segments(
            &self.scripture_book,
            self.scripture_chapter,
            self.scripture_verse_start,
            self.scripture_last_chapter(),
            self.scripture_verse_end,
        )
        .join(",");

        let current = self
            .youversion
            .passage
            .as_ref()
            .filter(|p| p.bible_id == bible_id && p.passage_id == passage_id)
            .cloned();
        if self.youversion.loading_passage() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    egui::RichText::new(format!(
                        "Fetching {} from YouVersion…",
                        passage_id.replace(',', ", ")
                    ))
                    .size(11.0)
                    .color(theme::TEXT_SECONDARY),
                );
            });
        }
        if let Some(error) = &self.youversion.lookup_error {
            ui.colored_label(theme::SYS_RED, error);
        }
        let ready = current.as_ref().is_some_and(LoadedPassage::presentable);
        match &current {
            Some(passage) => {
                egui::Frame::new()
                    .fill(theme::GROUP_BG)
                    .corner_radius(8)
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            egui::RichText::new(format!("{} · {label}", passage.reference))
                                .strong(),
                        );
                        egui::ScrollArea::vertical()
                            .max_height(110.0)
                            .id_salt("online_preview")
                            .show(ui, |ui| ui.label(&passage.text));
                        ui.separator();
                        match &passage.attribution {
                            Some(credit) => {
                                ui.label(
                                    egui::RichText::new(credit)
                                        .size(11.0)
                                        .color(theme::TEXT_SECONDARY),
                                );
                            }
                            None => {
                                ui.colored_label(
                                    theme::SYS_ORANGE,
                                    "Attribution unavailable — can't present.",
                                );
                            }
                        }
                    });
            }
            None if self.youversion.passage.is_some() => {
                ui.label(
                    egui::RichText::new("The reference changed. Look up again to preview it.")
                        .size(11.0)
                        .color(theme::TEXT_SECONDARY),
                );
            }
            None => {}
        }
        let live_chunks = self
            .online_session_live()
            .then(|| {
                self.youversion
                    .session
                    .as_ref()
                    .map(|s| (s.index, s.slides.len()))
            })
            .flatten();
        let mut step: Option<isize> = None;
        ui.horizontal(|ui| {
            present = ui.add_enabled(ready, egui::Button::new("Present")).on_hover_text("Shows this passage on the output screens for now; it isn't saved to your library.").clicked();
            if let Some((index, total)) = live_chunks.filter(|(_, total)| *total > 1) {
                if ui.add_enabled(index > 0, egui::Button::new("◀")).clicked() { step = Some(-1); }
                ui.label(format!("{}/{}", index + 1, total));
                if ui.add_enabled(index + 1 < total, egui::Button::new("▶")).clicked() { step = Some(1); }
            }
        });

        if look_up {
            self.youversion.look_up(bible_id, passage_id);
        }
        if present {
            if let Some(passage) = current {
                self.present_online(passage);
            }
        }
        if let Some(step) = step {
            self.step_online_session(step);
        }
    }

    /// Whether an online passage is what the outputs show right now.
    pub(super) fn online_session_live(&self) -> bool {
        let Some(session) = &self.youversion.session else {
            return false;
        };
        let credit = session.passage.attribution.as_deref();
        self.outputs.iter().any(|o| {
            o.source.is_none()
                && !o.text.is_empty()
                && o.copyright_text_items.first().map(|c| c.text.as_str()) == credit
        })
    }

    /// Session-only Present: nothing is registered or saved.
    pub(super) fn present_online(&mut self, passage: LoadedPassage) {
        if !passage.presentable() {
            self.youversion.lookup_error =
                Some("Attribution is missing, so this passage can't be presented.".into());
            return;
        }
        self.drop_pending_scripture();
        let (slides, marked) = match self.split_verses.budget() {
            Some(budget) => (split_verse(&passage.text, budget), true),
            None => (split_slides(&passage.text, SLIDE_CHARS), false),
        };
        self.youversion.session = Some(Session {
            passage,
            slides,
            marked,
            index: 0,
        });
        self.show_online_slide(None);
    }

    /// For a split online passage on screen, whether it has a part `step` away.
    pub(super) fn online_part_step(&self, step: isize) -> Option<bool> {
        let session = self.youversion.session.as_ref()?;
        let shown = session.shown()?;
        let on_screen = self.outputs.iter().any(|o| still_showing(o, &shown));
        let can = session
            .index
            .checked_add_signed(step)
            .is_some_and(|n| n < session.slides.len());
        (session.marked && session.slides.len() > 1 && on_screen).then_some(can)
    }

    /// Moves the passage one slide on the screens still showing it.
    pub(super) fn step_online_session(&mut self, step: isize) {
        let Some(session) = &mut self.youversion.session else {
            return;
        };
        let Some(shown) = session.shown() else {
            return;
        };
        let Some(next) = session
            .index
            .checked_add_signed(step)
            .filter(|n| *n < session.slides.len())
        else {
            return;
        };
        if !self.outputs.iter().any(|o| still_showing(o, &shown)) {
            return;
        }
        session.index = next;
        self.show_online_slide(Some(&shown));
        // Only the operator steps: the keys, the remote and the arrows beside Present.
        self.note_manual_live();
    }

    /// The slide items for one part of a passage, styled with the Scripture theme.
    fn online_items(&self, text: &str, reference: &str) -> Vec<canticle_model::Item> {
        let items = vec![
            super::themes::text_item(
                150,
                110,
                1620,
                690,
                "left",
                "font-size:66px;color:#FFFFFF;",
                text,
            ),
            super::themes::text_item(
                150,
                790,
                1620,
                100,
                "right",
                "font-size:46px;color:#F1C40F;",
                reference,
            ),
        ];
        let themes = self.theme_list();
        let scripture_theme = themes
            .iter()
            .find(|(id, _)| id == "pw-scripture")
            .or_else(|| {
                themes
                    .iter()
                    .find(|(_, t)| t.name.to_lowercase().contains("scripture"))
            });
        match scripture_theme {
            Some((_, t)) => super::themes::merge_with_theme(&items, &t.items),
            None => items,
        }
    }

    /// The text and items [`Self::step_online_session`] would put on screen.
    pub(super) fn online_part(&self, step: isize) -> Option<(String, Vec<canticle_model::Item>)> {
        let session = self.youversion.session.as_ref()?;
        let index = session.index.checked_add_signed(step)?;
        let text = session.slides.get(index)?;
        let items = self.online_items(text, &session.reference_at(index));
        Some((session.shown_at(index)?, items))
    }

    /// Puts the session's current slide and its attribution on every audience screen, or,
    /// when stepping, only on those still showing `replacing`.
    fn show_online_slide(&mut self, replacing: Option<&str>) {
        let Some(session) = &self.youversion.session else {
            return;
        };
        let (Some(text), Some(credit)) = (
            session.slides.get(session.index).cloned(),
            session.passage.attribution.clone(),
        ) else {
            return;
        };
        let reference = session.reference_at(session.index);
        self.drop_pending_scripture();
        self.screen_test.end_for_live_or_clear();
        let items = self.online_items(&text, &reference);
        if self.outputs.is_empty() {
            self.open_all_screens();
        }
        let credit_settings = super::copyright_display::CopyrightSettings {
            enabled: true,
            position: super::copyright_display::Position::BottomCenter,
            ..Default::default()
        };
        let credit_items = super::copyright_display::credit_items(&credit, &credit_settings);
        for output in &mut self.outputs {
            if replacing.is_some_and(|shown| !still_showing(output, shown)) {
                continue;
            }
            output.source = None;
            output.slide_index = None;
            output.slide_id = None;
            output.needs_restore = false;
            // A fresh Present replaces whatever was cleared. Stepping keeps a cleared
            // background or effect restorable.
            if replacing.is_none() {
                output.reset_clear_flags();
            }
            output.text = format!("{text}\n{reference}");
            output.slide_items.clone_from(&items);
            output.overlay_text_items.clear();
            output.overlay_box_items.clear();
            output.copyright_text_items.clone_from(&credit_items);
            output.transition = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use canticle_cloud::youversion::BibleSummary;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("canticle-yv-{name}-{}", super::super::uid()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn app_key_is_kept_in_the_key_store_and_never_in_settings_json() {
        let dir = scratch("keystore");
        let mut yv = YouVersion::load(&dir);
        yv.settings.enabled = true;
        yv.key_draft = "  super-secret-app-key \n".into();
        yv.save_key();
        yv.settings.bibles.push(EnabledBible {
            id: 111,
            label: "NIV".into(),
        });
        yv.save_if_changed(&dir);

        assert_eq!(
            yv.keys.get().unwrap().as_deref(),
            Some("super-secret-app-key"),
            "pasted key is trimmed and stored"
        );
        assert!(yv.key_draft.is_empty(), "draft is cleared after saving");
        let json = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(!json.contains("super-secret-app-key"), "{json}");
        assert!(json.contains("\"enabled\": true") && json.contains("NIV"));
        for entry in std::fs::read_dir(&dir).unwrap() {
            let text = std::fs::read_to_string(entry.unwrap().path()).unwrap_or_default();
            assert!(!text.contains("super-secret-app-key"));
        }

        yv.remove_key();
        assert_eq!(yv.keys.get().unwrap(), None);
        assert!(!yv.has_key());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn feature_is_off_by_default_and_never_reads_the_key_store_while_off() {
        // Tests compile with an empty bundled key; release builds default on when bundled.
        let mut yv = YouVersion::default();
        yv.keys.set(Some("k")).unwrap();
        assert!(!yv.settings.enabled);
        assert!(!yv.has_key());
        assert!(yv.drawer_versions().is_empty());
        assert_eq!(
            yv.key_present, None,
            "no credential-store read while disabled"
        );
        assert!(
            BUNDLED_APP_KEY.is_empty(),
            "tests must not embed the release App Key"
        );
    }

    #[test]
    fn cached_bundled_key_is_not_mislabeled_as_an_override() {
        let mut yv = YouVersion::default();
        yv.settings.enabled = true;
        // Release builds provide the bundled key, but test builds intentionally do not.
        // Exercise the cached state directly so this remains a deterministic unit test.
        yv.key_present = Some(true);
        yv.key_source = Some(KeySource::Bundled);

        assert!(yv.has_key());
        assert!(yv.using_bundled_key());
        assert!(!yv
            .key_source
            .is_some_and(|source| source == KeySource::Override));
    }

    #[test]
    fn key_resolution_keeps_source_and_value_consistent() {
        assert_eq!(
            resolve_key_value(Ok((Some(" custom ".into()), Persistence::Saved)), "bundled"),
            (KeySource::Override, Some("custom".into()), None)
        );
        assert_eq!(
            resolve_key_value(
                Ok((Some(" session ".into()), Persistence::SessionOnly)),
                "bundled"
            ),
            (KeySource::OverrideSession, Some("session".into()), None)
        );
        assert_eq!(
            resolve_key_value(Err("store locked".into()), "bundled"),
            (KeySource::Bundled, None, Some("store locked".into()))
        );
        assert_eq!(
            resolve_key_value(Ok((None, Persistence::Saved)), ""),
            (KeySource::Missing, None, None)
        );
        assert_eq!(
            resolve_key_value(Err("store failed".into()), ""),
            (KeySource::Missing, None, Some("store failed".into()))
        );
    }

    #[test]
    fn drawer_offers_versions_only_when_enabled_with_a_key() {
        let mut yv = YouVersion::default();
        yv.settings.bibles.push(EnabledBible {
            id: 111,
            label: "NIV".into(),
        });
        yv.settings.enabled = true;
        assert!(yv.drawer_versions().is_empty(), "no key: drawer unchanged");
        yv.key_present = None;
        yv.keys.set(Some("k")).unwrap();
        assert_eq!(yv.drawer_versions().len(), 1);
        yv.selected = Some(111);
        yv.sanitize_selection();
        assert_eq!(yv.selected, Some(111));
        yv.settings.enabled = false;
        yv.sanitize_selection();
        assert_eq!(
            yv.selected, None,
            "turning the feature off drops the online selection"
        );
    }

    #[test]
    fn settings_round_trip_and_default_off() {
        let dir = scratch("settings");
        assert!(!YouVersion::load(&dir).settings.enabled);
        let mut yv = YouVersion::load(&dir);
        yv.settings.enabled = true;
        yv.settings.bibles.push(EnabledBible {
            id: 3034,
            label: "BSB".into(),
        });
        yv.save_if_changed(&dir);
        let again = YouVersion::load(&dir);
        assert_eq!(again.settings, yv.settings);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn builds_usfm_passage_ids() {
        assert_eq!(usfm_passage("JHN", 3, 16, 16), "JHN.3.16");
        assert_eq!(usfm_passage("JHN", 3, 18, 16), "JHN.3.16-18");
        assert_eq!(usfm_passage("1CO", 13, 1, 13), "1CO.13.1-13");
    }

    #[test]
    fn a_range_over_chapters_is_one_id_per_chapter() {
        assert_eq!(usfm_segments("JHN", 3, 16, 3, 18), ["JHN.3.16-18"]);
        assert_eq!(
            usfm_segments("GEN", 6, 9, 9, 17),
            ["GEN.6.9-22", "GEN.7", "GEN.8", "GEN.9.1-17"]
        );
        assert_eq!(
            usfm_segments("GEN", 1, 1, 2, 3),
            ["GEN.1.1-31", "GEN.2.1-3"]
        );
    }

    #[test]
    fn a_range_over_chapters_has_one_reference() {
        let ids = ["GEN.6.9-22", "GEN.7", "GEN.9.1-17"].map(str::to_owned);
        assert_eq!(
            whole_reference("Genesis 6:9-22", &ids),
            "Genesis 6:9 – 9:17"
        );
        assert_eq!(
            whole_reference("John 3:16", &["JHN.3.16".into()]),
            "John 3:16"
        );
    }

    #[test]
    fn long_passages_split_on_word_boundaries() {
        let text = "For God so loved the world, that he gave his one and only Son. ".repeat(12);
        let slides = split_slides(text.trim(), 200);
        assert!(slides.len() > 1);
        assert!(slides.iter().all(|s| s.len() <= 200), "{slides:?}");
        assert_eq!(slides.join(" "), tidy_text(&text));
        assert_eq!(split_slides("  ", 200), Vec::<String>::new());
        assert_eq!(tidy_text("a   b\n\n  c  "), "a b\nc");
    }

    #[test]
    fn a_passage_without_attribution_is_not_presentable() {
        let mut passage = LoadedPassage {
            bible_id: 1,
            passage_id: "JHN.3.16".into(),
            bible_label: "NIV".into(),
            reference: "John 3:16".into(),
            text: "For God".into(),
            attribution: None,
        };
        assert!(!passage.presentable());
        passage.attribution = Some("© Biblica".into());
        assert!(passage.presentable());
        passage.text = " ".into();
        assert!(!passage.presentable());
    }

    #[test]
    fn present_is_session_only_and_shows_attribution() {
        let dir = scratch("present");
        let mut app = CanticleApp::with_config(Some(&dir), false);
        app.outputs.push(super::super::OutputWindow::blank(
            egui::ViewportId::from_hash_of("yv-out"),
        ));
        let shows_before = canticle_store::list_shows(app.paths.as_ref().unwrap())
            .map(|s| s.len())
            .unwrap_or(0);

        let missing = LoadedPassage {
            bible_id: 111,
            passage_id: "JHN.3.16".into(),
            bible_label: "NIV".into(),
            reference: "John 3:16".into(),
            text: "For God so loved the world.".into(),
            attribution: None,
        };
        app.present_online(missing.clone());
        assert!(app.outputs[0].text.is_empty(), "no attribution, no output");
        assert!(app.youversion.lookup_error.is_some());

        let passage = LoadedPassage {
            attribution: Some(
                "John 3:16 (NIV)\nCopyright © Biblica\nScripture via YouVersion".into(),
            ),
            ..missing
        };
        app.present_online(passage);
        assert!(app.outputs[0].text.contains("For God so loved the world."));
        assert!(
            app.outputs[0].copyright_text_items[0]
                .text
                .contains("Biblica"),
            "attribution is on the output"
        );
        assert!(app.outputs[0].source.is_none(), "not tied to a saved show");
        assert!(app.online_session_live());

        // Nothing YouVersion was written to disk: no new show, no Bible file.
        assert_eq!(
            canticle_store::list_shows(app.paths.as_ref().unwrap())
                .map(|s| s.len())
                .unwrap_or(0),
            shows_before
        );
        assert!(canticle_store::list_bibles(app.paths.as_ref().unwrap()).is_empty());

        app.outputs[0].clear(super::super::ClearLayer::Text);
        assert!(
            !app.online_session_live(),
            "clearing the slide ends the live session"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn long_passage_steps_through_slides_keeping_attribution() {
        let dir = scratch("steps");
        let mut app = CanticleApp::with_config(Some(&dir), false);
        app.outputs.push(super::super::OutputWindow::blank(
            egui::ViewportId::from_hash_of("yv-out2"),
        ));
        let text = (0..40)
            .map(|i| format!("Unique sentence number {i} is here."))
            .collect::<Vec<_>>()
            .join(" ");
        let passage = LoadedPassage {
            bible_id: 1,
            passage_id: "PSA.23.1-6".into(),
            bible_label: "BSB".into(),
            reference: "Psalm 23:1-6".into(),
            text: tidy_text(&text),
            attribution: Some("© BSB".into()),
        };
        app.present_online(passage);
        let total = app.youversion.session.as_ref().unwrap().slides.len();
        assert!(total > 1);
        let first = app.outputs[0].text.clone();
        app.step_online_session(1);
        assert_ne!(app.outputs[0].text, first);
        assert_eq!(app.outputs[0].copyright_text_items[0].text, "© BSB");
        app.step_online_session(-1);
        assert_eq!(app.outputs[0].text, first);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_stale_lookup_result_is_ignored() {
        let mut yv = YouVersion {
            pending: Some(2),
            ..Default::default()
        };
        let stale = LoadedPassage {
            bible_id: 1,
            passage_id: "A.1.1".into(),
            bible_label: "X".into(),
            reference: "A 1:1".into(),
            text: "old".into(),
            attribution: Some("c".into()),
        };
        yv.tx
            .send(Event::Passage {
                request: 1,
                result: Ok(stale),
            })
            .unwrap();
        yv.poll();
        assert!(yv.passage.is_none());
        assert_eq!(yv.pending, Some(2));
    }

    #[test]
    fn listing_updates_labels_of_enabled_versions() {
        let mut yv = YouVersion::default();
        yv.settings.bibles.push(EnabledBible {
            id: 111,
            label: "old".into(),
        });
        yv.tx
            .send(Event::Bibles {
                test: true,
                result: Ok(vec![BibleSummary {
                    id: 111,
                    abbreviation: "NIV".into(),
                    ..Default::default()
                }]),
            })
            .unwrap();
        yv.poll();
        assert_eq!(yv.settings.bibles[0].label, "NIV");
        assert!(yv
            .status
            .as_ref()
            .is_some_and(|s| !s.error && s.text.contains("1 Bible version")));
    }

    #[test]
    fn bible_fetch_errors_become_inline_messages() {
        let mut yv = YouVersion::default();
        yv.tx
            .send(Event::Bibles {
                test: true,
                result: Err(YouVersionError::BadKey),
            })
            .unwrap();
        yv.poll();
        let status = yv.status.unwrap();
        assert!(status.error && status.text.contains("rejected"));
    }
}

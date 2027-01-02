//! Smart features: listen to the service and suggest scripture.
//! Port of FreeShow's `AiManager`, `transcript.ts` chunking, `SmartSettings` and the
//! floating `SmartAction` / suggestions UI.
//!
//! The transcript comes from speech-to-text when that is installed; until then the
//! operator can type or paste what was said into the Smart tab, which runs the exact
//! same detection path.
//!
//! Detection itself lives in `canticle_ai::scripture`. This module decides what to do
//! with a match:
//! - matches at 50% or less are never offered as a pending confirmation or shown automatically;
//! - "Ask" never raises a pending card or shows automatically; Highest / High / Medium
//!   act above 95 / 75 / 50%;
//! - nothing is offered or shown for 30 s after the operator changed the output by hand;
//! - Confirm before showing (the default) holds a confident speech or AI match until
//!   the operator clicks Show; Show automatically keeps today's live behaviour;
//! - a reference already suggested is not suggested again unless more confident;
//! - a named translation ("in the ESV") suggests switching Bibles, never auto-switches;
//! - suggestions expire after five minutes, at most fifteen are kept.

use super::split_verses::Page;
use super::{theme, CanticleApp, SettingsTab};
use canticle_ai::lyrics::{LyricsCache, LyricsMatch};
use canticle_ai::scripture::{MatchKind, ScriptureIndex, ScriptureMatch};
use canticle_model::verse_split::{part_reference, split_verse};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

const SMART_FILE: &str = "proworship-smart.json";
const OVERLAP_WORDS: usize = 8;
const MAX_CHUNK_WORDS: usize = 120;
const SUGGESTION_MAX_AGE: Duration = Duration::from_secs(5 * 60);
const SUGGESTION_LIMIT: usize = 15;
const MANUAL_OUTPUT_HOLD: Duration = Duration::from_secs(30);
const SMART_ACTION_DURATION: Duration = Duration::from_secs(30);
const PRESENTED_DURATION: Duration = Duration::from_secs(4);
/// FreeShow `MAX_LLM_REQUEST_AFTER_MATCH`: no LLM fallback right after a string match.
const LLM_QUIET_AFTER_MATCH: Duration = Duration::from_secs(5);
/// Lyrics matches below this are ignored (the detector's scale is 0-100).
const LYRICS_MIN_CONFIDENCE: u32 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    #[default]
    Ask,
    Highest,
    High,
    Medium,
}

impl Confidence {
    pub const ALL: [Confidence; 4] = [
        Confidence::Ask,
        Confidence::Highest,
        Confidence::High,
        Confidence::Medium,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Confidence::Ask => "Ask me first",
            Confidence::Highest => "Highest confidence (> 95%)",
            Confidence::High => "High confidence (> 75%)",
            Confidence::Medium => "Medium confidence (> 50%)",
        }
    }

    /// Help under the Auto-present confidence menu.
    pub fn confirm_help(self, live: ScriptureLive) -> &'static str {
        match (self, live) {
            (Confidence::Ask, _) => {
                "Detections stay in the list until you click Present. Nothing goes on screen by itself."
            }
            (_, ScriptureLive::Confirm) => {
                "A sure match waits as a pending suggestion. Click Show to put it on screen, or Dismiss to drop it."
            }
            (_, ScriptureLive::Automatic) => {
                "A sure match goes on the audience, stage and NDI screens immediately."
            }
        }
    }

    /// FreeShow `getConfidenceScore`.
    fn threshold(self) -> u8 {
        match self {
            Confidence::Highest => 95,
            Confidence::High => 75,
            Confidence::Medium => 50,
            Confidence::Ask => 100,
        }
    }
}

/// What Smart does with a confident speech or AI scripture match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScriptureLive {
    /// Hold the match until the operator clicks Show. Default, including existing installs.
    #[default]
    Confirm,
    /// Put the match on screen immediately, as before confirmation was added.
    Automatic,
}

impl ScriptureLive {
    pub const ALL: [ScriptureLive; 2] = [ScriptureLive::Confirm, ScriptureLive::Automatic];

    pub fn label(self) -> &'static str {
        match self {
            ScriptureLive::Confirm => "Confirm before showing",
            ScriptureLive::Automatic => "Show automatically",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SmartSettings {
    pub enabled: bool,
    /// Confidence needed before a match is confirmed or shown automatically.
    pub scripture: Confidence,
    /// Confirm before showing, or show automatically. Missing keys read as Confirm.
    pub scripture_live: ScriptureLive,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SuggestionAction {
    /// Click to present this reference.
    Present(ScriptureMatch),
    /// Already presented after Show, Present, or automatic live.
    Presented(ScriptureMatch),
    /// Switch the active Bible to this id.
    OpenBible(String),
    /// Jump to (and present) this song slide.
    GoToSlide { show_id: String, slide_id: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub id: u64,
    pub at: Instant,
    pub content: String,
    pub confidence: u8,
    pub action: SuggestionAction,
}

impl Suggestion {
    pub(super) fn scripture(&self) -> Option<&ScriptureMatch> {
        match &self.action {
            SuggestionAction::Present(m) | SuggestionAction::Presented(m) => Some(m),
            _ => None,
        }
    }
}

/// FreeShow `Transcript.getTranscriptChunk`: the newest words plus a little overlap with
/// what was already searched, so a reference split across two updates is still found.
#[derive(Default)]
pub struct Chunker {
    last_sent: Vec<String>,
    /// Words before this index in `last_sent` must not appear in overlap again.
    fence: usize,
}

impl Chunker {
    /// Never include words heard before now in a later overlap.
    pub fn fence(&mut self) {
        self.fence = self.last_sent.len();
    }

    /// Returns the text to search and how many words are new; `None` when nothing is new.
    pub fn next(&mut self, transcript: &str) -> Option<(String, usize)> {
        let mut words: Vec<&str> = transcript.split_whitespace().collect();
        if words.is_empty() {
            self.last_sent.clear();
            self.fence = 0;
            return None;
        }
        if words.len() > MAX_CHUNK_WORDS {
            words = words.split_off(words.len() - MAX_CHUNK_WORDS);
        }
        let start = self.start_index(&words);
        let new_words = words.len() - start;
        let fenced = if self.last_sent.is_empty() {
            0
        } else {
            start.saturating_sub(self.last_sent.len().saturating_sub(self.fence))
        };
        self.last_sent = words.iter().map(|w| w.to_string()).collect();
        self.fence = fenced;
        if new_words == 0 {
            return None;
        }
        let from = start.saturating_sub(OVERLAP_WORDS).max(fenced);
        Some((words[from..].join(" "), new_words))
    }

    /// Where the new words start: the longest suffix of the last chunk that this
    /// transcript begins with (the transcript window slides as it grows).
    fn start_index(&self, words: &[&str]) -> usize {
        if self.last_sent.is_empty() {
            return 0;
        }
        let last: Vec<String> = self.last_sent.iter().map(|w| w.to_lowercase()).collect();
        let now: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
        for offset in 0..last.len() {
            let tail = &last[offset..];
            if tail.len() <= now.len() && now[..tail.len()] == *tail {
                return tail.len();
            }
        }
        0
    }
}

/// Suggestion bookkeeping and the pending-confirmation decision (FreeShow `AiManager`).
#[derive(Default)]
pub struct SmartEngine {
    pub settings: SmartSettings,
    pub suggestions: Vec<Suggestion>,
    /// The floating pill: newest suggestion and when it should disappear.
    pub smart_action: Option<(Suggestion, Instant)>,
    /// Reference currently on screen from a smart action.
    pub live_content: String,
    last_manual_output: Option<Instant>,
    /// Watch for manual output changes once a confirmed match has gone live.
    watching_output: bool,
    next_id: u64,
}

/// Scripture Smart matched from speech or AI, waiting for Show or Dismiss.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingScripture {
    pub scripture: ScriptureMatch,
    pub preview: String,
    pub at: Instant,
}

impl SmartEngine {
    pub fn note_manual_output(&mut self, now: Instant) {
        if self.watching_output {
            self.last_manual_output = Some(now);
        }
    }

    fn already_suggested(&self, m: &ScriptureMatch) -> bool {
        self.suggestions
            .iter()
            .filter(|s| s.content != m.reference || s.confidence >= m.confidence)
            .filter(|s| !canticle_ai::scripture::is_reference_within(&m.reference, &s.content))
            .any(|s| s.content == m.reference)
    }

    /// Whether this match should wait as a pending confirmation (never go live alone).
    pub fn should_auto_present(&self, m: &ScriptureMatch, now: Instant) -> bool {
        if m.confidence <= 95 && self.already_suggested(m) {
            return false;
        }
        if m.confidence <= 50 {
            return false;
        }
        if self
            .last_manual_output
            .is_some_and(|t| now.duration_since(t) < MANUAL_OUTPUT_HOLD)
        {
            return false;
        }
        if self.settings.scripture == Confidence::Ask {
            return false;
        }
        m.confidence > self.settings.scripture.threshold()
    }

    fn auto_presented(&mut self) {
        self.watching_output = true;
    }

    fn add(
        &mut self,
        content: String,
        confidence: u8,
        action: SuggestionAction,
        now: Instant,
    ) -> Suggestion {
        self.next_id += 1;
        let s = Suggestion {
            id: self.next_id,
            at: now,
            content,
            confidence,
            action,
        };
        let ttl = if matches!(s.action, SuggestionAction::Presented(_)) {
            PRESENTED_DURATION
        } else {
            SMART_ACTION_DURATION
        };
        self.smart_action = Some((s.clone(), now + ttl));
        self.suggestions.retain(|old| {
            now.duration_since(old.at) < SUGGESTION_MAX_AGE && old.content != s.content
        });
        self.suggestions.insert(0, s.clone());
        self.suggestions.truncate(SUGGESTION_LIMIT);
        s
    }

    /// A scripture match came in. Returns true when it meets the auto-present
    /// threshold. Audience output is never changed here.
    pub fn scripture_match(&mut self, m: ScriptureMatch, now: Instant) -> bool {
        if m.reference == self.live_content {
            return false;
        }
        let auto = self.should_auto_present(&m, now);
        let (content, confidence) = (m.reference.clone(), m.confidence);
        let show_now = auto && self.settings.scripture_live == ScriptureLive::Automatic;
        if show_now {
            self.auto_presented();
        }
        let action = if show_now {
            SuggestionAction::Presented(m)
        } else {
            SuggestionAction::Present(m)
        };
        self.add(content, confidence, action, now);
        auto
    }

    pub fn shows_automatically(&self) -> bool {
        self.settings.scripture_live == ScriptureLive::Automatic
    }

    /// Record that a confirmed match went live, so a later manual change holds Smart.
    pub fn note_confirmed_live(&mut self) {
        self.auto_presented();
    }

    /// A song slide matched what is being sung. Never taken live by itself (FreeShow: WIP).
    pub fn lyrics_match(&mut self, m: LyricsMatch, now: Instant) {
        if m.confidence < LYRICS_MIN_CONFIDENCE {
            return;
        }
        let content = if m.group.is_empty() {
            m.show_name.clone()
        } else {
            format!("{} — {}", m.show_name, m.group)
        };
        let action = SuggestionAction::GoToSlide {
            show_id: m.show_id,
            slide_id: m.slide_id,
        };
        if self.suggestions.iter().any(|s| s.action == action) {
            return;
        }
        self.add(content, m.confidence.min(100) as u8, action, now);
    }

    pub fn version_match(&mut self, bible_id: String, name: String, now: Instant) {
        if self
            .suggestions
            .iter()
            .any(|s| s.action == SuggestionAction::OpenBible(bible_id.clone()))
        {
            return;
        }
        self.add(name, 100, SuggestionAction::OpenBible(bible_id), now);
    }

    pub fn tick(&mut self, now: Instant) {
        if self
            .smart_action
            .as_ref()
            .is_some_and(|(_, until)| now >= *until)
        {
            self.smart_action = None;
        }
    }

    pub fn remove(&mut self, id: u64) {
        self.suggestions.retain(|s| s.id != id);
        if self.smart_action.as_ref().is_some_and(|(s, _)| s.id == id) {
            self.smart_action = None;
        }
    }
}

type CatalogEntry = (String, String, String, std::path::PathBuf);

/// Everything the app keeps for smart features.
#[derive(Default)]
pub struct SmartState {
    pub engine: SmartEngine,
    pub queue: Vec<Suggestion>,
    saved: SmartSettings,
    persist: bool,
    /// Finalized transcript.
    pub transcript: String,
    /// Text box for typing / pasting what was said.
    pub input: String,
    chunker: Chunker,
    pub(super) index: Option<(String, Arc<ScriptureIndex>)>,
    building: Option<(String, mpsc::Receiver<ScriptureIndex>)>,
    pub status: Option<String>,
    /// Bibles on disk: (id, name, abbreviation, path).
    bibles: Vec<CatalogEntry>,
    bibles_scanned: bool,
    /// The files that scan was started over.
    bible_files: Vec<std::path::PathBuf>,
    cataloging: Option<mpsc::Receiver<Vec<CatalogEntry>>>,
    last_match: Option<Instant>,
    /// Lyrics index over the song library, rebuilt when the library changes.
    lyrics: Option<Arc<LyricsCache>>,
    lyrics_building: Option<mpsc::Receiver<LyricsCache>>,
    lyrics_for: usize,
    /// Speech-to-text.
    pub stt: Stt,
    pub view: SmartView,
    /// Automatic scripture waiting for the operator to Show or Dismiss.
    pub pending: Option<PendingScripture>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SmartView {
    #[default]
    Listen,
    Chat,
}

/// Microphone listening state.
#[derive(Default)]
pub struct Stt {
    pub listener: Option<canticle_stt::Listener>,
    pub interim: String,
    pub device: Option<String>,
    pub devices: Vec<String>,
    pub model: Option<canticle_stt::ModelIntegrity>,
    model_check: Option<mpsc::Receiver<canticle_stt::ModelIntegrity>>,
    pub download: Option<Download>,
    pub error: Option<String>,
}

pub struct Download {
    done: Arc<AtomicU64>,
    total: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    result: mpsc::Receiver<Result<(), String>>,
}

/// `--sample` keeps model checks and downloads off the shared real `models/` folder.
static SAMPLE_MODEL_DIR: std::sync::Mutex<Option<std::path::PathBuf>> = std::sync::Mutex::new(None);

/// Where the speech model lives, shared by every library.
pub fn model_dir() -> std::path::PathBuf {
    if let Some(dir) = SAMPLE_MODEL_DIR
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
    {
        return dir;
    }
    canticle_store::paths::default_config_dir()
        .unwrap_or_else(|_| std::path::PathBuf::from("ProWorship"))
        .join("models/nemotron")
}

/// Point Smart at a throwaway `models/nemotron` folder for `--sample`.
pub(super) fn use_sample_model_dir(config_dir: &std::path::Path) {
    *SAMPLE_MODEL_DIR
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) =
        Some(config_dir.join("models/nemotron"));
}

impl SmartState {
    pub(super) fn enqueue(&mut self, id: u64) {
        if self.queue.iter().any(|s| s.id == id) {
            return;
        }
        if let Some(s) = self.engine.suggestions.iter().find(|s| s.id == id) {
            self.queue.push(s.clone());
        }
    }

    pub(super) fn dequeue(&mut self, id: u64) -> Option<Suggestion> {
        let index = self.queue.iter().position(|s| s.id == id)?;
        Some(self.queue.remove(index))
    }

    pub fn load(config_dir: &std::path::Path) -> Self {
        let (settings, status) =
            canticle_store::load_with_backup::<SmartSettings>(&config_dir.join(SMART_FILE));
        let settings = settings.unwrap_or_default();
        SmartState {
            engine: SmartEngine {
                settings: settings.clone(),
                ..Default::default()
            },
            saved: settings,
            status,
            persist: true,
            ..Default::default()
        }
    }

    /// Reload saved Smart settings without dropping the transcript or listener.
    pub fn reload_persisted(&mut self, config_dir: &std::path::Path) {
        let persist = self.persist;
        let (settings, status) =
            canticle_store::load_with_backup::<SmartSettings>(&config_dir.join(SMART_FILE));
        let settings = settings.unwrap_or_default();
        self.engine.settings = settings.clone();
        self.saved = settings;
        self.status = status;
        self.persist = persist;
    }

    pub fn save_if_changed(&mut self, config_dir: Option<&std::path::Path>) {
        if !self.persist || self.engine.settings == self.saved {
            return;
        }
        if let Some(dir) = config_dir {
            if let Err(e) = canticle_store::save_prefs(&dir.join(SMART_FILE), &self.engine.settings)
            {
                self.status = Some(format!("Could not save smart settings: {e}"));
                return;
            }
        }
        self.saved = self.engine.settings.clone();
    }

    /// Keep CLI overrides such as `--smart-auto` for this session only.
    pub(super) fn keep_session_settings(&mut self) {
        self.saved = self.engine.settings.clone();
    }
}

pub(super) fn strip_markup(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    for c in text.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn confidence_meter(ui: &mut egui::Ui, confidence: u8) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(46.0, 6.0), egui::Sense::hover());
    ui.painter().rect_filled(r, 3.0, theme::PRIMARY_LIGHTER);
    let color = if confidence > 75 {
        theme::SYS_GREEN
    } else if confidence > 50 {
        theme::SYS_YELLOW
    } else {
        egui::Color32::from_rgb(0xff, 0x6b, 0x5b)
    };
    let w = r.width() * (confidence.min(100) as f32 / 100.0);
    ui.painter().rect_filled(
        egui::Rect::from_min_size(r.min, egui::vec2(w, r.height())),
        3.0,
        color,
    );
}

impl CanticleApp {
    /// Another translation was opened. The catalog is only read again if the installed
    /// files differ; the old entries serve until the new scan arrives.
    pub(super) fn smart_bible_opened(
        &mut self,
        path: &std::path::Path,
        id: &str,
        bible: &canticle_model::Bible,
    ) {
        if self.smart.bibles_scanned && self.smart_installed_files() != self.smart.bible_files {
            self.smart.bibles_scanned = false;
            self.smart.cataloging = None;
        }
        self.smart_active_bible_reloaded(path, id, bible);
    }

    fn smart_installed_files(&self) -> Vec<std::path::PathBuf> {
        let Ok(paths) = &self.paths else {
            return Vec::new();
        };
        let mut files = canticle_store::list_bibles(paths);
        files.sort();
        files
    }

    /// Forgets the index, including one still being built from the Bible as it was.
    fn smart_drop_index(&mut self) {
        self.smart.index = None;
        self.smart.building = None;
    }

    /// The active Bible was read again. Updates its entry without reading every Bible.
    pub(super) fn smart_active_bible_reloaded(
        &mut self,
        path: &std::path::Path,
        id: &str,
        bible: &canticle_model::Bible,
    ) {
        update_entry(&mut self.smart.bibles, path, id, bible);
        self.smart_drop_index();
    }

    /// Reads the installed Bibles' names on a background thread.
    fn smart_scan_bibles(&mut self, ctx: &egui::Context) {
        if !self.smart.bibles_scanned {
            self.smart.bibles_scanned = true;
            let files = self.smart_installed_files();
            self.smart.bible_files = files.clone();
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let bibles = files
                    .into_iter()
                    .filter_map(|path| {
                        let (id, bible) = canticle_store::load_bible(&path).ok()?;
                        Some((id, bible.name, bible.metadata.identifier, path))
                    })
                    .collect();
                let _ = tx.send(bibles);
            });
            self.smart.cataloging = Some(rx);
            ctx.request_repaint_after(Duration::from_millis(200));
            return;
        }
        let Some(rx) = &self.smart.cataloging else {
            return;
        };
        match rx.try_recv() {
            Ok(mut bibles) => {
                // The active Bible may have been read again since the scan passed it.
                if let (Some(file), Some((id, bible))) = (&self.bible_file, &self.bible) {
                    if file.id == *id {
                        update_entry(&mut bibles, &file.path, id, bible);
                    }
                }
                self.smart.bibles = bibles;
                self.smart.cataloging = None;
            }
            Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(200)),
            Err(mpsc::TryRecvError::Disconnected) => self.smart.cataloging = None,
        }
    }

    /// Build the search index for the active Bible in the background.
    fn smart_ensure_index(&mut self) {
        let Some((id, bible)) = &self.bible else {
            return;
        };
        if self.smart.index.as_ref().is_some_and(|(i, _)| i == id)
            || self.smart.building.as_ref().is_some_and(|(i, _)| i == id)
        {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let bible = bible.clone();
        std::thread::spawn(move || {
            let _ = tx.send(ScriptureIndex::build(&bible));
        });
        self.smart.building = Some((id.clone(), rx));
        self.smart.status = Some(format!(
            "Preparing {} for detection…",
            bible_name(&self.bible)
        ));
    }

    /// Per frame: finish index builds, expire the pill, save settings.
    pub(super) fn smart_tick(&mut self, ctx: &egui::Context) {
        let dir = self.paths.as_ref().ok().map(|p| p.config_dir.clone());
        self.smart.save_if_changed(dir.as_deref());
        if !self.smart.engine.settings.enabled {
            return;
        }
        self.smart_scan_bibles(ctx);
        self.smart_ensure_index();
        if let Some((id, rx)) = &self.smart.building {
            match rx.try_recv() {
                Ok(index) => {
                    self.smart.index = Some((id.clone(), Arc::new(index)));
                    self.smart.building = None;
                    self.smart.status = None;
                    self.smart_process();
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(200))
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.smart.building = None;
                    self.smart.status = Some("Could not prepare this Bible for detection".into());
                }
            }
        }
        self.smart_lyrics_index();
        if let Some(rx) = &self.smart.lyrics_building {
            if let Ok(cache) = rx.try_recv() {
                self.smart.lyrics = Some(Arc::new(cache));
                self.smart.lyrics_building = None;
            }
        }
        self.smart_stt_tick(ctx);
        if let Some(m) = self.llm_poll() {
            self.smart_llm_match(m);
        }
        let now = Instant::now();
        self.smart.engine.tick(now);
        self.expire_pending_scripture(now);
        if self.smart.engine.smart_action.is_some() || self.smart.pending.is_some() {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }

    /// (Re)build the lyrics index in the background when the library changes.
    fn smart_lyrics_index(&mut self) {
        if self.smart.lyrics_building.is_some()
            || (self.smart.lyrics.is_some() && self.smart.lyrics_for == self.listings.len())
        {
            return;
        }
        let Ok(paths) = &self.paths else { return };
        let dir = paths.shows_dir();
        let names: Vec<String> = self.listings.iter().map(|l| l.name.clone()).collect();
        self.smart.lyrics_for = self.listings.len();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let shows: Vec<(String, canticle_model::Show)> = names
                .iter()
                .filter_map(|n| canticle_store::load_show(&dir, n).ok())
                .map(|(id, mut show)| {
                    // Songs: FreeShow's "song" category, or a category that reads like music.
                    let cat = show.category.clone().unwrap_or_default().to_lowercase();
                    if ["song", "worship", "hymn", "music"]
                        .iter()
                        .any(|w| cat.contains(w))
                    {
                        show.category = Some("song".into());
                    }
                    (id, show)
                })
                .collect();
            let _ = tx.send(LyricsCache::build(&shows));
        });
        self.smart.lyrics_building = Some(rx);
    }

    /// FreeShow only uses an LLM detection for scripture; the reference is resolved
    /// against the active Bible.
    fn smart_llm_match(&mut self, m: super::ai_chat::LlmMatch) {
        if m.kind != "scripture" {
            return;
        }
        let Some((_, index)) = &self.smart.index else {
            return;
        };
        let Some(mut found) = index.search(&m.content, None) else {
            return;
        };
        found.confidence = m.confidence.min(100);
        if self.pending_overlap_blocked(&found, "") {
            return;
        }
        let now = Instant::now();
        self.smart.last_match = Some(now);
        if self.smart.engine.scripture_match(found.clone(), now) {
            self.take_automatic_scripture(&found);
        }
    }

    /// New words were added to the transcript.
    pub(super) fn smart_hear(&mut self, words: &str) {
        let words = words.trim();
        self.song_follow_hear(words);
        self.song_follow_commit();
        if words.is_empty() {
            return;
        }
        if !self.smart.transcript.is_empty() {
            self.smart.transcript.push(' ');
        }
        self.smart.transcript.push_str(words);
        self.smart_process();
    }

    /// FreeShow `AiManager.processSTTChunk` (string detection only; the LLM fallback
    /// is not wired yet).
    fn smart_process(&mut self) {
        if !self.smart.engine.settings.enabled {
            return;
        }
        // Don't consume words while the Bible index is still building; they are
        // searched as soon as it is ready.
        let active = self.bible.as_ref().map(|(id, _)| id);
        if active.is_some() && self.smart.index.as_ref().map(|(id, _)| id) != active {
            return;
        }
        let Some((chunk, new_words)) = self.smart.chunker.next(&self.smart.transcript) else {
            return;
        };
        let now = Instant::now();
        let live = (!self.smart.engine.live_content.is_empty())
            .then(|| self.smart.engine.live_content.clone());
        if let Some((_, index)) = &self.smart.index {
            if let Some(m) = index.search(&chunk, live.as_deref()) {
                let new_text = new_words_text(&chunk, new_words);
                if self.pending_overlap_blocked(&m, &new_text) {
                    return;
                }
                self.smart.last_match = Some(now);
                if self.smart.engine.scripture_match(m.clone(), now) {
                    self.take_automatic_scripture(&m);
                }
                return;
            }
        }
        if let Some(lyrics) = &self.smart.lyrics {
            let current = self
                .selected
                .and_then(|i| self.listings.get(i))
                .map(|l| l.id.clone());
            if let Some(m) = lyrics.search(&chunk, current.as_deref()) {
                let on_screen = self
                    .selected
                    .and_then(|i| self.listings.get(i))
                    .is_some_and(|l| l.id == m.show_id)
                    && self.current_slide_id().as_deref() == Some(m.slide_id.as_str());
                if !on_screen {
                    self.smart.last_match = Some(now);
                    self.smart.engine.lyrics_match(m, now);
                    return;
                }
            }
        }
        if !self
            .smart
            .last_match
            .is_some_and(|t| now.duration_since(t) < LLM_QUIET_AFTER_MATCH)
        {
            self.llm_detect(&chunk, new_words);
        }
        let bibles: Vec<(String, String, String)> = self
            .smart
            .bibles
            .iter()
            .map(|(i, n, a, _)| (i.clone(), n.clone(), a.clone()))
            .collect();
        if let Some(id) = canticle_ai::scripture::detect_version(&chunk, &bibles) {
            let active = self.bible.as_ref().map(|(i, _)| i.as_str());
            if active != Some(id.as_str()) {
                let name = bibles
                    .iter()
                    .find(|b| b.0 == id)
                    .map_or(id.clone(), |b| b.1.clone());
                self.smart.engine.version_match(id, name, now);
            }
        }
    }

    pub(super) fn scripture_text(&self, m: &ScriptureMatch) -> Option<String> {
        let (_, bible) = self.bible.as_ref()?;
        let chapter = bible.book_by_id(&m.book_id)?.chapter(m.chapter)?;
        let verses = chapter.verses_in(m.verse_start..=m.verse_end.max(m.verse_start));
        (!verses.is_empty()).then(|| {
            strip_markup(
                &verses
                    .iter()
                    .map(|v| v.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
            )
        })
    }

    /// Apply a confident speech or AI match: confirm first, or show automatically.
    fn take_automatic_scripture(&mut self, m: &ScriptureMatch) {
        if self.smart.engine.shows_automatically() {
            if self.present_scripture(m) {
                self.smart.engine.note_confirmed_live();
                self.mark_scripture_presented(&m.reference);
            } else {
                self.mark_scripture_not_presented(&m.reference);
            }
        } else {
            self.offer_pending_scripture(m);
        }
    }

    /// Hold an automatic match until the operator clicks Show. A newer match replaces
    /// the older pending one. Screens stay as they are.
    pub(crate) fn offer_pending_scripture(&mut self, m: &ScriptureMatch) {
        let preview = self.scripture_text(m).unwrap_or_default();
        self.smart.pending = Some(PendingScripture {
            scripture: m.clone(),
            preview,
            at: Instant::now(),
        });
        self.smart.engine.smart_action = None;
    }

    /// Drop a pending automatic match so a stale verse cannot be shown by accident.
    pub(crate) fn drop_pending_scripture(&mut self) {
        self.drop_pending_scripture_with_cancel(true);
    }

    /// What every hand-made change to the screens does: hold automatic scripture and
    /// drop whatever was waiting to replace the operator's choice.
    pub(crate) fn note_manual_live(&mut self) {
        self.smart.engine.note_manual_output(Instant::now());
        self.drop_pending_after_manual_live();
    }

    /// Manual slide changes drop a pending card and fence already-heard words.
    /// AI detection is cancelled only when a card was showing, or when Show
    /// automatically could put a late reply on screen.
    pub(crate) fn drop_pending_after_manual_live(&mut self) {
        let cancel = self.smart.pending.is_some()
            || (self.smart.engine.shows_automatically()
                && self.smart.engine.settings.scripture != Confidence::Ask);
        self.drop_pending_scripture_with_cancel(cancel);
    }

    fn drop_pending_scripture_with_cancel(&mut self, cancel_detection: bool) {
        // Only a dropped card fences. Fencing after every live change would cut off
        // references that continue into the next segment ("... through seventeen").
        if self.smart.pending.take().is_some() {
            self.smart.chunker.fence();
        }
        if cancel_detection {
            self.discard_ai_detection();
        }
    }

    /// Fence already-heard words after a text-layer clear, even if no card is showing.
    pub(crate) fn fence_heard_scripture(&mut self) {
        self.smart.chunker.fence();
    }

    fn expire_pending_scripture(&mut self, now: Instant) {
        if self
            .smart
            .pending
            .as_ref()
            .is_some_and(|pending| now.duration_since(pending.at) >= SUGGESTION_MAX_AGE)
        {
            self.drop_pending_scripture();
        }
    }

    /// A pending card must not go live, or be marked Presented, just because the
    /// next chunk still contains the overlapped words.
    fn pending_overlap_blocked(&mut self, m: &ScriptureMatch, new_text: &str) -> bool {
        let Some(pending) = self.smart.pending.as_ref() else {
            return false;
        };
        if m.reference != pending.scripture.reference {
            return false;
        }
        if new_text.is_empty() {
            return true;
        }
        let mentioned_again = self
            .smart
            .index
            .as_ref()
            .and_then(|(_, index)| index.search(new_text, None))
            .is_some_and(|found| found.reference == m.reference);
        !mentioned_again
    }

    fn discard_ai_detection(&mut self) {
        self.ai_chat.discard_detection();
    }

    /// Operator clicked Show on the pending card.
    pub(crate) fn show_pending_scripture(&mut self) {
        let Some(pending) = self.smart.pending.take() else {
            return;
        };
        if !self.present_scripture(&pending.scripture) {
            // Nothing went out, so the card stays for another try.
            self.smart.pending = Some(pending);
            return;
        }
        self.smart.engine.note_confirmed_live();
        self.mark_scripture_presented(&pending.scripture.reference);
    }

    fn mark_scripture_presented(&mut self, reference: &str) {
        for suggestion in &mut self.smart.engine.suggestions {
            if suggestion.content == reference {
                if let SuggestionAction::Present(m) = suggestion.action.clone() {
                    suggestion.action = SuggestionAction::Presented(m);
                }
            }
        }
    }

    /// An automatic match is recorded as shown before it is sent; undo that on failure.
    fn mark_scripture_not_presented(&mut self, reference: &str) {
        for suggestion in &mut self.smart.engine.suggestions {
            if suggestion.content == reference {
                if let SuggestionAction::Presented(m) = suggestion.action.clone() {
                    suggestion.action = SuggestionAction::Present(m);
                }
            }
        }
    }

    /// Put a reference on every audience screen, styled with the Scripture theme.
    /// Operator-initiated: clicking a verse, search-and-present, or Show.
    /// False when nothing was sent.
    pub(super) fn present_scripture(&mut self, m: &ScriptureMatch) -> bool {
        // Refused too while another translation is still opening.
        if let Err(why) = self.ready_to_send_scripture() {
            self.smart.status = Some(why);
            return false;
        }
        let Some(text) = self.scripture_text(m) else {
            return false;
        };
        self.drop_pending_scripture();
        self.screen_test.end_for_live_or_clear();
        let previous_live = self
            .outputs
            .first()
            .map(|output| output.text.clone())
            .filter(|text| !text.trim().is_empty())
            .unwrap_or_else(|| "nothing on screen".into());
        let themes = self.theme_list();
        let scripture_theme = themes
            .iter()
            .find(|(id, _)| id == "pw-scripture")
            .or_else(|| {
                themes
                    .iter()
                    .find(|(_, t)| t.name.to_lowercase().contains("scripture"))
            });
        let parts = match self.split_verses.budget() {
            Some(budget) => split_verse(&text, budget),
            None => vec![text],
        };
        let pages: Vec<Page> = parts
            .iter()
            .enumerate()
            .map(|(index, part)| {
                let reference = part_reference(&m.reference, index, parts.len());
                let items = vec![
                    super::themes::text_item(
                        150,
                        130,
                        1620,
                        720,
                        "left",
                        "font-size:70px;color:#FFFFFF;",
                        part,
                    ),
                    super::themes::text_item(
                        150,
                        880,
                        1620,
                        110,
                        "right",
                        "font-size:52px;color:#F1C40F;",
                        &reference,
                    ),
                ];
                Page {
                    text: format!("{part}\n{reference}"),
                    items: match scripture_theme {
                        Some((_, t)) => super::themes::merge_with_theme(&items, &t.items),
                        None => items,
                    },
                }
            })
            .collect();
        if self.outputs.is_empty() {
            let held = self.smart.engine.last_manual_output;
            self.open_all_screens();
            self.smart.engine.last_manual_output = held;
        }
        for output in &mut self.outputs {
            output.source = None;
            output.slide_index = None;
            output.slide_id = None;
            output.needs_restore = false;
            output.text.clone_from(&pages[0].text);
            output.slide_items.clone_from(&pages[0].items);
            output.overlay_text_items.clear();
            output.overlay_box_items.clear();
            output.copyright_text_items.clear();
            output.transition = None;
            output.reset_clear_flags();
        }
        self.split_verses.set_live(pages);
        self.smart.engine.live_content = m.reference.clone();
        self.record_ai_change(super::ai_change_log::NewChange {
            kind: "liveScripture",
            item: m.reference.clone(),
            what: "Presented scripture on the live screens".into(),
            before: previous_live,
            after: m.reference.clone(),
            revert: None,
        });
        true
    }

    /// Poll the microphone, finish downloads and the model check.
    fn smart_stt_tick(&mut self, ctx: &egui::Context) {
        let stt = &mut self.smart.stt;
        if stt.model.is_none() && stt.model_check.is_none() && stt.download.is_none() {
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(canticle_stt::model_status(&model_dir()));
            });
            stt.model_check = Some(rx);
        }
        if let Some(rx) = &stt.model_check {
            if let Ok(status) = rx.try_recv() {
                stt.model = Some(status);
                stt.model_check = None;
            }
        }
        if let Some(d) = &stt.download {
            match d.result.try_recv() {
                Ok(Ok(())) => {
                    stt.download = None;
                    stt.model = Some(canticle_stt::ModelIntegrity::Ok);
                    stt.error = None;
                }
                Ok(Err(e)) => {
                    stt.download = None;
                    stt.model = None;
                    stt.error = Some(e);
                }
                Err(_) => ctx.request_repaint_after(Duration::from_millis(250)),
            }
        }
        if let Some(listener) = &stt.listener {
            let events = listener.poll();
            ctx.request_repaint_after(Duration::from_millis(100));
            for event in events {
                match event {
                    canticle_stt::SttEvent::Interim(text) => {
                        self.song_follow_hear(&text);
                        self.smart.stt.interim = text;
                    }
                    canticle_stt::SttEvent::Segment { text, .. } => {
                        self.smart.stt.interim.clear();
                        self.smart_hear(&text);
                    }
                    canticle_stt::SttEvent::Error(e) => self.smart.stt.error = Some(e),
                }
            }
        }
    }

    fn smart_start_download(&mut self) {
        let done = Arc::new(AtomicU64::new(0));
        let total = Arc::new(AtomicU64::new(canticle_stt::MODEL_BYTES));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (d, t, c) = (done.clone(), total.clone(), cancel.clone());
        std::thread::spawn(move || {
            let dir = model_dir();
            let result = std::fs::create_dir_all(&dir)
                .map_err(|e| e.to_string())
                .and_then(|_| {
                    canticle_stt::download_model(
                        &dir,
                        &|a, b| {
                            d.store(a, Ordering::Relaxed);
                            t.store(b, Ordering::Relaxed);
                        },
                        &c,
                    )
                    .map_err(|e| e.to_string())
                });
            let _ = tx.send(result);
        });
        self.smart.stt.download = Some(Download {
            done,
            total,
            cancel,
            result: rx,
        });
    }

    pub(super) fn smart_toggle_listening(&mut self) {
        let stt = &mut self.smart.stt;
        if let Some(listener) = stt.listener.take() {
            listener.stop();
            stt.interim.clear();
            return;
        }
        match canticle_stt::Listener::start(&model_dir(), stt.device.as_deref(), Some("en")) {
            Ok(listener) => {
                stt.listener = Some(listener);
                stt.error = None;
            }
            Err(e) => stt.error = Some(format!("Could not start listening: {e}")),
        }
    }

    /// Listen button, level meter, input picker and model download.
    fn stt_controls(&mut self, ui: &mut egui::Ui) {
        let model_ok = self.smart.stt.model == Some(canticle_stt::ModelIntegrity::Ok);
        if let Some(d) = &self.smart.stt.download {
            let (done, total) = (
                d.done.load(Ordering::Relaxed),
                d.total.load(Ordering::Relaxed).max(1),
            );
            ui.add(
                egui::ProgressBar::new(done as f32 / total as f32).text(format!(
                    "Downloading speech model… {} / {} MB",
                    done / 1_000_000,
                    total / 1_000_000
                )),
            );
            if ui.small_button("Cancel").clicked() {
                d.cancel.store(true, Ordering::Relaxed);
            }
        } else if !model_ok {
            let label = match self.smart.stt.model {
                None => "Checking speech model…".to_string(),
                Some(canticle_stt::ModelIntegrity::Outdated) => "Update speech model".to_string(),
                _ => format!(
                    "Download speech model ({} MB)",
                    canticle_stt::MODEL_BYTES / 1_000_000
                ),
            };
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(self.smart.stt.model.is_some(), egui::Button::new(label))
                    .clicked()
                {
                    self.smart_start_download();
                }
            });
            ui.label(egui::RichText::new("Listening runs on this computer with NVIDIA's Nemotron model. Audio never leaves this computer.").size(11.0).color(theme::TEXT_SECONDARY));
        } else {
            let listening = self.smart.stt.listener.is_some();
            ui.horizontal(|ui| {
                let (label, fill) = if listening {
                    (
                        "■  Stop Listening",
                        egui::Color32::from_rgb(0xd9, 0x3b, 0x3b),
                    )
                } else {
                    ("●  Start Listening", theme::ACCENT)
                };
                if ui
                    .add(
                        egui::Button::new(egui::RichText::new(label).color(egui::Color32::WHITE))
                            .fill(fill),
                    )
                    .clicked()
                {
                    self.smart_toggle_listening();
                }
                if let Some(listener) = &self.smart.stt.listener {
                    let (r, _) =
                        ui.allocate_exact_size(egui::vec2(60.0, 8.0), egui::Sense::hover());
                    ui.painter().rect_filled(r, 4.0, theme::PRIMARY_LIGHTER);
                    let w = r.width() * listener.level().clamp(0.0, 1.0);
                    ui.painter().rect_filled(
                        egui::Rect::from_min_size(r.min, egui::vec2(w, r.height())),
                        4.0,
                        theme::SYS_GREEN,
                    );
                }
            });
            if !listening {
                if self.smart.stt.devices.is_empty() {
                    self.smart.stt.devices = canticle_stt::input_devices();
                }
                let current = self
                    .smart
                    .stt
                    .device
                    .clone()
                    .unwrap_or_else(|| "Default microphone".into());
                let devices = self.smart.stt.devices.clone();
                egui::ComboBox::from_id_salt("stt_device")
                    .selected_text(current)
                    .width(ui.available_width().min(240.0))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.smart.stt.device, None, "Default microphone");
                        for d in devices {
                            ui.selectable_value(&mut self.smart.stt.device, Some(d.clone()), d);
                        }
                    });
            }
        }
        if let Some(e) = &self.smart.stt.error {
            ui.colored_label(egui::Color32::from_rgb(0xff, 0x6b, 0x5b), e);
        }
    }

    /// Select the song, jump to the slide and put it on every audience screen.
    fn smart_go_to_slide(&mut self, show_id: &str, slide_id: &str) {
        let Some(index) = self.listing_index_for_show_id(show_id) else {
            return;
        };
        self.select(index);
        let Ok(paths) = &self.paths else { return };
        let Some(listing) = self.listings.get(index) else {
            return;
        };
        let listing_name = listing.name.clone();
        let Ok((_, show)) = canticle_store::load_show(&paths.shows_dir(), &listing_name) else {
            return;
        };
        let Some(position) = self
            .current_cursor
            .as_ref()
            .and_then(|c| c.layout(&show))
            .and_then(|l| l.slides.iter().position(|s| s.id == slide_id))
        else {
            return;
        };
        if self.outputs.is_empty() {
            self.open_all_screens();
        }
        for n in 0..self.outputs.len() {
            if self.outputs[n].source.as_deref() != Some(show_id) {
                self.assign_output_source(n, Some(index));
            }
        }
        self.goto_slide(position);
        self.drop_pending_scripture();
        self.smart.engine.live_content.clear();
        self.record_ai_change(super::ai_change_log::NewChange {
            kind: "liveSong",
            item: listing_name,
            what: "Moved the live song slide".into(),
            before: "previous live slide".into(),
            after: format!("slide {}", position + 1),
            revert: None,
        });
    }

    fn current_slide_id(&self) -> Option<String> {
        let paths = self.paths.as_ref().ok()?;
        let listing = self.listings.get(self.selected?)?;
        let (_, show) = canticle_store::load_show(&paths.shows_dir(), &listing.name).ok()?;
        let cursor = self.current_cursor.as_ref()?;
        cursor
            .layout(&show)?
            .slides
            .get(cursor.index)
            .map(|s| s.id.clone())
    }

    fn smart_open_bible(&mut self, id: &str) {
        let Some((_, _, _, path)) = self.smart.bibles.iter().find(|b| b.0 == id) else {
            return;
        };
        let path = path.clone();
        let ctx = self.bible_find.ctx.clone();
        self.open_bible(&ctx, path, super::bible_find::Then::Switch);
    }

    fn run_suggestion(&mut self, s: &Suggestion) {
        match &s.action {
            SuggestionAction::Present(m) => {
                let m = m.clone();
                self.present_scripture(&m);
            }
            SuggestionAction::OpenBible(id) => {
                let id = id.clone();
                self.smart_open_bible(&id);
            }
            SuggestionAction::GoToSlide { show_id, slide_id } => {
                let (a, b) = (show_id.clone(), slide_id.clone());
                self.smart_go_to_slide(&a, &b);
            }
            SuggestionAction::Presented(_) => {}
        }
        self.smart.engine.smart_action = None;
    }

    pub(super) fn run_live_suggestion(&mut self, mut s: Suggestion) {
        if let SuggestionAction::Presented(m) = s.action {
            s.action = SuggestionAction::Present(m);
        }
        self.run_suggestion(&s);
    }

    pub(super) fn present_queued(&mut self, id: u64) {
        if let Some(s) = self.smart.dequeue(id) {
            self.run_live_suggestion(s);
        }
    }

    /// Pending confirmation, or the floating pill, over the slides.
    pub(super) fn smart_action_pill(&mut self, ui: &mut egui::Ui, area: egui::Rect) {
        if self.smart.pending.is_some() {
            self.pending_scripture_overlay(ui, area);
            return;
        }
        let Some((s, _)) = self.smart.engine.smart_action.clone() else {
            return;
        };
        let (verb, glyph) = match &s.action {
            SuggestionAction::Presented(_) => ("Presented:", "✓"),
            SuggestionAction::Present(_) => ("Click to present:", "▶"),
            SuggestionAction::OpenBible(_) => ("Switch Bible to", "→"),
            SuggestionAction::GoToSlide { .. } => ("Click to go to:", "♪"),
        };
        let text = format!("{glyph}  {verb}  {}", s.content);
        let galley = ui.painter().layout_no_wrap(
            text.clone(),
            egui::FontId::proportional(13.5),
            egui::Color32::WHITE,
        );
        let size = galley.size() + egui::vec2(36.0, 18.0);
        let rect = egui::Rect::from_min_size(
            area.right_bottom() - size - egui::vec2(16.0, super::BOTTOM_BAR_H + 12.0),
            size,
        );
        let resp = ui.interact(
            rect,
            egui::Id::unique("smart_action_pill"),
            egui::Sense::click(),
        );
        let fill = if resp.hovered() {
            theme::FILL_STRONG
        } else {
            theme::ACCENT
        };
        ui.painter().rect_filled(rect, rect.height() / 2.0, fill);
        ui.painter().rect_stroke(
            rect,
            rect.height() / 2.0,
            egui::Stroke::new(1.5, egui::Color32::from_white_alpha(90)),
            egui::StrokeKind::Inside,
        );
        ui.painter().galley(
            rect.center() - galley.size() / 2.0,
            galley,
            egui::Color32::WHITE,
        );
        if resp.clicked() {
            self.run_suggestion(&s);
        }
    }

    /// Pending card in Settings, the Smart drawer, or anywhere auto-present used to run.
    pub(crate) fn pending_scripture_card(&mut self, ui: &mut egui::Ui) {
        let Some(pending) = self.smart.pending.clone() else {
            return;
        };
        ui.add_space(8.0);
        egui::Frame::new()
            .fill(theme::PRIMARY_LIGHTER)
            .stroke(egui::Stroke::new(1.0, theme::ACCENT))
            .corner_radius(6)
            .inner_margin(egui::Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new("Waiting to show")
                        .size(11.0)
                        .color(theme::TEXT_SECONDARY),
                );
                ui.label(
                    egui::RichText::new(&pending.scripture.reference)
                        .strong()
                        .color(theme::TEXT_PRIMARY),
                );
                pending_preview(ui, &pending.preview);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new("Show").color(egui::Color32::WHITE),
                            )
                            .fill(theme::ACCENT),
                        )
                        .clicked()
                    {
                        self.show_pending_scripture();
                    }
                    if ui.button("Dismiss").clicked() {
                        self.drop_pending_scripture();
                    }
                });
            });
        ui.add_space(6.0);
    }

    /// Overlay so the pending card stays reachable when the drawer is collapsed,
    /// Settings is closed, or Presenter hides other Smart setup.
    fn pending_scripture_overlay(&mut self, ui: &mut egui::Ui, area: egui::Rect) {
        let Some(pending) = self.smart.pending.clone() else {
            return;
        };
        let width = 320.0_f32.min(area.width() - 32.0).max(220.0);
        let preview = if pending.preview.is_empty() {
            pending.scripture.reference.clone()
        } else {
            pending.preview.clone()
        };
        let mut shown = false;
        let mut dismissed = false;
        egui::Area::new(egui::Id::unique("pending_scripture"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(
                area.right() - width - 16.0,
                area.bottom() - super::BOTTOM_BAR_H - 168.0,
            ))
            .show(ui.ctx(), |ui| {
                ui.set_width(width);
                egui::Frame::new()
                    .fill(theme::PRIMARY_LIGHTER)
                    .stroke(egui::Stroke::new(1.5, theme::ACCENT))
                    .corner_radius(8)
                    .inner_margin(egui::Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new("Waiting to show")
                                .size(11.0)
                                .color(theme::TEXT_SECONDARY),
                        );
                        ui.label(
                            egui::RichText::new(&pending.scripture.reference)
                                .strong()
                                .color(theme::TEXT_PRIMARY),
                        );
                        pending_preview(ui, &preview);
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new("Show").color(egui::Color32::WHITE),
                                    )
                                    .fill(theme::ACCENT),
                                )
                                .clicked()
                            {
                                shown = true;
                            }
                            if ui.button("Dismiss").clicked() {
                                dismissed = true;
                            }
                        });
                    });
            });
        if shown {
            self.show_pending_scripture();
        } else if dismissed {
            self.drop_pending_scripture();
        }
    }

    /// The Smart page in Settings: listening, transcript, suggestions and chat.
    pub(super) fn smart_tab_body(&mut self, ui: &mut egui::Ui) {
        if !self.smart.engine.settings.enabled {
            ui.add_space(12.0);
            ui.label(egui::RichText::new("Smart features listen to the service and suggest the scripture being read. By default a confident match waits for you to click Show. You can also choose to show it automatically.").color(theme::TEXT_SECONDARY));
            ui.add_space(8.0);
            ui.label(egui::RichText::new("Listening and matching run on this computer. Optionally connect ChatGPT, Claude, or Grok under AI Provider for chat and harder speech matches.").size(11.5).color(theme::TEXT_SECONDARY));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button("Turn On Smart Features").clicked() {
                    self.smart.engine.settings.enabled = true;
                }
                if ui.button("AI Provider…").clicked() {
                    self.open_settings(SettingsTab::Ai);
                }
            });
            return;
        }
        if self.bible.is_none() {
            ui.colored_label(
                theme::SYS_YELLOW,
                "Add a Bible (.fsb) to your library to detect scripture.",
            );
        } else {
            ui.label(
                egui::RichText::new(format!("Bible: {}", bible_name(&self.bible)))
                    .size(11.5)
                    .color(theme::TEXT_SECONDARY),
            );
        }
        if let Some(status) = &self.smart.status {
            ui.label(
                egui::RichText::new(status)
                    .size(11.5)
                    .color(theme::TEXT_SECONDARY),
            );
        }
        ui.horizontal(|ui| {
            ui.label("Auto-present");
            let mut c = self.smart.engine.settings.scripture;
            egui::ComboBox::from_id_salt("smart_conf")
                .selected_text(c.label())
                .show_ui(ui, |ui| {
                    for option in Confidence::ALL {
                        ui.selectable_value(&mut c, option, option.label());
                    }
                });
            self.smart.engine.settings.scripture = c;
        });
        ui.horizontal(|ui| {
            ui.label("When a match is sure enough");
            let mut live = self.smart.engine.settings.scripture_live;
            egui::ComboBox::from_id_salt("smart_scripture_live")
                .selected_text(live.label())
                .show_ui(ui, |ui| {
                    for option in ScriptureLive::ALL {
                        ui.selectable_value(&mut live, option, option.label());
                    }
                });
            // Switching to automatic must not push an already pending verse on screen.
            self.smart.engine.settings.scripture_live = live;
        });
        ui.label(
            egui::RichText::new(
                self.smart
                    .engine
                    .settings
                    .scripture
                    .confirm_help(self.smart.engine.settings.scripture_live),
            )
            .size(11.5)
            .color(theme::TEXT_SECONDARY),
        );
        self.pending_scripture_card(ui);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.smart.view, SmartView::Listen, "Listen");
            ui.selectable_value(&mut self.smart.view, SmartView::Chat, "Chat");
        });
        ui.separator();
        if self.smart.view == SmartView::Chat {
            self.ai_chat_panel(ui);
            return;
        }
        self.stt_controls(ui);
        ui.add_space(6.0);

        ui.label(
            egui::RichText::new("TRANSCRIPT")
                .size(11.0)
                .strong()
                .color(theme::TEXT_SECONDARY),
        );
        egui::Frame::new()
            .fill(theme::FIELD_BG)
            .corner_radius(4)
            .inner_margin(8)
            .show(ui, |ui| {
                ui.set_min_height(70.0);
                egui::ScrollArea::vertical()
                    .max_height(110.0)
                    .stick_to_bottom(true)
                    .id_salt("smart_transcript")
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if self.smart.transcript.is_empty() && self.smart.stt.interim.is_empty() {
                            ui.label(
                                egui::RichText::new("Waiting for speech…")
                                    .color(theme::TEXT_SECONDARY),
                            );
                        } else {
                            let mut job = egui::text::LayoutJob::default();
                            let font = egui::FontId::proportional(13.0);
                            job.append(
                                &self.smart.transcript,
                                0.0,
                                egui::TextFormat::simple(font.clone(), theme::TEXT_PRIMARY),
                            );
                            if !self.smart.stt.interim.is_empty() {
                                job.append(
                                    &format!(" {}", self.smart.stt.interim),
                                    0.0,
                                    egui::TextFormat::simple(font, theme::TEXT_SECONDARY),
                                );
                            }
                            ui.label(job);
                        }
                    });
            });
        let mut send = false;
        ui.horizontal(|ui| {
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.smart.input)
                    .hint_text("Type what was said…")
                    .desired_width(ui.available_width() - 70.0),
            );
            if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                send = true;
                edit.request_focus();
            }
            if ui.button("Send").clicked() {
                send = true;
            }
        });
        if send {
            let words = std::mem::take(&mut self.smart.input);
            self.smart_hear(&words);
        }
        if ui.small_button("Clear transcript").clicked() {
            self.smart.transcript.clear();
            self.smart.chunker = Chunker::default();
        }

        ui.add_space(8.0);
        ui.label(
            egui::RichText::new("SUGGESTIONS")
                .size(11.0)
                .strong()
                .color(theme::TEXT_SECONDARY),
        );
        if self.smart.engine.suggestions.is_empty() {
            ui.label(
                egui::RichText::new("References you might want appear here.")
                    .color(theme::TEXT_SECONDARY),
            );
        }
        let mut run = None;
        let mut remove = None;
        for s in &self.smart.engine.suggestions {
            egui::Frame::new()
                .fill(theme::PRIMARY_LIGHTER)
                .corner_radius(5)
                .inner_margin(egui::Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(
                                egui::RichText::new(&s.content)
                                    .strong()
                                    .color(theme::TEXT_PRIMARY),
                            );
                            ui.horizontal(|ui| {
                                confidence_meter(ui, s.confidence);
                                let kind = match &s.action {
                                    SuggestionAction::Present(m)
                                        if m.kind == MatchKind::Content =>
                                    {
                                        "read aloud"
                                    }
                                    SuggestionAction::Present(_) => "reference",
                                    SuggestionAction::Presented(_) => "presented",
                                    SuggestionAction::OpenBible(_) => "translation",
                                    SuggestionAction::GoToSlide { .. } => "lyrics",
                                };
                                ui.label(
                                    egui::RichText::new(format!("{}% · {kind}", s.confidence))
                                        .size(11.0)
                                        .color(theme::TEXT_SECONDARY),
                                );
                            });
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("×").on_hover_text("Dismiss").clicked() {
                                remove = Some(s.id);
                            }
                            let label = match &s.action {
                                SuggestionAction::OpenBible(_) => "Switch",
                                SuggestionAction::Presented(_) => "Again",
                                SuggestionAction::GoToSlide { .. } => "Go",
                                _ => "Present",
                            };
                            if ui.button(label).clicked() {
                                run = Some(s.clone());
                            }
                        });
                    });
                });
            ui.add_space(4.0);
        }
        if let Some(mut s) = run {
            if matches!(s.action, SuggestionAction::Presented(_)) {
                // re-present: search the reference text itself
                if let Some((_, index)) = &self.smart.index {
                    if let Some(m) = index.search(&s.content, None) {
                        s.action = SuggestionAction::Present(m);
                    }
                }
            }
            self.run_suggestion(&s);
        }
        if let Some(id) = remove {
            if self.smart.pending.as_ref().is_some_and(|pending| {
                self.smart
                    .engine
                    .suggestions
                    .iter()
                    .any(|s| s.id == id && s.content == pending.scripture.reference)
            }) {
                self.drop_pending_scripture();
            }
            self.smart.engine.remove(id);
        }
        ui.add_space(8.0);
        if ui.small_button("Turn Off Smart Features").clicked() {
            self.smart.engine.settings.enabled = false;
            self.drop_pending_scripture();
        }
    }
}

fn update_entry(
    bibles: &mut [CatalogEntry],
    path: &std::path::Path,
    id: &str,
    bible: &canticle_model::Bible,
) {
    if let Some(entry) = bibles.iter_mut().find(|b| b.3 == path) {
        entry.0 = id.to_owned();
        entry.1 = bible.name.clone();
        entry.2 = bible.metadata.identifier.clone();
    }
}

fn new_words_text(chunk: &str, new_words: usize) -> String {
    let words: Vec<&str> = chunk.split_whitespace().collect();
    let start = words.len().saturating_sub(new_words);
    words[start..].join(" ")
}

fn pending_preview(ui: &mut egui::Ui, preview: &str) {
    if preview.is_empty() {
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt("pending_scripture_preview")
        .max_height(72.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(preview)
                    .size(12.5)
                    .color(theme::TEXT_SECONDARY),
            );
        });
}

fn bible_name(bible: &Option<(String, canticle_model::Bible)>) -> String {
    bible
        .as_ref()
        .map_or_else(String::new, |(_, b)| b.name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(reference: &str, confidence: u8) -> ScriptureMatch {
        ScriptureMatch {
            reference: reference.into(),
            book_id: "JHN".into(),
            chapter: 3,
            verse_start: 16,
            verse_end: 16,
            confidence,
            kind: MatchKind::Reference,
        }
    }

    #[test]
    fn chunker_sends_only_new_words_with_overlap() {
        let mut c = Chunker::default();
        assert_eq!(
            c.next("turn with me to").unwrap(),
            ("turn with me to".to_string(), 4)
        );
        let (chunk, new) = c.next("turn with me to john three sixteen").unwrap();
        assert_eq!(new, 3);
        assert_eq!(chunk, "turn with me to john three sixteen");
        assert!(c.next("turn with me to john three sixteen").is_none());
        c.fence();
        let (chunk, new) = c
            .next("turn with me to john three sixteen and we will")
            .unwrap();
        assert_eq!(new, 3);
        assert_eq!(chunk, "and we will");
        let long: String = (0..30).map(|i| format!("w{i} ")).collect();
        c = Chunker::default();
        c.next(&long);
        let (chunk, new) = c.next(&format!("{long} a b")).unwrap();
        assert_eq!(new, 2);
        assert_eq!(chunk.split_whitespace().count(), 2 + OVERLAP_WORDS);
    }

    #[test]
    fn ask_never_auto_presents_and_thresholds_follow_freeshow() {
        let now = Instant::now();
        let mut e = SmartEngine::default();
        assert!(!e.should_auto_present(&m("John 3:16", 99), now));
        e.settings.scripture = Confidence::High;
        assert!(e.should_auto_present(&m("John 3:16", 80), now));
        assert!(!e.should_auto_present(&m("John 3:16", 75), now));
        e.settings.scripture = Confidence::Medium;
        assert!(
            !e.should_auto_present(&m("John 3:16", 50), now),
            "never at 50% or less"
        );
        e.note_manual_output(now);
        assert!(
            e.should_auto_present(&m("John 3:16", 99), now),
            "not watching the output until a confirmed match goes live"
        );
        assert!(e.scripture_match(m("John 3:15", 99), now));
        e.note_confirmed_live();
        e.note_manual_output(now);
        assert!(!e.should_auto_present(&m("John 3:16", 99), now + Duration::from_secs(10)));
        assert!(e.should_auto_present(&m("John 3:16", 99), now + Duration::from_secs(31)));
    }

    #[test]
    fn suggestions_dedupe_expire_and_pill_times_out() {
        let now = Instant::now();
        let mut e = SmartEngine::default();
        assert!(!e.scripture_match(m("John 3:16", 70), now));
        assert!(!e.scripture_match(m("John 3:16", 72), now));
        assert_eq!(e.suggestions.len(), 1);
        assert_eq!(e.suggestions[0].confidence, 72);
        e.tick(now + Duration::from_secs(29));
        assert!(e.smart_action.is_some());
        e.tick(now + Duration::from_secs(31));
        assert!(e.smart_action.is_none());
        e.scripture_match(m("John 3:17", 70), now + SUGGESTION_MAX_AGE);
        assert_eq!(e.suggestions.len(), 1, "old suggestion expired");
        e.live_content = "John 3:17".into();
        assert!(!e.scripture_match(m("John 3:17", 99), now));
    }

    #[test]
    fn lyrics_suggestions_need_confidence_and_are_not_repeated() {
        let now = Instant::now();
        let mut e = SmartEngine::default();
        let lm = |c| LyricsMatch {
            show_id: "s".into(),
            slide_id: "v2".into(),
            show_name: "Amazing Grace".into(),
            group: "Verse 2".into(),
            confidence: c,
        };
        e.lyrics_match(lm(40), now);
        assert!(e.suggestions.is_empty());
        e.lyrics_match(lm(80), now);
        e.lyrics_match(lm(90), now);
        assert_eq!(e.suggestions.len(), 1);
        assert_eq!(e.suggestions[0].content, "Amazing Grace — Verse 2");
    }

    #[test]
    fn markup_is_stripped_for_display() {
        assert_eq!(
            strip_markup("For <i>God</i>  so\nloved"),
            "For God so loved"
        );
    }

    #[test]
    fn queue_keeps_operator_order_and_survives_dismissed_detections() {
        let now = Instant::now();
        let mut state = SmartState::default();
        state.engine.scripture_match(m("John 3:16", 98), now);
        state
            .engine
            .version_match("kjv".into(), "King James Version".into(), now);
        let scripture = state.engine.suggestions[1].id;
        let translation = state.engine.suggestions[0].id;

        state.enqueue(scripture);
        state.enqueue(scripture);
        state.enqueue(translation);
        state.engine.remove(scripture);
        assert_eq!(
            state.queue.iter().map(|s| s.id).collect::<Vec<_>>(),
            [scripture, translation]
        );
        assert_eq!(state.dequeue(scripture).unwrap().content, "John 3:16");
        assert!(state.dequeue(scripture).is_none());
        assert_eq!(state.queue[0].id, translation);
    }

    #[test]
    fn presenting_a_queued_verse_puts_it_on_air_and_removes_it() {
        use canticle_model::{Bible, BibleMetadata, Book, Chapter, Verse};

        let dir = std::env::temp_dir().join(format!("canticle-smart-queue-{}", std::process::id()));
        let mut app = CanticleApp::with_config(Some(&dir), false);
        app.bible = Some((
            "test-bible".into(),
            Bible {
                name: "Test Bible".into(),
                metadata: BibleMetadata::default(),
                books: vec![Book {
                    id: "JHN".into(),
                    number: 43,
                    name: "John".into(),
                    chapters: vec![Chapter {
                        number: 3,
                        verses: vec![Verse {
                            number: 16,
                            text: "For God so loved the world".into(),
                        }],
                    }],
                }],
            },
        ));
        app.smart
            .engine
            .scripture_match(m("John 3:16", 98), Instant::now());
        let id = app.smart.engine.suggestions[0].id;
        app.smart.enqueue(id);
        app.present_queued(id);

        assert!(app.smart.queue.is_empty());
        assert_eq!(app.smart.engine.live_content, "John 3:16");
        assert_eq!(app.outputs[0].text, "For God so loved the world\nJohn 3:16");
    }

    fn test_bible() -> canticle_model::Bible {
        use canticle_model::{Bible, BibleMetadata, Book, Chapter, Verse};
        Bible {
            name: "Test Bible".into(),
            metadata: BibleMetadata::default(),
            books: vec![Book {
                id: "JHN".into(),
                number: 43,
                name: "John".into(),
                chapters: vec![Chapter {
                    number: 3,
                    verses: vec![
                        Verse {
                            number: 16,
                            text: "For God so loved the world".into(),
                        },
                        Verse {
                            number: 17,
                            text: "For God sent not his Son to condemn the world".into(),
                        },
                    ],
                }],
            }],
        }
    }

    fn app_with_bible() -> CanticleApp {
        let dir = std::env::temp_dir().join(format!(
            "canticle-smart-pending-{}-{}",
            std::process::id(),
            super::super::uid()
        ));
        let mut app = CanticleApp::with_config(Some(&dir), false);
        let bible = test_bible();
        app.smart.index = Some((
            "test-bible".into(),
            std::sync::Arc::new(canticle_ai::scripture::ScriptureIndex::build(&bible)),
        ));
        app.bible = Some(("test-bible".into(), bible));
        app.smart.engine.settings.enabled = true;
        app.smart.engine.settings.scripture = Confidence::High;
        app
    }

    fn live_text(app: &CanticleApp) -> String {
        app.outputs
            .first()
            .map(|output| output.text.clone())
            .unwrap_or_default()
    }

    #[test]
    fn automatic_speech_and_llm_matches_wait_for_show() {
        let mut app = app_with_bible();
        app.outputs.push(super::super::OutputWindow::blank(
            egui::ViewportId::from_hash_of("pending-speech"),
        ));
        app.outputs[0].text = "Amazing grace".into();

        app.smart_hear("turn with me to john three sixteen");
        assert_eq!(live_text(&app), "Amazing grace");
        let pending = app.smart.pending.as_ref().expect("speech match waits");
        assert_eq!(pending.scripture.reference, "John 3:16");
        assert!(pending.preview.contains("For God so loved the world"));

        app.smart_llm_match(super::super::ai_chat::LlmMatch {
            kind: "scripture".into(),
            content: "John 3:17".into(),
            confidence: 98,
        });
        assert_eq!(live_text(&app), "Amazing grace");
        let pending = app.smart.pending.as_ref().expect("newer match replaces");
        assert_eq!(pending.scripture.reference, "John 3:17");

        app.drop_pending_scripture();
        assert!(app.smart.pending.is_none());
        assert_eq!(live_text(&app), "Amazing grace");

        app.smart_hear("john three sixteen");
        app.show_pending_scripture();
        assert!(app.smart.pending.is_none());
        assert_eq!(live_text(&app), "For God so loved the world\nJohn 3:16");
    }

    #[test]
    fn a_build_overtaken_by_another_bible_cannot_become_the_index() {
        let mut app = app_with_bible();
        let (id, bible) = app.bible.clone().unwrap();
        let (tx, rx) = mpsc::channel();
        app.smart.index = None;
        app.smart.building = Some((id.clone(), rx));

        // Another file with the same id is chosen while the first is still indexing.
        app.set_bible("other.fsb".into(), None, (id, bible.clone()));

        assert!(tx.send(ScriptureIndex::build(&bible)).is_err());
        assert!(app.smart.index.is_none());
    }

    fn write_test_bible(app: &CanticleApp, id: &str) -> std::path::PathBuf {
        let dir = app.paths.as_ref().unwrap().data_dir.join("Bibles");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{id}.fsb"));
        let mut bible = test_bible();
        bible.name = id.into();
        std::fs::write(&path, serde_json::json!([id, bible]).to_string()).unwrap();
        path
    }

    fn tick_until(app: &mut CanticleApp, done: impl Fn(&CanticleApp) -> bool) {
        let ctx = egui::Context::default();
        for _ in 0..500 {
            app.bible_file_tick(&ctx);
            app.smart_tick(&ctx);
            if done(app) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the Bible was not read");
    }

    #[test]
    fn switching_translation_reads_no_bible_on_the_ui_thread() {
        let mut app = app_with_bible();
        app.outputs.push(super::super::OutputWindow::blank(
            egui::ViewportId::from_hash_of("switching"),
        ));
        write_test_bible(&app, "first");
        let second = write_test_bible(&app, "second");

        app.smart_tick(&egui::Context::default());
        assert!(app.smart.bibles.is_empty(), "the catalog is not read here");
        tick_until(&mut app, |app| app.smart.bibles.len() == 2);

        app.smart_hear("john three sixteen");
        app.smart_open_bible("second");
        assert_eq!(app.bible.as_ref().unwrap().0, "test-bible", "not read here");
        // A card raised before the switch cannot send the translation being left.
        app.show_pending_scripture();
        assert!(app.smart.pending.is_some());
        assert_eq!(live_text(&app), "");

        tick_until(&mut app, |app| app.bible.as_ref().unwrap().0 == "second");
        assert!(app.smart.pending.is_none());
        assert_eq!(app.smart.bibles.len(), 2);
        assert!(app.smart.cataloging.is_none() && app.smart.bibles_scanned);
        app.smart_tick(&egui::Context::default());
        assert!(
            app.smart.cataloging.is_none(),
            "same files, so the catalog stands"
        );

        // A new file is picked up at the next switch, still off the UI thread.
        write_test_bible(&app, "third");
        app.pick_local_bible(second);
        tick_until(&mut app, |app| app.smart.bibles.len() == 3);
    }

    /// The active Bible's file has changed and cannot be read again.
    fn break_bible_file(app: &mut CanticleApp) {
        let id = app.bible.as_ref().unwrap().0.clone();
        let stamp = super::super::bible_import::file_stamp("Cargo.toml".as_ref());
        app.bible_file = Some(super::super::bible_import::BibleFile::new(
            id,
            "gone.fsb".into(),
            stamp,
        ));
    }

    #[test]
    fn a_verse_that_could_not_be_sent_keeps_its_card() {
        let mut app = app_with_bible();
        app.outputs.push(super::super::OutputWindow::blank(
            egui::ViewportId::from_hash_of("refused"),
        ));
        app.smart_hear("john three sixteen");
        break_bible_file(&mut app);
        assert!(app.smart.pending.is_some());

        app.show_pending_scripture();

        assert!(app.smart.pending.is_some());
        assert_eq!(live_text(&app), "");
        assert!(app
            .smart
            .engine
            .suggestions
            .iter()
            .all(|s| !matches!(s.action, SuggestionAction::Presented(_))));
    }

    #[test]
    fn a_refused_automatic_verse_is_not_marked_presented() {
        let mut app = app_with_bible();
        app.smart.engine.settings.scripture_live = ScriptureLive::Automatic;
        break_bible_file(&mut app);
        let found = m("John 3:16", 99);
        app.smart
            .engine
            .scripture_match(found.clone(), Instant::now());

        app.take_automatic_scripture(&found);

        assert!(matches!(
            app.smart.engine.suggestions[0].action,
            SuggestionAction::Present(_)
        ));
    }

    #[test]
    fn operator_present_and_clear_drop_a_stale_pending_verse() {
        let mut app = app_with_bible();
        app.outputs.push(super::super::OutputWindow::blank(
            egui::ViewportId::from_hash_of("pending-clear"),
        ));
        app.smart_hear("john three sixteen");
        assert!(app.smart.pending.is_some());

        let verse = ScriptureMatch {
            verse_start: 17,
            verse_end: 17,
            ..m("John 3:17", 99)
        };
        app.present_scripture(&verse);
        assert!(app.smart.pending.is_none());
        assert_eq!(
            live_text(&app),
            "For God sent not his Son to condemn the world\nJohn 3:17"
        );

        app.smart.engine.settings.scripture = Confidence::High;
        app.smart.engine.live_content.clear();
        app.smart_hear("john three sixteen");
        assert!(app.smart.pending.is_some());
        app.drop_pending_scripture();
        assert!(app.smart.pending.is_none());
        assert_eq!(
            live_text(&app),
            "For God sent not his Son to condemn the world\nJohn 3:17"
        );
    }

    #[test]
    fn missing_scripture_live_defaults_to_confirm() {
        let loaded: SmartSettings = serde_json::from_str(r#"{"enabled":true,"scripture":"high"}"#)
            .expect("legacy smart settings");
        assert_eq!(loaded.scripture_live, ScriptureLive::Confirm);
        assert_eq!(
            SmartSettings::default().scripture_live,
            ScriptureLive::Confirm
        );
    }

    #[test]
    fn show_automatically_puts_speech_and_llm_matches_on_screen() {
        let mut app = app_with_bible();
        app.smart.engine.settings.scripture_live = ScriptureLive::Automatic;
        app.outputs.push(super::super::OutputWindow::blank(
            egui::ViewportId::from_hash_of("auto-speech"),
        ));
        app.outputs[0].text = "Amazing grace".into();

        app.smart_hear("turn with me to john three sixteen");
        assert!(app.smart.pending.is_none());
        assert_eq!(live_text(&app), "For God so loved the world\nJohn 3:16");

        app.smart.engine.live_content.clear();
        app.smart_llm_match(super::super::ai_chat::LlmMatch {
            kind: "scripture".into(),
            content: "John 3:17".into(),
            confidence: 98,
        });
        assert!(app.smart.pending.is_none());
        assert_eq!(
            live_text(&app),
            "For God sent not his Son to condemn the world\nJohn 3:17"
        );
    }

    #[test]
    fn switching_to_automatic_does_not_show_a_pending_verse() {
        let mut app = app_with_bible();
        app.outputs.push(super::super::OutputWindow::blank(
            egui::ViewportId::from_hash_of("switch-auto"),
        ));
        app.outputs[0].text = "Amazing grace".into();
        app.smart_hear("john three sixteen");
        assert!(app.smart.pending.is_some());
        assert_eq!(live_text(&app), "Amazing grace");

        app.smart.engine.settings.scripture_live = ScriptureLive::Automatic;
        assert!(app.smart.pending.is_some());
        assert_eq!(live_text(&app), "Amazing grace");

        app.smart_hear("and we will");
        assert!(app.smart.pending.is_some());
        assert_eq!(live_text(&app), "Amazing grace");
        assert!(
            app.smart
                .engine
                .suggestions
                .iter()
                .any(|s| s.content == "John 3:16"
                    && matches!(s.action, SuggestionAction::Present(_))),
            "overlap must not mark the pending verse Presented"
        );

        app.smart_llm_match(super::super::ai_chat::LlmMatch {
            kind: "scripture".into(),
            content: "John 3:16".into(),
            confidence: 99,
        });
        assert!(app.smart.pending.is_some());
        assert_eq!(live_text(&app), "Amazing grace");
    }

    #[test]
    fn scripture_live_setting_round_trips() {
        let dir = std::env::temp_dir().join(format!(
            "canticle-smart-live-{}-{}",
            std::process::id(),
            super::super::uid()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut state = SmartState::load(&dir);
        assert_eq!(state.engine.settings.scripture_live, ScriptureLive::Confirm);
        state.engine.settings.enabled = true;
        state.engine.settings.scripture_live = ScriptureLive::Automatic;
        state.save_if_changed(Some(&dir));
        let loaded = SmartState::load(&dir);
        assert_eq!(
            loaded.engine.settings.scripture_live,
            ScriptureLive::Automatic
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn presenter_without_settings_cannot_open_the_scripture_live_menu() {
        let mut app = app_with_bible();
        app.set_app_mode(super::super::app_mode::AppMode::Presenter);
        app.volunteer_parts.settings = false;
        app.enforce_app_mode();
        app.open_smart_setup();
        assert!(!app.show_settings);
        app.volunteer_parts.settings = true;
        app.open_settings(SettingsTab::Smart);
        assert!(app.show_settings && app.settings_tab == SettingsTab::Smart);
    }

    #[test]
    fn dismiss_or_clear_does_not_reoffer_from_overlapped_words() {
        let mut app = app_with_bible();
        app.outputs.push(super::super::OutputWindow::blank(
            egui::ViewportId::from_hash_of("overlap-drop"),
        ));
        app.smart_hear("turn with me to john three sixteen");
        assert_eq!(
            app.smart.pending.as_ref().unwrap().scripture.reference,
            "John 3:16"
        );
        app.drop_pending_scripture();
        app.smart_hear("and we will");
        assert!(
            app.smart.pending.is_none(),
            "overlap must not bring the dismissed verse back"
        );

        app.smart_hear("john three sixteen");
        assert_eq!(
            app.smart.pending.as_ref().unwrap().scripture.reference,
            "John 3:16",
            "a new mention later still offers the verse"
        );
        app.clear_everything();
        app.smart_hear("pray");
        assert!(
            app.smart.pending.is_none(),
            "Clear All must not re-offer from overlapped words"
        );
    }

    #[test]
    fn late_ai_detection_cannot_raise_a_card_after_dismiss() {
        let mut app = app_with_bible();
        app.smart_hear("john three sixteen");
        assert!(app.smart.pending.is_some());
        app.ai_chat
            .set_found_for_test(super::super::ai_chat::LlmMatch {
                kind: "scripture".into(),
                content: "John 3:17".into(),
                confidence: 98,
            });
        app.drop_pending_scripture();
        if let Some(found) = app.llm_poll() {
            app.smart_llm_match(found);
        }
        assert!(app.smart.pending.is_none());
    }

    #[test]
    fn turning_smart_off_and_switching_bibles_drop_the_pending_card() {
        let mut app = app_with_bible();
        app.smart_hear("john three sixteen");
        assert!(app.smart.pending.is_some());
        app.smart.engine.settings.enabled = false;
        app.drop_pending_scripture();
        assert!(app.smart.pending.is_none());

        app.smart.engine.settings.enabled = true;
        app.smart.engine.settings.scripture = Confidence::High;
        app.smart_hear("john three seventeen");
        assert!(app.smart.pending.is_some());
        let mut other = test_bible();
        other.books[0].chapters[0].verses[1].text =
            "A different translation of verse seventeen".into();
        app.bible = Some(("other-bible".into(), other));
        app.drop_pending_scripture();
        assert!(app.smart.pending.is_none());
    }

    #[test]
    fn pending_scripture_expires_after_five_minutes() {
        let mut app = app_with_bible();
        app.smart_hear("john three sixteen");
        let pending = app.smart.pending.as_mut().unwrap();
        pending.at = Instant::now() - SUGGESTION_MAX_AGE;
        app.expire_pending_scripture(Instant::now());
        assert!(app.smart.pending.is_none());
    }

    #[test]
    fn cleared_or_dismissed_verse_does_not_return_from_overlap() {
        for automatic in [false, true] {
            let mut app = app_with_bible();
            if automatic {
                app.smart.engine.settings.scripture_live = ScriptureLive::Automatic;
            }
            app.outputs.push(super::super::OutputWindow::blank(
                egui::ViewportId::from_hash_of(if automatic {
                    "clear-auto"
                } else {
                    "clear-confirm"
                }),
            ));
            app.smart_hear("turn with me to john three sixteen");
            if automatic {
                assert_eq!(live_text(&app), "For God so loved the world\nJohn 3:16");
            } else {
                app.show_pending_scripture();
            }
            app.clear_outputs(super::super::ClearLayer::Text);
            app.outputs[0].text = "cleared".into();
            app.smart_hear("and we will");
            if automatic {
                assert_eq!(live_text(&app), "cleared");
            } else {
                assert!(app.smart.pending.is_none());
            }
        }

        let mut app = app_with_bible();
        app.outputs.push(super::super::OutputWindow::blank(
            egui::ViewportId::from_hash_of("clear-layers"),
        ));
        app.smart_hear("john three sixteen");
        app.show_pending_scripture();
        app.clear_outputs(super::super::ClearLayer::Background);
        app.clear_outputs(super::super::ClearLayer::Effect);
        app.smart_hear("and we will");
        assert!(app.smart.pending.is_none());
        assert_eq!(app.smart.engine.live_content, "John 3:16");

        app.smart.engine.live_content.clear();
        app.smart_hear("john three sixteen");
        assert!(app.smart.pending.is_some());
        app.drop_pending_scripture();
        app.smart_hear("one two three four five six seven eight nine ten");
        assert!(
            app.smart.pending.is_none(),
            "a 10-word segment after Dismiss must not reuse fenced words"
        );

        app.smart_hear("john three sixteen");
        assert_eq!(
            app.smart.pending.as_ref().unwrap().scripture.reference,
            "John 3:16"
        );
        app.drop_pending_scripture();
        app.smart_hear("turn again to john");
        app.smart_hear("three sixteen");
        assert_eq!(
            app.smart.pending.as_ref().unwrap().scripture.reference,
            "John 3:16"
        );
    }

    #[test]
    fn references_still_continue_when_no_card_was_dropped() {
        for automatic in [false, true] {
            let mut app = app_with_bible();
            if automatic {
                app.smart.engine.settings.scripture_live = ScriptureLive::Automatic;
            }
            app.outputs.push(super::super::OutputWindow::blank(
                egui::ViewportId::from_hash_of(("range", automatic)),
            ));
            app.smart_hear("john three sixteen");
            if !automatic {
                app.show_pending_scripture();
            }
            app.smart_hear("through seventeen");
            if !automatic {
                app.show_pending_scripture();
            }
            assert!(
                live_text(&app).ends_with("John 3:16-17"),
                "{}",
                live_text(&app)
            );
        }

        let mut app = app_with_bible();
        app.smart_hear("turn with me to john three");
        assert!(app.smart.pending.is_none());
        app.drop_pending_after_manual_live();
        app.smart_hear("sixteen");
        assert_eq!(
            app.smart.pending.as_ref().unwrap().scripture.reference,
            "John 3:16"
        );
    }
}

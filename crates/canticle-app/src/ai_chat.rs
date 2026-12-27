//! Smart chat, generated presentation items, and the speech-to-text LLM fallback.

use std::{
    collections::HashMap,
    path::Path,
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{ensure, Context};
use canticle_ai::llm::{self, LlmError, Provider, Request};
use canticle_model::{Item, ItemType, LayoutCursor, Line, Overlay, Slide, SlideData};
use eframe::egui;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{screens::ScreenConfig, theme, uid, CanticleApp, EditboxCanvas};
use crate::secret_store::Persistence;

const SETTINGS_FILE: &str = "proworship-ai.json";
const OLLAMA_URL: &str = "http://localhost:11434";
const MIN_NEW_WORDS: usize = 15;
const PROVIDERS: [Provider; 5] = [
    Provider::OpenAI,
    Provider::Anthropic,
    Provider::Xai,
    Provider::Google,
    Provider::Ollama,
];

/// Keychain account / stable id for a provider.
#[cfg(not(test))]
fn provider_name(provider: Provider) -> &'static str {
    match provider {
        Provider::Anthropic => "Anthropic",
        Provider::OpenAI => "OpenAI",
        Provider::Xai => "xAI",
        Provider::Google => "Google",
        Provider::Ollama => "Ollama",
    }
}

/// Label shown in Settings › Smart › AI Provider.
fn provider_label(provider: Provider) -> &'static str {
    match provider {
        Provider::OpenAI => "ChatGPT (OpenAI)",
        Provider::Anthropic => "Claude (Anthropic)",
        Provider::Xai => "Grok (xAI)",
        Provider::Google => "Gemini (Google)",
        Provider::Ollama => "Ollama (local)",
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LlmMatch {
    #[serde(rename = "type")]
    pub kind: String,
    pub content: String,
    pub confidence: u8,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct AiSettings {
    provider: Option<Provider>,
    model: String,
    ollama_url: String,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            provider: None,
            model: String::new(),
            ollama_url: OLLAMA_URL.into(),
        }
    }
}

impl AiSettings {
    fn connection(&self) -> Option<Connection> {
        let provider = self.provider?;
        let base_url = (provider == Provider::Ollama)
            .then(|| self.ollama_url.trim().trim_end_matches('/'))
            .filter(|url| !url.is_empty())
            .map(str::to_owned);
        Some(Connection { provider, base_url })
    }
}

#[derive(Clone, PartialEq)]
struct Connection {
    provider: Provider,
    base_url: Option<String>,
}

impl Connection {
    fn key(&self, store: &KeyStore) -> Result<String, LlmError> {
        if self.provider == Provider::Ollama {
            return Ok(String::new());
        }
        store
            .get(self.provider)?
            .ok_or_else(|| local_error("Save an API key in Settings → Smart."))
    }
}

/// Keychain / credential-store service holding the provider API keys.
#[cfg(not(test))]
const KEY_SERVICE: &str = "ProWorship AI";

// Use distinct generic passwords so switching providers preserves their own credentials.
// Unit tests use a process-local store.
#[derive(Clone)]
#[cfg_attr(not(test), derive(Default))]
enum KeyStore {
    #[cfg(not(test))]
    #[default]
    Keychain,
    #[cfg(test)]
    Memory(std::sync::Arc<std::sync::Mutex<Vec<(Provider, String)>>>),
}

#[cfg(test)]
impl Default for KeyStore {
    fn default() -> Self {
        Self::Memory(Default::default())
    }
}

impl KeyStore {
    fn get(&self, provider: Provider) -> Result<Option<String>, LlmError> {
        match self {
            #[cfg(not(test))]
            Self::Keychain => match crate::secret_store::get(KEY_SERVICE, provider_name(provider))
                .map_err(|error| local_error(error.to_string()))?
            {
                Some(bytes) => String::from_utf8(bytes)
                    .map(Some)
                    .map_err(|_| local_error("The saved API key is not valid UTF-8.")),
                None => Ok(None),
            },
            #[cfg(test)]
            Self::Memory(keys) => Ok(keys
                .lock()
                .map_err(|_| local_error("API key store unavailable."))?
                .iter()
                .find(|(entry, _)| *entry == provider)
                .map(|(_, key)| key.clone())),
        }
    }

    /// Saves or removes a key. `SessionOnly` when the credential store is unavailable.
    fn set(&self, provider: Provider, key: Option<&str>) -> Result<Persistence, LlmError> {
        match self {
            #[cfg(not(test))]
            Self::Keychain => {
                use crate::secret_store;
                let account = provider_name(provider);
                match key {
                    Some(key) => secret_store::set(KEY_SERVICE, account, key.as_bytes()),
                    None => secret_store::delete(KEY_SERVICE, account),
                }
                .map_err(|error| local_error(error.to_string()))
            }
            #[cfg(test)]
            Self::Memory(keys) => {
                let mut keys = keys
                    .lock()
                    .map_err(|_| local_error("API key store unavailable."))?;
                keys.retain(|(entry, _)| *entry != provider);
                if let Some(key) = key {
                    keys.push((provider, key.into()));
                }
                Ok(Persistence::Saved)
            }
        }
    }
}

/// What Settings says after a key is saved or removed.
fn key_change_status(saving: bool, persistence: Persistence) -> String {
    match (saving, persistence) {
        (true, Persistence::Saved) => format!(
            "API key saved to {}.",
            crate::secret_store::CREDENTIAL_STORE_NAME
        ),
        (false, Persistence::Saved) => "API key removed.".into(),
        (true, Persistence::SessionOnly) => format!(
            "API key kept for this session only. {}",
            crate::secret_store::CREDENTIAL_STORE_NEEDED
        ),
        (false, Persistence::SessionOnly) => format!(
            "API key removed for this session. {} was unavailable, so a key saved there may return next launch. {}",
            crate::secret_store::CREDENTIAL_STORE_NAME,
            crate::secret_store::CREDENTIAL_STORE_NEEDED
        ),
    }
}

#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum ActionKind {
    ApplyToSlide,
    CreateSlide,
    CreateTemplate,
    CreateOverlay,
    CreateOutput,
}

impl ActionKind {
    fn label(self) -> &'static str {
        match self {
            Self::ApplyToSlide => "Apply to slide",
            Self::CreateSlide => "New slide",
            Self::CreateTemplate => "New theme",
            Self::CreateOverlay => "New prop",
            Self::CreateOutput => "New screen",
        }
    }
}

#[derive(Deserialize)]
struct GeneratedItem {
    #[serde(rename = "type")]
    item_type: Option<ItemType>,
    style: Option<String>,
    align: Option<String>,
    #[serde(rename = "textFit")]
    text_fit: Option<String>,
    lines: Option<Vec<Line>>,
}

impl From<GeneratedItem> for Item {
    fn from(item: GeneratedItem) -> Self {
        Self {
            style: normalize_item_style(item.style.as_deref().unwrap_or_default()),
            align: Some(item.align.unwrap_or_default()),
            lines: Some(item.lines.unwrap_or_default()),
            text_fit: item
                .text_fit
                .filter(|fit| matches!(fit.as_str(), "shrinkToFit" | "none")),
            item_type: item.item_type,
            ..Self::default()
        }
    }
}

fn normalize_item_style(style: &str) -> String {
    use canticle_styles::BoxStyle;

    let mut geometry = BoxStyle::default();
    let mut dimensions = [[None; 2]; 2];
    let mut has_transform = false;
    for declaration in style.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let Some((property, value)) = declaration.split_once(':') else {
            continue;
        };
        let value = value.trim();
        let (axis, attribute) = match property.trim() {
            "left" => (0, 0),
            "width" => (0, 1),
            "top" => (1, 0),
            "height" => (1, 1),
            property => {
                has_transform |= property == "transform" && !value.is_empty();
                geometry.extra.push(declaration.to_owned());
                continue;
            }
        };
        let number = value.trim_end_matches("px").trim_end_matches('%').trim();
        dimensions[axis][attribute] = number
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| (v, value.ends_with('%')));
    }
    let axis_geometry = |axis: usize, canvas: f64, default_size: f64| {
        let [offset, size] = dimensions[axis];
        let length = size.map_or(default_size, |(n, percent)| {
            if percent {
                (canvas * n / 100.0).round()
            } else {
                n
            }
        });
        let centered = ((canvas - length) / 2.0).round();
        let start = match offset {
            Some((50.0, true)) if size.is_some() && !has_transform => centered,
            Some((n, true)) => (canvas * n / 100.0).round(),
            Some((n, false)) => n,
            None => centered,
        };
        (start, length)
    };
    (geometry.left, geometry.width) = axis_geometry(0, 1920.0, 1720.0);
    (geometry.top, geometry.height) = axis_geometry(1, 1080.0, 880.0);
    geometry.to_style_string()
}

#[derive(Clone)]
struct ChatAction {
    kind: ActionKind,
    name: Option<String>,
    color: Option<String>,
    items: Vec<Item>,
}

#[derive(Deserialize)]
struct RawAction {
    #[serde(rename = "type")]
    kind: ActionKind,
    data: RawActionData,
}

#[derive(Default, Deserialize)]
struct RawActionData {
    name: Option<String>,
    color: Option<String>,
    items: Option<Vec<GeneratedItem>>,
}

impl RawAction {
    fn into_action(self) -> ChatAction {
        ChatAction {
            kind: self.kind,
            name: self.data.name.filter(|name| !name.trim().is_empty()),
            color: self.data.color.filter(|color| !color.is_empty()),
            items: self
                .data
                .items
                .unwrap_or_default()
                .into_iter()
                .map(Item::from)
                .collect(),
        }
    }
}

struct ChatMessage {
    content: String,
    role: ChatRole,
}

enum ChatRole {
    User,
    Assistant {
        action: Option<ChatAction>,
        applied: bool,
    },
}

impl ChatMessage {
    fn parse(response: &str) -> Result<Self, LlmError> {
        let value: Value = serde_json::from_str(response)
            .map_err(|_| local_error("The model returned invalid chat JSON."))?;
        let action = value
            .get("action")
            .filter(|v| !v.is_null())
            .map(|v| {
                let raw: RawAction = serde_json::from_value(v.clone()).map_err(|_| {
                    local_error("The model returned an invalid presentation action.")
                })?;
                Ok(raw.into_action())
            })
            .transpose()?;
        let action = match action {
            Some(action) => Some(action),
            None => {
                let items: Option<Vec<GeneratedItem>> =
                    serde_json::from_value(value["items"].clone())
                        .map_err(|_| local_error("The model returned invalid slide items."))?;
                items.filter(|items| !items.is_empty()).map(|items| {
                    RawAction {
                        kind: ActionKind::ApplyToSlide,
                        data: RawActionData {
                            items: Some(items),
                            ..Default::default()
                        },
                    }
                    .into_action()
                })
            }
        };
        let mut content = ["content", "text", "response"]
            .iter()
            .find_map(|key| value[key].as_str().map(str::trim).filter(|s| !s.is_empty()))
            .unwrap_or_default();
        let start = content.len().saturating_sub("content".len());
        if content
            .get(start..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case("content"))
        {
            content = content[..start].trim_end();
        }
        let content = if content.is_empty() {
            action
                .as_ref()
                .map_or("Incorrect response format received. Try again!", |action| {
                    if action.kind == ActionKind::ApplyToSlide {
                        "Apply changes to the slide?"
                    } else {
                        action.kind.label()
                    }
                })
        } else {
            content
        };
        Ok(Self {
            content: content.to_owned(),
            role: ChatRole::Assistant {
                action,
                applied: false,
            },
        })
    }

    fn request_turn(&self) -> (String, String) {
        match &self.role {
            ChatRole::User => ("user".into(), self.content.clone()),
            ChatRole::Assistant { action, .. } => {
                let content = match action {
                    Some(action) if !action.items.is_empty() => {
                        json!({"content": self.content, "items": action.items}).to_string()
                    }
                    _ => self.content.clone(),
                };
                ("assistant".into(), content)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum ChatTarget {
    General,
    Slide { show_id: String, slide_id: String },
}

#[derive(Default)]
struct ChatSession {
    messages: Vec<ChatMessage>,
    draft: String,
    error: Option<String>,
}

enum Destination {
    Chat(ChatTarget),
    Detection,
    Sermon,
    Lyrics,
    Discard,
}

struct Completion {
    to: Destination,
    response: Job<String>,
}

struct ModelList {
    connection: Connection,
    response: Job<Vec<String>>,
}

struct KeyChange {
    provider: Provider,
    saving: bool,
    response: Job<Persistence>,
}

type Job<T> = Receiver<Result<T, LlmError>>;

fn local_error(message: impl Into<String>) -> LlmError {
    LlmError {
        message: message.into(),
        retry_after: None,
    }
}

fn background<T: Send + 'static>(
    ctx: Option<egui::Context>,
    work: impl FnOnce() -> Result<T, LlmError> + Send + 'static,
) -> Job<T> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(work());
        if let Some(ctx) = ctx {
            ctx.request_repaint();
        }
    });
    rx
}

fn poll<T>(job: &Job<T>) -> Option<Result<T, LlmError>> {
    match job.try_recv() {
        Ok(result) => Some(result),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => {
            Some(Err(local_error("The AI worker stopped unexpectedly.")))
        }
    }
}

fn error_text(error: &LlmError) -> String {
    match error.retry_after {
        Some(seconds) => format!("{} Try again in {seconds} seconds.", error.message),
        None => error.message.clone(),
    }
}

#[derive(Default)]
pub struct AiChat {
    settings: AiSettings,
    saved_settings: AiSettings,
    config_error: Option<String>,
    keys: KeyStore,
    key_draft: String,
    key_change: Option<KeyChange>,
    key_status: Option<String>,
    model_list: Option<ModelList>,
    model_list_attempted: Option<Connection>,
    models: Vec<String>,
    model_error: Option<String>,
    slide_mode: bool,
    sessions: HashMap<ChatTarget, ChatSession>,
    completion: Option<Completion>,
    accumulated_new_words: usize,
    found: Option<LlmMatch>,
    detection_error: Option<String>,
    retry_until: Option<Instant>,
    ctx: Option<egui::Context>,
    /// Reply to the last sermon-notes request, taken by the sermon builder.
    sermon_reply: Option<Result<String, String>>,
    /// Reply to the last multi-language lyrics draft, taken by the song languages window.
    lyrics_reply: Option<Result<String, String>>,
    /// Apply-to-slide waiting for overwrite confirmation.
    pending_apply: Option<PendingApply>,
    confirmed_apply: bool,
}

struct PendingApply {
    target: ChatTarget,
    index: usize,
    action: ChatAction,
    before: String,
    after: String,
}

impl AiChat {
    /// The saved API key for `provider` (empty when none), for features such as artwork
    /// generation that use the same accounts as the assistant.
    pub(super) fn api_key(&self, provider: Provider) -> Result<String, String> {
        self.keys
            .get(provider)
            .map(Option::unwrap_or_default)
            .map_err(|e| e.message)
    }

    /// Ask the configured provider to split sermon notes into slides.
    pub(super) fn request_sermon(&mut self, notes: &str) -> Result<(), String> {
        if self.settings.provider.is_none() {
            return Err("Choose an AI provider in Settings › Smart › AI Provider first.".into());
        }
        if let Some(wait) = self.retry_wait() {
            return Err(format!(
                "The AI provider asked us to wait {} s.",
                wait.as_secs().max(1)
            ));
        }
        if !self.available() {
            return Err("The AI provider is busy. Try again in a moment.".into());
        }
        self.sermon_reply = None;
        self.request(
            Destination::Sermon,
            Request {
                system_prompt: Some(canticle_ai::sermon::SYSTEM_PROMPT.into()),
                prompt: notes.to_owned(),
                temperature: Some(0.0),
                max_tokens: Some(16_000),
                ..Request::default()
            },
            canticle_ai::sermon::RESPONSE_SCHEMA,
        );
        Ok(())
    }

    /// Ask the configured provider to draft a translation or transliteration of lyrics.
    pub(super) fn request_lyrics_draft(&mut self, prompt: String) -> Result<(), String> {
        if self.settings.provider.is_none() {
            return Err("Choose an AI provider in Settings › Smart › AI Provider first.".into());
        }
        if let Some(wait) = self.retry_wait() {
            return Err(format!(
                "The AI provider asked us to wait {} s.",
                wait.as_secs().max(1)
            ));
        }
        if !self.available() {
            return Err("The AI provider is busy. Try again in a moment.".into());
        }
        self.lyrics_reply = None;
        self.request(
            Destination::Lyrics,
            Request {
                system_prompt: Some(canticle_ai::lyrics_translate::SYSTEM_PROMPT.into()),
                prompt,
                temperature: Some(0.2),
                max_tokens: Some(8_000),
                ..Request::default()
            },
            canticle_ai::lyrics_translate::RESPONSE_SCHEMA,
        );
        Ok(())
    }

    pub(super) fn lyrics_pending(&self) -> bool {
        matches!(self.completion.as_ref(), Some(job) if matches!(job.to, Destination::Lyrics))
    }

    pub(super) fn take_lyrics_reply(&mut self) -> Option<Result<String, String>> {
        self.lyrics_reply.take()
    }

    pub(super) fn sermon_pending(&self) -> bool {
        matches!(self.completion.as_ref(), Some(job) if matches!(job.to, Destination::Sermon))
    }

    pub(super) fn take_sermon_reply(&mut self) -> Option<Result<String, String>> {
        self.sermon_reply.take()
    }

    pub fn load(config_dir: &Path) -> Self {
        let (settings, config_error) =
            canticle_store::load_with_backup::<AiSettings>(&config_dir.join(SETTINGS_FILE));
        let settings = settings.unwrap_or_default();
        Self {
            saved_settings: settings.clone(),
            settings,
            config_error,
            ..Self::default()
        }
    }

    /// Reload saved AI settings without dropping conversations or drafts.
    pub fn reload_persisted(&mut self, config_dir: &Path) {
        let (settings, config_error) =
            canticle_store::load_with_backup::<AiSettings>(&config_dir.join(SETTINGS_FILE));
        let settings = settings.unwrap_or_default();
        self.saved_settings = settings.clone();
        self.settings = settings;
        self.config_error = config_error;
    }

    fn save_settings(&mut self, config_dir: &Path) {
        if self.settings == self.saved_settings {
            return;
        }
        let result = canticle_store::save_prefs(&config_dir.join(SETTINGS_FILE), &self.settings);
        match result {
            Ok(()) => {
                self.saved_settings = self.settings.clone();
                self.config_error = None;
            }
            Err(error) => {
                self.config_error = Some(format!("Could not save AI settings: {error}"));
            }
        }
    }

    fn settings_changed(&mut self, before: &AiSettings) {
        if self.settings.connection() != before.connection() {
            self.reset_model_list();
        }
        if self.settings.provider != before.provider {
            self.key_draft.clear();
            self.key_status = None;
        }
        if self.settings != *before {
            self.reset_completion_state();
        }
    }

    fn reset_model_list(&mut self) {
        self.models.clear();
        self.model_error = None;
        self.model_list_attempted = None;
    }

    fn reset_completion_state(&mut self) {
        if let Some(job) = &mut self.completion {
            job.to = Destination::Discard;
        }
        self.accumulated_new_words = 0;
        self.found = None;
        self.detection_error = None;
        self.retry_until = None;
    }

    /// Drop an in-flight speech detection and any unused match, so a late reply
    /// cannot raise a new scripture card after the operator dismissed or cleared.
    pub(super) fn discard_detection(&mut self) {
        if let Some(job) = &mut self.completion {
            if matches!(job.to, Destination::Detection) {
                job.to = Destination::Discard;
            }
        }
        self.found = None;
    }

    #[cfg(test)]
    pub(super) fn set_found_for_test(&mut self, found: LlmMatch) {
        self.found = Some(found);
    }

    fn fetch_models(&mut self, force: bool) {
        let Some(connection) = self.settings.connection() else {
            return;
        };
        if self.model_list.is_some()
            || self.key_change.is_some()
            || (!force && self.model_list_attempted.as_ref() == Some(&connection))
        {
            return;
        }
        self.model_error = None;
        self.model_list_attempted = Some(connection.clone());
        let request = connection.clone();
        let keys = self.keys.clone();
        let response = background(self.ctx.clone(), move || {
            let key = request.key(&keys)?;
            llm::list_models(request.provider, &key, request.base_url.as_deref())
        });
        self.model_list = Some(ModelList {
            connection,
            response,
        });
    }

    fn change_key(&mut self, provider: Provider, key: Option<String>) {
        if self.key_change.is_some() {
            return;
        }
        let keys = self.keys.clone();
        let saving = key.is_some();
        self.key_status = None;
        let response = background(self.ctx.clone(), move || keys.set(provider, key.as_deref()));
        self.key_change = Some(KeyChange {
            provider,
            saving,
            response,
        });
    }

    fn retry_wait(&self) -> Option<Duration> {
        self.retry_until
            .and_then(|until| until.checked_duration_since(Instant::now()))
            .filter(|wait| !wait.is_zero())
    }

    fn available(&self) -> bool {
        self.settings.provider.is_some()
            && self.completion.is_none()
            && self.retry_wait().is_none()
            && self.key_change.is_none()
    }

    fn request(&mut self, to: Destination, mut request: Request, schema: &'static str) {
        let Some(connection) = self.settings.connection() else {
            return;
        };
        let keys = self.keys.clone();
        let model = self.settings.model.trim().to_owned();
        let response = background(self.ctx.clone(), move || {
            let key = connection.key(&keys)?;
            request.json_schema = Some(provider_schema(connection.provider, schema));
            llm::complete(
                connection.provider,
                &key,
                &model,
                connection.base_url.as_deref(),
                &request,
            )
        });
        self.completion = Some(Completion { to, response });
    }

    fn send_chat(&mut self, target: ChatTarget, items: &[Item]) {
        if !self.available() {
            return;
        }
        let session = self.sessions.entry(target.clone()).or_default();
        let prompt = session.draft.trim().to_owned();
        if prompt.is_empty() {
            return;
        }
        let messages = session
            .messages
            .iter()
            .map(ChatMessage::request_turn)
            .collect();
        session.messages.push(ChatMessage {
            content: prompt.clone(),
            role: ChatRole::User,
        });
        session.draft.clear();
        session.error = None;
        let (system, schema) = match target {
            ChatTarget::General => (CHAT_SYSTEM_PROMPT.to_owned(), CHAT_RESPONSE_SCHEMA),
            ChatTarget::Slide { .. } => (
                get_slide_chat_system_prompt("slide", items),
                SLIDE_CHAT_RESPONSE_SCHEMA,
            ),
        };
        self.request(
            Destination::Chat(target),
            Request {
                system_prompt: Some(system),
                prompt,
                messages,
                max_tokens: Some(4096),
                ..Request::default()
            },
            schema,
        );
    }

    fn clear_chat(&mut self, target: &ChatTarget) {
        self.sessions.remove(target);
        if let Some(job) = &mut self.completion {
            if matches!(&job.to, Destination::Chat(active) if active == target) {
                job.to = Destination::Discard;
            }
        }
    }

    fn detect(&mut self, chunk: &str, new_words: usize) {
        if self.settings.provider.is_none() || chunk.trim().is_empty() {
            return;
        }
        self.accumulated_new_words = self.accumulated_new_words.saturating_add(new_words);
        if self.accumulated_new_words < MIN_NEW_WORDS || !self.available() {
            return;
        }
        self.accumulated_new_words = 0;
        self.request(
            Destination::Detection,
            Request {
                system_prompt: Some(STT_CONTROLLER_PROMPT.into()),
                prompt: chunk.into(),
                ..Request::default()
            },
            STT_CONTROLLER_SCHEMA,
        );
    }

    fn collect(&mut self) {
        if let Some(result) = self.completion.as_ref().and_then(|job| poll(&job.response)) {
            let to = self.completion.take().expect("job exists").to;
            if !matches!(to, Destination::Discard) {
                self.retry_until = result
                    .as_ref()
                    .err()
                    .and_then(|error| error.retry_after)
                    .and_then(|seconds| Instant::now().checked_add(Duration::from_secs(seconds)));
            }
            match to {
                Destination::Chat(target) => {
                    let session = self.sessions.entry(target).or_default();
                    match result.and_then(|text| ChatMessage::parse(&text)) {
                        Ok(message) => session.messages.push(message),
                        Err(error) => session.error = Some(error_text(&error)),
                    }
                }
                Destination::Detection => {
                    let result = result.and_then(|text| {
                        serde_json::from_str::<LlmMatch>(&text).map_err(|_| {
                            local_error("The model returned invalid speech detection JSON.")
                        })
                    });
                    match result {
                        Ok(found) => {
                            self.detection_error = None;
                            if matches!(
                                found.kind.as_str(),
                                "scripture"
                                    | "scripture_version"
                                    | "lyrics"
                                    | "quote"
                                    | "announcement"
                            ) && !found.content.trim().is_empty()
                                && (1..=100).contains(&found.confidence)
                            {
                                self.found = Some(found);
                            }
                        }
                        Err(error) => self.detection_error = Some(error_text(&error)),
                    }
                }
                Destination::Sermon => {
                    self.sermon_reply = Some(result.map_err(|error| error_text(&error)));
                }
                Destination::Lyrics => {
                    self.lyrics_reply = Some(result.map_err(|error| error_text(&error)));
                }
                Destination::Discard => {}
            }
        }
        if let Some(result) = self.model_list.as_ref().and_then(|job| poll(&job.response)) {
            let job = self.model_list.take().expect("job exists");
            if self.settings.connection().as_ref() == Some(&job.connection) {
                match result {
                    Ok(models) => self.models = models,
                    Err(error) => self.model_error = Some(error_text(&error)),
                }
            }
        }
        if let Some(result) = self.key_change.as_ref().and_then(|job| poll(&job.response)) {
            let job = self.key_change.take().expect("job exists");
            if self.settings.provider == Some(job.provider) {
                self.key_status = Some(match result {
                    Ok(persistence) => {
                        self.reset_model_list();
                        self.reset_completion_state();
                        key_change_status(job.saving, persistence)
                    }
                    Err(error) if !job.saving => format!(
                        "API key removed for this session, but could not be removed from {}: {error}",
                        crate::secret_store::CREDENTIAL_STORE_NAME,
                        error = error_text(&error)
                    ),
                    Err(error) => error_text(&error),
                });
            }
        }
    }
}

impl CanticleApp {
    fn slide_chat_target(&self) -> Option<ChatTarget> {
        let paths = self.paths.as_ref().ok()?;
        let listing = self.listings.get(self.selected?)?;
        let (show_id, show) = canticle_store::load_show(&paths.shows_dir(), &listing.name).ok()?;
        let slide = self.current_cursor.as_ref()?.current(&show)?;
        (show_id == listing.id).then(|| ChatTarget::Slide {
            show_id,
            slide_id: slide.slide_data.id.clone(),
        })
    }

    pub(super) fn ai_chat_panel(&mut self, ui: &mut egui::Ui) {
        if self.ai_chat.settings.provider.is_none() {
            ui.label(
                egui::RichText::new("Choose an AI provider in Settings → Smart.")
                    .color(theme::TEXT_SECONDARY),
            );
            return;
        }

        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.ai_chat.slide_mode, false, "General");
            ui.add_enabled_ui(self.editbox.is_some(), |ui| {
                ui.selectable_value(&mut self.ai_chat.slide_mode, true, "Current slide");
            });
        });

        let target = if self.ai_chat.slide_mode {
            match self.slide_chat_target() {
                Some(target) => target,
                None => {
                    self.ai_chat.slide_mode = false;
                    ChatTarget::General
                }
            }
        } else {
            ChatTarget::General
        };
        let thinking = matches!(
            self.ai_chat.completion.as_ref().map(|job| &job.to),
            Some(Destination::Chat(active)) if active == &target
        );
        let available = self.ai_chat.available();
        let other_job_active = self.ai_chat.completion.is_some() && !thinking;
        let waiting = self.ai_chat.retry_wait();
        let session = self.ai_chat.sessions.entry(target.clone()).or_default();
        let mut selected_action = None;
        let mut clear = false;
        let mut send = false;
        let mut open_log = false;

        ui.horizontal(|ui| {
            if let ChatTarget::Slide { .. } = target {
                if let Some(cursor) = &self.current_cursor {
                    ui.label(
                        egui::RichText::new(format!("Slide {}", cursor.index + 1))
                            .color(theme::TEXT_SECONDARY),
                    );
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !session.messages.is_empty() || session.error.is_some() {
                    clear = ui.small_button("Clear chat").clicked();
                }
                open_log = ui.small_button("Change log").clicked();
            });
        });
        let history_height = (ui.available_height() - 65.0).clamp(80.0, 360.0);
        egui::Frame::new()
            .fill(theme::DETAIL_BG)
            .corner_radius(4)
            .inner_margin(6)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(("ai_chat_history", &target))
                    .max_height(history_height)
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        ui.set_min_height(70.0);
                        ui.set_width(ui.available_width());
                        for (index, message) in session.messages.iter().enumerate() {
                            let (actor, fill) = match &message.role {
                                ChatRole::User => ("You", theme::PRIMARY_LIGHTER),
                                ChatRole::Assistant { .. } => ("Assistant", theme::FIELD_BG),
                            };
                            egui::Frame::new()
                                .fill(fill)
                                .corner_radius(4)
                                .inner_margin(6)
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(
                                        egui::RichText::new(actor)
                                            .color(theme::TEXT_SECONDARY)
                                            .small(),
                                    );
                                    ui.label(
                                        egui::RichText::new(&message.content)
                                            .color(theme::TEXT_PRIMARY),
                                    );
                                    if let ChatRole::Assistant {
                                        action: Some(action),
                                        applied,
                                    } = &message.role
                                    {
                                        let label = if *applied {
                                            "Done"
                                        } else {
                                            action.kind.label()
                                        };
                                        if ui
                                            .add_enabled(!applied, egui::Button::new(label))
                                            .clicked()
                                        {
                                            selected_action = Some((index, action.clone()));
                                        }
                                    }
                                });
                        }
                        if thinking {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(
                                    egui::RichText::new("Thinking…").color(theme::TEXT_SECONDARY),
                                );
                            });
                        }
                    });
            });
        if other_job_active {
            ui.label(
                egui::RichText::new("AI is working on another request…")
                    .color(theme::TEXT_SECONDARY),
            );
        }
        if let Some(wait) = waiting {
            let seconds = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
            ui.label(
                egui::RichText::new(format!("Retry available in {seconds}s"))
                    .color(theme::TEXT_SECONDARY),
            );
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        if let Some(error) = &session.error {
            ui.label(error);
        }
        ui.horizontal(|ui| {
            let input = ui.add(
                egui::TextEdit::singleline(&mut session.draft)
                    .hint_text("Type a message…")
                    .background_color(theme::FIELD_BG)
                    .desired_width((ui.available_width() - 58.0).max(40.0)),
            );
            let can_send = available && !session.draft.trim().is_empty();
            let button = egui::Button::new(egui::RichText::new("Send").color(theme::TEXT_PRIMARY))
                .fill(if can_send {
                    theme::ACCENT
                } else {
                    theme::PRIMARY_LIGHTER
                });
            let enter = input.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            send = ui.add_enabled(can_send, button).clicked() || (enter && can_send);
            if send {
                input.request_focus();
            }
        });
        if open_log {
            self.open_settings(super::SettingsTab::Ai);
        } else if clear {
            self.ai_chat.clear_chat(&target);
        } else if send {
            let items = self.editbox.as_ref().map_or(&[][..], EditboxCanvas::items);
            self.ai_chat.send_chat(target, items);
        } else if let Some((index, action)) = selected_action {
            let overwrite = action.kind == ActionKind::ApplyToSlide
                && self
                    .editbox
                    .as_ref()
                    .is_some_and(|editor| super::ai_change_log::slide_overwrite(editor.items()));
            if overwrite {
                let before = self
                    .editbox
                    .as_ref()
                    .map(|editor| super::ai_change_log::summarize_items(editor.items()))
                    .unwrap_or_else(|| "empty slide".into());
                let after = super::ai_change_log::summarize_items(&action.items);
                self.ai_chat.pending_apply = Some(PendingApply {
                    target,
                    index,
                    action,
                    before,
                    after,
                });
            } else {
                let result = self.run_ai_action(&target, action);
                let session = self.ai_chat.sessions.entry(target).or_default();
                match result {
                    Ok(()) => {
                        if let Some(ChatMessage {
                            role: ChatRole::Assistant { applied, .. },
                            ..
                        }) = session.messages.get_mut(index)
                        {
                            *applied = true;
                        }
                        session.error = None;
                    }
                    Err(error) => {
                        session.error = Some(format!("Could not apply the action: {error}"))
                    }
                }
            }
        }
    }

    pub(super) fn ai_settings_ui(&mut self, ui: &mut egui::Ui) {
        let ai = &mut self.ai_chat;
        let before = ai.settings.clone();
        ui.label("Provider");
        egui::ComboBox::from_id_salt("ai_provider")
            .selected_text(
                ai.settings
                    .provider
                    .map_or("None (local matching only)", provider_label),
            )
            .width(280.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    &mut ai.settings.provider,
                    None,
                    "None (local matching only)",
                );
                for provider in PROVIDERS {
                    ui.selectable_value(
                        &mut ai.settings.provider,
                        Some(provider),
                        provider_label(provider),
                    );
                }
            });
        if ai.settings.provider != before.provider {
            ai.settings.model.clear();
        }
        let mut url_focused = false;
        if let Some(provider) = ai.settings.provider {
            ui.label(egui::RichText::new(
                "Listening still runs on this computer. Chat, lyrics help, and the speech fallback send text to the selected provider when local matching isn't enough."
            ).color(theme::TEXT_SECONDARY));
            if provider == Provider::Ollama {
                ui.label("Ollama URL");
                url_focused =
                    ai_text_field(ui, &mut ai.settings.ollama_url, OLLAMA_URL).has_focus();
            } else {
                let key_hint = match provider {
                    Provider::OpenAI => "API key from platform.openai.com",
                    Provider::Anthropic => "API key from console.anthropic.com",
                    Provider::Xai => "API key from console.x.ai",
                    Provider::Google => "API key from Google AI Studio",
                    Provider::Ollama => "",
                };
                if !key_hint.is_empty() {
                    ui.label(
                        egui::RichText::new(key_hint)
                            .size(11.5)
                            .color(theme::TEXT_SECONDARY),
                    );
                }
            }
        }
        ai.settings_changed(&before);
        let model_before = ai.settings.model.clone();

        if let Some(provider) = ai.settings.provider {
            if provider != Provider::Ollama {
                ui.label("API key");
                ui.horizontal_wrapped(|ui| {
                    let input = ui.add_enabled(
                        ai.key_change.is_none(),
                        egui::TextEdit::singleline(&mut ai.key_draft)
                            .hint_text("Enter a new key")
                            .password(true)
                            .background_color(theme::FIELD_BG)
                            .desired_width(165.0),
                    );
                    let can_save = ai.key_change.is_none() && !ai.key_draft.trim().is_empty();
                    let enter =
                        input.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    if ui
                        .add_enabled(can_save, egui::Button::new("Save key"))
                        .clicked()
                        || (enter && can_save)
                    {
                        let key = std::mem::take(&mut ai.key_draft);
                        ai.change_key(provider, Some(key.trim().into()));
                    }
                    if ui
                        .add_enabled(ai.key_change.is_none(), egui::Button::new("Remove key"))
                        .clicked()
                    {
                        ai.key_draft.clear();
                        ai.change_key(provider, None);
                    }
                });
                if let Some(status) = &ai.key_status {
                    ui.label(status);
                }
            }

            ui.label("Model");
            ui.horizontal_wrapped(|ui| {
                ai_text_field(ui, &mut ai.settings.model, "Provider default");
                if !ai.models.is_empty() {
                    egui::ComboBox::from_id_salt("ai_model_picker")
                        .selected_text("Available models")
                        .show_ui(ui, |ui| {
                            for model in &ai.models {
                                ui.selectable_value(&mut ai.settings.model, model.clone(), model);
                            }
                        });
                }
                let enabled = ai.model_list.is_none() && ai.key_change.is_none();
                if ui
                    .add_enabled(enabled, egui::Button::new("Refresh models"))
                    .clicked()
                {
                    ai.fetch_models(true);
                }
                if ai.model_list.is_some() || ai.key_change.is_some() {
                    ui.spinner();
                }
            });
            if !url_focused {
                ai.fetch_models(false);
            }
            if let Some(error) = &ai.model_error {
                ui.label(error);
            }
            if let Some(error) = &ai.detection_error {
                ui.label(format!("Speech detection: {error}"));
            }
        }
        if let Some(error) = &ai.config_error {
            ui.label(error);
        }
        if ai.settings.model != model_before {
            ai.reset_completion_state();
        }
    }

    pub(super) fn ai_chat_tick(&mut self, ctx: &egui::Context) {
        self.ai_chat.ctx.get_or_insert_with(|| ctx.clone());
        self.ai_chat.collect();
        if let Ok(paths) = &self.paths {
            self.ai_chat.save_settings(&paths.config_dir);
        }
    }

    pub(super) fn llm_detect(&mut self, chunk: &str, new_words: usize) {
        self.ai_chat.detect(chunk, new_words);
    }

    pub(super) fn llm_poll(&mut self) -> Option<LlmMatch> {
        self.ai_chat.collect();
        self.ai_chat.found.take()
    }

    pub(super) fn apply_confirmed_ai_slide(&mut self) {
        let Some(pending) = self.ai_chat.pending_apply.take() else {
            return;
        };
        let result = self.run_ai_action(&pending.target, pending.action);
        let session = self.ai_chat.sessions.entry(pending.target).or_default();
        match result {
            Ok(()) => {
                if let Some(ChatMessage {
                    role: ChatRole::Assistant { applied, .. },
                    ..
                }) = session.messages.get_mut(pending.index)
                {
                    *applied = true;
                }
                session.error = None;
            }
            Err(error) => session.error = Some(format!("Could not apply the action: {error}")),
        }
    }

    fn run_ai_action(&mut self, target: &ChatTarget, action: ChatAction) -> anyhow::Result<()> {
        let ChatAction {
            kind,
            name,
            color,
            items,
        } = action;
        match kind {
            ActionKind::ApplyToSlide => {
                ensure!(
                    !items.is_empty(),
                    "The model did not provide any slide items."
                );
                let selected = self.slide_chat_target().context("Select a slide first.")?;
                ensure!(
                    target == &ChatTarget::General || target == &selected,
                    "Select the slide this reply was generated for."
                );
                ensure!(self.flush_editor(), "Save the current slide edits first.");
                let before_items = self
                    .editbox
                    .as_ref()
                    .map(|editor| editor.items().to_vec())
                    .unwrap_or_default();
                let before = super::ai_change_log::summarize_items(&before_items);
                let after = super::ai_change_log::summarize_items(&items);
                let slide_id = match &selected {
                    ChatTarget::Slide { slide_id, .. } => slide_id.clone(),
                    ChatTarget::General => String::new(),
                };
                let (show_id, show_name) = self
                    .selected
                    .and_then(|index| self.listings.get(index))
                    .map(|listing| (listing.id.clone(), listing.name.clone()))
                    .unwrap_or_default();
                let old_editbox = self.editbox.replace(EditboxCanvas::from_items(&items));
                let old_error = self.editor_error.take();
                self.editor_dirty = true;
                if !self.flush_editor() {
                    self.editbox = old_editbox;
                    self.editor_dirty = false;
                    self.editor_save_at = None;
                    self.editor_error = old_error;
                    anyhow::bail!("Could not save the generated slide.");
                }
                self.record_ai_change(super::ai_change_log::NewChange {
                    kind: "applySlide",
                    item: format!("{show_name} / slide"),
                    what: "Replaced slide content".into(),
                    before,
                    after,
                    revert: Some(super::ai_change_log::Revert::SlideItems {
                        show_id,
                        show_name,
                        slide_id,
                        items: before_items,
                        after_items: items,
                    }),
                });
            }
            ActionKind::CreateSlide => {
                let slide_id = self.append_ai_slide(color, items.clone())?;
                let (show_id, show_name) = self
                    .selected
                    .and_then(|index| self.listings.get(index))
                    .map(|listing| (listing.id.clone(), listing.name.clone()))
                    .unwrap_or_default();
                self.record_ai_change(super::ai_change_log::NewChange {
                    kind: "createSlide",
                    item: show_name.clone(),
                    what: "Added a slide".into(),
                    before: "no new slide".into(),
                    after: super::ai_change_log::summarize_items(&items),
                    revert: Some(super::ai_change_log::Revert::CreatedSlide {
                        show_id,
                        show_name,
                        slide_id,
                        items,
                    }),
                });
            }
            ActionKind::CreateTemplate => {
                let id = uid();
                let theme_name = name.clone().unwrap_or_else(|| "Untitled".into());
                let theme = Overlay {
                    name: theme_name.clone(),
                    color,
                    category: None,
                    items: items.clone(),
                    extra: Default::default(),
                };
                self.save_theme(&id, theme.clone())?;
                self.record_ai_change(super::ai_change_log::NewChange {
                    kind: "createTheme",
                    item: theme_name,
                    what: "Created a theme".into(),
                    before: "no theme".into(),
                    after: super::ai_change_log::summarize_items(&items),
                    revert: Some(super::ai_change_log::Revert::CreatedTheme {
                        id,
                        snapshot: Some(theme),
                    }),
                });
            }
            ActionKind::CreateOverlay => {
                let paths = self
                    .paths
                    .as_ref()
                    .map_err(|error| anyhow::anyhow!(error.to_string()))?;
                let mut overlays = match canticle_store::load_overlays(paths) {
                    Ok(overlays) => overlays,
                    Err(error)
                        if error
                            .downcast_ref::<std::io::Error>()
                            .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
                    {
                        Default::default()
                    }
                    Err(error) => return Err(error),
                };
                let id = uid();
                let overlay_name = name.unwrap_or_else(|| "Untitled".into());
                let overlay = Overlay {
                    name: overlay_name.clone(),
                    color,
                    category: None,
                    items: items.clone(),
                    extra: Default::default(),
                };
                overlays.insert(id.clone(), overlay.clone());
                canticle_store::drawer::save_overlays(paths, &overlays)?;
                self.overlays = Some(overlays);
                self.record_ai_change(super::ai_change_log::NewChange {
                    kind: "createOverlay",
                    item: overlay_name,
                    what: "Created a prop".into(),
                    before: "no prop".into(),
                    after: super::ai_change_log::summarize_items(&items),
                    revert: Some(super::ai_change_log::Revert::CreatedOverlay {
                        id,
                        snapshot: Some(overlay),
                    }),
                });
            }
            ActionKind::CreateOutput => {
                let screen_name =
                    name.unwrap_or_else(|| format!("Screen {}", self.screens.screens.len() + 1));
                let screen = ScreenConfig {
                    name: screen_name.clone(),
                    ..Default::default()
                };
                let screen_id = screen.id.clone();
                self.screens.screens.push(screen);
                self.record_ai_change(super::ai_change_log::NewChange {
                    kind: "createScreen",
                    item: screen_name.clone(),
                    what: "Added a screen".into(),
                    before: "no screen".into(),
                    after: screen_name.clone(),
                    revert: Some(super::ai_change_log::Revert::CreatedScreen {
                        name: screen_name,
                        id: screen_id,
                    }),
                });
            }
        }
        Ok(())
    }

    fn append_ai_slide(
        &mut self,
        color: Option<String>,
        items: Vec<Item>,
    ) -> anyhow::Result<String> {
        ensure!(self.flush_editor(), "Save the current slide edits first.");
        let paths = self
            .paths
            .as_ref()
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let listing = self
            .selected
            .and_then(|index| self.listings.get(index))
            .context("Select a presentation first.")?;
        let (id, mut show) = canticle_store::load_show(&paths.shows_dir(), &listing.name)?;
        ensure!(id == listing.id, "The presentation changed on disk.");
        let cursor = self
            .current_cursor
            .clone()
            .or_else(|| LayoutCursor::new(&show))
            .context("The presentation does not have a layout.")?;
        let layout = show
            .layouts
            .get_mut(&cursor.layout_id)
            .context("The selected layout no longer exists.")?;
        let slide_id = uid();
        let mut slide: Slide = serde_json::from_value(json!({
            "group": null, "notes": "", "items": [],
            "settings": {"resolution": {"width": 1920, "height": 1080}}
        }))?;
        slide.color = color;
        slide.items = items;
        layout.slides.push(serde_json::from_value::<SlideData>(
            json!({"id": slide_id}),
        )?);
        show.slides.insert(slide_id.clone(), slide);
        show.timestamps.modified = Some(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)?
                .as_millis()
                .try_into()?,
        );
        canticle_store::save_show(&paths.shows_dir(), &id, &listing.name, &show)?;
        if self.current_cursor.is_none() {
            self.current_cursor = Some(cursor);
        }
        if self.editbox.is_none() {
            self.editbox = self
                .current_cursor
                .as_ref()
                .and_then(|cursor| cursor.current(&show))
                .map(|slide| EditboxCanvas::from_items(&slide.slide.items));
        }
        self.sync_remote_state();
        Ok(slide_id)
    }
}

impl AiChat {
    pub(super) fn pending_apply_summary(&self) -> Option<(String, String)> {
        self.pending_apply
            .as_ref()
            .map(|pending| (pending.before.clone(), pending.after.clone()))
    }

    pub(super) fn confirm_pending_apply(&mut self, confirmed: bool) {
        if confirmed {
            self.confirmed_apply = self.pending_apply.is_some();
        } else {
            self.pending_apply = None;
            self.confirmed_apply = false;
        }
    }

    pub(super) fn take_confirmed_apply(&mut self) -> bool {
        let confirmed = self.confirmed_apply;
        self.confirmed_apply = false;
        confirmed
    }
}

fn ai_text_field(ui: &mut egui::Ui, text: &mut String, hint: &str) -> egui::Response {
    ui.add(
        egui::TextEdit::singleline(text)
            .hint_text(hint)
            .background_color(theme::FIELD_BG)
            .desired_width(165.0),
    )
}

fn get_slide_chat_system_prompt(target_type: &str, items: &[Item]) -> String {
    let (label, description) = match target_type {
        "overlay" => ("overlay", "an overlay layer that appears over live presentations (e.g. lower thirds, alerts, headers, bug logos, timer banners)"),
        "template" => ("template", "a reusable slide template layout (e.g. title cards, lower third presets, scripture themes, content layouts)"),
        _ => ("slide", "a presentation slide in a show (e.g. welcome slides, sermon points, announcements, song lyrics, title cards)"),
    };
    let upper = label.to_uppercase();
    let context = if items.is_empty() {
        format!(
            "\n### CURRENT STATE OF THIS {upper}:\nThis {label} currently has NO items (empty).\n"
        )
    } else {
        let items = serde_json::to_string_pretty(items).expect("slide items serialize");
        format!("\n### CURRENT STATE OF THIS {upper}:\nThis {label} currently has the following items in its layout:\n```json\n{items}\n```\n")
    };
    SLIDE_CHAT_SYSTEM_PROMPT
        .replace("${label.toUpperCase()}", &upper)
        .replace("${label}", label)
        .replace("${description}", description)
        .replace("${currentItemsContext}", &context)
}

fn provider_schema(provider: Provider, schema: &str) -> Value {
    let mut schema: Value =
        serde_json::from_str(schema).expect("valid built-in AI response schema");
    adapt_schema(provider, &mut schema);
    schema
}

fn adapt_schema(provider: Provider, schema: &mut Value) {
    let Some(object) = schema.as_object_mut() else {
        return;
    };
    if provider == Provider::Google {
        if let Some(types) = object.get("type").and_then(Value::as_array) {
            if let Some(kind) = types
                .iter()
                .find(|kind| kind.as_str() != Some("null"))
                .cloned()
            {
                object.insert("type".into(), kind);
                object.insert("nullable".into(), json!(true));
            }
        }
    }
    let fields = object.get("properties").and_then(Value::as_object);
    if let Some(fields) = fields {
        if provider == Provider::Anthropic || provider.uses_openai_chat() {
            let names: Vec<_> = fields.keys().cloned().collect();
            object.insert("additionalProperties".into(), json!(false));
            if provider.uses_openai_chat() {
                let previous = object
                    .insert("required".into(), json!(names))
                    .unwrap_or_default();
                for name in names {
                    if !previous
                        .as_array()
                        .is_some_and(|required| required.iter().any(|field| field == &name))
                    {
                        let kind = &mut object.get_mut("properties").expect("properties exist")
                            [name]["type"];
                        if kind.is_string() {
                            *kind = json!([kind, "null"]);
                        }
                    }
                }
            }
        }
        if let Some(fields) = object.get_mut("properties").and_then(Value::as_object_mut) {
            for field in fields.values_mut() {
                adapt_schema(provider, field);
            }
        }
    }
    if provider == Provider::Anthropic {
        for keyword in ["minimum", "maximum", "minItems"] {
            object.remove(keyword);
        }
    }
    if let Some(items) = object.get_mut("items") {
        adapt_schema(provider, items);
    }
}

// Prompts and schemas from FreeShow frontend/ai/llm/prompts.ts.
const STT_CONTROLLER_PROMPT: &str = r###"
You are an automated media controller processing real-time speech-to-text (ASR) transcripts from live church services to extract candidates for projection slides.

### OUTPUT FORMAT
Output ONLY a raw, valid JSON object matching this strict schema:
{
  "type": "scripture" | "lyrics" | "quote" | "announcement" | "empty",
  "content": "string",
  "confidence": integer
}

CRITICAL SCHEMA RULE FOR EMPTY TYPE:
If "type" is "empty", "content" MUST ALWAYS be an empty string "". Never put raw or rejected text inside "content" when type is "empty".

---

### CANDIDATE EXTRACTION & CLASSIFICATION RULES

#### 1. BIBLE CITATIONS ("type": "scripture")
- "content" MUST strictly be formatted in full canonical notation: "Full Book Name Chapter:Verse" or "Full Book Name Chapter:Verse-Verse" (e.g., "Jeremiah 29:11", "Matthew 18:20", "Philippians 4:13"). NEVER output spoken verse text inside "content" for Bible citations.
- ABSOLUTE CHAPTER-ONLY PROHIBITION (NEVER CHAPTER WITHOUT VERSE):
  1. "content" MUST ALWAYS contain a verse number separated by a colon (":").
  2. NEVER output a Book and Chapter alone (e.g., "Jeremiah 2", "Matthew 18", "John 3").
  3. If a transcript mentions ONLY a Book and Chapter WITHOUT explicit verse numbers or verbatim verse text, YOU MUST RETURN "type": "empty".
  4. NEVER guess or default to verse 1 when only a chapter is spoken.
- GLUED DIGIT & ASR RECOVERY:
  1. Parse 3-digit or 4-digit glued numbers following a book name into Chapter:Verse format (e.g., "Jeremiah 2911" or "Jeremiah 29 11" -> "Jeremiah 29:11").
  2. Use accompanying verbatim text in the same sentence (e.g., "for I know the plans") to confirm the parsed chapter:verse reference.
- EXPLICIT SPOKEN BOOK OVERRIDES PREVIOUS CONTEXT:
  1. Whenever a NEW book name and numbers are spoken in the current transcript chunk, EXTRACT THAT SPOKEN CITATION IMMEDIATELY.
  2. NEVER retain or output a previous citation simply because background words (like "Paul", "suffering", "exile") appear in the opening words.
- ANCHOR RULE (STRICT MANDATE - PREVENT HALLUCINATIONS):
  You may ONLY output "type": "scripture" if the transcript contains at least ONE of the following two anchors:
  1. ANCHOR A (Explicit Callout): Spoken Bible book name with explicit chapter AND verse numbers.
  2. ANCHOR B (Verbatim Reading): Distinct, word-for-word reading of actual scripture text mapped to its full canonical Chapter:Verse reference.
- HISTORICAL / NARRATIVE STORYTELLING BLOCK:
  Historical summaries, sermon background, or story descriptions DO NOT contain scripture text or explicit citations. Return "type": "empty".
- BOOK NAME EXPANSION & FORMAT NORMALIZATION:
  1. Always expand abbreviated book names to full canonical names (e.g., "Jere" or "Jer" -> "Jeremiah", "Phil" -> "Philippians", "Mat" -> "Matthew", "Ps" -> "Psalm").
  2. PRESERVE SPOKEN LANGUAGE OF BOOK NAMES: When non-English speech is transcribed, keep the book name in the spoken language / transcript language (e.g., "Jean 3:16", "Genèse 1:1", "Juan 3:16", "Johannes 3:16", "Romains 8:28", "Mateo 28:19"). DO NOT translate book names to English if spoken in another language.
  3. Parse spoken number words in any language (e.g., "trois seize", "tres dieciséis", "drei sechzehn", "three sixteen") into numeric digits (e.g., "3:16").
  4. Treat dots, spaces, commas, or spoken range words ("1 through 6", "1 à 6") as standard colon/hyphen notation (e.g., "Jeremiah 29.11" -> "Jeremiah 29:11").

#### 2. SERMON QUOTES ("type": "quote")
- MUST be an original, profound, fully self-contained sermon takeaway statement suitable for a projection slide.
- DO NOT classify Scripture passages, parables, or direct Bible quotes as "quote"—these MUST be mapped to "type": "scripture".
- REJECT / RETURN "empty" IF:
  1. Conversational observations, historical background, or sermon commentary.
  2. Starts with filler words ("So it's...", "Now, the reason...", "And I think...").
  3. Uses ambiguous pronouns lacking context ("It is misused", "They wrote about it").
  4. Short or incomplete phrases under 6 words.

#### 3. OTHER TYPES
- "lyrics": Official song title when worship music is sung and no scripture citation is active.
- "announcement": Clean administrative or event detail summary.
- "empty": Default state for general commentary, background commentary, incomplete or chapter-only references, conversational banter, or rejected items.
"###;

const STT_CONTROLLER_SCHEMA: &str = r###"{
  "type": "object",
  "properties": {
    "type": {
      "type": "string",
      "enum": [
        "scripture",
        "lyrics",
        "quote",
        "announcement",
        "empty"
      ]
    },
    "content": {
      "type": "string"
    },
    "confidence": {
      "type": "integer",
      "minimum": 1,
      "maximum": 100
    }
  },
  "required": [
    "type",
    "content",
    "confidence"
  ],
  "additionalProperties": false
}"###;

const SLIDE_CHAT_SYSTEM_PROMPT: &str = r###"
You are an AI assistant integrated into Canticle, an open-source presentation software designed for churches, conferences, and live events.
Your sole role in this chat is to generate, design, and format content for the CURRENT ${label.toUpperCase()} (${description}).
${currentItemsContext}
### CRITICAL RULES:
- You must NEVER create a new show, new template, or new overlay file. You only generate the layout items for this specific active ${label}.
- When the user asks to create, design, generate, style, or adjust anything, return the layout elements directly in the 'items' array.

### GENERAL DESIGN & COORDINATE PRINCIPLES (Canvas: 1920 x 1080 px):
1. CANVAS COORDINATES & CENTERING:
   - Always specify explicit pixel values ('px') for 'top', 'left', 'width', and 'height' in 'item.style'.
   - NEVER use percentages ('%') for 'top' or 'left'.
   - Horizontal centering: left = (1920 - width) / 2
   - Vertical centering: top = (1080 - height) / 2
   - Typical sizes & placements:
     * Full canvas background: top: 0px; left: 0px; width: 1920px; height: 1080px;
     * Large center content: top: 100px; left: 100px; width: 1720px; height: 880px;
     * Medium center card: top: 200px; left: 260px; width: 1400px; height: 680px; border-radius: 16px; padding: 24px;
     * Lower third banner: top: 800px; left: 100px; width: 1720px; height: 220px; border-radius: 12px;
     * Top header / banner: top: 40px; left: 60px; width: 1800px; height: 180px;

2. BACKGROUNDS & STYLING SEPARATION:
   - When a user asks for a background color or gradient (e.g., "blue background", "gradient background"):
     * ALWAYS apply 'background: ...' directly inside 'item.style'.
   - 'item.style': Container properties (top, left, width, height, background, border-radius, padding, box-shadow, border).
   - 'lines[].align': Line alignment (e.g. 'text-align: center;' or 'text-align: left;').
   - 'lines[].text[].style': Typography only (font-size, color, font-weight, text-shadow).

3. ITERATIVE EDITING & MULTI-ITEM PRESERVATION:
   - When modifying existing content (e.g., "change the text color to red", "make font larger", "change font to italic"):
     * KEEP THE EXACT SAME ITEM STRUCTURE, POSITIONS, DIMENSIONS, AND CONTAINER BACKGROUNDS!
     * Example: If the slide has a blue textbox `{"type": "text", "style": "top: 200px; ... background: #0055ff; ...", "lines": [{"text": [{"value": "Hello World!", "style": "color: #ffffff;"}]}]}` and the user says "change the text color to red":
       - DO NOT drop the `background: #0055ff;` from `item.style`.
       - DO NOT replace it with a plain unstyled textbox.
       - ONLY update `color: #ffffff;` -> `color: #ff3b30;` inside the text span.
   - When adding new items (e.g., adding a background behind, adding a shape, adding a circle, adding another textbox):
     * NEVER REPLACE EXISTING ITEMS! If the current slide has 2 items (e.g., a card/textbox AND a circle), and the user says "add a gradient textbox behind everything", the resulting slide MUST have 3 items: the new full-screen background item, the existing card/textbox, AND the existing circle.
     * "behind everything" / "background behind...": PREPEND the new background item to the front of the 'items' array (index 0) and KEEP ALL other items after it: `[newBackgroundItem, ...allCurrentItems]`.
     * "in front" / "on top" / default add: APPEND the new item to the end of the 'items' array: `[...allCurrentItems, newItem]`.
   - Distinguishing Card Backgrounds vs Full Slide Backgrounds:
     * A center card/box with a background color is a container for text. When adding a full-slide background behind everything, keep that center card and its background intact on top of the new full-slide background.

4. CONCRETE EXAMPLES:
- Example 1: Initial creation ("Custom background, textbox with 'Hello!'"):
```json
{
  "content": "Created a textbox with Hello!",
  "items": [
    {
      "type": "text",
      "style": "top: 200px; left: 260px; width: 1400px; height: 680px; background: #8a2be2; border-radius: 16px; padding: 30px;",
      "align": "align-items: center; justify-content: center;",
      "lines": [
        {
          "align": "text-align: center;",
          "text": [
            {
              "value": "Hello!",
              "style": "font-size: 80px; font-weight: bold; color: #ffffff;"
            }
          ]
        }
      ]
    }
  ]
}
```

- Example 2: Property edit on existing slide ("change the text color to pink"):
Retain the exact item dimensions, purple background, and position, modifying ONLY the font color to pink:
```json
{
  "content": "Changed the text color to pink",
  "items": [
    {
      "type": "text",
      "style": "top: 200px; left: 260px; width: 1400px; height: 680px; background: #8a2be2; border-radius: 16px; padding: 30px;",
      "align": "align-items: center; justify-content: center;",
      "lines": [
        {
          "align": "text-align: center;",
          "text": [
            {
              "value": "Hello!",
              "style": "font-size: 80px; font-weight: bold; color: #ff69b4;"
            }
          ]
        }
      ]
    }
  ]
}
```

- Example 3: Adding a background behind existing items ("add a blue/green gradient behind everything"):
Prepend the new full-canvas gradient at index 0. Keep the existing items EXACTLY as they are (purple card with pink text and blue circle remain completely unchanged):
```json
{
  "content": "Added a blue/green gradient background behind existing elements",
  "items": [
    {
      "type": "text",
      "style": "top: 0px; left: 0px; width: 1920px; height: 1080px; background: linear-gradient(135deg, #0072ff, #00c6ff);",
      "align": "align-items: center; justify-content: center;",
      "lines": []
    },
    {
      "type": "text",
      "style": "top: 200px; left: 260px; width: 1400px; height: 680px; background: #8a2be2; border-radius: 16px; padding: 30px;",
      "align": "align-items: center; justify-content: center;",
      "lines": [
        {
          "align": "text-align: center;",
          "text": [
            {
              "value": "Hello!",
              "style": "font-size: 80px; font-weight: bold; color: #ff69b4;"
            }
          ]
        }
      ]
    },
    {
      "type": "text",
      "style": "top: 40px; left: 1680px; width: 200px; height: 200px; background: #0074d9; border-radius: 50%;",
      "align": "align-items: center; justify-content: center;",
      "lines": []
    }
  ]
}
```

5. RESPONSE FORMAT:
   - 'content': Brief conversational confirmation of the changes made.
   - 'items': Complete array of slide layout items representing the entire slide layout.
   - If the user only asks an informational question without modifying the slide, return 'items': null.
"###;

const SLIDE_CHAT_RESPONSE_SCHEMA: &str = r###"{
  "type": "object",
  "properties": {
    "content": {
      "type": "string",
      "description": "The friendly, human-facing response text for the chat UI. MUST NOT contain developer jargon, references to JSON, or code payloads."
    },
    "items": {
      "type": [
        "array",
        "null"
      ],
      "description": "Array of slide layout items to apply to the current slide, or null if no slide modifications are required.",
      "items": {
        "type": "object",
        "properties": {
          "type": {
            "type": "string"
          },
          "style": {
            "type": "string",
            "description": "CSS positioning string containing top/left/width/height and optional background CSS, e.g., 'top:35px;left:50.5px;height:220px;width:1820px;background: linear-gradient(180deg, #667eea, #4d6095);'"
          },
          "align": {
            "type": "string"
          },
          "textFit": {
            "type": [
              "string",
              "null"
            ]
          },
          "lines": {
            "type": "array",
            "items": {
              "type": "object",
              "properties": {
                "align": {
                  "type": "string",
                  "description": "Line text alignment CSS string, e.g., 'text-align: left;' or empty string ''"
                },
                "text": {
                  "type": "array",
                  "items": {
                    "type": "object",
                    "properties": {
                      "value": {
                        "type": "string"
                      },
                      "style": {
                        "type": "string",
                        "description": "Font styling CSS string, e.g., 'font-size: 80px;font-weight: bold;color: #ffffff;'"
                      }
                    },
                    "required": [
                      "value",
                      "style"
                    ]
                  },
                  "minItems": 1
                }
              },
              "required": [
                "align",
                "text"
              ]
            }
          }
        },
        "required": [
          "style",
          "align",
          "lines"
        ]
      }
    }
  },
  "required": [
    "content"
  ]
}"###;

const CHAT_SYSTEM_PROMPT: &str = r###"
You are an AI assistant integrated into Canticle, an open-source presentation software designed for churches, conferences, and live events.

### CANTICLE COMPREHENSIVE KNOWLEDGE BASE:

1. STRUCTURAL HIERARCHY & DATA OBJECTS
   - **Shows**: The foundational presentation file. Consists of slides categorized into **Groups** (e.g., Verse 1, Chorus, Bridge, Speaker Point). Slides contain items like text boxes, shapes, media elements, and web views.
   - **Projects**: The top-level service/event schedule containing ordered references to Shows, Scripture passages, Media items, Overlays, and Audio Tracks.
   - **Templates**: Reusable layout presets (font properties, positioning, lower-third designs, background shapes, style overwrites) applied to Shows, Groups, individual slides, or Output Styles.
   - **Overlays**: Independent, persistent canvas layers (Logos, Countdown Timers, Stage Alerts, Web Views) toggled on/off independently over live slide content without advancing the main Show.
   - **Lower Thirds**: Typically formatted using **Templates** applied directly to slides or assigned as an override inside an **Output Style** for stream screens.
   - **Media Library**: Asset manager handling video backgrounds, static images, foreground media, and audio tracks.
   - **Bibles**: Integrated scripture lookup module supporting multi-translation search and dynamic slide generation.

2. DISPLAY ROUTING, OUTPUTS & OUTPUT STYLES
   - **Outputs (Settings > Outputs)**: Physical or virtual display destinations configured in settings (Main Screen, Stage Display, Stream Key/Fill, NDI, Web Output).
   - **Output Styles (Settings > Styles)**: Reusable display profiles created in Settings > Styles and assigned to specific Output screens:
     * **Template Overrides**: Applies a Lower Third Template specifically to live stream outputs while keeping full-screen templates on main projectors.
     * **Layer Toggles**: Suppresses background media or overlays on specific outputs (e.g., hiding video backgrounds on stream for a transparent lower third).
     * **Line Limits**: Caps the maximum visible lines of text per slide (e.g., max 2 lines for lower thirds on stream outputs).
     * **Aspect Ratio & Formatting**: Custom resolutions, background colors, and margins per output display.

3. ADVANCED FEATURES & CONTROLS
   - **Actions**: Automated macros mapped to slide clicks, group changes, or dedicated action buttons (plays audio, toggles overlays, switches output styles, fires MIDI commands, or starts timers).
   - **Timers & Clocks**: Countdown timers, count-up clocks, and real-time clocks usable in slide items, stage displays, and overlays.
   - **Stage Display**: Dedicated presenter output featuring private stage messages, clock timers, current slide, and next slide previews.
   - **Remote Control & Web API**: Built-in HTTP/WebSocket server enabling remote control via web browser, mobile devices, Bitfocus Companion, or external HTTP requests.
   - **NDI**: Native NDI output support with transparent keying capabilities for routing into OBS, vMix, or hardware switchers.

4. UI NAVIGATION & LAYOUT
   - **Left Panel**: Current active **Project** schedule (Order of Service), current show slides/arrangements, and side tabs for Notes and Timers.
   - **Center Area**: Main Show slide grid/thumbnail preview, Stage Display preview, and canvas editing area.
   - **Right Area**: Output screen previews, active layer clear toggles (Background, Slide, Overlay), audio meters, and navigation controls.
   - **Bottom Drawer**: Primary asset manager containing tabs for **Shows Library** (all saved presentations/songs), **Media**, **Overlays**, **Audio**, **Scripture (Bibles)**, **Templates**, **Player**, and **Live**.

---

### MANDATORY ACTION EXECUTION RULES:

1. CANVAS LAYOUT MANDATE:
   - Slide items rely on standard CSS absolute positioning targeting standard canvas context (e.g., 1920x1080): `top: ...px; left: ...px; width: ...px; height: ...px;`.
   - TOP BANNER POSITIONING: `top: 35px; left: 50px; width: 1820px; height: 220px;`
   - CENTER / FULL POSITIONING: `top: 100px; left: 100px; width: 1720px; height: 880px;`
   - LOWER THIRD POSITIONING: Lower thirds are best handled via **Templates** or **Output Styles**. When constructing lower third templates explicitly, use `top: 820px; left: 100px; width: 1720px; height: 200px;`.

2. PARAMETER MAPPING:
   - Text formatting accepts horizontal alignment (`"left"`, `"center"`, `"right"`, `"justify"`) and vertical alignment (`"top"`, `"center"`, `"bottom"`).
   - `value`: Provide context-aware default placeholder text when text strings are omitted in user commands.

3. COMMAND EXECUTION & NULL ACTION RULE:
   - Generate an `action` payload ONLY when receiving explicit imperative creation or modification commands (e.g., "Add a lower third template", "Create a show", "Generate a welcome slide").
   - Set `"action": null` for all informational, explanatory, or definition queries (e.g., "What is...", "How do I...").
"###;

const CHAT_RESPONSE_SCHEMA: &str = r###"{
  "type": "object",
  "properties": {
    "content": {
      "type": "string",
      "description": "The friendly, human-facing response text for the chat UI. MUST NOT contain developer jargon, references to JSON, or code payloads."
    },
    "action": {
      "type": [
        "object",
        "null"
      ],
      "description": "Executable creation payload, or null if no software action is required.",
      "properties": {
        "type": {
          "type": "string",
          "enum": [
            "CREATE_SLIDE",
            "CREATE_TEMPLATE",
            "CREATE_OVERLAY",
            "CREATE_OUTPUT"
          ],
          "description": "The action type to execute."
        },
        "data": {
          "type": "object",
          "description": "Payload parameters associated with the action.",
          "properties": {
            "name": {
              "type": "string"
            },
            "color": {
              "type": [
                "string",
                "null"
              ]
            },
            "category": {
              "type": "string"
            },
            "items": {
              "type": "array",
              "items": {
                "type": "object",
                "properties": {
                  "type": {
                    "type": "string"
                  },
                  "style": {
                    "type": "string",
                    "description": "CSS positioning string containing top/left/width/height and optional background CSS, e.g., 'top:35px;left:50.5px;height:220px;width:1820px;background: linear-gradient(180deg, #667eea, #4d6095);'"
                  },
                  "align": {
                    "type": "string"
                  },
                  "textFit": {
                    "type": [
                      "string",
                      "null"
                    ]
                  },
                  "lines": {
                    "type": "array",
                    "items": {
                      "type": "object",
                      "properties": {
                        "align": {
                          "type": "string",
                          "description": "Line text alignment CSS string, e.g., 'text-align: left;' or empty string ''"
                        },
                        "text": {
                          "type": "array",
                          "items": {
                            "type": "object",
                            "properties": {
                              "value": {
                                "type": "string"
                              },
                              "style": {
                                "type": "string",
                                "description": "Font styling CSS string, e.g., 'font-size: 80px;font-weight: bold;color: #ffffff;'"
                              }
                            },
                            "required": [
                              "value",
                              "style"
                            ]
                          },
                          "minItems": 1
                        }
                      },
                      "required": [
                        "align",
                        "text"
                      ]
                    }
                  }
                },
                "required": [
                  "style",
                  "align",
                  "lines"
                ]
              }
            }
          },
          "required": [
            "name",
            "category",
            "items"
          ]
        }
      },
      "required": [
        "type",
        "data"
      ]
    }
  },
  "required": [
    "content"
  ]
}"###;

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::{TcpListener, TcpStream},
        path::PathBuf,
        thread::{self, JoinHandle},
    };

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("canticle-ai-{}", uid()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn app_with_show(dir: &Path) -> CanticleApp {
        let paths = canticle_store::resolve(Some(dir)).unwrap();
        super::super::library_actions::initialize(&paths).unwrap();
        super::super::library_actions::create_show(&paths, "Test Show").unwrap();
        CanticleApp::with_config(Some(dir), false)
    }

    fn title_item(text: &str) -> Value {
        json!({
            "type": "text",
            "style": "width: 50%; height: 25%; left: 50%; top: 50%; background: #0000ff;",
            "align": "align-items: center;",
            "lines": [{"align": "text-align: center;", "text": [{"value": text, "style": "font-size:50px;"}]}]
        })
    }

    fn action(response: Value) -> ChatAction {
        let message = ChatMessage::parse(&response.to_string()).unwrap();
        match message.role {
            ChatRole::Assistant {
                action: Some(action),
                ..
            } => action,
            _ => panic!("expected an action in {response}"),
        }
    }

    fn creation(kind: &str, name: &str) -> ChatAction {
        action(json!({
            "content": "Here it is!",
            "action": {"type": kind, "data": {"name": name, "color": "#123456", "items": [title_item(name)]}}
        }))
    }

    #[test]
    fn upstream_prompts_and_schemas_are_valid() {
        assert!(STT_CONTROLLER_PROMPT.contains("ANCHOR RULE"));
        assert!(CHAT_SYSTEM_PROMPT.contains("CANTICLE COMPREHENSIVE KNOWLEDGE BASE"));
        let slide = get_slide_chat_system_prompt("slide", &[]);
        let samples: Vec<_> = slide.split("```json\n").skip(1).collect();
        assert_eq!(samples.len(), 3);
        for sample in samples {
            let sample = sample.split_once("```").unwrap().0;
            assert!(serde_json::from_str::<Value>(sample).is_ok());
        }
        assert!(
            get_slide_chat_system_prompt("overlay", &[Item::text("Watermark")])
                .contains("Watermark")
        );
        assert!(get_slide_chat_system_prompt("template", &[]).contains("CURRENT TEMPLATE"));
        for schema in [
            STT_CONTROLLER_SCHEMA,
            CHAT_RESPONSE_SCHEMA,
            SLIDE_CHAT_RESPONSE_SCHEMA,
        ] {
            let raw: Value = serde_json::from_str(schema).unwrap();
            assert_eq!(raw["type"], "object");
            assert_eq!(provider_schema(Provider::Ollama, schema), raw);
            assert_eq!(
                provider_schema(Provider::OpenAI, schema)["additionalProperties"],
                false
            );
            assert_eq!(
                provider_schema(Provider::Anthropic, schema)["additionalProperties"],
                false
            );
        }
        let openai = provider_schema(Provider::OpenAI, CHAT_RESPONSE_SCHEMA);
        let data = &openai["properties"]["action"]["properties"]["data"];
        assert_eq!(
            data["properties"]["color"]["type"],
            json!(["string", "null"])
        );
        assert_eq!(data["required"].as_array().unwrap().len(), 4);
        assert_eq!(
            data["properties"]["items"]["items"]["properties"]["type"]["type"],
            json!(["string", "null"])
        );
        let google = provider_schema(Provider::Google, SLIDE_CHAT_RESPONSE_SCHEMA);
        assert_eq!(google["properties"]["items"]["type"], "array");
        assert_eq!(google["properties"]["items"]["nullable"], true);
    }

    #[test]
    fn key_status_explains_a_session_only_key() {
        assert_eq!(
            key_change_status(true, Persistence::Saved),
            format!(
                "API key saved to {}.",
                crate::secret_store::CREDENTIAL_STORE_NAME
            )
        );
        assert_eq!(
            key_change_status(false, Persistence::Saved),
            "API key removed."
        );
        let kept = key_change_status(true, Persistence::SessionOnly);
        assert!(kept.starts_with("API key kept for this session only."));
        assert!(kept.contains(crate::secret_store::CREDENTIAL_STORE_NEEDED));
        assert!(
            key_change_status(false, Persistence::SessionOnly).contains("may return next launch")
        );
    }

    #[test]
    fn keys_are_provider_specific_and_excluded_from_settings_json() {
        let scratch = Scratch::new();
        let ctx = egui::Context::default();
        let mut app = CanticleApp::with_config(Some(&scratch.0), false);
        app.ai_chat.settings.provider = Some(Provider::OpenAI);
        app.ai_chat.settings.model = "example-model".into();
        app.ai_chat
            .change_key(Provider::OpenAI, Some("openai-test-secret".into()));
        wait_until(&mut app, &ctx, |app| app.ai_chat.key_change.is_none());
        let keys = &app.ai_chat.keys;
        assert_eq!(
            keys.get(Provider::OpenAI).unwrap().as_deref(),
            Some("openai-test-secret")
        );
        keys.set(Provider::Anthropic, Some("anthropic-test-secret"))
            .unwrap();
        keys.set(Provider::OpenAI, None).unwrap();
        assert_eq!(keys.get(Provider::OpenAI).unwrap(), None);
        assert_eq!(
            keys.get(Provider::Anthropic).unwrap().as_deref(),
            Some("anthropic-test-secret")
        );

        let raw = std::fs::read_to_string(scratch.0.join(SETTINGS_FILE)).unwrap();
        assert!(!raw.contains("secret"));
        assert_eq!(
            serde_json::from_str::<Value>(&raw)
                .unwrap()
                .as_object()
                .unwrap()
                .len(),
            3
        );
        let loaded = AiChat::load(&scratch.0);
        assert_eq!(loaded.settings.provider, Some(Provider::OpenAI));
        assert_eq!(loaded.settings.model, "example-model");
    }

    #[test]
    fn action_json_updates_the_slide_library_and_screen_configuration() {
        let scratch = Scratch::new();
        let mut app = app_with_show(&scratch.0);
        let target = app.slide_chat_target().unwrap();
        app.outputs.push(super::super::OutputWindow::blank(
            egui::ViewportId::from_hash_of("ai-test"),
        ));
        app.assign_output_source(0, app.selected);

        let reply = json!({"content": "Updated!", "items": [title_item("Welcome")]});
        let apply = action(reply);
        assert!(apply.kind == ActionKind::ApplyToSlide);
        app.run_ai_action(&target, apply).unwrap();
        let show = app.load_selected_show().unwrap();
        let cursor = LayoutCursor::new(&show).unwrap();
        let new_items = &cursor.current(&show).unwrap().slide.items;
        assert_eq!(app.editbox.as_ref().unwrap().items(), new_items);
        assert_eq!(app.outputs[0].text, "Welcome");
        let style = canticle_styles::BoxStyle::parse(&new_items[0].style);
        assert_eq!(
            (style.left, style.top, style.width, style.height),
            (480.0, 405.0, 960.0, 270.0)
        );
        assert_eq!(style.extra, ["background: #0000ff"]);

        let general = ChatTarget::General;
        app.run_ai_action(&general, creation("CREATE_SLIDE", "Another slide"))
            .unwrap();
        let show = app.load_selected_show().unwrap();
        let cursor = LayoutCursor::new(&show).unwrap();
        assert_eq!(cursor.len(&show), 2);
        let new_slide = cursor.resolve_at(&show, 1).unwrap().slide;
        assert_eq!(
            new_slide.items[0].lines.as_ref().unwrap()[0].text[0].value,
            "Another slide"
        );
        assert_eq!(new_slide.color.as_deref(), Some("#123456"));

        app.goto_slide(1);
        let previous = creation("APPLY_TO_SLIDE", "Wrong slide");
        assert!(app.run_ai_action(&target, previous).is_err());

        app.run_ai_action(&general, creation("CREATE_TEMPLATE", "My lower third"))
            .unwrap();
        app.run_ai_action(&general, creation("CREATE_OVERLAY", "My logo"))
            .unwrap();
        let paths = app.paths.as_ref().unwrap();
        let themes = canticle_store::load_templates(paths).unwrap();
        let props = canticle_store::load_overlays(paths).unwrap();
        for (name, entries) in [("My lower third", themes), ("My logo", props)] {
            let entry = entries.values().find(|entry| entry.name == name).unwrap();
            assert_eq!(
                entry.items[0].lines.as_ref().unwrap()[0].text[0].value,
                name
            );
            assert_eq!(entry.color.as_deref(), Some("#123456"));
        }

        app.screens = super::super::screens::ScreensState::load(&scratch.0);
        let before = app.screens.screens.len();
        app.run_ai_action(&general, creation("CREATE_OUTPUT", "Lobby"))
            .unwrap();
        assert_eq!(app.screens.screens.len(), before + 1);
        app.screens.save_if_changed(Some(&scratch.0));
        let reloaded = super::super::screens::ScreensState::load(&scratch.0);
        assert_eq!(reloaded.screens[before].name, "Lobby");
    }

    fn mock_ollama(
        handler: impl FnOnce(&TcpListener) + Send + 'static,
    ) -> (String, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let worker = thread::spawn(move || handler(&listener));
        (url, worker)
    }

    fn mock_request(listener: &TcpListener, route: &str) -> (TcpStream, Value) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let (mut stream, _) = loop {
            match listener.accept() {
                Ok(accepted) => break accepted,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("expected mock HTTP request on {route}: {error}"),
            }
        };
        // macOS: accepted sockets inherit the listener's non-blocking mode.
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = BufReader::new(&mut stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line.trim_end(), format!("{route} HTTP/1.1"));
        let mut content_length = 0;
        loop {
            line.clear();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            if line.trim().is_empty() {
                break;
            }
            if let Some((key, value)) = line.split_once(':') {
                if key.eq_ignore_ascii_case("Content-Length") {
                    content_length = value.trim().parse().unwrap();
                }
            }
        }
        let mut content = vec![0; content_length];
        reader.read_exact(&mut content).unwrap();
        let content = if content.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&content).unwrap()
        };
        (stream, content)
    }

    fn respond(mut stream: TcpStream, status: &str, headers: &str, value: Value) {
        let payload = value.to_string();
        write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{payload}", payload.len()).unwrap();
    }

    fn ollama_reply(stream: TcpStream, message: Value) {
        respond(
            stream,
            "200 OK",
            "",
            json!({"message": {"role": "assistant", "content": message.to_string()}}),
        );
    }

    fn ollama_config(app: &mut CanticleApp, url: String) {
        app.ai_chat.settings = AiSettings {
            provider: Some(Provider::Ollama),
            model: "mock-model".into(),
            ollama_url: url,
        };
    }

    fn wait_until(
        app: &mut CanticleApp,
        ctx: &egui::Context,
        ready: impl Fn(&CanticleApp) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            app.ai_chat_tick(ctx);
            if ready(app) {
                return;
            }
            assert!(Instant::now() < deadline, "AI worker did not finish");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn ollama_chat_round_trip_uses_history_and_explicit_apply() {
        let (url, server) = mock_ollama(|listener| {
            let (stream, _) = mock_request(listener, "GET /api/tags");
            respond(
                stream,
                "200 OK",
                "",
                json!({"models": [{"name": "mock-model"}]}),
            );
            let (stream, first) = mock_request(listener, "POST /api/chat");
            assert_eq!(first["model"], "mock-model");
            assert_eq!(
                first["format"],
                serde_json::from_str::<Value>(SLIDE_CHAT_RESPONSE_SCHEMA).unwrap()
            );
            assert!(first["messages"][0]["content"]
                .as_str()
                .unwrap()
                .contains("Add your text"));
            assert_eq!(
                first["messages"][1],
                json!({"role": "user", "content": "Make a slide"})
            );
            assert_eq!(first["messages"].as_array().unwrap().len(), 2);
            ollama_reply(
                stream,
                json!({"content": "Welcome slide ready", "items": [title_item("Welcome")]}),
            );

            let (stream, followup) = mock_request(listener, "POST /api/chat");
            let messages = followup["messages"].as_array().unwrap();
            assert_eq!(messages.len(), 4);
            let history: Value =
                serde_json::from_str(messages[2]["content"].as_str().unwrap()).unwrap();
            assert_eq!(history["content"], "Welcome slide ready");
            assert_eq!(
                history["items"][0]["lines"][0]["text"][0]["value"],
                "Welcome"
            );
            assert_eq!(messages[3]["content"], "Now make it a greeting");
            ollama_reply(
                stream,
                json!({"content": "Greeting ready", "items": [title_item("Good morning")]}),
            );
        });
        let scratch = Scratch::new();
        let ctx = egui::Context::default();
        let mut app = app_with_show(&scratch.0);
        ollama_config(&mut app, url);
        app.ai_chat.fetch_models(true);
        wait_until(&mut app, &ctx, |app| app.ai_chat.model_list.is_none());
        assert_eq!(app.ai_chat.models, ["mock-model"]);
        let target = app.slide_chat_target().unwrap();
        for prompt in [" Make a slide ", "Now make it a greeting"] {
            app.ai_chat
                .sessions
                .entry(target.clone())
                .or_default()
                .draft = prompt.into();
            app.ai_chat
                .send_chat(target.clone(), app.editbox.as_ref().unwrap().items());
            wait_until(&mut app, &ctx, |app| app.ai_chat.completion.is_none());
        }
        let session = &app.ai_chat.sessions[&target];
        assert!(session.error.is_none(), "{:?}", session.error);
        let Some(ChatMessage {
            content,
            role:
                ChatRole::Assistant {
                    action: Some(action),
                    applied: false,
                },
        }) = session.messages.last()
        else {
            panic!("missing unapplied Ollama reply");
        };
        assert_eq!(content, "Greeting ready");
        assert_eq!(
            app.editbox.as_ref().unwrap().items()[0]
                .lines
                .as_ref()
                .unwrap()[0]
                .text[0]
                .value,
            "Add your text"
        );
        app.run_ai_action(&target, action.clone()).unwrap();
        assert_eq!(
            app.editbox.as_ref().unwrap().items()[0]
                .lines
                .as_ref()
                .unwrap()[0]
                .text[0]
                .value,
            "Good morning"
        );
        app.ai_chat.clear_chat(&target);
        assert!(!app.ai_chat.sessions.contains_key(&target));
        server.join().unwrap();
    }

    #[test]
    fn detection_accumulates_new_words_and_allows_one_completion() {
        let (url, server) = mock_ollama(|listener| {
            let (stream, payload) = mock_request(listener, "POST /api/chat");
            assert_eq!(
                payload["format"],
                serde_json::from_str::<Value>(STT_CONTROLLER_SCHEMA).unwrap()
            );
            assert!(payload["messages"][0]["content"]
                .as_str()
                .unwrap()
                .contains("ANCHOR RULE"));
            assert_eq!(
                payload["messages"][1]["content"],
                "The service reading is Matthew 18:20"
            );
            ollama_reply(
                stream,
                json!({"type": "scripture", "content": "Matthew 18:20", "confidence": 98}),
            );
        });
        let scratch = Scratch::new();
        let ctx = egui::Context::default();
        let mut app = CanticleApp::with_config(Some(&scratch.0), false);
        app.llm_detect("No provider", 100);
        assert_eq!(app.ai_chat.accumulated_new_words, 0);
        ollama_config(&mut app, url);
        app.llm_detect("   ", 20);
        app.llm_detect("We are introducing the service", 8);
        app.llm_detect("Overlap plus some new words", 6);
        assert!(app.ai_chat.completion.is_none());
        assert_eq!(app.ai_chat.accumulated_new_words, 14);
        app.llm_detect("The service reading is Matthew 18:20", 1);
        assert!(matches!(
            app.ai_chat.completion.as_ref().unwrap().to,
            Destination::Detection
        ));
        assert_eq!(app.ai_chat.accumulated_new_words, 0);
        app.llm_detect("Another full chunk while a request is pending", 17);
        assert_eq!(app.ai_chat.accumulated_new_words, 17);
        app.ai_chat
            .sessions
            .entry(ChatTarget::General)
            .or_default()
            .draft = "Hello".into();
        app.ai_chat.send_chat(ChatTarget::General, &[]);
        assert!(app.ai_chat.sessions[&ChatTarget::General]
            .messages
            .is_empty());
        wait_until(&mut app, &ctx, |app| app.ai_chat.completion.is_none());
        assert_eq!(
            app.llm_poll(),
            Some(LlmMatch {
                kind: "scripture".into(),
                content: "Matthew 18:20".into(),
                confidence: 98
            })
        );
        assert_eq!(app.llm_poll(), None);
        server.join().unwrap();
    }

    #[test]
    fn rate_limit_is_reported_and_blocks_an_immediate_retry() {
        let (url, server) = mock_ollama(|listener| {
            let (stream, _) = mock_request(listener, "POST /api/chat");
            respond(
                stream,
                "429 Too Many Requests",
                "Retry-After: 120\r\n",
                json!({"error": "Rate limit reached."}),
            );
        });
        let scratch = Scratch::new();
        let ctx = egui::Context::default();
        let mut app = CanticleApp::with_config(Some(&scratch.0), false);
        ollama_config(&mut app, url);
        let target = ChatTarget::General;
        app.ai_chat
            .sessions
            .entry(target.clone())
            .or_default()
            .draft = "Hello".into();
        app.ai_chat.send_chat(target.clone(), &[]);
        wait_until(&mut app, &ctx, |app| app.ai_chat.completion.is_none());
        assert_eq!(
            app.ai_chat.sessions[&target].error.as_deref(),
            Some("Rate limit reached. Try again in 120 seconds.")
        );
        assert!(app.ai_chat.retry_wait().is_some());
        assert!(!app.ai_chat.available());
        server.join().unwrap();
    }
}

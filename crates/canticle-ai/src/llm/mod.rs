//! LLM clients over plain HTTP. Port of FreeShow `src/electron/ai/llm`.
//!
//! PUBLIC API CONTRACT - the app is written against exactly these items.

mod http;
mod providers;
mod retry_after;

use reqwest::Method;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Anthropic,
    OpenAI,
    /// xAI Grok — OpenAI-compatible Chat Completions at `api.x.ai`.
    Xai,
    Google,
    Ollama,
}

#[derive(Debug, Clone, Default)]
pub struct Request {
    pub system_prompt: Option<String>,
    pub prompt: String,
    /// Earlier turns as (role "user"/"assistant", content).
    pub messages: Vec<(String, String)>,
    /// When set, ask the provider for JSON matching this schema.
    pub json_schema: Option<serde_json::Value>,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LlmError {
    pub message: String,
    /// Seconds to wait, when the provider rate-limited us.
    pub retry_after: Option<u64>,
}

impl LlmError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retry_after: None,
        }
    }
}

/// Blocking completion; call from a worker thread. `api_key` is ignored for Ollama.
/// The provider's API paths are appended to `base_url` when supplied.
pub fn complete(
    provider: Provider,
    api_key: &str,
    model: &str,
    base_url: Option<&str>,
    request: &Request,
) -> Result<String, LlmError> {
    let model = provider.model_or_default(model);
    let (path, body) = provider.completion(model, request);
    let response = http::request(
        provider,
        api_key,
        base_url,
        Method::POST,
        &path,
        Some(&body),
    )?;
    provider.completion_text(&response)
}

/// Blocking model list for the provider.
pub fn list_models(
    provider: Provider,
    api_key: &str,
    base_url: Option<&str>,
) -> Result<Vec<String>, LlmError> {
    let response = http::request(
        provider,
        api_key,
        base_url,
        Method::GET,
        provider.models_path(),
        None,
    )?;
    Ok(provider.models(&response))
}

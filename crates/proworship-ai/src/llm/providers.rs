use std::{fmt::Write, iter};

use serde_json::{json, Value};

use super::{LlmError, Provider, Request};

impl Provider {
    pub(super) fn base_url(self) -> &'static str {
        match self {
            Self::Anthropic => "https://api.anthropic.com",
            Self::OpenAI => "https://api.openai.com",
            Self::Xai => "https://api.x.ai",
            Self::Google => "https://generativelanguage.googleapis.com",
            Self::Ollama => "http://localhost:11434",
        }
    }

    pub(super) fn model_or_default(self, model: &str) -> &str {
        if !model.is_empty() {
            return model;
        }

        match self {
            Self::Anthropic => "claude-haiku-4-5",
            Self::OpenAI => "gpt-4o-mini",
            Self::Xai => "grok-4-1-fast-non-reasoning",
            Self::Google => "gemini-3.1-flash-lite",
            Self::Ollama => "gemma3:4b",
        }
    }

    pub(super) fn models_path(self) -> &'static str {
        match self {
            Self::Anthropic | Self::OpenAI | Self::Xai => "/v1/models",
            Self::Google => "/v1beta/models",
            Self::Ollama => "/api/tags",
        }
    }

    /// OpenAI Chat Completions wire format (also used by xAI Grok).
    pub fn uses_openai_chat(self) -> bool {
        matches!(self, Self::OpenAI | Self::Xai)
    }

    pub(super) fn completion(self, model: &str, request: &Request) -> (String, Value) {
        let system_prompt = request.system_prompt.as_deref().filter(|s| !s.is_empty());
        let schema = request.json_schema.as_ref();
        // Preserve the f32's shortest decimal when building a JSON Value.
        let temperature: Value = request
            .temperature
            .unwrap_or_default()
            .to_string()
            .parse()
            .unwrap_or_default();

        match self {
            Self::Anthropic => {
                let mut body = json!({
                    "model": model,
                    "max_tokens": request.max_tokens.unwrap_or(4096),
                    "messages": chat_messages(request, None),
                });
                if let Some(system_prompt) = system_prompt {
                    body["system"] = json!(system_prompt);
                }
                if let Some(schema) = schema {
                    body["output_config"] =
                        json!({"format": {"type": "json_schema", "schema": schema}});
                }
                ("/v1/messages".into(), body)
            }
            Self::OpenAI | Self::Xai => {
                let mut body = json!({
                    "model": model,
                    "temperature": temperature,
                    "max_tokens": request.max_tokens.unwrap_or(1024),
                    "messages": chat_messages(request, system_prompt),
                });
                if let Some(schema) = schema {
                    body["response_format"] = json!({
                        "type": "json_schema",
                        "json_schema": {"name": "response_schema", "strict": true, "schema": schema},
                    });
                }
                ("/v1/chat/completions".into(), body)
            }
            Self::Google => (
                format!(
                    "{}/{}:generateContent",
                    self.models_path(),
                    encode_model(model)
                ),
                google_body(model, request, system_prompt, temperature),
            ),
            Self::Ollama => {
                let mut body = json!({
                    "model": model,
                    "stream": false,
                    "options": {"temperature": temperature, "num_predict": request.max_tokens.unwrap_or(1024)},
                    "messages": chat_messages(request, system_prompt),
                });
                if let Some(schema) = schema {
                    body["format"] = schema.clone();
                }
                ("/api/chat".into(), body)
            }
        }
    }

    pub(super) fn completion_text(self, response: &Value) -> Result<String, LlmError> {
        let limit_error = || LlmError::new("Response was cut off at the token limit");
        let text = match self {
            Self::Anthropic => {
                match response["stop_reason"].as_str() {
                    Some("refusal") => {
                        return Err(LlmError::new("Request was refused by the model"))
                    }
                    Some("length" | "max_tokens") => return Err(limit_error()),
                    _ => {}
                }
                response["content"].as_array().and_then(|blocks| {
                    blocks.iter().find(|block| block["type"] == "text")?["text"].as_str()
                })
            }
            Self::OpenAI | Self::Xai => {
                let choice = &response["choices"][0];
                if let Some(reason) = nonempty_text(&choice["message"]["refusal"]) {
                    return Err(LlmError::new(format!(
                        "Request was refused by the model: {reason}"
                    )));
                }
                if choice["finish_reason"] == "length" {
                    return Err(limit_error());
                }
                choice["message"]["content"].as_str()
            }
            Self::Google => return google_text(response),
            Self::Ollama => response["message"]["content"].as_str(),
        };
        Ok(text.unwrap_or_default().to_owned())
    }

    pub(super) fn models(self, response: &Value) -> Vec<String> {
        let field = match self {
            Self::Anthropic | Self::OpenAI | Self::Xai => "data",
            Self::Google | Self::Ollama => "models",
        };
        let mut models: Vec<_> = response[field]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|model| match self {
                Self::Anthropic => model["id"].as_str(),
                Self::OpenAI => model["id"].as_str().filter(|id| {
                    ["gpt-", "o1", "o3"]
                        .iter()
                        .any(|prefix| id.starts_with(prefix))
                }),
                Self::Xai => model["id"].as_str().filter(|id| id.starts_with("grok-")),
                Self::Google => {
                    if !model["supportedGenerationMethods"]
                        .as_array()?
                        .iter()
                        .any(|method| method == "generateContent")
                    {
                        return None;
                    }
                    let name = model["name"].as_str()?;
                    Some(name.strip_prefix("models/").unwrap_or(name))
                }
                Self::Ollama => model["name"].as_str(),
            })
            .map(str::to_owned)
            .collect();
        if self.uses_openai_chat() {
            models.sort_unstable();
        }
        models
    }
}

fn turns(request: &Request) -> impl Iterator<Item = (&str, &str)> {
    request
        .messages
        .iter()
        .map(|(role, content)| (role.as_str(), content.as_str()))
        .chain(iter::once(("user", request.prompt.as_str())))
}

fn chat_messages(request: &Request, system_prompt: Option<&str>) -> Vec<Value> {
    system_prompt
        .map(|content| ("system", content))
        .into_iter()
        .chain(turns(request))
        .map(|(role, content)| json!({"role": role, "content": content}))
        .collect()
}

fn google_body(
    model: &str,
    request: &Request,
    system_prompt: Option<&str>,
    temperature: Value,
) -> Value {
    let default_max_tokens = if model.starts_with("gemini-1.") || model.starts_with("gemini-2.") {
        1024
    } else {
        4096
    };
    let mut generation_config = json!({
        "temperature": temperature,
        "maxOutputTokens": request.max_tokens.unwrap_or(default_max_tokens),
    });
    if model.starts_with("gemini-2.5") {
        let budget = if model.contains("pro") { 128 } else { 0 };
        generation_config["thinkingConfig"] = json!({"thinkingBudget": budget});
    }
    if let Some(mut schema) = request.json_schema.clone() {
        clean_google_schema(&mut schema);
        generation_config["responseMimeType"] = json!("application/json");
        generation_config["responseSchema"] = schema;
    }

    let contents: Vec<_> = turns(request)
        .map(|(role, text)| {
            let role = if role == "assistant" { "model" } else { role };
            json!({"role": role, "parts": [{"text": text}]})
        })
        .collect();
    let mut body = json!({"contents": contents, "generationConfig": generation_config});
    if let Some(system_prompt) = system_prompt {
        body["systemInstruction"] = json!({"parts": [{"text": system_prompt}]});
    }
    body
}

fn clean_google_schema(schema: &mut Value) {
    match schema {
        Value::Object(fields) => {
            fields.remove("additionalProperties");
            fields.values_mut().for_each(clean_google_schema);
        }
        Value::Array(items) => items.iter_mut().for_each(clean_google_schema),
        _ => {}
    }
}

fn google_text(response: &Value) -> Result<String, LlmError> {
    if let Some(reason) = nonempty_text(&response["promptFeedback"]["blockReason"]) {
        return Err(LlmError::new(format!(
            "Request was refused by the model: {reason}"
        )));
    }

    let candidate = &response["candidates"][0];
    let parts = candidate["content"]["parts"].as_array();
    match candidate["finishReason"].as_str() {
        Some("SAFETY") => Err(LlmError::new("Request was refused by the model due to safety reasons")),
        Some("MAX_TOKENS") if parts.is_none() => Err(LlmError::new(
            "The model spent its whole token budget without producing an answer (finishReason MAX_TOKENS)",
        )),
        _ => Ok(parts.into_iter().flatten().filter_map(|part| part["text"].as_str()).collect()),
    }
}

fn nonempty_text(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.is_empty())
}

fn encode_model(model: &str) -> String {
    // Match encodeURIComponent on the model path segment before adding the RPC suffix.
    let mut encoded = String::with_capacity(model.len());
    for byte in model.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            write!(encoded, "%{byte:02X}").expect("writing to a String cannot fail");
        }
    }
    encoded
}

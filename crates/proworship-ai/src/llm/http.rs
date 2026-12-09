use std::{sync::OnceLock, time::Duration};

use reqwest::{
    blocking::Client,
    header::{CONTENT_TYPE, RETRY_AFTER},
    redirect::Policy,
    Method, StatusCode,
};
use serde_json::Value;

use super::{retry_after, LlmError, Provider};

pub(super) fn request(
    provider: Provider,
    api_key: &str,
    base_url: Option<&str>,
    method: Method,
    path: &str,
    body: Option<&Value>,
) -> Result<Value, LlmError> {
    if provider != Provider::Ollama && api_key.is_empty() {
        return Err(LlmError::new("Missing API key"));
    }

    let timeout_seconds = match (provider, body.is_some()) {
        (Provider::Ollama, true) => 30,
        (Provider::Ollama, false) => 10,
        _ => 12,
    };
    let base_url = base_url
        .unwrap_or_else(|| provider.base_url())
        .trim_end_matches('/');
    let url = format!("{base_url}{path}");
    let mut request = client()?
        .request(method, url)
        .timeout(Duration::from_secs(timeout_seconds));
    if provider != Provider::Ollama {
        request = request.header(CONTENT_TYPE, "application/json");
    }
    request = match provider {
        Provider::Anthropic => request
            .header("x-api-key", api_key)
            .header("anthropic-version", "2023-06-01"),
        Provider::OpenAI | Provider::Xai => request.bearer_auth(api_key),
        Provider::Google => request.header("x-goog-api-key", api_key),
        Provider::Ollama => request,
    };
    if let Some(body) = body {
        request = request.json(body);
    }

    let response = request.send().map_err(transport_error)?;
    let status = response.status();
    if status.is_success() {
        return response.json().map_err(transport_error);
    }

    let header_delay = response
        .headers()
        .get(RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(retry_after::header);
    let body = response.json::<Value>().unwrap_or_default();
    let provider_message = [
        body["error"].as_str(),
        body["error"]["message"].as_str(),
        body["message"].as_str(),
    ]
    .into_iter()
    .flatten()
    .find(|message| !message.is_empty());
    let message = provider_message
        .map(str::to_owned)
        .unwrap_or_else(|| match status {
            StatusCode::UNAUTHORIZED => "Invalid API key".into(),
            StatusCode::FORBIDDEN => "Access forbidden".into(),
            StatusCode::NOT_FOUND => "Model not found".into(),
            StatusCode::TOO_MANY_REQUESTS => "Rate limit exceeded".into(),
            status if status.is_server_error() => "Server error".into(),
            status => format!("HTTP {}", status.as_u16()),
        });

    let retry_after = if status == StatusCode::TOO_MANY_REQUESTS {
        header_delay.or_else(|| retry_after::body(&body, provider_message))
    } else {
        None
    };
    Err(LlmError {
        message,
        retry_after,
    })
}

fn client() -> Result<&'static Client, LlmError> {
    static CLIENT: OnceLock<Result<Client, LlmError>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            Client::builder()
                .redirect(Policy::custom(|attempt| {
                    // Reqwest does not automatically strip providers' custom key headers.
                    if attempt
                        .previous()
                        .first()
                        .is_some_and(|url| url.origin() == attempt.url().origin())
                    {
                        Policy::default().redirect(attempt)
                    } else {
                        attempt.stop()
                    }
                }))
                .build()
                .map_err(transport_error)
        })
        .as_ref()
        .map_err(Clone::clone)
}

fn transport_error(error: reqwest::Error) -> LlmError {
    if error.is_timeout() {
        LlmError::new("Request timed out")
    } else {
        LlmError::new(error.without_url().to_string())
    }
}

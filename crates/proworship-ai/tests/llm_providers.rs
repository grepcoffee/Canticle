use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::mpsc,
    thread,
    time::Duration,
};

use proworship_ai::llm::{complete, list_models, LlmError, Provider, Request};
use serde_json::{json, Value};

const KEY: &str = "mock-key";

struct HttpRequest {
    line: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

impl HttpRequest {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }

    fn assert_provider_headers(&self, provider: Provider, post: bool) {
        let header = |name| self.headers.get(name).map(String::as_str);
        assert_eq!(
            header("authorization"),
            provider.uses_openai_chat().then_some("Bearer mock-key")
        );
        assert_eq!(
            header("x-api-key"),
            (provider == Provider::Anthropic).then_some(KEY)
        );
        assert_eq!(
            header("anthropic-version"),
            (provider == Provider::Anthropic).then_some("2023-06-01")
        );
        assert_eq!(
            header("x-goog-api-key"),
            (provider == Provider::Google).then_some(KEY)
        );
        assert_eq!(
            header("content-type"),
            (post || provider != Provider::Ollama).then_some("application/json")
        );
    }
}

fn exchange<T>(
    status: u16,
    reply_headers: &[(&str, &str)],
    reply: Value,
    call: impl FnOnce(&str) -> T,
) -> (HttpRequest, T) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let reply_headers = reply_headers
        .iter()
        .map(|(key, value)| format!("{key}: {value}\r\n"))
        .collect::<String>();
    let (sent, received) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();

        let mut reader = BufReader::new(&mut stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let mut headers = HashMap::new();
        loop {
            let mut field = String::new();
            assert_ne!(
                reader.read_line(&mut field).unwrap(),
                0,
                "incomplete headers"
            );
            if field == "\r\n" {
                break;
            }
            let (name, value) = field.split_once(':').unwrap();
            headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
        }
        let length = headers
            .get("content-length")
            .map_or(0, |value| value.parse().unwrap());
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        let reply = reply.to_string();
        write!(stream,
            "HTTP/1.1 {status} Mock\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{reply_headers}\r\n{reply}",
            reply.len(),
        ).unwrap();

        sent.send(HttpRequest {
            line: line.trim_end().into(),
            headers,
            body,
        })
        .unwrap();
    });
    let result = call(&base_url);
    let request = received
        .recv_timeout(Duration::from_secs(5))
        .expect("no HTTP request reached the mock server");
    server.join().unwrap();
    (request, result)
}

fn structured_request() -> Request {
    Request {
        system_prompt: Some("Follow the schema.".into()),
        prompt: "Current question".into(),
        messages: vec![
            ("user".into(), "Earlier question".into()),
            ("assistant".into(), "Earlier answer".into()),
        ],
        json_schema: Some(json!({
            "type": "object",
            "properties": {"answer": {"anyOf": [{"type": "string"}, {"type": "object", "additionalProperties": false}]}},
            "required": ["answer"],
            "additionalProperties": false,
        })),
        temperature: Some(0.1),
        max_tokens: Some(128),
    }
}

fn expected_chat_history() -> Value {
    json!([
        {"role": "system", "content": "Follow the schema."},
        {"role": "user", "content": "Earlier question"},
        {"role": "assistant", "content": "Earlier answer"},
        {"role": "user", "content": "Current question"},
    ])
}

#[test]
fn anthropic_sends_native_structured_output_and_reads_first_text_block() {
    let provider = Provider::Anthropic;
    let request = structured_request();
    let text = r#"{"answer":"yes"}"#;
    let (http, result) = exchange(
        200,
        &[],
        json!({"stop_reason": "end_turn", "content": [
            {"type": "thinking", "thinking": "hidden"}, {"type": "text", "text": text}, {"type": "text", "text": "later"}
        ]}),
        |base| complete(provider, KEY, "", Some(base), &request),
    );

    assert_eq!(http.line, "POST /v1/messages HTTP/1.1");
    http.assert_provider_headers(provider, true);
    assert_eq!(
        http.json(),
        json!({
            "model": "claude-haiku-4-5",
            "system": "Follow the schema.",
            "messages": &expected_chat_history().as_array().unwrap()[1..],
            "max_tokens": 128,
            "output_config": {"format": {"type": "json_schema", "schema": request.json_schema}},
        })
    );
    assert_eq!(result.unwrap(), text);
}

#[test]
fn openai_sends_strict_response_schema_and_reads_first_choice() {
    let provider = Provider::OpenAI;
    let request = structured_request();
    let text = r#"{"answer":"yes"}"#;
    let (http, result) = exchange(
        200,
        &[],
        json!({"choices": [
            {"finish_reason": "stop", "message": {"content": text}}, {"message": {"content": "later"}}
        ]}),
        |base| complete(provider, KEY, "", Some(base), &request),
    );

    assert_eq!(http.line, "POST /v1/chat/completions HTTP/1.1");
    http.assert_provider_headers(provider, true);
    assert_eq!(
        http.json(),
        json!({
            "model": "gpt-4o-mini",
            "messages": expected_chat_history(),
            "temperature": 0.1,
            "max_tokens": 128,
            "response_format": {"type": "json_schema", "json_schema": {
                "name": "response_schema", "strict": true, "schema": request.json_schema,
            }},
        })
    );
    assert_eq!(result.unwrap(), text);
}

#[test]
fn xai_grok_uses_openai_chat_completions_wire_format() {
    let provider = Provider::Xai;
    let request = structured_request();
    let text = r#"{"answer":"yes"}"#;
    let (http, result) = exchange(
        200,
        &[],
        json!({"choices": [{"finish_reason": "stop", "message": {"content": text}}]}),
        |base| complete(provider, KEY, "", Some(base), &request),
    );

    assert_eq!(http.line, "POST /v1/chat/completions HTTP/1.1");
    http.assert_provider_headers(provider, true);
    assert_eq!(http.json()["model"], "grok-4-1-fast-non-reasoning");
    assert_eq!(result.unwrap(), text);
}

#[test]
fn google_encodes_the_model_builds_native_turns_and_joins_text_parts() {
    let provider = Provider::Google;
    let request = structured_request();
    let (http, result) = exchange(
        200,
        &[],
        json!({"candidates": [{"content": {"parts": [
            {"text": "{\"answer\":"}, {"functionCall": {}}, {"text": "\"yes\"}"}
        ]}}]}),
        |base| {
            complete(
                provider,
                KEY,
                "gemini-2.5-pro/preview:α",
                Some(&format!("{base}/proxy/")),
                &request,
            )
        },
    );

    assert_eq!(
        http.line,
        "POST /proxy/v1beta/models/gemini-2.5-pro%2Fpreview%3A%CE%B1:generateContent HTTP/1.1"
    );
    http.assert_provider_headers(provider, true);
    assert_eq!(
        http.json(),
        json!({
            "systemInstruction": {"parts": [{"text": "Follow the schema."}]},
            "contents": [
                {"role": "user", "parts": [{"text": "Earlier question"}]},
                {"role": "model", "parts": [{"text": "Earlier answer"}]},
                {"role": "user", "parts": [{"text": "Current question"}]},
            ],
            "generationConfig": {
                "temperature": 0.1, "maxOutputTokens": 128,
                "thinkingConfig": {"thinkingBudget": 128},
                "responseMimeType": "application/json",
                "responseSchema": {
                    "type": "object",
                    "properties": {"answer": {"anyOf": [{"type": "string"}, {"type": "object"}]}},
                    "required": ["answer"],
                },
            },
        })
    );
    assert_eq!(result.unwrap(), r#"{"answer":"yes"}"#);
}

#[test]
fn ollama_sends_schema_with_streaming_disabled_and_without_credentials() {
    let provider = Provider::Ollama;
    let request = structured_request();
    let text = r#"{"answer":"yes"}"#;
    let (http, result) = exchange(
        200,
        &[],
        json!({"message": {"role": "assistant", "content": text}}),
        |base| complete(provider, KEY, "", Some(base), &request),
    );

    assert_eq!(http.line, "POST /api/chat HTTP/1.1");
    http.assert_provider_headers(provider, true);
    assert_eq!(
        http.json(),
        json!({
            "model": "gemma3:4b", "stream": false,
            "options": {"temperature": 0.1, "num_predict": 128},
            "messages": expected_chat_history(), "format": request.json_schema,
        })
    );
    assert_eq!(result.unwrap(), text);
}

#[test]
fn sends_provider_defaults_for_plain_completions() {
    let request = Request {
        prompt: "ping".into(),
        system_prompt: Some(String::new()),
        ..Request::default()
    };
    let messages = json!([{"role": "user", "content": "ping"}]);
    let contents = json!([{"role": "user", "parts": [{"text": "ping"}]}]);
    let cases = [
        (
            Provider::Anthropic,
            "claude-mock",
            "/v1/messages",
            json!({"model": "claude-mock", "max_tokens": 4096, "messages": messages}),
            json!({"content": [{"type": "text", "text": "pong"}]}),
        ),
        (
            Provider::OpenAI,
            "gpt-mock",
            "/v1/chat/completions",
            json!({"model": "gpt-mock", "temperature": 0, "max_tokens": 1024, "messages": messages}),
            json!({"choices": [{"message": {"content": "pong"}}]}),
        ),
        (
            Provider::Xai,
            "grok-mock",
            "/v1/chat/completions",
            json!({"model": "grok-mock", "temperature": 0, "max_tokens": 1024, "messages": messages}),
            json!({"choices": [{"message": {"content": "pong"}}]}),
        ),
        (
            Provider::Google,
            "",
            "/v1beta/models/gemini-3.1-flash-lite:generateContent",
            json!({"contents": contents, "generationConfig": {"temperature": 0, "maxOutputTokens": 4096}}),
            json!({"candidates": [{"content": {"parts": [{"text": "pong"}]}}]}),
        ),
        (
            Provider::Google,
            "gemini-2.5-flash",
            "/v1beta/models/gemini-2.5-flash:generateContent",
            json!({"contents": contents, "generationConfig": {"temperature": 0, "maxOutputTokens": 1024, "thinkingConfig": {"thinkingBudget": 0}}}),
            json!({"candidates": [{"content": {"parts": [{"text": "pong"}]}}]}),
        ),
        (
            Provider::Ollama,
            "local-mock",
            "/api/chat",
            json!({"model": "local-mock", "stream": false, "options": {"temperature": 0, "num_predict": 1024}, "messages": messages}),
            json!({"message": {"content": "pong"}}),
        ),
    ];
    for (provider, model, path, body, response) in cases {
        let (http, result) = exchange(200, &[], response, |base| {
            complete(provider, KEY, model, Some(base), &request)
        });
        assert_eq!(http.line, format!("POST {path} HTTP/1.1"));
        http.assert_provider_headers(provider, true);
        assert_eq!(http.json(), body);
        assert_eq!(result.unwrap(), "pong");
    }
}

#[test]
fn lists_provider_models_with_upstream_filters_and_ordering() {
    let cases = [
        (
            Provider::Anthropic,
            "/v1/models",
            json!({"data": [{"display_name": "Sonnet", "id": "claude-b"}, {"id": "claude-a"}]}),
            vec!["claude-b", "claude-a"],
        ),
        (
            Provider::OpenAI,
            "/v1/models",
            json!({"data": [{"id": "o3-mini"}, {"id": "o1"}, {"id": "text-embedding-3"}, {"id": "gpt-4o-mini"}, {"id": "gpt-4o"}, {"id": "o4-mini"}]}),
            vec!["gpt-4o", "gpt-4o-mini", "o1", "o3-mini"],
        ),
        (
            Provider::Xai,
            "/v1/models",
            json!({"data": [{"id": "grok-3"}, {"id": "other"}, {"id": "grok-4-1-fast-non-reasoning"}]}),
            vec!["grok-3", "grok-4-1-fast-non-reasoning"],
        ),
        (
            Provider::Google,
            "/v1beta/models",
            json!({"models": [
                {"name": "models/gemini-b", "supportedGenerationMethods": ["generateContent", "countTokens"]},
                {"name": "models/embedding", "supportedGenerationMethods": ["embedContent"]},
                {"name": "gemini-a", "supportedGenerationMethods": ["generateContent"]},
            ]}),
            vec!["gemini-b", "gemini-a"],
        ),
        (
            Provider::Ollama,
            "/api/tags",
            json!({"models": [{"name": "local:b", "model": "ignored"}, {"name": "local:a"}]}),
            vec!["local:b", "local:a"],
        ),
    ];
    for (provider, path, response, models) in cases {
        let (http, result) = exchange(200, &[], response, |base| {
            list_models(provider, KEY, Some(base))
        });
        assert_eq!(http.line, format!("GET {path} HTTP/1.1"));
        http.assert_provider_headers(provider, false);
        assert!(http.body.is_empty());
        assert_eq!(result.unwrap(), models);
    }
}

#[test]
fn rate_limit_uses_retry_after_header_before_the_body_for_all_providers() {
    for provider in [
        Provider::Anthropic,
        Provider::OpenAI,
        Provider::Xai,
        Provider::Google,
        Provider::Ollama,
    ] {
        let (_, result) = exchange(
            429,
            &[("Retry-After", "17")],
            json!({"error": {"message": "Too many requests", "retry_after": 3}}),
            |base| complete(provider, KEY, "", Some(base), &Request::default()),
        );
        assert_eq!(
            result.unwrap_err(),
            LlmError {
                message: "Too many requests".into(),
                retry_after: Some(17)
            }
        );
    }
}

#[test]
fn rate_limit_accepts_an_http_date_and_provider_body_delays() {
    let cases = [
        (
            Provider::Anthropic,
            vec![("Retry-After", "Thu, 01 Jan 1970 00:00:00 GMT")],
            json!({"error": "Slow down"}),
            "Slow down",
            0,
        ),
        (
            Provider::Anthropic,
            vec![("Retry-After", "invalid")],
            json!({"error": {"message": "Slow down", "retryAfter": 9}}),
            "Slow down",
            9,
        ),
        (
            Provider::Google,
            vec![],
            json!({"error": {"message": "Quota exceeded", "details": [
                {"@type": "type.googleapis.com/google.rpc.QuotaFailure"},
                {"@type": "type.googleapis.com/google.rpc.RetryInfo", "retryDelay": "4.2s"},
            ]}}),
            "Quota exceeded",
            5,
        ),
        (
            Provider::OpenAI,
            vec![],
            json!({"error": {"message": "Please try again in 1m1.25s."}}),
            "Please try again in 1m1.25s.",
            62,
        ),
        (
            Provider::Ollama,
            vec![],
            json!({"message": "Too many requests", "retry_after": "13"}),
            "Too many requests",
            13,
        ),
    ];
    for (provider, headers, body, message, seconds) in cases {
        let (_, result) = exchange(429, &headers, body, |base| {
            list_models(provider, KEY, Some(base))
        });
        assert_eq!(
            result.unwrap_err(),
            LlmError {
                message: message.into(),
                retry_after: Some(seconds)
            }
        );
    }
}

#[test]
fn extracts_error_bodies_and_uses_status_fallbacks() {
    let cases = [
        (
            Provider::Anthropic,
            401,
            json!({"error": {"type": "authentication_error", "message": "Key expired"}}),
            "Key expired",
        ),
        (
            Provider::OpenAI,
            403,
            json!({"message": "Project denied"}),
            "Project denied",
        ),
        (
            Provider::Ollama,
            404,
            json!({"error": "model 'mock' not found"}),
            "model 'mock' not found",
        ),
        (Provider::Google, 401, json!({}), "Invalid API key"),
        (Provider::Google, 403, json!({}), "Access forbidden"),
        (Provider::Google, 404, json!({}), "Model not found"),
        (Provider::Google, 429, json!({}), "Rate limit exceeded"),
        (Provider::Google, 500, json!({}), "Server error"),
        (Provider::Google, 400, json!({}), "HTTP 400"),
    ];
    for (provider, status, body, message) in cases {
        let (_, result) = exchange(status, &[], body, |base| {
            complete(provider, KEY, "", Some(base), &Request::default())
        });
        assert_eq!(
            result.unwrap_err(),
            LlmError {
                message: message.into(),
                retry_after: None
            }
        );
    }
}

#[test]
fn reports_model_refusals_and_token_limits_from_successful_http_responses() {
    let cases = [
        (Provider::Anthropic, json!({"stop_reason": "refusal"}), "Request was refused by the model"),
        (Provider::Anthropic, json!({"stop_reason": "max_tokens"}), "Response was cut off at the token limit"),
        (Provider::OpenAI, json!({"choices": [{"message": {"refusal": "declined"}}]}), "Request was refused by the model: declined"),
        (Provider::OpenAI, json!({"choices": [{"finish_reason": "length"}]}), "Response was cut off at the token limit"),
        (Provider::Google, json!({"promptFeedback": {"blockReason": "BLOCKLIST"}}), "Request was refused by the model: BLOCKLIST"),
        (Provider::Google, json!({"candidates": [{"finishReason": "SAFETY"}]}), "Request was refused by the model due to safety reasons"),
        (Provider::Google, json!({"candidates": [{"finishReason": "MAX_TOKENS"}]}), "The model spent its whole token budget without producing an answer (finishReason MAX_TOKENS)"),
    ];
    for (provider, response, message) in cases {
        let (_, result) = exchange(200, &[], response, |base| {
            complete(provider, KEY, "", Some(base), &Request::default())
        });
        assert_eq!(
            result.unwrap_err(),
            LlmError {
                message: message.into(),
                retry_after: None
            }
        );
    }
}

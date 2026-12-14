//! Text-free background artwork for sermon slides.
//!
//! One provider-neutral request ([`ArtworkRequest`]) and several backends:
//! - [`Backend::Local`]: any Automatic1111-compatible server on this Mac, such as the free
//!   Draw Things app (Settings → API Server, port 7860), Forge or SD.Next. Free, private,
//!   and works offline once a model (e.g. FLUX.2 Klein 4B, Apache 2.0) is downloaded.
//! - [`Backend::OpenAI`] (GPT Image) and [`Backend::Google`] (Imagen): paid cloud models using
//!   the same API keys as the Smart assistant.
//!
//! Sermon words are never drawn into the image: every prompt asks for no lettering, and the
//! text stays editable on the slide above it.

use base64::Engine as _;
use reqwest::blocking::Client;
use serde_json::{json, Value};
use std::time::Duration;

/// Default address of Draw Things' API server (and Automatic1111's).
pub const LOCAL_URL: &str = "http://127.0.0.1:7860";

/// Appended to every prompt: the slide's words are set by Canticle, never by the model.
pub const NO_TEXT: &str =
    "No text, no letters, no words, no numbers, no signage, no watermark, no logo.";
/// Things local models should avoid (cloud models take this as part of the prompt).
pub const NEGATIVE: &str =
    "text, letters, words, typography, writing, caption, signature, watermark, logo, frame, border, low quality, blurry";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backend {
    Local,
    OpenAI,
    Google,
}

impl Backend {
    pub const ALL: [Backend; 3] = [Backend::Local, Backend::OpenAI, Backend::Google];

    pub fn label(self) -> &'static str {
        match self {
            Backend::Local => "On this computer (Draw Things, free)",
            Backend::OpenAI => "OpenAI GPT Image (paid)",
            Backend::Google => "Google Imagen (paid)",
        }
    }

    /// The chat provider whose saved API key this backend uses.
    pub fn key_provider(self) -> Option<crate::llm::Provider> {
        match self {
            Backend::Local => None,
            Backend::OpenAI => Some(crate::llm::Provider::OpenAI),
            Backend::Google => Some(crate::llm::Provider::Google),
        }
    }
}

/// What one background is for; it decides how busy the artwork may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtworkKind {
    /// Title slide: the richest artwork, with calm space in the centre for the title.
    Title,
    /// Scripture, points and lists: quiet and low-contrast so text stays readable.
    Content,
    /// Section breaks and closing: between the two.
    Section,
}

impl ArtworkKind {
    pub const ALL: [ArtworkKind; 3] = [
        ArtworkKind::Title,
        ArtworkKind::Content,
        ArtworkKind::Section,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ArtworkKind::Title => "Title",
            ArtworkKind::Content => "Scripture & points",
            ArtworkKind::Section => "Sections",
        }
    }

    fn composition(self) -> &'static str {
        match self {
            ArtworkKind::Title => "Rich, detailed artwork framing the edges, with a calm open area in the centre",
            ArtworkKind::Content => "A quiet, minimal, low-contrast background with a large plain area for reading; only faint detail near the edges",
            ArtworkKind::Section => "Atmospheric artwork with a soft open centre",
        }
    }
}

/// Suggested settings for a local (Automatic1111-compatible) model. They suit SD 1.5 / SDXL
/// checkpoints; distilled models such as FLUX.2 [klein] want their own few-step settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sampler {
    /// Automatic1111 sampler name (Draw Things accepts the same names).
    pub name: &'static str,
    pub steps: u32,
    pub cfg_scale: f32,
}

/// How one style's artwork should look, for every backend.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArtDirection {
    /// What to paint: medium, subject, palette and mood. Never asks for lettering.
    pub prompt: &'static str,
    /// What this style should avoid, on top of the shared no-text terms ([`NEGATIVE`]).
    pub negative: &'static str,
    /// Suggested local sampler settings.
    pub sampler: Sampler,
}

impl ArtDirection {
    /// The full negative prompt: the shared no-text terms first, then the style's own.
    pub fn negative_prompt(&self) -> String {
        let extra = self.negative.trim().trim_matches(',').trim();
        if extra.is_empty() {
            NEGATIVE.into()
        } else {
            format!("{NEGATIVE}, {extra}")
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArtworkRequest {
    pub prompt: String,
    pub negative_prompt: String,
    pub width: u32,
    pub height: u32,
    pub seed: Option<u64>,
    /// Local sampler settings; `None` keeps whatever the local server is set to.
    pub sampler: Option<Sampler>,
}

impl ArtworkRequest {
    /// A widescreen background in the style's art `direction` for `theme`.
    pub fn new(direction: &ArtDirection, theme: &str, kind: ArtworkKind) -> Self {
        let theme = theme.trim();
        let theme = if theme.is_empty() {
            String::new()
        } else {
            format!(" Inspired by the theme \u{201c}{theme}\u{201d}.")
        };
        Self {
            prompt: format!(
                "{}.{theme} {}. 16:9 widescreen presentation background, full-bleed. {NO_TEXT}",
                direction.prompt.trim_end_matches('.'),
                kind.composition()
            ),
            negative_prompt: direction.negative_prompt(),
            // 16:9 and multiples of 64, small enough for an 8–16 GB Mac.
            width: 1344,
            height: 768,
            seed: None,
            sampler: Some(direction.sampler),
        }
    }
}

/// A finished image (PNG or JPEG bytes as returned by the backend).
#[derive(Debug, Clone, PartialEq)]
pub struct Artwork {
    pub bytes: Vec<u8>,
    pub extension: &'static str,
}

// ---- request / response shapes (pure, tested) ------------------------------------------

/// POST {base}/sdapi/v1/txt2img
fn local_body(request: &ArtworkRequest) -> Value {
    let mut body = json!({
        "prompt": request.prompt,
        "negative_prompt": request.negative_prompt,
        "width": request.width,
        "height": request.height,
        "batch_size": 1,
    });
    if let Some(seed) = request.seed {
        body["seed"] = json!(seed);
    }
    if let Some(sampler) = request.sampler {
        body["sampler_name"] = json!(sampler.name);
        body["steps"] = json!(sampler.steps);
        body["cfg_scale"] = json!(sampler.cfg_scale);
    }
    body
}

/// POST https://api.openai.com/v1/images/generations
fn openai_body(request: &ArtworkRequest) -> Value {
    json!({
        "model": "gpt-image-1",
        "prompt": format!("{} Avoid: {}.", request.prompt, request.negative_prompt),
        "size": "1536x1024",
        "quality": "medium",
        "n": 1,
    })
}

/// POST https://generativelanguage.googleapis.com/v1beta/models/{model}:predict
fn google_body(request: &ArtworkRequest) -> Value {
    json!({
        "instances": [{ "prompt": request.prompt }],
        "parameters": { "sampleCount": 1, "aspectRatio": "16:9", "negativePrompt": request.negative_prompt },
    })
}

const GOOGLE_MODEL: &str = "imagen-4.0-generate-001";

/// The JSON body `backend` is sent for `request` (pure: no network).
pub fn request_body(backend: Backend, request: &ArtworkRequest) -> Value {
    match backend {
        Backend::Local => local_body(request),
        Backend::OpenAI => openai_body(request),
        Backend::Google => google_body(request),
    }
}

fn decode(base64: &str) -> anyhow::Result<Artwork> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(base64.trim())
        .map_err(|e| anyhow::anyhow!("The image data could not be read ({e})."))?;
    let extension = if bytes.starts_with(b"\x89PNG") {
        "png"
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        "jpg"
    } else {
        anyhow::bail!("The server did not return a PNG or JPEG image.");
    };
    Ok(Artwork { bytes, extension })
}

fn parse_reply(backend: Backend, reply: &Value) -> anyhow::Result<Artwork> {
    let image = match backend {
        Backend::Local => reply["images"][0].as_str(),
        Backend::OpenAI => reply["data"][0]["b64_json"].as_str(),
        Backend::Google => reply["predictions"][0]["bytesBase64Encoded"].as_str(),
    };
    match image {
        Some(image) => decode(image),
        None => {
            let reason = [
                reply["error"]["message"].as_str(),
                reply["error"].as_str(),
                reply["detail"].as_str(),
            ]
            .into_iter()
            .flatten()
            .next()
            .unwrap_or(
                "The server returned no image (it may have been blocked by a safety filter).",
            );
            anyhow::bail!("{reason}")
        }
    }
}

// ---- transport ---------------------------------------------------------------------------

fn client() -> anyhow::Result<Client> {
    Ok(Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()?)
}

/// Generate one image. Blocking: call from a worker thread. Local generation on an M1 can
/// take a few minutes, so the timeout is long.
pub fn generate(
    backend: Backend,
    api_key: &str,
    local_url: &str,
    request: &ArtworkRequest,
) -> anyhow::Result<Artwork> {
    let client = client()?;
    let call = match backend {
        Backend::Local => client
            .post(format!("{}/sdapi/v1/txt2img", base(local_url)))
            .timeout(Duration::from_secs(900))
            .json(&request_body(backend, request)),
        Backend::OpenAI => client
            .post("https://api.openai.com/v1/images/generations")
            .timeout(Duration::from_secs(240))
            .bearer_auth(require_key(api_key)?)
            .json(&request_body(backend, request)),
        Backend::Google => client
            .post(format!(
                "https://generativelanguage.googleapis.com/v1beta/models/{GOOGLE_MODEL}:predict"
            ))
            .timeout(Duration::from_secs(240))
            .header("x-goog-api-key", require_key(api_key)?)
            .json(&request_body(backend, request)),
    };
    let response = call
        .send()
        .map_err(|e| connection_error(backend, local_url, &e))?;
    let status = response.status();
    let reply: Value = response.json().unwrap_or_default();
    if !status.is_success() && parse_reply(backend, &reply).is_err() {
        let detail = parse_reply(backend, &reply)
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        anyhow::bail!("HTTP {}: {detail}", status.as_u16());
    }
    parse_reply(backend, &reply)
}

/// Is the local server up? Returns the loaded model's name when the server reports it.
pub fn check_local(local_url: &str) -> anyhow::Result<Option<String>> {
    let reply: Value = client()?
        .get(format!("{}/sdapi/v1/options", base(local_url)))
        .timeout(Duration::from_secs(5))
        .send()
        .map_err(|e| connection_error(Backend::Local, local_url, &e))?
        .json()
        .unwrap_or_default();
    Ok(reply["sd_model_checkpoint"]
        .as_str()
        .or(reply["model"].as_str())
        .map(str::to_owned))
}

fn base(url: &str) -> &str {
    let url = url.trim().trim_end_matches('/');
    if url.is_empty() {
        LOCAL_URL
    } else {
        url
    }
}

fn require_key(key: &str) -> anyhow::Result<&str> {
    if key.trim().is_empty() {
        anyhow::bail!("Save an API key for this provider in Settings → Smart.");
    }
    Ok(key.trim())
}

fn connection_error(backend: Backend, local_url: &str, error: &reqwest::Error) -> anyhow::Error {
    match backend {
        Backend::Local if error.is_connect() => anyhow::anyhow!(
            "Nothing is answering at {}. Open Draw Things, turn on its API Server (HTTP, port 7860), and download a model such as FLUX.2 [klein] 4B.",
            base(local_url)
        ),
        _ if error.is_timeout() => anyhow::anyhow!("The image took too long to generate."),
        _ => anyhow::anyhow!("Could not reach the image service: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIRECTION: ArtDirection = ArtDirection {
        prompt: "Antique botanical engraving on aged paper",
        negative: "neon colours",
        sampler: Sampler {
            name: "DPM++ 2M Karras",
            steps: 28,
            cfg_scale: 6.5,
        },
    };

    fn direction(prompt: &'static str) -> ArtDirection {
        ArtDirection {
            prompt,
            ..DIRECTION
        }
    }

    const PNG_1X1: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

    #[test]
    fn prompts_ask_for_text_free_widescreen_art_and_quiet_content_backgrounds() {
        let r = ArtworkRequest::new(&DIRECTION, "Abundant Grace", ArtworkKind::Content);
        assert!(r
            .prompt
            .starts_with("Antique botanical engraving on aged paper."));
        assert!(r.prompt.contains("\u{201c}Abundant Grace\u{201d}"));
        assert!(r.prompt.contains("quiet, minimal"));
        assert!(r.prompt.ends_with(NO_TEXT));
        assert_eq!((r.width % 64, r.height % 64), (0, 0));
        assert!((r.width as f32 / r.height as f32 - 16.0 / 9.0).abs() < 0.03);
        assert!(
            !ArtworkRequest::new(&direction("x"), "  ", ArtworkKind::Title)
                .prompt
                .contains("theme")
        );
        // The style's own negatives follow the shared no-text terms.
        assert_eq!(r.negative_prompt, format!("{NEGATIVE}, neon colours"));
        assert_eq!(
            ArtDirection {
                negative: " ",
                ..DIRECTION
            }
            .negative_prompt(),
            NEGATIVE
        );
        assert_eq!(r.sampler, Some(DIRECTION.sampler));
    }

    #[test]
    fn each_backend_gets_its_own_request_shape() {
        let mut r = ArtworkRequest::new(&direction("x"), "y", ArtworkKind::Title);
        let local = request_body(Backend::Local, &r);
        assert_eq!(local["width"], 1344);
        assert_eq!(local["negative_prompt"], r.negative_prompt.as_str());
        assert_eq!(local["sampler_name"], "DPM++ 2M Karras");
        assert_eq!(
            (local["steps"].as_u64(), local["cfg_scale"].as_f64()),
            (Some(28), Some(6.5))
        );
        assert!(local.get("seed").is_none());
        r.seed = Some(7);
        assert_eq!(request_body(Backend::Local, &r)["seed"], 7);
        r.sampler = None;
        assert!(
            request_body(Backend::Local, &r)
                .get("sampler_name")
                .is_none(),
            "keeps the server's own settings"
        );
        let openai = request_body(Backend::OpenAI, &r);
        assert_eq!(openai["size"], "1536x1024");
        assert!(openai["prompt"].as_str().unwrap().contains("Avoid: text"));
        assert!(openai["prompt"].as_str().unwrap().contains("neon colours"));
        assert!(
            openai.get("steps").is_none(),
            "cloud models take no sampler settings"
        );
        let google = request_body(Backend::Google, &r);
        assert_eq!(google["parameters"]["aspectRatio"], "16:9");
        assert_eq!(
            google["parameters"]["negativePrompt"],
            r.negative_prompt.as_str()
        );
    }

    #[test]
    fn replies_are_decoded_or_explained() {
        let local = json!({"images": [PNG_1X1], "parameters": {}});
        assert_eq!(
            parse_reply(Backend::Local, &local).unwrap().extension,
            "png"
        );
        let openai = json!({"data": [{"b64_json": PNG_1X1}]});
        assert!(parse_reply(Backend::OpenAI, &openai)
            .unwrap()
            .bytes
            .starts_with(b"\x89PNG"));
        let google =
            json!({"predictions": [{"bytesBase64Encoded": PNG_1X1, "mimeType": "image/png"}]});
        assert!(parse_reply(Backend::Google, &google).is_ok());
        let blocked = json!({"predictions": []});
        assert!(parse_reply(Backend::Google, &blocked)
            .unwrap_err()
            .to_string()
            .contains("safety filter"));
        let error = json!({"error": {"message": "Invalid API key"}});
        assert_eq!(
            parse_reply(Backend::OpenAI, &error)
                .unwrap_err()
                .to_string(),
            "Invalid API key"
        );
        assert!(
            parse_reply(Backend::Local, &json!({"images": ["aGVsbG8="]})).is_err(),
            "not an image"
        );
    }

    /// A one-shot stand-in for Draw Things' API server on a random local port.
    fn fake_server(
        status: &'static str,
        body: String,
    ) -> (String, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buf = [0u8; 8192];
            loop {
                let n = stream.read(&mut buf).unwrap();
                request.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&request);
                if let Some(end) = text.find("\r\n\r\n") {
                    let length = text[..end]
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if request.len() >= end + 4 + length {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            String::from_utf8_lossy(&request).into_owned()
        });
        (url, handle)
    }

    #[test]
    fn generates_through_a_local_automatic1111_server() {
        let (url, server) = fake_server("200 OK", json!({"images": [PNG_1X1]}).to_string());
        let request = ArtworkRequest::new(
            &direction("Botanical engraving"),
            "Grace",
            ArtworkKind::Title,
        );
        let art = generate(Backend::Local, "", &url, &request).unwrap();
        assert_eq!(art.extension, "png");
        let sent = server.join().unwrap();
        assert!(sent.starts_with("POST /sdapi/v1/txt2img "), "{sent}");
        assert!(sent.contains("\"negative_prompt\""));
        assert!(
            sent.contains("\"sampler_name\":\"DPM++ 2M Karras\""),
            "{sent}"
        );
        assert!(
            !sent.to_ascii_lowercase().contains("authorization"),
            "no key is sent to a local server"
        );

        let (url, server) = fake_server(
            "500 Internal Server Error",
            json!({"detail": "No model loaded"}).to_string(),
        );
        let error = generate(Backend::Local, "", &url, &request)
            .unwrap_err()
            .to_string();
        server.join().unwrap();
        assert_eq!(error, "HTTP 500: No model loaded");

        let (url, server) = fake_server(
            "200 OK",
            json!({"sd_model_checkpoint": "flux_2_klein_4b"}).to_string(),
        );
        assert_eq!(
            check_local(&url).unwrap().as_deref(),
            Some("flux_2_klein_4b")
        );
        server.join().unwrap();
    }

    #[test]
    fn an_absent_local_server_explains_how_to_set_up_draw_things() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let error = check_local(&format!("http://127.0.0.1:{port}"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("Draw Things"), "{error}");
    }

    #[test]
    fn local_url_defaults_and_cloud_needs_a_key() {
        assert_eq!(base(""), LOCAL_URL);
        assert_eq!(
            base(" http://studio-mac.local:7860/ "),
            "http://studio-mac.local:7860"
        );
        assert!(require_key(" ").is_err());
        assert_eq!(Backend::Local.key_provider(), None);
    }
}

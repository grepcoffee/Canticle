//! YouVersion Platform REST client - the optional online Bible source.
//!
//! The App Key travels only in the `X-YVP-App-Key` request header, never in a URL.
//! Release builds may ship ProWorship's public client id; Keychain overrides are
//! optional. Responses are cached in memory only, honouring the server's
//! `Cache-Control` (`max-age` / `no-store`): nothing is written to disk and no
//! entry is served past its `max-age` (see [`cache`]).
//!
//! Every network function has an `_at` form taking an explicit base URL so tests can
//! point it at a local mock server.

use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub use cache::{CacheDirective, ResponseCache};
pub use errors::YouVersionError;

pub const API_BASE: &str = "https://api.youversion.com/v1";
pub const APP_KEY_HEADER: &str = "X-YVP-App-Key";
/// Where an operator manages App Keys and per-version licences.
pub const PORTAL_URL: &str = "https://platform.youversion.com";
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
/// Bible lists are paged by the API; this bounds how many pages one call follows.
const MAX_LIST_PAGES: usize = 10;

/// One entry of the Bible list (`GET /bibles`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BibleSummary {
    pub id: u32,
    #[serde(default)]
    pub abbreviation: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub localized_abbreviation: String,
    #[serde(default)]
    pub localized_title: String,
    #[serde(default)]
    pub language_tag: String,
}

impl BibleSummary {
    /// Short label for pickers ("NIV"), falling back to the title.
    pub fn label(&self) -> String {
        first_non_empty(&[
            &self.localized_abbreviation,
            &self.abbreviation,
            &self.localized_title,
            &self.title,
        ])
        .map_or_else(|| format!("Bible {}", self.id), str::to_owned)
    }

    pub fn full_title(&self) -> String {
        first_non_empty(&[&self.localized_title, &self.title])
            .map_or_else(|| self.label(), str::to_owned)
    }
}

/// `GET /bibles/{id}`: the licence text a passage must be shown with.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BibleDetail {
    pub id: u32,
    #[serde(default)]
    pub abbreviation: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub localized_abbreviation: String,
    #[serde(default)]
    pub localized_title: String,
    #[serde(default)]
    pub copyright: String,
    #[serde(default)]
    pub promotional_content: String,
}

/// `GET /bibles/{id}/passages/{usfm}`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Passage {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub reference: String,
    #[serde(default)]
    pub content: String,
}

fn first_non_empty<'a>(values: &[&'a String]) -> Option<&'a str> {
    values.iter().map(|v| v.trim()).find(|v| !v.is_empty())
}

/// The credit line that must accompany a passage on the preview and live output, or
/// `None` when the licence information is incomplete (callers then refuse to present).
pub fn attribution(bible: &BibleDetail, passage: &Passage) -> Option<String> {
    let version = first_non_empty(&[
        &bible.localized_abbreviation,
        &bible.abbreviation,
        &bible.localized_title,
        &bible.title,
    ])?;
    let copyright = bible.copyright.trim();
    let reference = passage.reference.trim();
    if copyright.is_empty() || reference.is_empty() {
        return None;
    }
    Some(format!(
        "{reference} ({version})\n{copyright}\nScripture via YouVersion"
    ))
}

/// A decoded response plus how the server allowed it to be cached.
#[derive(Debug, Clone, PartialEq)]
pub struct Fetched<T> {
    pub value: T,
    pub cache: CacheDirective,
}

pub mod errors {
    use std::fmt;

    /// Everything that can go wrong talking to YouVersion, each with its own
    /// operator-facing message ([`YouVersionError::user_message`]).
    #[derive(Debug, Clone, PartialEq)]
    pub enum YouVersionError {
        /// No App Key has been saved.
        MissingKey,
        /// 401: the key is not recognised.
        BadKey,
        /// 403: the key is valid but not licensed for this version/feature.
        Forbidden,
        /// 404: unknown version or passage.
        NotFound,
        /// 429: too many requests.
        RateLimited { retry_after_secs: Option<u64> },
        /// 5xx.
        Server(u16),
        /// Any other non-success status.
        Http(u16),
        /// The request did not finish in time.
        Timeout,
        /// The server could not be reached.
        Offline(String),
        /// The reply was not the JSON we expected.
        BadResponse(String),
    }

    impl YouVersionError {
        pub fn from_status(status: u16, retry_after_secs: Option<u64>) -> Self {
            match status {
                401 => Self::BadKey,
                403 => Self::Forbidden,
                404 => Self::NotFound,
                429 => Self::RateLimited { retry_after_secs },
                500..=599 => Self::Server(status),
                other => Self::Http(other),
            }
        }

        pub fn user_message(&self) -> String {
            match self {
                Self::MissingKey => "Add your YouVersion App Key in Settings › Bible.".into(),
                Self::BadKey => "YouVersion rejected the App Key. Check it in Settings › Bible.".into(),
                Self::Forbidden => "This App Key is not licensed for that Bible version. Request it in the YouVersion portal, then try again.".into(),
                Self::NotFound => "YouVersion has no such passage in this version.".into(),
                Self::RateLimited { retry_after_secs: Some(s) } => format!("YouVersion is rate limiting requests. Try again in {s} seconds."),
                Self::RateLimited { retry_after_secs: None } => "YouVersion is rate limiting requests. Try again in a minute.".into(),
                Self::Server(status) => format!("YouVersion is having trouble (HTTP {status}). Try again shortly, or use a local Bible."),
                Self::Http(status) => format!("YouVersion returned an unexpected response (HTTP {status})."),
                Self::Timeout => "YouVersion took too long to answer. Check the connection, or use a local Bible.".into(),
                Self::Offline(_) => "Can't reach YouVersion. You appear to be offline; local Bibles still work.".into(),
                Self::BadResponse(_) => "YouVersion sent a reply ProWorship couldn't read.".into(),
            }
        }
    }

    impl fmt::Display for YouVersionError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(&self.user_message())
        }
    }

    impl std::error::Error for YouVersionError {}

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::youversion::mock::{serve, Reply};
        use crate::youversion::{get_passage_at, list_bibles_at, Client};
        use std::time::Duration;

        #[test]
        fn statuses_map_to_distinct_messages() {
            let errors = [
                YouVersionError::from_status(401, None),
                YouVersionError::from_status(403, None),
                YouVersionError::from_status(404, None),
                YouVersionError::from_status(429, Some(7)),
                YouVersionError::from_status(503, None),
                YouVersionError::Timeout,
                YouVersionError::Offline("refused".into()),
                YouVersionError::MissingKey,
            ];
            let messages: Vec<String> = errors.iter().map(YouVersionError::user_message).collect();
            for (i, a) in messages.iter().enumerate() {
                for b in &messages[i + 1..] {
                    assert_ne!(a, b);
                }
            }
            assert_eq!(errors[0], YouVersionError::BadKey);
            assert_eq!(
                errors[3],
                YouVersionError::RateLimited {
                    retry_after_secs: Some(7)
                }
            );
            assert!(messages[3].contains("7 seconds"));
        }

        #[tokio::test]
        async fn http_errors_surface_as_typed_errors_without_leaking_the_key() {
            for (status, expected) in [
                ("401 Unauthorized", YouVersionError::BadKey),
                ("403 Forbidden", YouVersionError::Forbidden),
                ("404 Not Found", YouVersionError::NotFound),
                ("500 Internal Server Error", YouVersionError::Server(500)),
            ] {
                let (base, server) = serve(vec![Reply::status(status)]);
                let err = list_bibles_at(&base, "secret-key", None).await.unwrap_err();
                server.join().unwrap();
                assert_eq!(err, expected);
                assert!(!err.user_message().contains("secret-key"));
            }
        }

        #[tokio::test]
        async fn rate_limit_reads_retry_after() {
            let (base, server) = serve(vec![
                Reply::status("429 Too Many Requests").header("Retry-After", "12")
            ]);
            let err = get_passage_at(&base, "k", 111, "JHN.3.16")
                .await
                .unwrap_err();
            server.join().unwrap();
            assert_eq!(
                err,
                YouVersionError::RateLimited {
                    retry_after_secs: Some(12)
                }
            );
        }

        #[tokio::test]
        async fn unreachable_host_is_offline_not_a_panic() {
            // Bind then drop so the port is closed.
            let port = std::net::TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            let err = list_bibles_at(&format!("http://127.0.0.1:{port}/v1"), "k", None)
                .await
                .unwrap_err();
            assert!(matches!(err, YouVersionError::Offline(_)), "{err:?}");
        }

        #[tokio::test]
        async fn slow_server_times_out() {
            let (base, server) = serve(vec![
                Reply::status("200 OK").stall(Duration::from_millis(600))
            ]);
            let client = Client::new(base, "k").with_timeout(Duration::from_millis(100));
            let err = client.list_bibles(None).await.unwrap_err();
            server.join().unwrap();
            assert_eq!(err, YouVersionError::Timeout);
        }

        #[tokio::test]
        async fn garbage_body_is_a_bad_response() {
            let (base, server) = serve(vec![Reply::json("200 OK", "not json")]);
            let err = list_bibles_at(&base, "k", None).await.unwrap_err();
            server.join().unwrap();
            assert!(matches!(err, YouVersionError::BadResponse(_)));
        }
    }
}

pub mod cache {
    //! In-memory response cache honouring `Cache-Control: max-age` and `no-store`.
    //! Entries are never served past their `max-age`; responses with `no-store`/`no-cache`,
    //! a zero or missing `max-age` are not kept.

    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub struct CacheDirective {
        pub max_age: Option<Duration>,
        pub no_store: bool,
    }

    impl CacheDirective {
        /// Parses a `Cache-Control` header value. `no-cache` is treated like `no-store`
        /// (we cannot revalidate, so we simply don't keep the response).
        pub fn parse(header: Option<&str>) -> Self {
            let mut out = CacheDirective::default();
            for token in header.unwrap_or_default().split(',') {
                let token = token.trim().to_ascii_lowercase();
                if token == "no-store" || token == "no-cache" {
                    out.no_store = true;
                } else if let Some(value) = token.strip_prefix("max-age=") {
                    if let Ok(secs) = value.trim().trim_matches('"').parse::<u64>() {
                        out.max_age = Some(Duration::from_secs(secs));
                    }
                }
            }
            out
        }

        /// How long the response may be reused, if at all.
        pub fn ttl(&self) -> Option<Duration> {
            if self.no_store {
                return None;
            }
            self.max_age.filter(|age| !age.is_zero())
        }
    }

    struct Entry {
        body: String,
        expires: Instant,
    }

    /// Cache of raw response bodies keyed by request path + query (never the App Key).
    #[derive(Default)]
    pub struct ResponseCache {
        entries: Mutex<HashMap<String, Entry>>,
    }

    impl ResponseCache {
        pub fn get(&self, key: &str) -> Option<String> {
            self.get_at(key, Instant::now())
        }

        pub fn put(&self, key: &str, body: &str, directive: CacheDirective) {
            self.put_at(key, body, directive, Instant::now());
        }

        pub fn get_at(&self, key: &str, now: Instant) -> Option<String> {
            let mut entries = self.entries.lock().ok()?;
            match entries.get(key) {
                Some(entry) if now < entry.expires => Some(entry.body.clone()),
                Some(_) => {
                    entries.remove(key);
                    None
                }
                None => None,
            }
        }

        pub fn put_at(&self, key: &str, body: &str, directive: CacheDirective, now: Instant) {
            let Ok(mut entries) = self.entries.lock() else {
                return;
            };
            match directive.ttl() {
                Some(ttl) => {
                    entries.insert(
                        key.to_owned(),
                        Entry {
                            body: body.to_owned(),
                            expires: now + ttl,
                        },
                    );
                }
                None => {
                    entries.remove(key);
                }
            }
        }

        pub fn len(&self) -> usize {
            self.entries.lock().map_or(0, |e| e.len())
        }

        pub fn is_empty(&self) -> bool {
            self.len() == 0
        }

        pub fn clear(&self) {
            if let Ok(mut entries) = self.entries.lock() {
                entries.clear();
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::youversion::mock::{serve, Reply};
        use crate::youversion::Client;

        #[test]
        fn parses_max_age_and_no_store() {
            assert_eq!(
                CacheDirective::parse(Some("public, max-age=3600")).max_age,
                Some(Duration::from_secs(3600))
            );
            assert_eq!(
                CacheDirective::parse(Some("Max-Age=\"60\"")).ttl(),
                Some(Duration::from_secs(60))
            );
            assert!(CacheDirective::parse(Some("no-store")).no_store);
            assert!(CacheDirective::parse(Some("max-age=60, no-store"))
                .ttl()
                .is_none());
            assert!(CacheDirective::parse(Some("max-age=0")).ttl().is_none());
            assert!(CacheDirective::parse(Some("max-age=soon")).ttl().is_none());
            assert!(CacheDirective::parse(None).ttl().is_none());
        }

        #[test]
        fn expired_entries_are_not_served() {
            let cache = ResponseCache::default();
            let t0 = Instant::now();
            cache.put_at("k", "body", CacheDirective::parse(Some("max-age=10")), t0);
            assert_eq!(
                cache.get_at("k", t0 + Duration::from_secs(9)).as_deref(),
                Some("body")
            );
            assert_eq!(
                cache.get_at("k", t0 + Duration::from_secs(10)),
                None,
                "exactly at max-age is stale"
            );
            assert!(cache.is_empty(), "stale entry evicted on read");
        }

        #[test]
        fn no_store_and_missing_headers_are_not_kept_and_evict_older_copies() {
            let cache = ResponseCache::default();
            cache.put("a", "1", CacheDirective::parse(Some("max-age=60")));
            cache.put("a", "2", CacheDirective::parse(Some("no-store")));
            assert_eq!(cache.get("a"), None);
            cache.put("b", "1", CacheDirective::parse(None));
            assert!(cache.is_empty());
        }

        #[tokio::test]
        async fn client_serves_repeat_requests_from_memory_until_max_age() {
            let body = r#"{"data":[{"id":111,"abbreviation":"NIV"}]}"#;
            // Only ONE reply is queued: a second network call would find no server reply
            // (the mock panics when asked for an extra connection it was not given).
            let (base, server) = serve(vec![
                Reply::json("200 OK", body).header("Cache-Control", "max-age=300")
            ]);
            let client = Client::new(base, "k");
            let first = client.list_bibles(Some("en")).await.unwrap();
            let second = client.list_bibles(Some("en")).await.unwrap();
            server.join().unwrap();
            assert_eq!(first, second);
            assert_eq!(first[0].id, 111);
        }

        #[tokio::test]
        async fn client_refetches_when_no_store() {
            let body = r#"{"data":[]}"#;
            let (base, server) = serve(vec![
                Reply::json("200 OK", body).header("Cache-Control", "no-store"),
                Reply::json("200 OK", body).header("Cache-Control", "no-store"),
            ]);
            let client = Client::new(base, "k");
            client.list_bibles(None).await.unwrap();
            client.list_bibles(None).await.unwrap();
            server.join().unwrap();
        }
    }
}

/// Builds an HTTP client; `timeout` bounds the whole request.
fn http(timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .unwrap_or_default()
}

fn map_transport(error: reqwest::Error) -> YouVersionError {
    if error.is_timeout() {
        YouVersionError::Timeout
    } else {
        YouVersionError::Offline(error.to_string())
    }
}

/// One GET. The App Key goes in the header only. Returns the body and the server's
/// cache directive, or a typed error.
async fn get_text_at(
    base_url: &str,
    app_key: &str,
    path_and_query: &str,
    timeout: Duration,
) -> Result<(String, CacheDirective), YouVersionError> {
    let app_key = app_key.trim();
    if app_key.is_empty() {
        return Err(YouVersionError::MissingKey);
    }
    let response = http(timeout)
        .get(format!(
            "{}{path_and_query}",
            base_url.trim_end_matches('/')
        ))
        .header(APP_KEY_HEADER, app_key)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(map_transport)?;
    let status = response.status();
    if !status.is_success() {
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok());
        return Err(YouVersionError::from_status(status.as_u16(), retry_after));
    }
    let directive = CacheDirective::parse(
        response
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
    );
    let body = response.text().await.map_err(map_transport)?;
    Ok((body, directive))
}

fn parse<T: serde::de::DeserializeOwned>(body: &str) -> Result<T, YouVersionError> {
    serde_json::from_str(body).map_err(|e| YouVersionError::BadResponse(e.to_string()))
}

#[derive(Deserialize)]
struct BiblePage {
    #[serde(default)]
    data: Vec<BibleSummary>,
    #[serde(default)]
    next_page_token: Option<String>,
}

fn bibles_path(language: Option<&str>, page_token: Option<&str>) -> String {
    let mut query = Vec::new();
    if let Some(language) = language.map(str::trim).filter(|l| !l.is_empty()) {
        query.push(format!("language_ranges%5B%5D={}", urlencode(language)));
    }
    if let Some(token) = page_token {
        query.push(format!("page_token={}", urlencode(token)));
    }
    if query.is_empty() {
        "/bibles".to_owned()
    } else {
        format!("/bibles?{}", query.join("&"))
    }
}

/// `GET /bibles`: the versions this App Key can see (first pages only). `language` is a
/// BCP 47 range such as `en`; `None` lists every language.
pub async fn list_bibles_at(
    base_url: &str,
    app_key: &str,
    language: Option<&str>,
) -> Result<Fetched<Vec<BibleSummary>>, YouVersionError> {
    list_bibles_with(base_url, app_key, language, DEFAULT_TIMEOUT, None).await
}

async fn list_bibles_with(
    base_url: &str,
    app_key: &str,
    language: Option<&str>,
    timeout: Duration,
    cache: Option<&ResponseCache>,
) -> Result<Fetched<Vec<BibleSummary>>, YouVersionError> {
    let mut all = Vec::new();
    let mut token: Option<String> = None;
    let mut directive = CacheDirective::default();
    for page in 0..MAX_LIST_PAGES {
        let path = bibles_path(language, token.as_deref());
        let (body, page_directive) = fetch_cached(base_url, app_key, &path, timeout, cache).await?;
        if page == 0 {
            directive = page_directive;
        }
        let page: BiblePage = parse(&body)?;
        all.extend(page.data);
        match page.next_page_token.filter(|t| !t.is_empty()) {
            Some(next) => token = Some(next),
            None => break,
        }
    }
    Ok(Fetched {
        value: all,
        cache: directive,
    })
}

/// `GET /bibles/{id}`.
pub async fn get_bible_at(
    base_url: &str,
    app_key: &str,
    bible_id: u32,
) -> Result<Fetched<BibleDetail>, YouVersionError> {
    get_bible_with(base_url, app_key, bible_id, DEFAULT_TIMEOUT, None).await
}

async fn get_bible_with(
    base_url: &str,
    app_key: &str,
    bible_id: u32,
    timeout: Duration,
    cache: Option<&ResponseCache>,
) -> Result<Fetched<BibleDetail>, YouVersionError> {
    let (body, cache) = fetch_cached(
        base_url,
        app_key,
        &format!("/bibles/{bible_id}"),
        timeout,
        cache,
    )
    .await?;
    Ok(Fetched {
        value: parse(&body)?,
        cache,
    })
}

/// `GET /bibles/{id}/passages/{usfm}?format=text`. `passage_id` is a USFM reference such
/// as `JHN.3.16` or `JHN.3.16-18`.
pub async fn get_passage_at(
    base_url: &str,
    app_key: &str,
    bible_id: u32,
    passage_id: &str,
) -> Result<Fetched<Passage>, YouVersionError> {
    get_passage_with(
        base_url,
        app_key,
        bible_id,
        passage_id,
        DEFAULT_TIMEOUT,
        None,
    )
    .await
}

async fn get_passage_with(
    base_url: &str,
    app_key: &str,
    bible_id: u32,
    passage_id: &str,
    timeout: Duration,
    cache: Option<&ResponseCache>,
) -> Result<Fetched<Passage>, YouVersionError> {
    let path = format!(
        "/bibles/{bible_id}/passages/{}?format=text",
        urlencode(passage_id)
    );
    let (body, cache) = fetch_cached(base_url, app_key, &path, timeout, cache).await?;
    Ok(Fetched {
        value: parse(&body)?,
        cache,
    })
}

async fn fetch_cached(
    base_url: &str,
    app_key: &str,
    path: &str,
    timeout: Duration,
    cache: Option<&ResponseCache>,
) -> Result<(String, CacheDirective), YouVersionError> {
    if app_key.trim().is_empty() {
        return Err(YouVersionError::MissingKey);
    }
    if let Some(body) = cache.and_then(|c| c.get(&cache_key(base_url, path))) {
        return Ok((body, CacheDirective::default()));
    }
    let (body, directive) = get_text_at(base_url, app_key, path, timeout).await?;
    if let Some(cache) = cache {
        cache.put(&cache_key(base_url, path), &body, directive);
    }
    Ok((body, directive))
}

fn cache_key(base_url: &str, path: &str) -> String {
    format!("{}{path}", base_url.trim_end_matches('/'))
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// A configured client with a shared in-memory cache. Cheap to clone.
#[derive(Clone)]
pub struct Client {
    base_url: String,
    app_key: String,
    timeout: Duration,
    cache: Arc<ResponseCache>,
}

impl Client {
    pub fn new(base_url: impl Into<String>, app_key: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            app_key: app_key.into(),
            timeout: DEFAULT_TIMEOUT,
            cache: Arc::default(),
        }
    }

    /// The production endpoint.
    pub fn production(app_key: impl Into<String>) -> Self {
        Self::new(API_BASE, app_key)
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Reuse an existing cache (so the cache survives a key re-save or settings change).
    pub fn with_cache(mut self, cache: Arc<ResponseCache>) -> Self {
        self.cache = cache;
        self
    }

    pub async fn list_bibles(
        &self,
        language: Option<&str>,
    ) -> Result<Vec<BibleSummary>, YouVersionError> {
        Ok(list_bibles_with(
            &self.base_url,
            &self.app_key,
            language,
            self.timeout,
            Some(&self.cache),
        )
        .await?
        .value)
    }

    pub async fn get_bible(&self, bible_id: u32) -> Result<BibleDetail, YouVersionError> {
        Ok(get_bible_with(
            &self.base_url,
            &self.app_key,
            bible_id,
            self.timeout,
            Some(&self.cache),
        )
        .await?
        .value)
    }

    pub async fn get_passage(
        &self,
        bible_id: u32,
        passage_id: &str,
    ) -> Result<Passage, YouVersionError> {
        Ok(get_passage_with(
            &self.base_url,
            &self.app_key,
            bible_id,
            passage_id,
            self.timeout,
            Some(&self.cache),
        )
        .await?
        .value)
    }

    /// Passage text plus its attribution. `attribution` is `None` when the licence
    /// information is incomplete; callers must not present such a passage.
    pub async fn passage_with_attribution(
        &self,
        bible_id: u32,
        passage_id: &str,
    ) -> Result<(Passage, Option<String>), YouVersionError> {
        let passage = self.get_passage(bible_id, passage_id).await?;
        let bible = self.get_bible(bible_id).await?;
        let credit = attribution(&bible, &passage);
        Ok((passage, credit))
    }
}

#[cfg(test)]
pub(crate) mod mock {
    //! A one-shot-per-reply HTTP mock on 127.0.0.1 (same approach as the PCO tests). Each
    //! queued [`Reply`] answers exactly one request, and asserts the App Key header is
    //! present and absent from the request line.

    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::thread;
    use std::time::{Duration, Instant};

    pub const TEST_KEY: &str = "secret-key";

    pub struct Reply {
        status: &'static str,
        body: String,
        headers: Vec<(&'static str, String)>,
        stall: Option<Duration>,
        expect_key: Option<&'static str>,
    }

    impl Reply {
        pub fn status(status: &'static str) -> Self {
            Self {
                status,
                body: String::new(),
                headers: Vec::new(),
                stall: None,
                expect_key: None,
            }
        }

        pub fn json(status: &'static str, body: &str) -> Self {
            let mut reply = Self::status(status);
            reply.body = body.to_owned();
            reply
        }

        pub fn header(mut self, name: &'static str, value: &str) -> Self {
            self.headers.push((name, value.to_owned()));
            self
        }

        pub fn stall(mut self, how_long: Duration) -> Self {
            self.stall = Some(how_long);
            self
        }

        /// Assert this exact key arrives in the header.
        pub fn expect_key(mut self, key: &'static str) -> Self {
            self.expect_key = Some(key);
            self
        }
    }

    /// Serves `replies` in order on an ephemeral port; returns the base URL (ending in
    /// `/v1`) and a handle whose `join` panics if the server saw a problem.
    pub fn serve(replies: Vec<Reply>) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let handle = thread::spawn(move || {
            for reply in replies {
                let deadline = Instant::now() + Duration::from_secs(5);
                let mut connection = loop {
                    match listener.accept() {
                        Ok((connection, _)) => break connection,
                        Err(err)
                            if err.kind() == std::io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            thread::sleep(Duration::from_millis(5))
                        }
                        Err(err) => panic!("mock never received an expected request: {err}"),
                    }
                };
                connection.set_nonblocking(false).unwrap();
                connection
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(&mut connection);
                let mut request_line = String::new();
                reader.read_line(&mut request_line).unwrap();
                assert!(request_line.starts_with("GET /v1/"), "{request_line}");
                let expected = reply.expect_key.unwrap_or(TEST_KEY);
                assert!(
                    !request_line.contains(expected),
                    "App Key must never appear in the URL: {request_line}"
                );
                let mut key_header = None;
                let mut line = String::new();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap() == 0 || line.trim().is_empty() {
                        break;
                    }
                    if let Some((name, value)) = line.trim_end().split_once(':') {
                        if name.eq_ignore_ascii_case("x-yvp-app-key") {
                            key_header = Some(value.trim().to_owned());
                        }
                    }
                }
                if reply.expect_key.is_some() {
                    assert_eq!(
                        key_header.as_deref(),
                        reply.expect_key,
                        "X-YVP-App-Key header"
                    );
                } else {
                    assert!(key_header.is_some(), "X-YVP-App-Key header missing");
                }
                if let Some(stall) = reply.stall {
                    thread::sleep(stall);
                }
                let mut head = format!("HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n", reply.status, reply.body.len());
                for (name, value) in &reply.headers {
                    head.push_str(&format!("{name}: {value}\r\n"));
                }
                // The client may have timed out and hung up: ignore write errors.
                let _ = write!(connection, "{head}\r\n{}", reply.body);
            }
        });
        (base, handle)
    }
}

#[cfg(test)]
mod tests {
    use super::mock::{serve, Reply};
    use super::*;

    const KEY: &str = "secret-key";

    #[tokio::test]
    async fn lists_bibles_with_the_app_key_header_and_never_in_the_url() {
        let body = r#"{"data":[
            {"id":111,"abbreviation":"NIV","title":"New International Version","language_tag":"en","localized_abbreviation":"NIV","localized_title":"New International Version"},
            {"id":3034,"abbreviation":"BSB","title":"Berean Standard Bible","language_tag":"en"}],
            "total_size":2}"#;
        let (base, server) = serve(vec![Reply::json("200 OK", body).expect_key(KEY)]);
        let listed = list_bibles_at(&base, &format!("  {KEY}  "), Some("en"))
            .await
            .unwrap();
        server.join().unwrap();
        assert_eq!(listed.value.len(), 2);
        assert_eq!(listed.value[0].label(), "NIV");
        assert_eq!(listed.value[1].label(), "BSB");
        assert_eq!(listed.value[1].full_title(), "Berean Standard Bible");
        assert_eq!(listed.cache, CacheDirective::default());
    }

    #[tokio::test]
    async fn follows_next_page_token() {
        let (base, server) = serve(vec![
            Reply::json(
                "200 OK",
                r#"{"data":[{"id":1,"abbreviation":"A"}],"next_page_token":"abc"}"#,
            ),
            Reply::json("200 OK", r#"{"data":[{"id":2,"abbreviation":"B"}]}"#),
        ]);
        let listed = list_bibles_at(&base, KEY, None).await.unwrap();
        server.join().unwrap();
        assert_eq!(
            listed.value.iter().map(|b| b.id).collect::<Vec<_>>(),
            [1, 2]
        );
    }

    #[tokio::test]
    async fn fetches_a_passage_and_builds_its_attribution() {
        let (base, server) = serve(vec![
            Reply::json("200 OK", r#"{"id":"JHN.3.16","reference":"John 3:16","content":"For God so loved the world…"}"#).header("Cache-Control", "max-age=60"),
            Reply::json("200 OK", r#"{"id":111,"abbreviation":"NIV","copyright":"Copyright © 2011 Biblica, Inc."}"#),
        ]);
        let client = Client::new(base, KEY);
        let (passage, credit) = client
            .passage_with_attribution(111, "JHN.3.16")
            .await
            .unwrap();
        server.join().unwrap();
        assert_eq!(passage.content, "For God so loved the world…");
        let credit = credit.unwrap();
        assert!(
            credit.contains("John 3:16 (NIV)")
                && credit.contains("Biblica")
                && credit.contains("YouVersion")
        );
    }

    #[test]
    fn attribution_is_withheld_when_licence_text_is_missing() {
        let passage = Passage {
            id: "JHN.3.16".into(),
            reference: "John 3:16".into(),
            content: "x".into(),
        };
        let no_copyright = BibleDetail {
            id: 1,
            abbreviation: "NIV".into(),
            ..Default::default()
        };
        assert_eq!(attribution(&no_copyright, &passage), None);
        let no_version = BibleDetail {
            id: 1,
            copyright: "© X".into(),
            ..Default::default()
        };
        assert_eq!(attribution(&no_version, &passage), None);
        let ok = BibleDetail {
            id: 1,
            abbreviation: "NIV".into(),
            copyright: "© X".into(),
            ..Default::default()
        };
        assert!(attribution(
            &ok,
            &Passage {
                reference: String::new(),
                ..passage.clone()
            }
        )
        .is_none());
        assert!(attribution(&ok, &passage).is_some());
    }

    #[tokio::test]
    async fn an_empty_key_never_touches_the_network() {
        let err = list_bibles_at("http://127.0.0.1:1/v1", "   ", None)
            .await
            .unwrap_err();
        assert_eq!(err, YouVersionError::MissingKey);
    }

    #[test]
    fn passage_ids_are_url_encoded() {
        assert_eq!(urlencode("JHN.3.16-18"), "JHN.3.16-18");
        assert_eq!(urlencode("a b/c"), "a%20b%2Fc");
    }
}

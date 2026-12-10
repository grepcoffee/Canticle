//! Planning Center Services (PCO) integration - OAuth2 login + importing a real Plan as
//! a `proworship_model::Project`, the same "Plan" concept ProPresenter's own Planning
//! Center panel uses (log in -> pick a Service Type -> pick a Plan -> import).
//!
//! Confirmed against real PCO documentation (not guessed): OAuth2 endpoints are
//! `https://api.planningcenteronline.com/oauth/{authorize,token}` (standard
//! Authorization Code flow - `client_id`/`redirect_uri`/`response_type=code`/`scope`,
//! then a token POST); the Services API resource shapes (`ServiceType`/`Plan`/
//! `PlanItem`/`Song`/`Arrangement`, JSON:API envelope) match the real attribute names
//! (`title`, `sort_date`, `series_title`, `sequence`, `item_type`, `song_id`,
//! `arrangement_id`, etc.) documented at Planning Center's own developer docs and
//! corroborated by Planning Center's public `developers` GitHub org and third-party API
//! clients that mirror the same schema.
//!
//! **Requires a real registered OAuth application** (free, a few minutes, at
//! <https://api.planningcenteronline.com/oauth/applications> while logged into a real
//! Planning Center account) to actually log in - this module's HTTP calls are real, not
//! mocked, but they need a real `client_id`/`client_secret`/`redirect_uri` the caller
//! supplies; there is no bundled FreeShow-owned PCO app to ship against here.

use serde::{Deserialize, Serialize};

pub const AUTHORIZE_URL: &str = "https://api.planningcenteronline.com/oauth/authorize";
pub const TOKEN_URL: &str = "https://api.planningcenteronline.com/oauth/token";
pub(crate) const API_BASE: &str = "https://api.planningcenteronline.com/services/v2";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OAuthConfig {
    pub client_id: String,
    /// Empty for a public app (one anyone can download cannot keep a secret): the login
    /// is then protected by PKCE alone, as Planning Center's own PKCE example does.
    pub client_secret: String,
    pub redirect_uri: String,
}

/// PKCE (RFC 7636) pair for one login: the verifier stays in the app, the S256
/// challenge goes in the browser URL, so an intercepted code is useless on its own.
#[derive(Debug, Clone)]
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

impl Pkce {
    pub fn new() -> Self {
        Self::from_verifier(base64url(&random_bytes::<32>()))
    }

    pub fn from_verifier(verifier: String) -> Self {
        let challenge = base64url(&sha256(verifier.as_bytes()));
        Self {
            verifier,
            challenge,
        }
    }
}

impl Default for Pkce {
    fn default() -> Self {
        Self::new()
    }
}

/// Builds the real PCO authorize URL to open in the user's system browser - the first
/// step of the same login flow ProPresenter's Planning Center panel uses. The user
/// types their username and password on Planning Center's page, never in this app.
pub fn authorize_url(config: &OAuthConfig, state: &str, pkce: &Pkce) -> String {
    let redirect = urlencode(&config.redirect_uri);
    format!(
        "{AUTHORIZE_URL}?client_id={}&redirect_uri={redirect}&response_type=code&scope=services&state={}&code_challenge={}&code_challenge_method=S256",
        config.client_id, urlencode(state), pkce.challenge
    )
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    #[cfg(unix)]
    {
        use std::io::Read;
        if std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut out))
            .is_ok()
        {
            return out;
        }
    }
    // Fallback: OS-seeded SipHash keys mixed with time; only reached off-unix.
    use std::hash::{BuildHasher, Hasher};
    for (i, chunk) in out.chunks_mut(8).enumerate() {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_usize(i);
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        );
        chunk.copy_from_slice(&h.finish().to_le_bytes()[..chunk.len()]);
    }
    out
}

fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len() * 4 / 3 + 2);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, b)| acc | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..=chunk.len() {
            out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

/// SHA-256 (FIPS 180-4), only for the PKCE challenge.
fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for block in msg.chunks(64) {
        let mut w = [0u32; 64];
        for (i, word) in block.chunks(4).enumerate().take(16) {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, v) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(v);
        }
    }
    let mut out = [0u8; 32];
    for (i, v) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    out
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

#[derive(Debug, Clone, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    pub token_type: String,
    #[serde(default)]
    pub expires_in: Option<i64>,
}

/// Exchanges a real OAuth authorization code (from the redirect callback) for a real
/// access token via the real PCO token endpoint. Each function here builds its own
/// short-lived `reqwest::Client` rather than taking one as a parameter - these are
/// infrequent, user-initiated calls (login, browse plans, import), not a hot path, so
/// callers don't need to manage a client's lifetime just to call into this module.
pub async fn exchange_code(
    config: &OAuthConfig,
    code: &str,
    pkce: &Pkce,
) -> anyhow::Result<TokenResponse> {
    let mut form = vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("client_id", config.client_id.as_str()),
        ("redirect_uri", config.redirect_uri.as_str()),
        ("code_verifier", pkce.verifier.as_str()),
    ];
    if !config.client_secret.is_empty() {
        form.push(("client_secret", config.client_secret.as_str()));
    }
    token_request(&form, "token exchange").await
}

/// Renews an expired access token without asking the user to log in again.
pub async fn refresh_access_token(
    config: &OAuthConfig,
    refresh_token: &str,
) -> anyhow::Result<TokenResponse> {
    let mut form = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", config.client_id.as_str()),
    ];
    if !config.client_secret.is_empty() {
        form.push(("client_secret", config.client_secret.as_str()));
    }
    token_request(&form, "token refresh").await
}

async fn token_request(form: &[(&str, &str)], what: &str) -> anyhow::Result<TokenResponse> {
    let resp = reqwest::Client::new()
        .post(TOKEN_URL)
        .form(form)
        .send()
        .await?;
    if !resp.status().is_success() {
        anyhow::bail!(
            "PCO {what} failed: HTTP {} - {}",
            resp.status(),
            resp.text().await.unwrap_or_default()
        );
    }
    Ok(resp.json().await?)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ServiceType {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Plan {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub series_title: Option<String>,
    #[serde(default)]
    pub sort_date: Option<String>,
    #[serde(default)]
    pub items_count: Option<i64>,
    /// PCO's human-readable date string, e.g. "March 1, 2026".
    #[serde(default)]
    pub dates: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlanItem {
    pub id: String,
    #[serde(default)]
    pub title: Option<String>,
    pub sequence: i64,
    /// Real PCO values include "song", "header", "media", "item" (plus others for
    /// scripture-reading-style elements); this crate doesn't enumerate them as an enum
    /// since the real set is extensible per-ServiceType via `custom_item_types`.
    pub item_type: String,
    #[serde(default)]
    pub length: Option<i64>,
    #[serde(default)]
    pub song_id: Option<String>,
    #[serde(default)]
    pub arrangement_id: Option<String>,
    /// This plan item's arrangement order, when it overrides the song's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_arrangement_sequence: Option<Vec<String>>,
    /// Free-text line under the title ("Welcome by Prince").
    #[serde(default)]
    pub description: Option<String>,
    /// Song key ("A"), from the PlanItem's `key_name`.
    #[serde(default)]
    pub key_name: Option<String>,
    /// Arrangement name ("Bethel Arrangement"), from the included Arrangement.
    #[serde(default)]
    pub arrangement_name: Option<String>,
    /// "pre" / "during" / "post".
    #[serde(default)]
    pub service_position: Option<String>,
}

#[derive(Debug, Deserialize)]
struct JsonApiAttrs<T> {
    id: String,
    attributes: T,
}

#[derive(Debug, Deserialize)]
struct JsonApiList<T> {
    data: Vec<JsonApiAttrs<T>>,
}

#[derive(Debug, Deserialize)]
struct ServiceTypeAttrs {
    name: String,
}

#[derive(Debug, Deserialize)]
struct PlanAttrs {
    title: String,
    #[serde(default)]
    series_title: Option<String>,
    #[serde(default)]
    sort_date: Option<String>,
    #[serde(default)]
    items_count: Option<i64>,
    #[serde(default)]
    dates: Option<String>,
}

pub(crate) async fn get_response_at(
    token: &str,
    base_url: &str,
    path: &str,
) -> reqwest::Result<reqwest::Response> {
    let request = reqwest::Client::new().get(format!("{base_url}{path}"));
    // A Personal Access Token is "application_id:secret" over HTTP Basic (PCO's
    // single-church option, no OAuth app redirect needed); OAuth tokens never contain ':'.
    let request = match token.split_once(':') {
        Some((app_id, secret)) => request.basic_auth(app_id, Some(secret)),
        None => request.bearer_auth(token),
    };
    request.send().await
}

pub(crate) async fn get_json<T: serde::de::DeserializeOwned>(
    token: &str,
    path: &str,
) -> anyhow::Result<T> {
    let resp = get_response_at(token, API_BASE, path).await?;
    if !resp.status().is_success() {
        anyhow::bail!(
            "PCO API request to {path} failed: HTTP {} - {}",
            resp.status(),
            resp.text().await.unwrap_or_default()
        );
    }
    Ok(resp.json().await?)
}

pub async fn list_service_types(token: &str) -> anyhow::Result<Vec<ServiceType>> {
    let list: JsonApiList<ServiceTypeAttrs> = get_json(token, "/service_types").await?;
    Ok(list
        .data
        .into_iter()
        .map(|e| ServiceType {
            id: e.id,
            name: e.attributes.name,
        })
        .collect())
}

/// How many past plans the list keeps above the upcoming ones (last Sunday's
/// service can still be opened the day after, as in ProPresenter).
pub const RECENT_PAST_PLANS: usize = 3;

/// The most recent past plans (oldest first) followed by every upcoming plan.
pub async fn list_plans(token: &str, service_type_id: &str) -> anyhow::Result<Vec<Plan>> {
    let to_plans = |list: JsonApiList<PlanAttrs>| -> Vec<Plan> {
        list.data
            .into_iter()
            .map(|e| Plan {
                id: e.id,
                title: e.attributes.title,
                series_title: e.attributes.series_title,
                sort_date: e.attributes.sort_date,
                items_count: e.attributes.items_count,
                dates: e.attributes.dates,
            })
            .collect()
    };
    let future = to_plans(
        get_json(
            token,
            &format!(
                "/service_types/{service_type_id}/plans?filter=future&order=sort_date&per_page=100"
            ),
        )
        .await?,
    );
    // Past plans are a convenience: a failure here must not hide the upcoming ones.
    let past = match get_json(token, &format!("/service_types/{service_type_id}/plans?filter=past&order=-sort_date&per_page={RECENT_PAST_PLANS}")).await {
        Ok(list) => to_plans(list),
        Err(_) => Vec::new(),
    };
    Ok(merge_recent_plans(past, future))
}

/// `past` arrives newest first; the result is oldest first, without duplicates.
pub fn merge_recent_plans(mut past: Vec<Plan>, future: Vec<Plan>) -> Vec<Plan> {
    past.truncate(RECENT_PAST_PLANS);
    past.reverse();
    past.retain(|p| !future.iter().any(|f| f.id == p.id));
    past.extend(future);
    past
}

pub async fn list_plan_items(
    token: &str,
    service_type_id: &str,
    plan_id: &str,
) -> anyhow::Result<Vec<PlanItem>> {
    let doc: serde_json::Value = get_json(token, &format!("/service_types/{service_type_id}/plans/{plan_id}/items?include=arrangement&per_page=100")).await?;
    parse_plan_items(&doc)
}

/// Parses a PlanItems JSON:API document. Song/arrangement ids live under
/// `relationships`; arrangement names come from the `included` resources.
pub fn parse_plan_items(doc: &serde_json::Value) -> anyhow::Result<Vec<PlanItem>> {
    use serde_json::Value;
    let text = |v: &Value| {
        v.as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let rel_id = |item: &Value, name: &str| {
        item.pointer(&format!("/relationships/{name}/data/id"))
            .and_then(text)
    };
    let arrangements: std::collections::HashMap<String, String> = doc["included"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["type"] == "Arrangement")
        .filter_map(|r| Some((text(&r["id"])?, text(&r["attributes"]["name"])?)))
        .collect();
    let data = doc["data"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("PCO items response has no data array"))?;
    data.iter()
        .map(|item| {
            let attrs = &item["attributes"];
            let arrangement_id =
                rel_id(item, "arrangement").or_else(|| text(&attrs["arrangement_id"]));
            Ok(PlanItem {
                id: text(&item["id"]).ok_or_else(|| anyhow::anyhow!("PCO item without id"))?,
                title: text(&attrs["title"]),
                sequence: attrs["sequence"].as_i64().unwrap_or(0),
                item_type: text(&attrs["item_type"]).unwrap_or_else(|| "item".into()),
                length: attrs["length"].as_i64(),
                song_id: rel_id(item, "song").or_else(|| text(&attrs["song_id"])),
                arrangement_name: arrangement_id
                    .as_ref()
                    .and_then(|id| arrangements.get(id).cloned()),
                arrangement_id,
                custom_arrangement_sequence: item["custom_arrangement_sequence"]
                    .as_array()
                    .or_else(|| attrs["custom_arrangement_sequence"].as_array())
                    .map(|sequence| {
                        sequence
                            .iter()
                            .filter_map(|label| label.as_str().map(str::to_owned))
                            .collect()
                    }),
                description: text(&attrs["description"]),
                key_name: text(&attrs["key_name"]),
                service_position: text(&attrs["service_position"]),
            })
        })
        .collect()
}

/// Simplified title for matching a PCO song to a library show: lowercase letters and
/// digits only, so "Be Thou My Vision" matches "Be Thou my Vision!".
pub fn song_match_key(title: &str) -> String {
    title
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The line under a song title, as in PCO's export: "Bethel Arrangement in A".
fn song_subtitle(item: &PlanItem) -> Option<String> {
    let parts = match (&item.arrangement_name, &item.key_name) {
        (Some(a), Some(k)) => Some(format!("{a} in {k}")),
        (Some(a), None) => Some(a.clone()),
        (None, Some(k)) => Some(format!("Key of {k}")),
        (None, None) => None,
    };
    match (parts, &item.description) {
        (Some(p), Some(d)) => Some(format!("{p} - {d}")),
        (p, d) => p.or_else(|| d.clone()),
    }
}

/// Converts an imported Plan into a FreeShow plan in the same header/item format used
/// for manually built plans: PCO headers become section headers; songs link to a
/// library show when `find_show` matches the title, otherwise (like every other item)
/// they become named placeholders that can be linked later. Descriptions and
/// arrangement/key go into the entry notes, lengths into `duration`.
pub fn plan_to_project(
    plan: &Plan,
    items: &[PlanItem],
    parent_folder: &str,
    find_show: &dyn Fn(&str) -> Option<(String, String)>,
) -> proworship_model::Project {
    use proworship_model::ProjectShowRef;
    let mut sorted = items.to_vec();
    sorted.sort_by_key(|i| i.sequence);

    let shows = sorted
        .into_iter()
        .map(|item| {
            let name = item.title.clone().unwrap_or_else(|| "Untitled".to_string());
            let placeholder_id = format!("pco-{}", item.id);
            let mut entry = match item.item_type.as_str() {
                "header" => ProjectShowRef::header(placeholder_id, &name),
                "song" => match find_show(&name) {
                    Some((show_id, show_name)) => ProjectShowRef::show(show_id, &show_name),
                    None => ProjectShowRef::placeholder(placeholder_id, &name),
                },
                _ => ProjectShowRef::placeholder(placeholder_id, &name),
            };
            if !entry.is_header() {
                let notes = if item.item_type == "song" {
                    song_subtitle(&item)
                } else {
                    item.description.clone()
                };
                entry.set_notes(notes.as_deref());
                entry.set_duration_secs(
                    item.length
                        .and_then(|l| u32::try_from(l).ok())
                        .filter(|l| *l > 0),
                );
                entry.set_service_position(item.service_position.as_deref());
                if item.item_type == "song" {
                    entry.set_pco_arrangement(item.arrangement_name.as_deref());
                    if let Some(key) = item
                        .key_name
                        .as_deref()
                        .map(str::trim)
                        .filter(|key| !key.is_empty())
                    {
                        entry
                            .extra
                            .insert("key".into(), serde_json::Value::from(key));
                    }
                }
            }
            entry.provider_item_id = Some(item.id);
            // What Planning Center gave, so a later update can tell the operator's
            // edits (kept) from Planning Center's changes (taken).
            entry.extra.insert(
                PCO_BASE_KEY.into(),
                serde_json::json!({
                    "id": entry.show_ref.id,
                    "name": entry.show_ref.name.as_deref().map(str::trim),
                    "notes": entry.notes(),
                    "duration": entry.duration_secs(),
                }),
            );
            entry
        })
        .collect();

    let title = plan.title.trim();
    let title = if title.is_empty() {
        plan.series_title
            .clone()
            .unwrap_or_else(|| "Untitled plan".into())
    } else {
        title.to_string()
    };
    let name = match plan
        .dates
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
    {
        Some(dates) => format!("{dates} - {title}"),
        None => title,
    };

    proworship_model::Project {
        id: None,
        deleted: None,
        name,
        notes: None,
        created: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0),
        modified: None,
        used: None,
        parent: parent_folder.to_string(),
        shows,
        timeline: None,
        archived: None,
        sections_collapsed: None,
        sections_locked: None,
        source_path: None,
        // "pco" is the real app's own convention (`Project.origin`).
        origin: Some("pco".to_string()),
        extra: [(
            FINGERPRINT_KEY.to_string(),
            serde_json::Value::String(plan_fingerprint(items)),
        )]
        .into_iter()
        .collect(),
    }
}

/// Stable fingerprint of a plan's items (order, titles, lengths, arrangements, ...), so
/// a later check can tell whether the plan changed in Planning Center since import
/// (ProPresenter's "Update Available"). FNV-1a over the fields an operator would see.
pub fn plan_fingerprint(items: &[PlanItem]) -> String {
    let mut sorted: Vec<&PlanItem> = items.iter().collect();
    sorted.sort_by_key(|i| i.sequence);
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |text: &str| {
        for byte in text.bytes().chain(std::iter::once(0x1f)) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    };
    for item in sorted {
        feed(&item.id);
        feed(&item.item_type);
        for field in [
            &item.title,
            &item.description,
            &item.key_name,
            &item.arrangement_name,
            &item.service_position,
            &item.song_id,
        ] {
            feed(field.as_deref().unwrap_or(""));
        }
        feed(&item.length.unwrap_or(0).to_string());
    }
    format!("{hash:016x}")
}

/// Project-level key holding the fingerprint of the items last imported.
pub const FINGERPRINT_KEY: &str = "pcoFingerprint";

/// Per-entry snapshot of what Planning Center supplied at import (name, notes, length).
pub const PCO_BASE_KEY: &str = "pcoBase";
/// Plan-level list of Planning Center item ids the operator removed from the plan.
pub const PCO_REMOVED_KEY: &str = "pcoRemovedItems";
/// Entry keys an import writes; every other entry key is the operator's and carries over.
const IMPORT_OWNED_KEYS: &[&str] = &[
    "notes",
    "duration",
    "servicePosition",
    "pcoArrangement",
    "key",
    PCO_BASE_KEY,
];
/// Plan keys an import writes; every other plan key carries over.
const IMPORT_OWNED_PLAN_KEYS: &[&str] = &[FINGERPRINT_KEY, "pcoPlan", "pcoServiceTypeId"];

/// Remember Planning Center items the operator took out of a plan, so updating the
/// plan from Planning Center does not bring them back.
pub fn note_removed_items(
    before: &[proworship_model::ProjectShowRef],
    plan: &mut proworship_model::Project,
) {
    let still_there: std::collections::HashSet<&str> = plan
        .shows
        .iter()
        .filter_map(|e| e.provider_item_id.as_deref())
        .collect();
    let gone: Vec<String> = before
        .iter()
        .filter_map(|e| e.provider_item_id.clone())
        .filter(|id| !still_there.contains(id.as_str()))
        .collect();
    if gone.is_empty() {
        return;
    }
    let mut removed = removed_items(plan);
    for id in gone {
        if !removed.contains(&id) {
            removed.push(id)
        }
    }
    plan.extra
        .insert(PCO_REMOVED_KEY.into(), serde_json::json!(removed));
}

fn removed_items(plan: &proworship_model::Project) -> Vec<String> {
    plan.extra
        .get(PCO_REMOVED_KEY)
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Updating a plan from Planning Center takes Planning Center's items, order and details
/// but keeps what the operator did by hand:
/// - rows they added (songs, media, headers, notes) stay, after the same item as before;
/// - items they removed stay removed;
/// - placeholders they linked to a library show stay linked; colors, layouts, hidden and
///   other per-item settings carry over;
/// - a name, note or length they edited wins over Planning Center's;
/// - the plan's own notes, folder and settings carry over (its name follows Planning Center).
pub fn merge_reimport(
    previous: &proworship_model::Project,
    imported: &mut proworship_model::Project,
) {
    use proworship_model::ProjectShowRef;
    let old_by_id: std::collections::HashMap<&str, &ProjectShowRef> = previous
        .shows
        .iter()
        .filter_map(|o| o.provider_item_id.as_deref().map(|id| (id, o)))
        .collect();

    // Items the operator removed stay removed (unless they are back in the plan, e.g. by undo).
    let removed: Vec<String> = removed_items(previous)
        .into_iter()
        .filter(|id| !old_by_id.contains_key(id.as_str()))
        .collect();
    imported.shows.retain(|e| {
        e.provider_item_id
            .as_ref()
            .is_none_or(|id| !removed.contains(id))
    });

    for entry in imported.shows.iter_mut() {
        let Some(item_id) = entry.provider_item_id.clone() else {
            continue;
        };
        let Some(old) = old_by_id.get(item_id.as_str()).copied() else {
            continue;
        };
        // A show the operator linked by hand stays linked: a placeholder they linked, or a
        // song they relinked to a different library show than the import matched.
        // Plans imported before Alpha 6 have no base: any link differing from today's
        // match is then treated as the operator's, which is the safe way to be wrong.
        let base = old.extra.get(PCO_BASE_KEY);
        let base_id = base.and_then(|b| b.get("id")).and_then(|v| v.as_str());
        let differs = match base {
            Some(_) => base_id.is_some_and(|id| id != old.show_ref.id),
            None => entry.show_ref.id != old.show_ref.id,
        };
        let linked_by_hand = old.show_ref.show_type == Some(proworship_model::ShowType::Show)
            && (entry.is_placeholder() || differs);
        if linked_by_hand {
            entry.show_ref.id = old.show_ref.id.clone();
            entry.show_ref.name = old.show_ref.name.clone();
            entry.show_ref.show_type = Some(proworship_model::ShowType::Show);
        }
        entry.color = entry.color.take().or_else(|| old.color.clone());
        entry.icon = entry.icon.take().or_else(|| old.icon.clone());
        entry.muted = entry.muted.or(old.muted);
        entry.show_loop = entry.show_loop.or(old.show_loop);
        entry.played = entry.played.or(old.played);
        if entry.show_ref.id == old.show_ref.id {
            entry.layout = entry.layout.take().or_else(|| old.layout.clone());
        }
        for (key, value) in &old.extra {
            if !IMPORT_OWNED_KEYS.contains(&key.as_str()) && !entry.extra.contains_key(key) {
                entry.extra.insert(key.clone(), value.clone());
            }
        }
        // Edits the operator made since the last import win. Plans imported before Alpha 6
        // have no base, so the plan's own name, note and length win once whenever they
        // differ (the update then records a base, and later updates tell the two apart).
        let edited = |field: &str, now: serde_json::Value| match base {
            Some(base) => base.get(field).cloned().unwrap_or(serde_json::Value::Null) != now,
            None => true,
        };
        let old_name = old
            .show_ref
            .name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty());
        if old_name.is_some()
            && edited("name", serde_json::json!(old_name))
            && entry.show_ref.id == old.show_ref.id
        {
            entry.show_ref.name = old.show_ref.name.clone();
        }
        if (base.is_some() || old.notes().is_some())
            && edited("notes", serde_json::json!(old.notes()))
        {
            entry.set_notes(old.notes());
        }
        if (base.is_some() || old.duration_secs().is_some())
            && edited("duration", serde_json::json!(old.duration_secs()))
        {
            entry.set_duration_secs(old.duration_secs());
        }
    }

    // Rows the operator added go back after the Planning Center item they followed.
    let present: std::collections::HashSet<String> = imported
        .shows
        .iter()
        .filter_map(|e| e.provider_item_id.clone())
        .collect();
    let mut at_start: Vec<ProjectShowRef> = Vec::new();
    let mut after: std::collections::HashMap<String, Vec<ProjectShowRef>> =
        std::collections::HashMap::new();
    let mut anchor: Option<String> = None;
    for old in &previous.shows {
        match &old.provider_item_id {
            Some(id) if present.contains(id) => anchor = Some(id.clone()),
            Some(_) => {}
            None => match &anchor {
                Some(id) => after.entry(id.clone()).or_default().push(old.clone()),
                None => at_start.push(old.clone()),
            },
        }
    }
    if !at_start.is_empty() || !after.is_empty() {
        let mut shows = at_start;
        for entry in std::mem::take(&mut imported.shows) {
            let extra = entry
                .provider_item_id
                .as_ref()
                .and_then(|id| after.remove(id));
            shows.push(entry);
            shows.extend(extra.into_iter().flatten());
        }
        imported.shows = shows;
    }

    // The plan itself: the operator's notes, folder and settings stay.
    imported.id.clone_from(&previous.id);
    imported.notes.clone_from(&previous.notes);
    imported.parent.clone_from(&previous.parent);
    imported.created = previous.created;
    imported.used = previous.used;
    imported.archived = previous.archived;
    imported.timeline.clone_from(&previous.timeline);
    imported.sections_collapsed = previous.sections_collapsed;
    imported.sections_locked = previous.sections_locked;
    for (key, value) in &previous.extra {
        if !IMPORT_OWNED_PLAN_KEYS.contains(&key.as_str()) && !imported.extra.contains_key(key) {
            imported.extra.insert(key.clone(), value.clone());
        }
    }
    if removed.is_empty() {
        imported.extra.remove(PCO_REMOVED_KEY);
    } else {
        imported
            .extra
            .insert(PCO_REMOVED_KEY.into(), serde_json::json!(removed));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorize_url_matches_the_real_pco_endpoint_and_params() {
        let config = OAuthConfig {
            client_id: "abc123".to_string(),
            client_secret: "secret".to_string(),
            redirect_uri: "http://127.0.0.1:9999/callback".to_string(),
        };
        let pkce = Pkce::from_verifier("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".into());
        let url = authorize_url(&config, "xyz", &pkce);
        assert!(url.contains("code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM&code_challenge_method=S256"), "RFC 7636 appendix B vector");
        assert!(url.starts_with("https://api.planningcenteronline.com/oauth/authorize?"));
        assert!(url.contains("client_id=abc123"));
        assert!(url.contains("response_type=code"));
        assert!(url.contains("scope=services"));
        assert!(url.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A9999%2Fcallback"));
        assert!(url.contains("state=xyz"));
    }

    fn sample_doc() -> serde_json::Value {
        // Shape of GET /plans/{id}/items?include=arrangement, a typical Sunday plan.
        serde_json::json!({
            "data": [
                {"type": "Item", "id": "3", "attributes": {"title": "Call to Worship", "sequence": 2, "item_type": "header", "length": null, "description": null, "key_name": null}},
                {"type": "Item", "id": "1", "attributes": {"title": "Countdown", "sequence": 1, "item_type": "item", "length": 300, "description": "Countdown Video", "key_name": null, "service_position": "pre"}},
                {"type": "Item", "id": "4", "attributes": {"title": "Welcome", "sequence": 3, "item_type": "item", "length": 60, "description": "Welcome by Prince"}},
                {"type": "Item", "id": "5", "attributes": {"title": "Worship Set (20 Minutes)", "sequence": 4, "item_type": "header"}},
                {"type": "Item", "id": "6", "attributes": {"title": "Amazing Grace", "sequence": 5, "item_type": "song", "length": 380, "key_name": "A"},
                 "relationships": {"song": {"data": {"type": "Song", "id": "s1"}}, "arrangement": {"data": {"type": "Arrangement", "id": "a1"}}}},
                {"type": "Item", "id": "7", "attributes": {"title": "Be Thou My Vision", "sequence": 6, "item_type": "song", "length": 300, "key_name": "B"},
                 "relationships": {"song": {"data": {"type": "Song", "id": "s2"}}, "arrangement": {"data": {"type": "Arrangement", "id": "a2"}}}}
            ],
            "included": [
                {"type": "Arrangement", "id": "a1", "attributes": {"name": "Bethel Arrangement"}},
                {"type": "Arrangement", "id": "a2", "attributes": {"name": "Female Original"}}
            ]
        })
    }

    #[test]
    fn recent_past_plans_come_first_oldest_first() {
        let plan = |id: &str| Plan {
            id: id.into(),
            title: id.into(),
            series_title: None,
            sort_date: None,
            items_count: None,
            dates: None,
        };
        let past = vec![plan("dec6"), plan("nov29"), plan("nov22"), plan("nov15")];
        let future = vec![plan("dec13"), plan("dec24")];
        let ids: Vec<String> = merge_recent_plans(past, future)
            .into_iter()
            .map(|p| p.id)
            .collect();
        assert_eq!(ids, ["nov22", "nov29", "dec6", "dec13", "dec24"]);
        let ids: Vec<String> = merge_recent_plans(vec![plan("dec13")], vec![plan("dec13")])
            .into_iter()
            .map(|p| p.id)
            .collect();
        assert_eq!(ids, ["dec13"]);
    }

    #[test]
    fn imports_headers_items_notes_lengths_and_links_songs() {
        let items = parse_plan_items(&sample_doc()).unwrap();
        assert_eq!(
            items[4].arrangement_name.as_deref(),
            Some("Bethel Arrangement")
        );
        assert_eq!(items[4].song_id.as_deref(), Some("s1"));
        let plan = Plan {
            id: "p".into(),
            title: "Sunday Morning Service".into(),
            series_title: None,
            sort_date: None,
            items_count: None,
            dates: Some("March 1, 2026".into()),
        };
        let library = [("show-1".to_string(), "Be Thou my Vision!".to_string())];
        let find = |title: &str| {
            library
                .iter()
                .find(|(_, n)| song_match_key(n) == song_match_key(title))
                .cloned()
        };
        let project = plan_to_project(&plan, &items, "/", &find);
        assert_eq!(project.name, "March 1, 2026 - Sunday Morning Service");
        let names: Vec<_> = project
            .shows
            .iter()
            .map(|e| e.show_ref.name.clone().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "Countdown",
                "Call to Worship",
                "Welcome",
                "Worship Set (20 Minutes)",
                "Amazing Grace",
                "Be Thou my Vision!"
            ]
        );
        let s = &project.shows;
        assert!(s[0].is_placeholder() && s[1].is_header() && s[3].is_header());
        assert_eq!(s[0].notes(), Some("Countdown Video"));
        assert_eq!(s[0].duration_secs(), Some(300));
        assert_eq!(s[4].notes(), Some("Bethel Arrangement in A"));
        assert_eq!(s[4].pco_arrangement(), Some("Bethel Arrangement"));
        assert!(s[4].is_placeholder());
        assert_eq!(s[5].show_ref.id, "show-1");
        assert_eq!(
            s[5].show_ref.show_type,
            Some(proworship_model::ShowType::Show)
        );
        assert_eq!(s[5].provider_item_id.as_deref(), Some("7"));
        let (per_header, total) = proworship_model::plan_timing(s);
        assert_eq!((per_header[&1], per_header[&3], total), (60, 680, 740));
        assert!(s[0].is_outside_service());
    }

    #[test]
    fn reimport_keeps_placeholders_the_operator_linked() {
        let items = parse_plan_items(&sample_doc()).unwrap();
        let plan = Plan {
            id: "p".into(),
            title: "Service".into(),
            series_title: None,
            sort_date: None,
            items_count: None,
            dates: None,
        };
        let mut previous = plan_to_project(&plan, &items, "/", &|_| None);
        previous.shows[4].show_ref.id = "my-amazing-grace".into();
        previous.shows[4].show_ref.show_type = Some(proworship_model::ShowType::Show);
        previous.shows[4].layout = Some("acoustic".into());
        previous.shows[1].color = Some("#c0392b".into());
        let mut again = plan_to_project(&plan, &items, "/", &|_| None);
        merge_reimport(&previous, &mut again);
        assert_eq!(again.shows[4].show_ref.id, "my-amazing-grace");
        assert_eq!(again.shows[4].layout.as_deref(), Some("acoustic"));
        assert_eq!(again.shows[1].color.as_deref(), Some("#c0392b"));
        assert!(again.shows[2].is_placeholder());
    }

    fn sample_plan() -> (Plan, Vec<PlanItem>) {
        let items = parse_plan_items(&sample_doc()).unwrap();
        (
            Plan {
                id: "p".into(),
                title: "Service".into(),
                series_title: None,
                sort_date: None,
                items_count: None,
                dates: None,
            },
            items,
        )
    }

    #[test]
    fn update_keeps_rows_the_operator_added_in_place() {
        let (plan, items) = sample_plan();
        let mut previous = plan_to_project(&plan, &items, "/", &|_| None);
        let after_id = previous.shows[1].provider_item_id.clone();
        previous.shows.insert(
            2,
            proworship_model::ProjectShowRef::show("local-video", "Announcements Video"),
        );
        previous.shows.insert(
            0,
            proworship_model::ProjectShowRef::header("local-h", "Pre-service"),
        );
        let mut again = plan_to_project(&plan, &items, "/", &|_| None);
        merge_reimport(&previous, &mut again);
        assert_eq!(again.shows.len(), previous.shows.len());
        assert_eq!(again.shows[0].show_ref.id, "local-h");
        assert_eq!(again.shows[2].provider_item_id, after_id);
        assert_eq!(again.shows[3].show_ref.id, "local-video");
    }

    #[test]
    fn update_keeps_local_rows_when_their_item_left_planning_center() {
        let (plan, items) = sample_plan();
        let mut previous = plan_to_project(&plan, &items, "/", &|_| None);
        let gone = previous.shows[2].provider_item_id.clone().unwrap();
        previous
            .shows
            .insert(3, proworship_model::ProjectShowRef::show("local", "Local"));
        let fewer: Vec<PlanItem> = items.iter().filter(|i| i.id != gone).cloned().collect();
        let mut again = plan_to_project(&plan, &fewer, "/", &|_| None);
        merge_reimport(&previous, &mut again);
        let pos = again
            .shows
            .iter()
            .position(|e| e.show_ref.id == "local")
            .expect("local row kept");
        assert_eq!(
            again.shows[pos - 1].provider_item_id,
            previous.shows[1].provider_item_id,
            "follows the nearest surviving item"
        );
    }

    #[test]
    fn update_keeps_the_operators_edits_and_takes_planning_centers() {
        let (plan, items) = sample_plan();
        let mut previous = plan_to_project(&plan, &items, "/", &|_| None);
        previous.shows[0].set_notes(Some("Pastor wants this short"));
        previous.shows[0].set_hidden(true);
        previous.shows[2].show_ref.name = Some("Welcome & Announcements".into());
        previous.notes = Some("Team: check the mics".into());
        previous.archived = Some(true);
        let mut changed = items.clone();
        let welcome = previous.shows[2].provider_item_id.clone().unwrap();
        let first = previous.shows[0].provider_item_id.clone().unwrap();
        for item in changed.iter_mut() {
            if item.id == first {
                item.length = Some(42);
            }
            if item.id == welcome {
                item.description = Some("Welcome by Sam".into());
            }
        }
        let mut again = plan_to_project(&plan, &changed, "/", &|_| None);
        merge_reimport(&previous, &mut again);
        let get = |id: &str| {
            again
                .shows
                .iter()
                .find(|e| e.provider_item_id.as_deref() == Some(id))
                .unwrap()
        };
        assert_eq!(
            get(&first).notes(),
            Some("Pastor wants this short"),
            "operator's note kept"
        );
        assert_eq!(
            get(&first).duration_secs(),
            Some(42),
            "Planning Center's new length taken"
        );
        assert_eq!(
            get(&first).extra.get("hidden"),
            Some(&serde_json::Value::Bool(true))
        );
        assert_eq!(
            get(&welcome).show_ref.name.as_deref(),
            Some("Welcome & Announcements")
        );
        assert_eq!(
            get(&welcome).notes(),
            Some("Welcome by Sam"),
            "unedited note follows Planning Center"
        );
        assert_eq!(again.notes.as_deref(), Some("Team: check the mics"));
        assert_eq!(again.archived, Some(true));
        // The second update from the merged plan behaves the same.
        let mut third = plan_to_project(&plan, &changed, "/", &|_| None);
        merge_reimport(&again, &mut third);
        assert_eq!(third.shows, again.shows);
    }

    #[test]
    fn update_keeps_a_song_the_operator_relinked() {
        let (plan, items) = sample_plan();
        let song = items
            .iter()
            .find(|i| i.item_type == "song")
            .unwrap()
            .title
            .clone()
            .unwrap();
        let matched = |t: &str| (t == song).then(|| ("auto-built".to_string(), song.clone()));
        let mut previous = plan_to_project(&plan, &items, "/", &matched);
        let row = previous
            .shows
            .iter()
            .position(|e| e.show_ref.id == "auto-built")
            .unwrap();
        previous.shows[row].show_ref.id = "my-version".into();
        previous.shows[row].show_ref.name = Some("Amazing Grace (My Chains)".into());
        previous.shows[row].layout = Some("acoustic".into());
        let mut again = plan_to_project(&plan, &items, "/", &matched);
        merge_reimport(&previous, &mut again);
        assert_eq!(
            again.shows[row].show_ref.id, "my-version",
            "the hand-made link wins"
        );
        assert_eq!(
            again.shows[row].show_ref.name.as_deref(),
            Some("Amazing Grace (My Chains)")
        );
        assert_eq!(again.shows[row].layout.as_deref(), Some("acoustic"));
    }

    #[test]
    fn first_update_of_an_alpha5_plan_keeps_the_operators_links_and_notes() {
        let (plan, items) = sample_plan();
        let song = items
            .iter()
            .find(|i| i.item_type == "song")
            .unwrap()
            .title
            .clone()
            .unwrap();
        let matched = |t: &str| (t == song).then(|| ("auto-built".to_string(), song.clone()));
        let mut previous = plan_to_project(&plan, &items, "/", &matched);
        for entry in &mut previous.shows {
            entry.extra.remove(PCO_BASE_KEY);
        } // imported by Alpha 5
        let row = previous
            .shows
            .iter()
            .position(|e| e.show_ref.id == "auto-built")
            .unwrap();
        previous.shows[row].show_ref.id = "my-version".into();
        previous.shows[row].show_ref.name = Some("Amazing Grace (My Chains)".into());
        previous.shows[0].set_notes(Some("Pastor wants this short"));
        previous.shows[0].set_duration_secs(Some(90));
        previous.shows[2].show_ref.name = Some("Welcome & Announcements".into());
        let mut again = plan_to_project(&plan, &items, "/", &matched);
        merge_reimport(&previous, &mut again);
        assert_eq!(
            again.shows[row].show_ref.id, "my-version",
            "a link that differs is the operator's"
        );
        assert_eq!(
            again.shows[row].show_ref.name.as_deref(),
            Some("Amazing Grace (My Chains)")
        );
        assert_eq!(again.shows[0].notes(), Some("Pastor wants this short"));
        assert_eq!(again.shows[0].duration_secs(), Some(90));
        assert_eq!(
            again.shows[2].show_ref.name.as_deref(),
            Some("Welcome & Announcements")
        );
        assert!(
            again.shows[0].extra.contains_key(PCO_BASE_KEY),
            "the update records a base for next time"
        );
    }

    #[test]
    fn update_keeps_removed_items_removed() {
        let (plan, items) = sample_plan();
        let mut previous = plan_to_project(&plan, &items, "/", &|_| None);
        let before = previous.shows.clone();
        let removed = previous.shows.remove(2).provider_item_id.unwrap();
        note_removed_items(&before, &mut previous);
        let mut again = plan_to_project(&plan, &items, "/", &|_| None);
        merge_reimport(&previous, &mut again);
        assert!(again
            .shows
            .iter()
            .all(|e| e.provider_item_id.as_deref() != Some(removed.as_str())));
        assert_eq!(again.shows.len(), previous.shows.len());
        // Back in the plan (e.g. undo): the update keeps it and forgets the removal.
        let mut restored = previous.clone();
        restored.shows = before;
        let mut again = plan_to_project(&plan, &items, "/", &|_| None);
        merge_reimport(&restored, &mut again);
        assert!(again
            .shows
            .iter()
            .any(|e| e.provider_item_id.as_deref() == Some(removed.as_str())));
        assert!(!again.extra.contains_key(PCO_REMOVED_KEY));
    }

    #[test]
    fn fingerprint_changes_only_when_the_plan_does() {
        let items = parse_plan_items(&sample_doc()).unwrap();
        let mut reordered = items.clone();
        reordered.reverse();
        assert_eq!(
            plan_fingerprint(&items),
            plan_fingerprint(&reordered),
            "fetch order does not matter"
        );
        let mut edited = items.clone();
        edited[4].arrangement_name = Some("Acoustic".into());
        assert_ne!(plan_fingerprint(&items), plan_fingerprint(&edited));
        let plan = Plan {
            id: "p".into(),
            title: "S".into(),
            series_title: None,
            sort_date: None,
            items_count: None,
            dates: None,
        };
        let project = plan_to_project(&plan, &items, "/", &|_| None);
        assert_eq!(
            project.extra[FINGERPRINT_KEY],
            serde_json::Value::String(plan_fingerprint(&items))
        );
    }

    #[test]
    fn sha256_and_pkce_match_published_vectors() {
        let hex = |b: [u8; 32]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        assert_eq!(
            hex(sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(sha256(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        let a = Pkce::new();
        let b = Pkce::new();
        assert_ne!(a.verifier, b.verifier);
        assert!(
            a.verifier.len() >= 43
                && a.verifier
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        );
    }
}

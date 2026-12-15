//! Planning Center sign-in that survives restarts.
//!
//! Canticle signs in through a bundled Planning Center OAuth app (public Client ID).
//! Users only approve access with their Planning Center username and password in the
//! browser; PKCE protects the exchange. A custom Client ID can still be set under
//! Advanced or overridden at build time with `PROWORSHIP_PCO_CLIENT_ID`. After the
//! user approves access once, the access and refresh tokens are kept in the platform
//! credential store and renewed in the background, so later launches are already
//! logged in. Without a credential store (some Linux desktops) the sign-in
//! lasts for the session only; it is never written to a plain file.

use serde::{Deserialize, Serialize};
use std::fmt;

pub(super) use crate::secret_store::Persistence;

/// The built-in Planning Center OAuth app (public client).
///
/// Planning Center public Client IDs are safe to ship in the binary; PKCE protects the
/// token exchange. CI may still override with `PROWORSHIP_PCO_CLIENT_ID` at compile time.
pub(super) const PROWORSHIP_PCO_CLIENT_ID: &str = match option_env!("PROWORSHIP_PCO_CLIENT_ID") {
    Some(id) if !id.is_empty() => id,
    _ => "1edd6c8aa89f5f115a5865bd79a84ee3c1228adc639a67771a1a7868f05dfc24",
};

/// Credential-store item name; the account is fixed because one Canticle install signs in to one church.
const KEYCHAIN_SERVICE: &str = "ProWorship Planning Center";
const KEYCHAIN_ACCOUNT: &str = "login";

/// Renew this many seconds before the access token actually expires.
const RENEW_EARLY_SECS: i64 = 300;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct SavedLogin {
    /// Bearer token, or `application_id:secret` for a Personal Access Token.
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    /// Unix seconds; `None` for tokens that do not expire (Personal Access Tokens).
    #[serde(default)]
    pub expires_at: Option<i64>,
}

impl fmt::Debug for SavedLogin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SavedLogin")
            .field("access_token", &"<redacted>")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "<redacted>"),
            )
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

pub(super) fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn decode_saved_login(bytes: &[u8]) -> Result<SavedLogin, String> {
    serde_json::from_slice(bytes).map_err(|error| {
        format!("The saved Planning Center sign-in is corrupted ({error}). Log in again.")
    })
}

impl SavedLogin {
    pub fn from_token(
        token: canticle_cloud::pco::TokenResponse,
        previous_refresh: Option<String>,
        now: i64,
    ) -> Self {
        SavedLogin {
            access_token: token.access_token,
            // PCO may not rotate the refresh token on every renewal; keep the old one then.
            refresh_token: token.refresh_token.or(previous_refresh),
            expires_at: token.expires_in.map(|secs| now + secs),
        }
    }

    pub fn personal_access_token(app_id: &str, secret: &str) -> Self {
        SavedLogin {
            access_token: format!("{app_id}:{secret}"),
            refresh_token: None,
            expires_at: None,
        }
    }

    /// True when the access token is expired or about to be, and can be renewed.
    pub fn needs_renewal(&self, now: i64) -> bool {
        self.refresh_token.is_some()
            && self
                .expires_at
                .is_some_and(|at| now >= at - RENEW_EARLY_SECS)
    }
}

/// True for an error that means "this token is no longer accepted".
pub(super) fn is_auth_error(message: &str) -> bool {
    message.contains("HTTP 401") || message.contains("HTTP 403")
}

/// Where the login is kept. Tests and screenshot runs use `Disabled` so they never touch
/// the user's real credential store.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum LoginStore {
    Disabled,
    Keychain,
}

/// Explains a sign-in that only lasts until the app quits.
pub(super) fn session_only_notice() -> String {
    format!(
        "{} You're signed in for this session only.",
        crate::secret_store::CREDENTIAL_STORE_NEEDED
    )
}

impl LoginStore {
    /// The saved login. `Ok(None)` when none is saved; `Err` explains why the store
    /// could not be read (for example, no keyring service on Linux).
    pub fn load(self) -> Result<Option<SavedLogin>, String> {
        match self {
            LoginStore::Disabled => Ok(None),
            LoginStore::Keychain => match keychain::get() {
                Ok(Some(bytes)) => decode_saved_login(&bytes).map(Some),
                Ok(None) => Ok(None),
                Err(error) => Err(error.to_string()),
            },
        }
    }

    pub fn save(self, login: &SavedLogin) -> Result<Persistence, String> {
        match self {
            LoginStore::Disabled => Ok(Persistence::Saved),
            LoginStore::Keychain => {
                keychain::set(&serde_json::to_vec(login).map_err(|e| e.to_string())?)
                    .map_err(|error| error.to_string())
            }
        }
    }

    pub fn clear(self) -> Result<Persistence, String> {
        match self {
            LoginStore::Disabled => Ok(Persistence::Saved),
            LoginStore::Keychain => keychain::delete().map_err(|error| error.to_string()),
        }
    }
}

mod keychain {
    use super::{KEYCHAIN_ACCOUNT, KEYCHAIN_SERVICE};
    use crate::secret_store::{self, Persistence, SecretError};

    pub fn get() -> Result<Option<Vec<u8>>, SecretError> {
        secret_store::get(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT)
    }
    pub fn set(data: &[u8]) -> Result<Persistence, SecretError> {
        secret_store::set(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT, data)
    }
    pub fn delete() -> Result<Persistence, SecretError> {
        secret_store::delete(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(
        access: &str,
        refresh: Option<&str>,
        expires_in: Option<i64>,
    ) -> canticle_cloud::pco::TokenResponse {
        serde_json::from_value(serde_json::json!({ "access_token": access, "refresh_token": refresh, "token_type": "bearer", "expires_in": expires_in })).unwrap()
    }

    #[test]
    fn bundled_client_id_is_present_for_username_password_login() {
        assert!(
            !PROWORSHIP_PCO_CLIENT_ID.is_empty(),
            "release builds ship a public PCO Client ID"
        );
        assert_eq!(PROWORSHIP_PCO_CLIENT_ID.len(), 64);
    }

    #[test]
    fn renewal_timing_and_refresh_token_carry_over() {
        let login = SavedLogin::from_token(token("a1", Some("r1"), Some(7200)), None, 1_000);
        assert_eq!(login.expires_at, Some(8_200));
        assert!(!login.needs_renewal(1_000));
        assert!(login.needs_renewal(8_200 - RENEW_EARLY_SECS));
        // a renewal without a new refresh token keeps the old one
        let renewed = SavedLogin::from_token(
            token("a2", None, Some(7200)),
            login.refresh_token.clone(),
            9_000,
        );
        assert_eq!(renewed.refresh_token.as_deref(), Some("r1"));
        // personal access tokens never expire and are never renewed
        let pat = SavedLogin::personal_access_token("id", "secret");
        assert_eq!(pat.access_token, "id:secret");
        assert!(!pat.needs_renewal(i64::MAX));
        // saved form round-trips
        let json = serde_json::to_vec(&renewed).unwrap();
        assert_eq!(
            serde_json::from_slice::<SavedLogin>(&json).unwrap(),
            renewed
        );
        assert!(is_auth_error(
            "PCO API request to /service_types failed: HTTP 401 Unauthorized - "
        ));
        assert!(!is_auth_error("PCO API request failed: HTTP 500"));
        assert_eq!(LoginStore::Disabled.load(), Ok(None));
        assert_eq!(LoginStore::Disabled.clear(), Ok(Persistence::Saved));
        assert!(session_only_notice().contains("system credential store"));
    }

    #[test]
    fn corrupted_saved_login_is_reported_instead_of_looking_absent() {
        let error = decode_saved_login(b"not-json").unwrap_err();
        assert!(error.contains("saved Planning Center sign-in is corrupted"));
        assert!(error.contains("Log in again"));
    }

    #[test]
    fn saved_login_debug_output_redacts_tokens() {
        let login = SavedLogin::personal_access_token("app-id", "secret-value");
        let debug = format!("{login:?}");
        assert!(!debug.contains("app-id"));
        assert!(!debug.contains("secret-value"));
        assert!(debug.contains("<redacted>"));
    }
}

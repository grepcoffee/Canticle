//! Planning Center sign-in that survives restarts.
//!
//! ProWorship signs in through a bundled Planning Center OAuth app (public Client ID).
//! Users only approve access with their Planning Center username and password in the
//! browser; PKCE protects the exchange. A custom Client ID can still be set under
//! Advanced or overridden at build time with `PROWORSHIP_PCO_CLIENT_ID`. After the
//! user approves access once, the access and refresh tokens are kept in the macOS
//! Keychain and renewed in the background, so later launches are already logged in.

use serde::{Deserialize, Serialize};

/// The built-in Planning Center OAuth app (public client).
///
/// Planning Center public Client IDs are safe to ship in the binary; PKCE protects the
/// token exchange. CI may still override with `PROWORSHIP_PCO_CLIENT_ID` at compile time.
pub(super) const PROWORSHIP_PCO_CLIENT_ID: &str = match option_env!("PROWORSHIP_PCO_CLIENT_ID") {
    Some(id) if !id.is_empty() => id,
    _ => "1edd6c8aa89f5f115a5865bd79a84ee3c1228adc639a67771a1a7868f05dfc24",
};

/// Keychain item name; the account is fixed because one ProWorship install signs in to one church.
const KEYCHAIN_SERVICE: &str = "ProWorship Planning Center";
const KEYCHAIN_ACCOUNT: &str = "login";

/// Renew this many seconds before the access token actually expires.
const RENEW_EARLY_SECS: i64 = 300;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct SavedLogin {
    /// Bearer token, or `application_id:secret` for a Personal Access Token.
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    /// Unix seconds; `None` for tokens that do not expire (Personal Access Tokens).
    #[serde(default)]
    pub expires_at: Option<i64>,
}

pub(super) fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl SavedLogin {
    pub fn from_token(
        token: proworship_cloud::pco::TokenResponse,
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
/// the user's real Keychain.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum LoginStore {
    Disabled,
    Keychain,
}

impl LoginStore {
    pub fn load(self) -> Option<SavedLogin> {
        match self {
            LoginStore::Disabled => None,
            LoginStore::Keychain => serde_json::from_slice(&keychain::get()?).ok(),
        }
    }

    pub fn save(self, login: &SavedLogin) -> Result<(), String> {
        match self {
            LoginStore::Disabled => Ok(()),
            LoginStore::Keychain => {
                keychain::set(&serde_json::to_vec(login).map_err(|e| e.to_string())?)
            }
        }
    }

    pub fn clear(self) {
        if self == LoginStore::Keychain {
            keychain::delete();
        }
    }
}

#[cfg(target_os = "macos")]
mod keychain {
    use super::{KEYCHAIN_ACCOUNT, KEYCHAIN_SERVICE};
    use security_framework::passwords;

    pub fn get() -> Option<Vec<u8>> {
        passwords::get_generic_password(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT).ok()
    }
    pub fn set(data: &[u8]) -> Result<(), String> {
        passwords::set_generic_password(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT, data)
            .map_err(|e| format!("Keychain: {e}"))
    }
    pub fn delete() {
        let _ = passwords::delete_generic_password(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT);
    }
}

#[cfg(not(target_os = "macos"))]
mod keychain {
    // No secure store wired up yet on other platforms: stay logged in for the session only.
    pub fn get() -> Option<Vec<u8>> {
        None
    }
    pub fn set(_: &[u8]) -> Result<(), String> {
        Ok(())
    }
    pub fn delete() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(
        access: &str,
        refresh: Option<&str>,
        expires_in: Option<i64>,
    ) -> proworship_cloud::pco::TokenResponse {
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
        assert_eq!(LoginStore::Disabled.load(), None);
    }
}

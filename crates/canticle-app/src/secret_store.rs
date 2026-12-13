//! Generic password storage: the macOS Keychain, or the platform credential store
//! elsewhere (Windows Credential Manager, the freedesktop Secret Service on Linux).
//! Service and account names are the same on every platform.

/// Reads a secret. `Ok(None)` when nothing is stored.
pub(super) fn get(service: &str, account: &str) -> Result<Option<Vec<u8>>, String> {
    imp::get(service, account)
}

/// Stores a secret, replacing any previous one.
pub(super) fn set(service: &str, account: &str, secret: &[u8]) -> Result<(), String> {
    imp::set(service, account, secret)
}

/// Removes a secret. Removing a missing secret succeeds.
pub(super) fn delete(service: &str, account: &str) -> Result<(), String> {
    imp::delete(service, account)
}

#[cfg(target_os = "macos")]
mod imp {
    use security_framework::passwords;

    const NOT_FOUND: i32 = -25300; // errSecItemNotFound

    pub fn get(service: &str, account: &str) -> Result<Option<Vec<u8>>, String> {
        match passwords::get_generic_password(service, account) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.code() == NOT_FOUND => Ok(None),
            Err(error) => Err(format!("Keychain: {error}")),
        }
    }

    pub fn set(service: &str, account: &str, secret: &[u8]) -> Result<(), String> {
        passwords::set_generic_password(service, account, secret)
            .map_err(|error| format!("Keychain: {error}"))
    }

    pub fn delete(service: &str, account: &str) -> Result<(), String> {
        match passwords::delete_generic_password(service, account) {
            Err(error) if error.code() != NOT_FOUND => Err(format!("Keychain: {error}")),
            _ => Ok(()),
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use keyring::{Entry, Error};

    fn entry(service: &str, account: &str) -> Result<Entry, String> {
        Entry::new(service, account).map_err(|error| format!("Credential store: {error}"))
    }

    pub fn get(service: &str, account: &str) -> Result<Option<Vec<u8>>, String> {
        match entry(service, account)?.get_secret() {
            Ok(bytes) => Ok(Some(bytes)),
            Err(Error::NoEntry) => Ok(None),
            Err(error) => Err(format!("Credential store: {error}")),
        }
    }

    pub fn set(service: &str, account: &str, secret: &[u8]) -> Result<(), String> {
        entry(service, account)?
            .set_secret(secret)
            .map_err(|error| format!("Credential store: {error}"))
    }

    pub fn delete(service: &str, account: &str) -> Result<(), String> {
        match entry(service, account)?.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(error) => Err(format!("Credential store: {error}")),
        }
    }
}

//! Generic password storage: the macOS Keychain, or the platform credential store
//! elsewhere (Windows Credential Manager, the freedesktop Secret Service on Linux).
//! Service and account names are the same on every platform.
//!
//! On Linux the Secret Service may be missing (no GNOME Keyring or KWallet running) or
//! locked. Secrets are never written to a plain file instead: a secret that cannot be
//! stored is kept in memory until the app quits, and every later save tries the store
//! again. Callers learn which happened from [`Persistence`], and can tell "nothing is
//! stored" (`Ok(None)`) apart from "the store could not be reached"
//! ([`SecretError::Unavailable`]).

use std::collections::HashMap;
use std::fmt;
use std::sync::{Mutex, OnceLock};

/// The native credential store used on this platform.
#[cfg(target_os = "macos")]
pub(super) const CREDENTIAL_STORE_NAME: &str = "macOS Keychain";
#[cfg(windows)]
pub(super) const CREDENTIAL_STORE_NAME: &str = "Windows Credential Manager";
#[cfg(all(unix, not(target_os = "macos")))]
pub(super) const CREDENTIAL_STORE_NAME: &str = "Linux Secret Service (GNOME Keyring or KWallet)";

/// Why saved sign-ins may only last for this session.
pub(super) const CREDENTIAL_STORE_NEEDED: &str =
    "Saved sign-ins need the system credential store to be available and unlocked.";

/// A credential store failure.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum SecretError {
    /// No credential store is running, or it is locked. The detail is for logs. The
    /// macOS Keychain is always there, so only other platforms report this.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Unavailable(String),
    /// The store answered but refused or failed the request.
    Failed(String),
}

#[cfg(test)]
impl SecretError {
    pub fn is_unavailable(&self) -> bool {
        matches!(self, SecretError::Unavailable(_))
    }
}

impl fmt::Display for SecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SecretError::Unavailable(detail) => write!(
                f,
                "{CREDENTIAL_STORE_NAME} is missing or locked ({detail}). {CREDENTIAL_STORE_NEEDED}"
            ),
            SecretError::Failed(message) => f.write_str(message),
        }
    }
}

/// Where a `set` or `delete` took effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Persistence {
    /// In the platform credential store: it survives a restart.
    Saved,
    /// Only in memory: the store was missing or locked. Lasts until the app quits.
    SessionOnly,
}

/// Reads a secret. `Ok(None)` when nothing is stored; `Err(Unavailable)` when the store
/// cannot be reached, so the caller can explain why instead of asking to sign in again.
pub(super) fn get(service: &str, account: &str) -> Result<Option<Vec<u8>>, SecretError> {
    store().get(service, account)
}

/// Reads a secret and reports whether it came from the native store or this
/// process's session fallback.
#[cfg_attr(test, allow(dead_code))]
pub(super) fn get_with_persistence(
    service: &str,
    account: &str,
) -> Result<(Option<Vec<u8>>, Persistence), SecretError> {
    store().get_with_persistence(service, account)
}

/// Stores a secret, replacing any previous one. Falls back to this session only when the
/// store is missing or locked.
pub(super) fn set(service: &str, account: &str, secret: &[u8]) -> Result<Persistence, SecretError> {
    store().set(service, account, secret)
}

/// Removes a secret. Removing a missing secret succeeds. When the store is missing or
/// locked the secret is forgotten for this session only.
pub(super) fn delete(service: &str, account: &str) -> Result<Persistence, SecretError> {
    store().delete(service, account)
}

fn store() -> &'static Store<imp::Platform> {
    static STORE: OnceLock<Store<imp::Platform>> = OnceLock::new();
    STORE.get_or_init(|| Store::new(imp::Platform))
}

/// The raw platform store, without the session fallback.
trait Backend {
    fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, SecretError>;
    fn set(&self, service: &str, account: &str, secret: &[u8]) -> Result<(), SecretError>;
    fn delete(&self, service: &str, account: &str) -> Result<(), SecretError>;
}

/// Secrets kept in memory for this session, by (service, account).
type Session = HashMap<(String, String), Option<Vec<u8>>>;

/// A backend plus the in-memory session fallback. A session entry of `None` means the
/// secret was removed this session while the store could not be reached.
struct Store<B> {
    backend: B,
    session: Mutex<Session>,
}

impl<B: Backend> Store<B> {
    fn new(backend: B) -> Self {
        Store {
            backend,
            session: Mutex::new(HashMap::new()),
        }
    }

    fn session(&self) -> std::sync::MutexGuard<'_, Session> {
        // The map holds plain data, so a panic elsewhere cannot leave it inconsistent.
        self.session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn key(service: &str, account: &str) -> (String, String) {
        (service.to_owned(), account.to_owned())
    }

    fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, SecretError> {
        self.get_with_persistence(service, account)
            .map(|(secret, _)| secret)
    }

    fn get_with_persistence(
        &self,
        service: &str,
        account: &str,
    ) -> Result<(Option<Vec<u8>>, Persistence), SecretError> {
        // A session entry is the newest value the user gave, so it wins over the store.
        if let Some(entry) = self.session().get(&Self::key(service, account)) {
            return Ok((entry.clone(), Persistence::SessionOnly));
        }
        self.backend
            .get(service, account)
            .map(|secret| (secret, Persistence::Saved))
    }

    fn set(&self, service: &str, account: &str, secret: &[u8]) -> Result<Persistence, SecretError> {
        let key = Self::key(service, account);
        match self.backend.set(service, account, secret) {
            Ok(()) => {
                self.session().remove(&key);
                Ok(Persistence::Saved)
            }
            Err(SecretError::Unavailable(_)) => {
                self.session().insert(key, Some(secret.to_vec()));
                Ok(Persistence::SessionOnly)
            }
            Err(error) => Err(error),
        }
    }

    fn delete(&self, service: &str, account: &str) -> Result<Persistence, SecretError> {
        let key = Self::key(service, account);
        match self.backend.delete(service, account) {
            Ok(()) => {
                self.session().remove(&key);
                Ok(Persistence::Saved)
            }
            Err(SecretError::Unavailable(_)) => {
                self.session().insert(key, None);
                Ok(Persistence::SessionOnly)
            }
            Err(error) => {
                // A failed persistent delete must not leave the credential usable in
                // this process. The tombstone also masks a still-present native item
                // until the user can retry deletion after the store recovers.
                self.session().insert(key, None);
                Err(error)
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{Backend, SecretError, CREDENTIAL_STORE_NAME};
    use security_framework::passwords;

    const NOT_FOUND: i32 = -25300; // errSecItemNotFound

    pub struct Platform;

    impl Backend for Platform {
        fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, SecretError> {
            match passwords::get_generic_password(service, account) {
                Ok(bytes) => Ok(Some(bytes)),
                Err(error) if error.code() == NOT_FOUND => Ok(None),
                Err(error) => Err(SecretError::Failed(format!(
                    "{CREDENTIAL_STORE_NAME}: {error}"
                ))),
            }
        }

        fn set(&self, service: &str, account: &str, secret: &[u8]) -> Result<(), SecretError> {
            passwords::set_generic_password(service, account, secret)
                .map_err(|error| SecretError::Failed(format!("{CREDENTIAL_STORE_NAME}: {error}")))
        }

        fn delete(&self, service: &str, account: &str) -> Result<(), SecretError> {
            match passwords::delete_generic_password(service, account) {
                Err(error) if error.code() != NOT_FOUND => Err(SecretError::Failed(format!(
                    "{CREDENTIAL_STORE_NAME}: {error}"
                ))),
                _ => Ok(()),
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::{Backend, SecretError, CREDENTIAL_STORE_NAME};
    use keyring::{Entry, Error};

    pub struct Platform;

    /// On Linux a missing Secret Service (no D-Bus provider) surfaces as a platform
    /// failure and a locked collection as no storage access; both mean "unavailable".
    /// Windows Credential Manager errors stay plain failures.
    pub(super) fn classify(error: Error) -> SecretError {
        #[cfg(not(windows))]
        if matches!(error, Error::PlatformFailure(_) | Error::NoStorageAccess(_)) {
            return SecretError::Unavailable(error.to_string());
        }
        SecretError::Failed(format!("{CREDENTIAL_STORE_NAME}: {error}"))
    }

    fn entry(service: &str, account: &str) -> Result<Entry, SecretError> {
        Entry::new(service, account).map_err(classify)
    }

    impl Backend for Platform {
        fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, SecretError> {
            match entry(service, account)?.get_secret() {
                Ok(bytes) => Ok(Some(bytes)),
                Err(Error::NoEntry) => Ok(None),
                Err(error) => Err(classify(error)),
            }
        }

        fn set(&self, service: &str, account: &str, secret: &[u8]) -> Result<(), SecretError> {
            entry(service, account)?
                .set_secret(secret)
                .map_err(classify)
        }

        fn delete(&self, service: &str, account: &str) -> Result<(), SecretError> {
            match entry(service, account)?.delete_credential() {
                Ok(()) | Err(Error::NoEntry) => Ok(()),
                Err(error) => Err(classify(error)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Mode {
        Available,
        /// No Secret Service running.
        Missing,
        /// The keyring is locked.
        Locked,
        /// The store answered with an error of its own.
        Error,
    }

    /// An in-memory credential store whose availability tests switch at will.
    struct Fake {
        mode: Cell<Mode>,
        items: RefCell<HashMap<(String, String), Vec<u8>>>,
    }

    impl Fake {
        fn new(mode: Mode) -> Self {
            Fake {
                mode: Cell::new(mode),
                items: RefCell::default(),
            }
        }

        fn check(&self) -> Result<(), SecretError> {
            match self.mode.get() {
                Mode::Available => Ok(()),
                Mode::Missing => Err(SecretError::Unavailable(
                    "org.freedesktop.secrets was not provided".into(),
                )),
                Mode::Locked => Err(SecretError::Unavailable("collection is locked".into())),
                Mode::Error => Err(SecretError::Failed("Credential store: boom".into())),
            }
        }
    }

    impl Backend for Fake {
        fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, SecretError> {
            self.check()?;
            Ok(self
                .items
                .borrow()
                .get(&(service.into(), account.into()))
                .cloned())
        }
        fn set(&self, service: &str, account: &str, secret: &[u8]) -> Result<(), SecretError> {
            self.check()?;
            self.items
                .borrow_mut()
                .insert((service.into(), account.into()), secret.to_vec());
            Ok(())
        }
        fn delete(&self, service: &str, account: &str) -> Result<(), SecretError> {
            self.check()?;
            self.items
                .borrow_mut()
                .remove(&(service.into(), account.into()));
            Ok(())
        }
    }

    const SERVICE: &str = "ProWorship Planning Center";
    const ACCOUNT: &str = "login";

    #[test]
    fn available_store_saves_and_reports_nothing_stored() {
        let store = Store::new(Fake::new(Mode::Available));
        assert_eq!(store.get(SERVICE, ACCOUNT), Ok(None));
        assert_eq!(store.set(SERVICE, ACCOUNT, b"t1"), Ok(Persistence::Saved));
        assert_eq!(store.get(SERVICE, ACCOUNT), Ok(Some(b"t1".to_vec())));
        assert!(store.session().is_empty(), "nothing kept in memory");
        assert_eq!(store.delete(SERVICE, ACCOUNT), Ok(Persistence::Saved));
        assert_eq!(store.get(SERVICE, ACCOUNT), Ok(None));
        // removing again is fine
        assert_eq!(store.delete(SERVICE, ACCOUNT), Ok(Persistence::Saved));
    }

    #[test]
    fn missing_or_locked_store_keeps_the_secret_for_the_session() {
        for mode in [Mode::Missing, Mode::Locked] {
            let store = Store::new(Fake::new(mode));
            // unreachable is not the same as "nothing stored"
            let error = store.get(SERVICE, ACCOUNT).unwrap_err();
            assert!(error.is_unavailable(), "{mode:?}");
            assert!(error.to_string().contains(CREDENTIAL_STORE_NEEDED));

            assert_eq!(
                store.set(SERVICE, ACCOUNT, b"t1"),
                Ok(Persistence::SessionOnly)
            );
            assert_eq!(store.get(SERVICE, ACCOUNT), Ok(Some(b"t1".to_vec())));
            assert!(store.backend.items.borrow().is_empty(), "never persisted");

            // signing out forgets it for the session even though the store is unreachable
            assert_eq!(store.delete(SERVICE, ACCOUNT), Ok(Persistence::SessionOnly));
            assert_eq!(store.get(SERVICE, ACCOUNT), Ok(None));
        }
    }

    #[test]
    fn next_save_retries_the_store_once_it_is_back() {
        let store = Store::new(Fake::new(Mode::Locked));
        assert_eq!(
            store.set(SERVICE, ACCOUNT, b"t1"),
            Ok(Persistence::SessionOnly)
        );
        store.backend.mode.set(Mode::Available);
        assert_eq!(store.set(SERVICE, ACCOUNT, b"t2"), Ok(Persistence::Saved));
        assert!(
            store.session().is_empty(),
            "session copy dropped once saved"
        );
        assert_eq!(
            store
                .backend
                .items
                .borrow()
                .get(&(SERVICE.into(), ACCOUNT.into())),
            Some(&b"t2".to_vec())
        );
        assert_eq!(store.get(SERVICE, ACCOUNT), Ok(Some(b"t2".to_vec())));
    }

    #[test]
    fn session_values_are_kept_per_service_and_account() {
        let store = Store::new(Fake::new(Mode::Missing));
        store.set("ProWorship AI", "OpenAI", b"o").unwrap();
        store.set("ProWorship AI", "Anthropic", b"a").unwrap();
        store.set("ProWorship YouVersion", "app-key", b"y").unwrap();
        assert_eq!(
            store.get("ProWorship AI", "OpenAI"),
            Ok(Some(b"o".to_vec()))
        );
        assert_eq!(
            store.get("ProWorship AI", "Anthropic"),
            Ok(Some(b"a".to_vec()))
        );
        assert_eq!(
            store.get("ProWorship YouVersion", "app-key"),
            Ok(Some(b"y".to_vec()))
        );
        // still unreachable for anything not set this session
        assert!(store.get(SERVICE, ACCOUNT).unwrap_err().is_unavailable());
    }

    #[test]
    fn other_store_errors_are_reported_and_nothing_is_kept() {
        let store = Store::new(Fake::new(Mode::Error));
        let failed = SecretError::Failed("Credential store: boom".into());
        assert_eq!(store.get(SERVICE, ACCOUNT), Err(failed.clone()));
        assert_eq!(store.set(SERVICE, ACCOUNT, b"t1"), Err(failed.clone()));
        assert_eq!(store.delete(SERVICE, ACCOUNT), Err(failed.clone()));
        assert_eq!(store.get(SERVICE, ACCOUNT), Ok(None));
        assert_eq!(failed.to_string(), "Credential store: boom");
    }

    #[test]
    fn failed_delete_masks_persistent_value_until_delete_can_retry() {
        let store = Store::new(Fake::new(Mode::Available));
        store.set(SERVICE, ACCOUNT, b"persistent").unwrap();
        store.backend.mode.set(Mode::Error);

        assert!(matches!(
            store.delete(SERVICE, ACCOUNT),
            Err(SecretError::Failed(_))
        ));
        assert_eq!(store.get(SERVICE, ACCOUNT), Ok(None));

        store.backend.mode.set(Mode::Available);
        assert_eq!(store.delete(SERVICE, ACCOUNT), Ok(Persistence::Saved));
        assert_eq!(store.get(SERVICE, ACCOUNT), Ok(None));
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    #[test]
    fn linux_secret_service_failures_count_as_unavailable() {
        use keyring::Error;
        let missing = Error::PlatformFailure("no secret service".into());
        assert!(imp::classify(missing).is_unavailable());
        let locked = Error::NoStorageAccess("locked".into());
        assert!(imp::classify(locked).is_unavailable());
        let other = Error::Invalid("service".into(), "empty".into());
        assert!(!imp::classify(other).is_unavailable());
    }
}

//! Which running copy has screens up: each one holds a shared lock on a file in the
//! config folder. The system drops the lock when a copy dies, so a host left over from a
//! dead copy can tell that another one needs the screens and get out of its way.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;
use std::time::{Duration, Instant};

use super::host::OWNER_FILE;

const LOCK_FILE: &str = "proworship-output-screens.lock";

/// How often a copy that has screens up but no lock yet looks again.
const RETRY: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(crate) struct ScreensClaim {
    held: Option<File>,
    tried: Option<Instant>,
}

impl ScreensClaim {
    /// Hold the claim while `screens_up`. Without the output process (`hosting`) there
    /// is only something to tell where a host has drawn before, so nothing is created
    /// for people who never used it.
    pub(crate) fn set(&mut self, config_dir: &Path, screens_up: bool, hosting: bool) {
        if !screens_up {
            *self = Self::default();
            return;
        }
        if self.held.is_some() || self.tried.is_some_and(|at| at.elapsed() < RETRY) {
            return;
        }
        self.tried = Some(Instant::now());
        if !hosting && !config_dir.join(OWNER_FILE).is_file() {
            return;
        }
        // An orphan checking at this moment makes this fail; the next try gets it.
        self.held = open(config_dir).filter(|file| file.try_lock_shared().is_ok());
    }
}

fn open(config_dir: &Path) -> Option<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(config_dir.join(LOCK_FILE))
        .ok()
}

/// Whether a running copy has screens up. Asked by a host whose own copy has died.
pub(super) fn claimed(config_dir: &Path) -> bool {
    let Some(file) = open(config_dir) else {
        return false;
    };
    // Dropping the file releases the lock if this got it.
    matches!(file.try_lock(), Err(TryLockError::WouldBlock))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "canticle-screens-claim-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_copy_with_screens_up_is_seen_until_it_turns_them_off_or_dies() {
        let dir = temp_dir("held");
        assert!(!claimed(&dir));
        let mut first = ScreensClaim::default();
        let mut second = ScreensClaim::default();
        first.set(&dir, true, true);
        second.set(&dir, true, true);
        assert!(claimed(&dir));
        first.set(&dir, false, true);
        assert!(claimed(&dir), "the other copy still has screens");
        // A copy that dies drops its file the same way.
        drop(second);
        assert!(!claimed(&dir));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn without_the_output_process_nothing_is_created_until_a_host_has_drawn() {
        let dir = temp_dir("off");
        let mut claim = ScreensClaim::default();
        claim.set(&dir, true, false);
        assert!(!dir.join(LOCK_FILE).exists());
        std::fs::write(dir.join(OWNER_FILE), "1-2").unwrap();
        claim.tried = None;
        claim.set(&dir, true, false);
        assert!(claimed(&dir));
        let _ = std::fs::remove_dir_all(dir);
    }
}

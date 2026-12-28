//! Which running copy has screens up: each one holds a shared lock on a file in the
//! config folder. The system drops the lock when a copy dies, so a host left over from a
//! dead copy can tell that another one needs the screens and get out of its way.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;
use std::time::{Duration, Instant};

use super::host::OWNER_FILE;

const LOCK_FILE: &str = "proworship-output-screens.lock";
/// Held while asking, so that two askers cannot see each other's lock as a live copy.
const PROBE_FILE: &str = "proworship-output-screens.probe.lock";

/// How often a copy that has screens up but no lock yet looks again.
const RETRY: Duration = Duration::from_secs(1);

/// A lock file that is unlocked, not just closed, when given up: a process being spawned
/// has a copy of every open file until it execs, and that copy would keep the lock.
struct LockFile(File);

impl Drop for LockFile {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

#[derive(Default)]
pub(crate) struct ScreensClaim {
    held: Option<LockFile>,
    tried: Option<Instant>,
    /// The last try could open the lock file but not lock it, so another is worth it.
    contended: bool,
}

impl ScreensClaim {
    /// Hold the claim while `screens_up`. Without the output process (`hosting`) there
    /// is only something to tell where a host has drawn before, so nothing is created
    /// for people who never used it.
    ///
    /// Returns when to call again if the lock was wanted and refused, since nothing else
    /// may redraw an idle copy.
    pub(crate) fn set(
        &mut self,
        config_dir: &Path,
        screens_up: bool,
        hosting: bool,
    ) -> Option<Duration> {
        if !screens_up {
            *self = Self::default();
            return None;
        }
        if self.held.is_none() && self.tried.is_none_or(|at| at.elapsed() >= RETRY) {
            self.tried = Some(Instant::now());
            self.contended = false;
            if hosting || config_dir.join(OWNER_FILE).is_file() {
                if let Some(file) = open(config_dir, LOCK_FILE) {
                    // An orphan checking at this moment makes this fail; the next try
                    // gets it.
                    match file.0.try_lock_shared() {
                        Ok(()) => self.held = Some(file),
                        Err(_) => self.contended = true,
                    }
                }
            }
        }
        // A little late, as egui may wake a frame early.
        self.tried
            .filter(|_| self.contended && self.held.is_none())
            .map(|at| RETRY.saturating_sub(at.elapsed()) + RETRY / 10)
    }
}

fn open(config_dir: &Path, name: &str) -> Option<LockFile> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(config_dir.join(name))
        .ok()
        .map(LockFile)
}

/// Whether a running copy has screens up. Asked by a host whose own copy has died.
pub(super) fn claimed(config_dir: &Path) -> bool {
    // Without the probe file the answer is still right unless another copy asks at the
    // same instant.
    let _probe = open(config_dir, PROBE_FILE).filter(|probe| probe.0.lock().is_ok());
    let Some(file) = open(config_dir, LOCK_FILE) else {
        return false;
    };
    // Dropping it releases the lock if this got it.
    matches!(file.0.try_lock(), Err(TryLockError::WouldBlock))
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

    #[test]
    fn giving_up_the_claim_frees_the_lock_though_a_child_still_has_the_file() {
        let dir = temp_dir("inherited");
        let mut claim = ScreensClaim::default();
        for dies in [false, true] {
            claim.set(&dir, true, true);
            // A process being spawned has a copy of every open file until it execs.
            let inherited = claim.held.as_ref().unwrap().0.try_clone().unwrap();
            if dies {
                claim = ScreensClaim::default();
            } else {
                claim.set(&dir, false, true);
            }
            assert!(!claimed(&dir), "dies: {dies}");
            drop(inherited);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn two_hosts_asking_at_once_do_not_take_each_other_for_a_live_copy() {
        let dir = temp_dir("probes");
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..500 {
                        assert!(!claimed(&dir));
                    }
                });
            }
        });
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_a_refused_lock_asks_to_be_called_again() {
        let dir = temp_dir("retry");
        let mut claim = ScreensClaim::default();
        // Nobody here has used the output process: no extra redraws.
        assert_eq!(claim.set(&dir, true, false), None);
        let orphan = open(&dir, LOCK_FILE).unwrap();
        orphan.0.try_lock().unwrap();
        claim.tried = None;
        assert!(claim.set(&dir, true, true).is_some());
        // Still asked for by a redraw that comes too soon to try again.
        assert!(claim.set(&dir, true, true).is_some());
        drop(orphan);
        claim.tried = None;
        assert_eq!(claim.set(&dir, true, true), None);
        assert!(claimed(&dir));
        assert_eq!(claim.set(&dir, false, true), None);
        let _ = std::fs::remove_dir_all(dir);
    }
}

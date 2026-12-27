//! Same-directory staged writes. No destination is touched until serialization,
//! writing and file sync have succeeded. This guarantees atomic visibility, not a
//! multi-file transaction or durability of directory entries after power loss.

use anyhow::Context;
use serde::Serialize;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

pub(crate) struct StagedFile {
    path: PathBuf,
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

impl StagedFile {
    pub(crate) fn write(destination: &Path, bytes: &[u8]) -> anyhow::Result<Self> {
        Self::with_writer(destination, |file| file.write_all(bytes))
    }

    fn with_writer(
        destination: &Path,
        write: impl FnOnce(&mut File) -> io::Result<()>,
    ) -> anyhow::Result<Self> {
        let parent = destination
            .parent()
            .context("destination needs a parent directory")?;
        fs::create_dir_all(parent)?;
        let (staged, mut file) = loop {
            let path = parent.join(format!(
                ".freeshow-{}-{}.tmp",
                std::process::id(),
                NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
            ));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => break (Self { path }, file),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            }
        };
        // Keep the existing file's access permissions on replacement.
        if let Some(metadata) = regular_file_metadata(destination)? {
            file.set_permissions(metadata.permissions())?;
        }
        write(&mut file)?;
        file.sync_all()?;
        Ok(staged)
    }

    pub(crate) fn replace(&self, destination: &Path) -> anyhow::Result<()> {
        regular_file_metadata(destination)?;
        fs::rename(&self.path, destination)
            .with_context(|| format!("replace {}", destination.display()))
    }

    /// Hard-link publication is atomic and never replaces an existing path. The
    /// temporary link remains until Drop, including while registration can roll back.
    pub(crate) fn publish_new(&self, destination: &Path) -> io::Result<()> {
        fs::hard_link(&self.path, destination)
    }

    pub(crate) fn rollback(&self, destination: &Path, bytes: &[u8]) -> anyhow::Result<()> {
        let Some(metadata) = regular_file_metadata(destination)? else {
            return Ok(());
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let staged = fs::metadata(&self.path)?;
            anyhow::ensure!(
                metadata.dev() == staged.dev() && metadata.ino() == staged.ino(),
                "created show was replaced; leaving it for recovery"
            );
        }
        #[cfg(not(unix))]
        let _ = metadata;
        anyhow::ensure!(
            fs::read(destination)? == bytes,
            "created show changed; leaving it for recovery"
        );
        fs::remove_file(destination)?;
        Ok(())
    }
}

pub(crate) fn regular_file_metadata(path: &Path) -> anyhow::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            anyhow::ensure!(
                metadata.is_file(),
                "refusing non-regular file {}",
                path.display()
            );
            Ok(Some(metadata))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Write JSON through a staged file in the destination directory.
pub fn save_json(path: &Path, value: &impl Serialize) -> anyhow::Result<()> {
    crate::refuse_if_library_writes_blocked()?;
    let bytes = serde_json::to_vec(value)?;
    StagedFile::write(path, &bytes)?.replace(path)
}

/// Write raw bytes through a staged file in the destination directory.
pub(crate) fn save_bytes(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    crate::refuse_if_library_writes_blocked()?;
    StagedFile::write(path, bytes)?.replace(path)
}

/// `<name>.<suffix>` next to `path`.
fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".");
    name.push(suffix);
    path.with_file_name(name)
}

/// Staged replace of a setup file that first copies the file being replaced to
/// `<name>.bak`, so a later corrupt file can fall back to the last good save.
pub fn save_with_backup(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    crate::refuse_if_library_writes_blocked()?;
    // A symlinked setup file (e.g. synced between machines) is saved at its target.
    let resolved;
    let path = if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        resolved = fs::canonicalize(path).with_context(|| format!("resolve {}", path.display()))?;
        resolved.as_path()
    } else {
        path
    };
    let staged = StagedFile::write(path, bytes)?;
    if regular_file_metadata(path)?.is_some() {
        let backup = sibling(path, "bak");
        StagedFile::write(&backup, &fs::read(path)?)?.replace(&backup)?;
    }
    staged.replace(path)
}

/// Load a file written by [`save_with_backup`]. Returns the value (None means use
/// defaults) and a message for the user when something had to be recovered.
///
/// A missing file is a first launch: no value, no message. A file that can't be read
/// (permissions, I/O) is left where it is: no value, plus a message. When the file
/// reads but doesn't parse, it is moved aside to `<name>.corrupt-<unix time>` so the next save
/// cannot overwrite it; the `.bak` copy is restored and used if it parses.
pub fn load_with_backup<T: serde::de::DeserializeOwned>(
    path: &Path,
) -> (Option<T>, Option<String>) {
    // A symlinked setup file is saved at its target (with its `.bak` beside the target),
    // so recovery works on the target too and leaves the link itself in place.
    let resolved;
    let path = if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        match fs::canonicalize(path) {
            Ok(target) => {
                resolved = target;
                resolved.as_path()
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => return (None, None),
            Err(e) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                return (None, Some(format!("{name} links to a file that could not be opened ({e}); using defaults for now and leaving it untouched.")));
            }
        }
    } else {
        path
    };
    let parse = |p: &Path| -> anyhow::Result<T> { Ok(serde_json::from_slice(&fs::read(p)?)?) };
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let backup = sibling(path, "bak");
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return (None, None),
        // Not corruption: leave the file alone so nothing replaces it by mistake.
        Err(e) => return (None, Some(format!("{name} could not be opened ({e}); using defaults for now and leaving the file untouched."))),
    };
    let error: anyhow::Error = match serde_json::from_slice(&bytes) {
        Ok(value) => return (Some(value), None),
        Err(e) => e.into(),
    };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut aside = sibling(path, &format!("corrupt-{stamp}"));
    for n in 1.. {
        if fs::symlink_metadata(&aside).is_err() {
            break;
        }
        aside = sibling(path, &format!("corrupt-{stamp}-{n}"));
    }
    let kept = match fs::rename(path, &aside) {
        Ok(()) => format!(
            "kept it as {}",
            aside.file_name().unwrap_or_default().to_string_lossy()
        ),
        Err(e) => format!("could not move it aside: {e}"),
    };
    match parse(&backup) {
        Ok(value) => {
            let restore = fs::read(&backup)
                .map_err(anyhow::Error::from)
                .and_then(|b| StagedFile::write(path, &b)?.replace(path));
            let restored = if restore.is_ok() {
                ""
            } else {
                " (could not copy the backup back into place)"
            };
            (Some(value), Some(format!("{name} could not be read ({error}); {kept} and restored the last good save{restored}.")))
        }
        Err(_) => (
            None,
            Some(format!(
                "{name} could not be read ({error}); {kept} and started from defaults."
            )),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("freeshow-backup-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_setup_file_recovers_from_the_backup_beside_its_target() {
        let dir = temp_dir("symlink-recover");
        let real = dir.join("synced").join("screens.json");
        fs::create_dir_all(real.parent().unwrap()).unwrap();
        fs::write(&real, "{}").unwrap();
        let link = dir.join("screens.json");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        save_with_backup(&link, br#"{"v":1}"#).unwrap();
        save_with_backup(&link, br#"{"v":2}"#).unwrap();
        fs::write(&real, "{broken").unwrap();
        let (value, message) = load_with_backup::<serde_json::Value>(&link);
        assert_eq!(value, Some(serde_json::json!({"v":1})), "{message:?}");
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink(),
            "the link stays"
        );
        assert_eq!(fs::read(&real).unwrap(), br#"{"v":1}"#);
        let _ = fs::remove_dir_all(&dir);
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_opened_is_left_in_place_not_treated_as_corrupt() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("unreadable");
        let path = dir.join("setup.json");
        fs::write(&path, b"[7]").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read(&path).is_ok() {
            // Running as root: permissions don't stop the read, nothing to check.
            fs::remove_dir_all(&dir).unwrap();
            return;
        }
        let (value, message) = load_with_backup::<Vec<u32>>(&path);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(value, None);
        assert!(message.unwrap().contains("could not be opened"));
        assert_eq!(
            names(&dir),
            ["setup.json"],
            "nothing moved aside or restored"
        );
        assert_eq!(fs::read(&path).unwrap(), b"[7]");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn saving_a_symlinked_file_writes_its_target_and_keeps_the_link() {
        let dir = temp_dir("symlink");
        let target = dir.join("synced.json");
        fs::write(&target, b"[1]").unwrap();
        let link = dir.join("setup.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        save_with_backup(&link, b"[2]").unwrap();
        assert!(fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(fs::read(&target).unwrap(), b"[2]");
        assert_eq!(fs::read(dir.join("synced.json.bak")).unwrap(), b"[1]");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn first_launch_is_silent_and_saves_keep_the_previous_file_as_bak() {
        let dir = temp_dir("save");
        let path = dir.join("setup.json");
        assert_eq!(load_with_backup::<Vec<u32>>(&path), (None, None));
        save_with_backup(&path, b"[1]").unwrap();
        assert_eq!(names(&dir), ["setup.json"]);
        save_with_backup(&path, b"[2]").unwrap();
        assert_eq!(fs::read(dir.join("setup.json.bak")).unwrap(), b"[1]");
        assert_eq!(load_with_backup::<Vec<u32>>(&path), (Some(vec![2]), None));
        assert_eq!(names(&dir), ["setup.json", "setup.json.bak"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn corrupt_file_recovers_from_bak_and_is_kept_aside() {
        let dir = temp_dir("bak");
        let path = dir.join("setup.json");
        fs::write(&path, b"[1, 2").unwrap();
        fs::write(dir.join("setup.json.bak"), b"[1]").unwrap();
        let (value, warning) = load_with_backup::<Vec<u32>>(&path);
        assert_eq!(value, Some(vec![1]));
        assert!(warning.unwrap().contains("restored the last good save"));
        assert_eq!(fs::read(&path).unwrap(), b"[1]");
        let aside = names(&dir)
            .into_iter()
            .find(|n| n.starts_with("setup.json.corrupt-"))
            .unwrap();
        assert_eq!(fs::read(dir.join(aside)).unwrap(), b"[1, 2");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn corrupt_file_without_bak_is_kept_aside_and_defaults_are_used() {
        let dir = temp_dir("nobak");
        let path = dir.join("setup.json");
        fs::write(&path, b"").unwrap();
        let (value, warning) = load_with_backup::<Vec<u32>>(&path);
        assert_eq!(value, None);
        assert!(warning.unwrap().contains("started from defaults"));
        let files = names(&dir);
        assert_eq!(files.len(), 1);
        assert!(files[0].starts_with("setup.json.corrupt-"));
        // A later save cannot touch the preserved copy.
        save_with_backup(&path, b"[3]").unwrap();
        assert_eq!(fs::read(dir.join(&files[0])).unwrap(), b"");
        fs::remove_dir_all(dir).unwrap();
    }

    struct SerializationFailure;
    impl Serialize for SerializationFailure {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("injected serialization failure"))
        }
    }

    #[test]
    fn serialization_and_partial_write_failures_preserve_old_bytes_and_clean_staging() {
        let dir = std::env::temp_dir().join(format!("freeshow-atomic-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("old.json");
        fs::write(&path, b"{\"valid\":true}").unwrap();
        assert!(save_json(&path, &SerializationFailure).is_err());
        assert!(StagedFile::with_writer(&path, |file| {
            file.write_all(b"partial")?;
            Err(io::Error::other("injected disk failure"))
        })
        .is_err());
        assert_eq!(fs::read(&path).unwrap(), b"{\"valid\":true}");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }
}

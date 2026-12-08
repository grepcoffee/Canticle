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

    fn with_writer(destination: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> anyhow::Result<Self> {
        let parent = destination.parent().context("destination needs a parent directory")?;
        fs::create_dir_all(parent)?;
        let (staged, mut file) = loop {
            let path = parent.join(format!(".freeshow-{}-{}.tmp", std::process::id(), NEXT_TEMP.fetch_add(1, Ordering::Relaxed)));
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
        fs::rename(&self.path, destination).with_context(|| format!("replace {}", destination.display()))
    }

    /// Hard-link publication is atomic and never replaces an existing path. The
    /// temporary link remains until Drop, including while registration can roll back.
    pub(crate) fn publish_new(&self, destination: &Path) -> io::Result<()> {
        fs::hard_link(&self.path, destination)
    }

    pub(crate) fn rollback(&self, destination: &Path, bytes: &[u8]) -> anyhow::Result<()> {
        let Some(metadata) = regular_file_metadata(destination)? else { return Ok(()) };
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
        anyhow::ensure!(fs::read(destination)? == bytes, "created show changed; leaving it for recovery");
        fs::remove_file(destination)?;
        Ok(())
    }
}

pub(crate) fn regular_file_metadata(path: &Path) -> anyhow::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            anyhow::ensure!(metadata.is_file(), "refusing non-regular file {}", path.display());
            Ok(Some(metadata))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Write JSON through a staged file in the destination directory.
pub fn save_json(path: &Path, value: &impl Serialize) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    StagedFile::write(path, &bytes)?.replace(path)
}

#[cfg(test)]
mod tests {
    use super::*;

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

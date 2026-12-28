//! ProPresenter 7 `.probundle` import: a ZIP archive of `.pro` songs and their media.
//!
//! The archive is untrusted. Nothing is extracted to disk and only `.pro` entries are
//! decompressed (into memory, by their actual size, whatever the headers claim).
//! Bundled media is not imported, just as the `.pro` importer brings no media.

use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

use anyhow::{anyhow, bail, ensure, Context, Result};
use zip::ZipArchive;

use crate::file::ImportedShow;
use crate::propresenter::pro_to_show;

#[derive(Clone, Copy)]
struct Limits {
    entries: usize,
    entry_bytes: u64,
    total_bytes: u64,
}

const LIMITS: Limits = Limits {
    entries: 10_000,
    // The `.pro` reader's own input limit.
    entry_bytes: crate::protobuf::MAX_INPUT as u64,
    total_bytes: 256 * 1024 * 1024,
};

/// Whether the path names a ProPresenter 7 bundle.
pub fn is_probundle(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("probundle"))
}

/// Reads every song in a bundle without modifying it, handing each one to `each` as
/// soon as it is converted. A song that cannot be read is passed on as an error and
/// the rest still import. An error from this function concerns the whole bundle.
pub fn read_probundle(path: &Path, each: impl FnMut(Result<ImportedShow>)) -> Result<()> {
    read_with_limits(path, LIMITS, each)
}

/// The number of `.pro` entries in a bundle, without decompressing any of them.
pub(crate) fn song_count(path: &Path) -> Result<usize> {
    let mut archive = open(path, LIMITS)?;
    Ok(song_entries(&mut archive)?.len())
}

fn open(path: &Path, limits: Limits) -> Result<ZipArchive<File>> {
    let file = File::open(path).with_context(|| format!("Could not read {}", path.display()))?;
    // Some bundles carry ZIP64 headers that do not match their contents.
    let archive = ZipArchive::new(file).context(
        "Could not open the ProPresenter bundle. It is damaged or its ZIP headers are not \
         readable; export the songs from ProPresenter as .pro files instead",
    )?;
    ensure!(
        archive.len() <= limits.entries,
        "ProPresenter bundle has more than {} files",
        limits.entries
    );
    Ok(archive)
}

/// Indexes and names of the song entries. macOS resource forks are not songs.
fn song_entries<R: Read + Seek>(archive: &mut ZipArchive<R>) -> Result<Vec<(usize, String)>> {
    let mut songs = Vec::new();
    for index in 0..archive.len() {
        let name = archive
            .name_for_index(index)
            .context("Missing ProPresenter bundle entry")?
            .context("ProPresenter bundle has an unreadable file name")?;
        let mut parts = name.split(['/', '\\']);
        let file = parts.next_back().unwrap_or_default();
        let is_song = file
            .len()
            .checked_sub(4)
            .and_then(|start| file.get(start..))
            .is_some_and(|ext| ext.eq_ignore_ascii_case(".pro"));
        if is_song && !file.starts_with("._") && !parts.any(|part| part == "__MACOSX") {
            songs.push((index, name.into_owned()));
        }
    }
    Ok(songs)
}

fn read_with_limits(
    path: &Path,
    limits: Limits,
    mut each: impl FnMut(Result<ImportedShow>),
) -> Result<()> {
    let mut archive = open(path, limits)?;
    let songs = song_entries(&mut archive)?;
    ensure!(
        !songs.is_empty(),
        "This ProPresenter bundle has no .pro songs to import"
    );
    let mut total = 0u64;
    for (index, name) in songs {
        if name.split(['/', '\\']).any(|part| part == "..") {
            each(Err(anyhow!("Skipped {name:?}: unsafe path in the bundle")));
            continue;
        }
        let allowed = limits.entry_bytes.min(limits.total_bytes - total);
        let mut bytes = Vec::new();
        let read = archive
            .by_index(index)
            .map_err(anyhow::Error::from)
            .and_then(|entry| {
                entry.take(allowed + 1).read_to_end(&mut bytes)?;
                Ok(())
            });
        // Count what was actually decompressed, including from entries that fail.
        let size = bytes.len() as u64;
        if size > allowed {
            if allowed < limits.entry_bytes {
                bail!(
                    "ProPresenter bundle holds more than {} bytes of songs",
                    limits.total_bytes
                );
            }
            total = limits.total_bytes.min(total + size);
            each(Err(anyhow!(
                "Skipped {name:?}: song is larger than the {} byte import limit",
                limits.entry_bytes
            )));
            continue;
        }
        total += size;
        let file = name.rsplit(['/', '\\']).next().unwrap_or_default();
        let title = &file[..file.len() - 4];
        each(
            read.and_then(|()| pro_to_show(&bytes, title))
                .map(|show| ImportedShow {
                    show,
                    category: "propresenter",
                    lyrics: true,
                })
                .with_context(|| format!("Could not import {name:?} from the bundle")),
        );
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod fixtures {
    use std::io::{Cursor, Write};

    use zip::write::SimpleFileOptions;

    /// A ZIP archive built in memory.
    pub(crate) fn bundle(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in entries {
            writer
                .start_file(*name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::{can_import, import_file, TestDir};
    use crate::pro7::fixtures::{arranged_song, sample_song};

    fn write(dir: &TestDir, bytes: &[u8]) -> std::path::PathBuf {
        let path = dir.0.join("Sunday.PROBUNDLE");
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn results(path: &Path, limits: Limits) -> (Result<()>, Vec<Result<String, String>>) {
        let mut songs = Vec::new();
        let outcome = read_with_limits(path, limits, |song| {
            songs.push(
                song.map(|song| song.show.name)
                    .map_err(|error| format!("{error:#}")),
            );
        });
        (outcome, songs)
    }

    #[test]
    fn imports_each_song_and_ignores_media_and_resource_forks() {
        let dir = TestDir::new();
        let song = sample_song();
        let bytes = fixtures::bundle(&[
            ("Amazing Grace.pro", &song),
            ("Media/backdrop.mov", b"not a video"),
            ("__MACOSX/._Amazing Grace.pro", b"fork"),
            ("../escape.pro", &song),
            ("songs/Broken.pro", b"\x1a\xff"),
            ("songs/Arranged.PRO", &arranged_song()),
        ]);
        let path = write(&dir, &bytes);
        assert!(can_import(&path));
        assert_eq!(song_count(&path).unwrap(), 4);
        let (outcome, songs) = results(&path, LIMITS);
        outcome.unwrap();
        assert_eq!(songs.len(), 4);
        assert_eq!(songs[0].as_deref(), Ok("Amazing Grace"));
        assert!(songs[1].as_ref().unwrap_err().contains("unsafe path"));
        assert!(songs[2].as_ref().unwrap_err().contains("Broken.pro"));
        assert!(songs[3].is_ok());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert!(!dir.0.join("escape.pro").exists());

        let error = import_file(&path, &dir.0.join("media")).unwrap_err();
        assert!(error.to_string().contains("songs"), "{error:#}");
    }

    #[test]
    fn a_single_song_bundle_imports_as_a_file() {
        let dir = TestDir::new();
        let path = write(
            &dir,
            &fixtures::bundle(&[("Amazing Grace.pro", &sample_song())]),
        );
        let media = dir.0.join("media");
        let imported = import_file(&path, &media).unwrap();
        assert_eq!(imported.show.name, "Amazing Grace");
        assert_eq!(imported.category, "propresenter");
        assert!(imported.lyrics);
        assert!(!media.exists());
    }

    #[test]
    fn damaged_and_songless_bundles_fail_cleanly() {
        let dir = TestDir::new();
        let good = fixtures::bundle(&[("Amazing Grace.pro", &sample_song())]);
        for bytes in [b"not a zip".as_slice(), &good[..good.len() / 2], b""] {
            let (outcome, songs) = results(&write(&dir, bytes), LIMITS);
            let error = format!("{:#}", outcome.unwrap_err());
            assert!(error.contains("Could not open the ProPresenter bundle"));
            assert!(songs.is_empty());
        }
        let media_only = fixtures::bundle(&[("backdrop.png", b"x")]);
        let (outcome, _) = results(&write(&dir, &media_only), LIMITS);
        assert!(outcome.unwrap_err().to_string().contains("no .pro songs"));
    }

    #[test]
    fn entry_count_and_sizes_are_bounded_by_bytes_read() {
        let dir = TestDir::new();
        let zeros = vec![0u8; 4096];
        let song = sample_song();
        let mut bytes = fixtures::bundle(&[("Big.pro", &zeros), ("Amazing Grace.pro", &song)]);
        let path = write(&dir, &bytes);

        let limits = Limits {
            entries: 2,
            entry_bytes: 2048,
            total_bytes: 1 << 20,
        };
        let (outcome, songs) = results(&path, limits);
        outcome.unwrap();
        assert!(songs[0].as_ref().unwrap_err().contains("larger than"));
        assert_eq!(songs[1].as_deref(), Ok("Amazing Grace"));

        let (outcome, _) = results(
            &path,
            Limits {
                total_bytes: 2048,
                ..limits
            },
        );
        assert!(outcome.unwrap_err().to_string().contains("bytes of songs"));

        let (outcome, songs) = results(
            &path,
            Limits {
                entries: 1,
                ..limits
            },
        );
        assert!(outcome
            .unwrap_err()
            .to_string()
            .contains("more than 1 files"));
        assert!(songs.is_empty());

        // A central directory that understates a size does not get past the reader.
        let header = bytes
            .windows(4)
            .position(|window| window == b"PK\x01\x02")
            .unwrap();
        bytes[header + 24..header + 28].copy_from_slice(&1u32.to_le_bytes());
        let (outcome, songs) = results(&write(&dir, &bytes), LIMITS);
        outcome.unwrap();
        assert!(songs[0].as_ref().unwrap_err().contains("Big.pro"));
        assert_eq!(songs[1].as_deref(), Ok("Amazing Grace"));
    }
}

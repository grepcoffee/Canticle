//! Example songs packaged with the app: `xtask bundle`/`dmg` copies the public-domain hymns
//! in the repository's `songs/` folder to `Canticle.app/Contents/Resources/Songs`. A plain
//! `cargo run` has no such folder, so nothing happens there.
//!
//! On launch, a background thread reads the packaged songs and adds any the Library doesn't
//! have yet (by show ID or name), keeping each song's own name, category and slides. It
//! remembers the app version it last added songs for (`proworship-bundled-songs.json`), so
//! later launches of the same version skip the work and songs removed from the Library stay
//! removed until the next update. `PROWORSHIP_BUNDLED_SONGS=DIR` points a dev build at a folder.

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use canticle_model::Show;
use canticle_store::{AddedShows, DataPaths};
use eframe::egui;
use serde::{Deserialize, Serialize};

use super::CanticleApp;

const STATE_FILE: &str = "proworship-bundled-songs.json";

#[derive(Default)]
pub(super) struct BundledSongs {
    receiver: Option<mpsc::Receiver<Result<AddedShows, String>>>,
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) struct State {
    version: String,
    songs: usize,
}

/// The packaged songs folder, if this build has one.
fn songs_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("PROWORSHIP_BUNDLED_SONGS") {
        return Some(PathBuf::from(dir)).filter(|d| d.is_dir());
    }
    let exe = std::env::current_exe().ok()?;
    let bin = exe.parent()?;
    // `Canticle.app/Contents/Resources/Songs`, or `Songs` next to the executable in the
    // Windows/Linux packages.
    [
        bin.parent()
            .map(|contents| contents.join("Resources/Songs")),
        Some(bin.join("Songs")),
    ]
    .into_iter()
    .flatten()
    .find(|dir| dir.is_dir())
}

fn song_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("show"))
        })
        // macOS "._" AppleDouble files (left by some installers and copies) aren't songs.
        .filter(|path| {
            !path
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("._"))
        })
        .collect();
    files.sort();
    files
}

/// Read every packaged song and add the new ones in one batch. Unreadable files are
/// skipped (they count as neither added nor skipped).
fn add_songs(paths: &DataPaths, files: &[PathBuf]) -> anyhow::Result<AddedShows> {
    let shows: Vec<(String, Show)> = files
        .iter()
        .filter_map(|path| {
            let bytes = std::fs::read(path).ok()?;
            let (id, mut show): (String, Show) = serde_json::from_slice(&bytes).ok()?;
            if show.id.as_deref().is_some_and(|embedded| embedded != id) {
                show.id = Some(id.clone());
            }
            if show.name.trim().is_empty() {
                show.name = path.file_stem()?.to_string_lossy().into_owned();
            }
            Some((id, show))
        })
        .collect();
    canticle_store::add_new_shows(paths, &shows)
}

impl CanticleApp {
    /// Start adding packaged songs, once per app version. Call once at startup.
    pub(super) fn start_bundled_songs(&mut self, ctx: &egui::Context) {
        let Some(dir) = songs_dir() else { return };
        let Ok(paths) = self.paths.as_ref().cloned() else {
            return;
        };
        let files = song_files(&dir);
        let state = State {
            version: env!("CARGO_PKG_VERSION").into(),
            songs: files.len(),
        };
        let state_path = paths.config_dir.join(STATE_FILE);
        let done_before = std::fs::read(&state_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<State>(&bytes).ok())
            .is_some_and(|saved| saved == state);
        if files.is_empty() || done_before {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("bundled-songs".into())
            .spawn(move || {
                let result = add_songs(&paths, &files).map_err(|e| format!("{e:#}"));
                if result.is_ok() {
                    let _ = canticle_store::save_json_keeping_unknown(&state_path, &state);
                }
                let _ = tx.send(result);
                ctx.request_repaint();
            });
        if spawned.is_ok() {
            self.bundled_songs.receiver = Some(rx);
        }
    }

    /// Finish up once the background work is done: refresh the Library and say what changed.
    pub(super) fn poll_bundled_songs(&mut self) {
        let Some(rx) = &self.bundled_songs.receiver else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("Adding the example songs ended unexpectedly.".into())
            }
        };
        self.bundled_songs.receiver = None;
        match result {
            Ok(added) if added.added > 0 => {
                let refreshed = self.refresh_listings();
                self.library_message = Some(match refreshed {
                    Ok(()) => crate::notice::LibraryNotice::ok(format!(
                        "Added {} example songs to your library.",
                        added.added
                    )),
                    Err(e) => crate::notice::LibraryNotice::warn(format!(
                        "Added {} example songs, but could not refresh the library. {e:#}",
                        added.added
                    )),
                });
            }
            Ok(_) => {}
            Err(e) => {
                self.library_message = Some(crate::notice::LibraryNotice::error(format!(
                    "Could not add the example songs. {e}"
                )))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_packaged_songs_once() {
        let root = std::env::temp_dir().join(format!("canticle-bundled-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let songs = root.join("Songs");
        std::fs::create_dir_all(&songs).unwrap();
        let paths = DataPaths {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
        };
        std::fs::create_dir_all(&paths.config_dir).unwrap();
        for (id, name) in [("a1", "Amazing Grace"), ("h1", "Holy, Holy, Holy")] {
            let show = serde_json::json!([id, {
                "name": name, "category": "Hymns", "settings": {"activeLayout": "default", "template": null},
                "timestamps": {"created": 1}, "slides": {}, "layouts": {}
            }]);
            std::fs::write(songs.join(format!("{name}.show")), show.to_string()).unwrap();
        }
        std::fs::write(songs.join("broken.show"), b"not json").unwrap();
        std::fs::write(songs.join("._Amazing Grace.show"), b"\0\x05\x16\x07").unwrap();
        let files = song_files(&songs);
        assert_eq!(files.len(), 3);
        assert_eq!(
            add_songs(&paths, &files).unwrap(),
            AddedShows {
                added: 2,
                skipped: 0
            }
        );
        assert_eq!(
            add_songs(&paths, &files).unwrap(),
            AddedShows {
                added: 0,
                skipped: 2
            }
        );
        let listed = canticle_store::list_shows(&paths).unwrap();
        assert_eq!(listed["h1"].category.as_deref(), Some("Hymns"));
        std::fs::remove_dir_all(root).unwrap();
    }
}

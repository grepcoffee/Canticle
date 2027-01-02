//! Import XML Bibles (Zefania, OSIS, OpenSong, Beblia) into `<data>/Bibles/*.fsb`, and
//! switch between the installed Bibles from the Bible drawer.

use super::{theme, CanticleApp};
use canticle_store::DataPaths;
use eframe::egui;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

/// Convert one XML Bible and save it beside the other `.fsb` files. Returns (id, name, path).
pub(super) fn import_xml_bible(
    paths: &DataPaths,
    source: &Path,
) -> anyhow::Result<(String, String, PathBuf)> {
    let bytes = std::fs::read(source)?;
    let xml = String::from_utf8_lossy(&bytes);
    anyhow::ensure!(
        canticle_import::xml_bible::is_xml_bible(&xml),
        "{} is not a Zefania, OSIS, OpenSong or Beblia XML Bible.",
        source.display()
    );
    let fallback = source.file_stem().map_or("Imported Bible".into(), |s| {
        s.to_string_lossy().into_owned()
    });
    let bible = canticle_import::xml_bible::parse_xml_bible(&xml, &fallback)?;
    let dir = paths.data_dir.join("Bibles");
    std::fs::create_dir_all(&dir)?;
    let stem: String = bible
        .name
        .replace(['/', '\\', ':'], "-")
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let stem = if stem.trim().is_empty() {
        "Imported Bible".to_owned()
    } else {
        stem.trim().to_owned()
    };
    let mut path = dir.join(format!("{stem}.fsb"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stem} {n}.fsb"));
        n += 1;
    }
    let id = super::uid();
    canticle_store::save_json(&path, &serde_json::json!([id, bible]))?;
    Ok((id, bible.name, path))
}

const BIBLE_CHECK_EVERY: Duration = Duration::from_secs(1);

/// What tells one version of a file from the next without reading it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct FileStamp {
    modified: Option<SystemTime>,
    len: u64,
    /// Inode and change time, which a copy that keeps the modification time still moves.
    #[cfg(unix)]
    changed: (u64, i64, i64),
}

/// `None` when there is no such file.
pub(super) fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    Some(FileStamp {
        modified: meta.modified().ok(),
        len: meta.len(),
        #[cfg(unix)]
        changed: (meta.ino(), meta.ctime(), meta.ctime_nsec()),
    })
}

type Reread = (
    Option<FileStamp>,
    Result<(String, canticle_model::Bible), String>,
);

/// The file the active Bible was read from.
pub(super) struct BibleFile {
    pub(super) id: String,
    pub(super) path: PathBuf,
    stamp: Option<FileStamp>,
    reading: Option<mpsc::Receiver<Reread>>,
    /// The version of the file that could not be read, and why.
    failed: Option<(Option<FileStamp>, String)>,
    notice: Option<String>,
    checked: Option<Instant>,
}

impl BibleFile {
    pub(super) fn new(id: String, path: PathBuf, stamp: Option<FileStamp>) -> Self {
        Self {
            id,
            path,
            stamp,
            reading: None,
            failed: None,
            notice: None,
            checked: None,
        }
    }

    #[cfg(test)]
    pub(super) fn is_reading(&self) -> bool {
        self.reading.is_some()
    }
}

impl CanticleApp {
    /// Bible chooser and "Import XML Bible…" row at the top of the Bible drawer.
    pub(super) fn bible_picker_row(&mut self, ui: &mut egui::Ui) {
        self.poll_bible_find();
        let Ok(paths) = &self.paths else { return };
        let installed: Vec<(PathBuf, String)> = canticle_store::list_bibles(paths)
            .into_iter()
            .filter_map(|p| {
                self.bible_find
                    .bible_name(ui.ctx(), &p)
                    .map(|name| (p, name))
            })
            .collect();
        let online = self.youversion.drawer_versions();
        let mut open = None;
        let mut pick_online: Option<u32> = None;
        let mut import = false;
        ui.horizontal(|ui| {
            let current = if let Some(label) = self.youversion.selected_label() {
                format!("{label}  ONLINE")
            } else {
                self.bible
                    .as_ref()
                    .map_or("No Bible".to_owned(), |(_, b)| b.name.clone())
            };
            egui::ComboBox::from_id_salt("bible_picker")
                .selected_text(current)
                .show_ui(ui, |ui| {
                    for (path, name) in &installed {
                        let active = self.youversion.selected.is_none()
                            && self.bible.as_ref().is_some_and(|(_, b)| &b.name == name);
                        if ui.selectable_label(active, name).clicked() {
                            open = Some(path.clone());
                        }
                    }
                    if !online.is_empty() {
                        ui.separator();
                        for bible in &online {
                            let active = self.youversion.selected == Some(bible.id);
                            let job =
                                super::youversion::online_label(&bible.label, theme::SYS_GREEN);
                            if ui.selectable_label(active, job).clicked() {
                                pick_online = Some(bible.id);
                            }
                        }
                    }
                });
            if ui
                .button("Import XML Bible…")
                .on_hover_text("Zefania, OSIS, OpenSong or Beblia .xml")
                .clicked()
            {
                import = true;
            }
        });
        if let Some(message) = &self.bible_message {
            ui.label(
                egui::RichText::new(message)
                    .size(11.0)
                    .color(theme::TEXT_SECONDARY),
            );
        }
        if let Some(path) = open {
            self.pick_local_bible(path);
        }
        if let Some(id) = pick_online {
            self.bible_find.cancel_opening();
            self.youversion.selected = Some(id);
            self.youversion.passage = None;
            self.youversion.lookup_error = None;
        }
        if import {
            match super::library_import::pick_import_paths(false) {
                Ok(files) => self.import_xml_bibles(&files),
                Err(e) => self.bible_message = Some(format!("{e:#}")),
            }
        }
    }

    pub(super) fn import_xml_bibles(&mut self, files: &[PathBuf]) {
        let Ok(paths) = &self.paths else { return };
        let paths = paths.clone();
        let mut messages = Vec::new();
        let mut last = None;
        for file in files {
            match import_xml_bible(&paths, file) {
                Ok((_, name, path)) => {
                    messages.push(format!("Imported \"{name}\"."));
                    last = Some(path);
                }
                Err(e) => messages.push(format!("{e:#}")),
            }
        }
        if let Some((path, stamp, Ok(loaded))) = last.map(|p| {
            let stamp = file_stamp(&p);
            let loaded = canticle_store::load_bible(&p);
            (p, stamp, loaded)
        }) {
            self.bible_find.cancel_opening();
            self.set_bible(path, stamp, loaded);
        }
        self.bible_message = (!messages.is_empty()).then(|| messages.join("\n"));
    }

    /// A choice from the Bible menu. One that will not open changes nothing and says so.
    pub(super) fn pick_local_bible(&mut self, path: PathBuf) {
        self.bible_find.cancel_opening();
        let stamp = file_stamp(&path);
        match canticle_store::load_bible(&path) {
            Ok(loaded) => {
                self.youversion.selected = None;
                self.bible_message = None;
                self.set_bible(path, stamp, loaded);
            }
            Err(e) => {
                self.bible_message = Some(format!(
                    "Couldn't open that Bible. Nothing was changed. {e:#}"
                ));
            }
        }
    }

    /// Makes sure the active Bible still matches its file, so that nothing is sent from
    /// a copy the file no longer matches. Only looks at the file's metadata: a changed
    /// file is read off the UI thread. An error means send nothing.
    pub(super) fn reread_bible(&mut self) -> Result<(), String> {
        self.poll_bible_reload();
        let Some(name) = self.check_bible_file(true) else {
            return self.bible_file_notice();
        };
        let file = self.bible_file.as_ref();
        Err(match file.and_then(|f| f.failed.as_ref()) {
            Some((_, error)) => {
                format!("Couldn't read {name} from its file. Nothing was sent. {error}")
            }
            None => format!(
                "{name} changed on disk and is being read again. Nothing was sent; try again in a moment."
            ),
        })
    }

    /// Told once: the file now holds another translation.
    fn bible_file_notice(&mut self) -> Result<(), String> {
        match self.bible_file.as_mut().and_then(|f| f.notice.take()) {
            Some(notice) => Err(notice),
            None => Ok(()),
        }
    }

    /// The active Bible's name if its file no longer matches it, starting a read if none
    /// is running. A read that failed is only tried again for `retry` or a newer file.
    fn check_bible_file(&mut self, retry: bool) -> Option<String> {
        let (Some(file), Some((active, bible))) = (&mut self.bible_file, &self.bible) else {
            return None;
        };
        if file.id != *active {
            return None;
        }
        let now = file_stamp(&file.path);
        if now == file.stamp {
            file.reading = None;
            file.failed = None;
            return None;
        }
        let failed = file.failed.as_ref().is_some_and(|(stamp, _)| *stamp == now);
        if file.reading.is_none() && (retry || !failed) {
            let (tx, rx) = mpsc::channel();
            let path = file.path.clone();
            std::thread::spawn(move || {
                // Stamped before reading, so a write during the read is seen next time.
                let stamp = file_stamp(&path);
                let read = canticle_store::load_bible(&path).map_err(|e| format!("{e:#}"));
                let _ = tx.send((stamp, read));
            });
            file.reading = Some(rx);
        }
        Some(bible.name.clone())
    }

    /// Takes in a finished read of the active Bible's changed file.
    pub(super) fn poll_bible_reload(&mut self) {
        let Some(file) = &mut self.bible_file else {
            return;
        };
        let Some(Ok((stamp, read))) = file.reading.as_ref().map(|rx| rx.try_recv()) else {
            return;
        };
        file.reading = None;
        match read {
            Err(error) => file.failed = Some((stamp, error)),
            Ok((id, bible)) => {
                let old = self.bible.as_ref().map(|(_, b)| b.name.as_str());
                if old.is_some_and(|old| old != bible.name) {
                    let notice = format!(
                        "That Bible file now holds {}. Nothing was sent; check the passage and try again.",
                        bible.name
                    );
                    self.scripture_message = Some(notice.clone());
                    file.notice = Some(notice);
                }
                file.id = id.clone();
                file.stamp = stamp;
                file.failed = None;
                // Not `set_bible`: the book must not move while something is being sent.
                let path = file.path.clone();
                self.smart_active_bible_reloaded(&path, &id, &bible);
                self.bible = Some((id, bible));
                self.drop_pending_scripture();
            }
        }
    }

    /// Per frame: reads a changed file again before anything needs to be sent from it.
    pub(super) fn bible_file_tick(&mut self, ctx: &egui::Context) {
        self.poll_bible_reload();
        let Some(file) = &mut self.bible_file else {
            return;
        };
        if file
            .checked
            .is_none_or(|at| at.elapsed() >= BIBLE_CHECK_EVERY)
        {
            file.checked = Some(Instant::now());
            self.check_bible_file(false);
        }
        let reading = self
            .bible_file
            .as_ref()
            .is_some_and(|f| f.reading.is_some());
        ctx.request_repaint_after(if reading {
            Duration::from_millis(50)
        } else {
            BIBLE_CHECK_EVERY
        });
    }

    pub(super) fn set_bible(
        &mut self,
        path: PathBuf,
        stamp: Option<FileStamp>,
        loaded: (String, canticle_model::Bible),
    ) {
        if let Some(book) = loaded.1.books.first() {
            if loaded.1.book_by_id(&self.scripture_book).is_none() {
                self.scripture_book = book.id.clone();
            }
        }
        self.bible_file = Some(BibleFile::new(loaded.0.clone(), path, stamp));
        self.bible = Some(loaded);
        self.smart_bibles_changed();
        self.drop_pending_scripture();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn imported_bible_loads_back_as_fsb() {
        let dir =
            std::env::temp_dir().join(format!("canticle-bible-import-{}", super::super::uid()));
        std::fs::create_dir_all(&dir).unwrap();
        let paths = canticle_store::DataPaths {
            config_dir: dir.join("Config"),
            data_dir: dir.clone(),
        };
        let source = dir.join("kjv.xml");
        std::fs::write(&source, r#"<XMLBIBLE biblename="Test"><BIBLEBOOK bnumber="43"><CHAPTER cnumber="3"><VERS vnumber="16">For God so loved the world</VERS></CHAPTER></BIBLEBOOK></XMLBIBLE>"#).unwrap();
        let (id, name, path) = super::import_xml_bible(&paths, &source).unwrap();
        let (_, second, second_path) = super::import_xml_bible(&paths, &source).unwrap();
        assert_eq!((name.as_str(), second.as_str()), ("Test", "Test"));
        assert_ne!(
            path, second_path,
            "a second import must not overwrite the first"
        );
        assert_eq!(canticle_store::list_bibles(&paths).len(), 2);
        let (loaded_id, bible) = canticle_store::load_bible(&path).unwrap();
        assert_eq!(loaded_id, id);
        assert_eq!(
            bible.book_by_id("JHN").unwrap().chapter(3).unwrap().verses[0].text,
            "For God so loved the world"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}

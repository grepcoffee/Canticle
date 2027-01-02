//! Import XML Bibles (Zefania, OSIS, OpenSong, Beblia) into `<data>/Bibles/*.fsb`, and
//! switch between the installed Bibles from the Bible drawer.

use super::{theme, CanticleApp};
use canticle_store::DataPaths;
use eframe::egui;
use std::path::{Path, PathBuf};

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
            self.youversion.selected = None;
            if let Ok(loaded) = canticle_store::load_bible(&path) {
                self.set_bible(loaded);
            }
        }
        if let Some(id) = pick_online {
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
        if let Some(loaded) = last.and_then(|p| canticle_store::load_bible(&p).ok()) {
            self.set_bible(loaded);
        }
        self.bible_message = (!messages.is_empty()).then(|| messages.join("\n"));
    }

    pub(super) fn set_bible(&mut self, loaded: (String, canticle_model::Bible)) {
        if let Some(book) = loaded.1.books.first() {
            if loaded.1.book_by_id(&self.scripture_book).is_none() {
                self.scripture_book = book.id.clone();
            }
        }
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

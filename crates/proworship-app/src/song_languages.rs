//! Paste and line up lyrics in several languages, then save a native song.

use std::path::Path;

use anyhow::Context as _;
use eframe::egui;
use proworship_ai::lyrics_translate::{self, DraftKind, DraftSection};
use proworship_compositor::transition_paint::SlideSnapshot;
use proworship_model::{
    languages::{self, AlignedRow, LanguageRole, PastedSection, SongLanguage},
    resplit::{LyricSplit, DEFAULT_LINES_PER_SLIDE},
    LayoutCursor,
};

use super::{lyric_layout, output_view, slide_preview_text, theme, LibraryTab, ProWorshipApp};

const MAIN: usize = 0;
const TRANSLITERATION: usize = 1;
const TRANSLATION: usize = 2;
const PREVIEW_SLOT: usize = usize::MAX - 2;

struct LyricsColumn {
    role: LanguageRole,
    /// Base code, without the Latin-script suffix on the transliteration.
    code: String,
    enabled: bool,
    text: String,
    sections: Vec<PastedSection>,
    /// None for pasted lyrics. Otherwise records whether the draft has been checked.
    checked: Option<bool>,
}

impl LyricsColumn {
    fn new(role: LanguageRole, code: &str) -> Self {
        Self {
            role,
            code: code.into(),
            enabled: role == LanguageRole::Primary,
            text: String::new(),
            sections: Vec::new(),
            checked: None,
        }
    }

    fn name(&self) -> String {
        let base = languages::language_name(&self.code);
        if self.role == LanguageRole::Transliteration {
            format!("{base} (transliteration)")
        } else {
            base.to_owned()
        }
    }

    fn language(&self) -> SongLanguage {
        SongLanguage {
            code: if self.role == LanguageRole::Transliteration {
                format!("{}-Latn", self.code)
            } else {
                self.code.clone()
            },
            name: self.name(),
            role: self.role,
            draft: self.checked == Some(false),
        }
    }

    fn parse(&mut self) {
        self.sections = languages::parse_sections(&self.text);
    }

    fn keep_draft(&mut self, source: Vec<DraftSection>, reply: Vec<Vec<String>>) {
        self.sections = source
            .into_iter()
            .zip(reply)
            .map(|(source, lines)| PastedSection {
                label: source.label,
                lines,
            })
            .collect();
        // Retain padded lines for alignment. Blank lines in the text box are section
        // separators when the operator edits the pasted lyrics.
        self.text = self
            .sections
            .iter()
            .map(|section| {
                let label = format!("[{}]", section.label);
                let text = section.lines.join("\n");
                let text = text.trim_end_matches('\n');
                if text.is_empty() {
                    label
                } else {
                    format!("{label}\n{text}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        self.checked = Some(false);
    }
}

struct DraftRequest {
    column: usize,
    source: Vec<DraftSection>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Paste,
    LineUp,
}

pub(super) struct SongLanguagesWindow {
    pub open: bool,
    step: Step,
    title: String,
    columns: [LyricsColumn; 3],
    request: Option<DraftRequest>,
    rows: Option<Vec<AlignedRow>>,
    selected: usize,
    row_version: u64,
    reveal_selected: bool,
    saved_id: Option<String>,
    error: Option<String>,
}

impl Default for SongLanguagesWindow {
    fn default() -> Self {
        Self {
            open: false,
            step: Step::Paste,
            title: String::new(),
            columns: [
                LyricsColumn::new(LanguageRole::Primary, "en"),
                LyricsColumn::new(LanguageRole::Transliteration, "en"),
                LyricsColumn::new(LanguageRole::Translation, "es"),
            ],
            request: None,
            rows: None,
            selected: 0,
            row_version: 0,
            reveal_selected: false,
            saved_id: None,
            error: None,
        }
    }
}

impl SongLanguagesWindow {
    fn languages(&self) -> Vec<SongLanguage> {
        self.columns
            .iter()
            .filter(|column| column.enabled)
            .map(LyricsColumn::language)
            .collect()
    }

    fn line_up(&mut self) {
        let main = &self.columns[MAIN];
        let translation = &self.columns[TRANSLATION];
        if main.sections.is_empty() {
            self.error = Some("Paste main lyrics first.".into());
            return;
        }
        if translation.enabled && translation.code == main.code {
            self.error = Some("Choose a different language for the translation.".into());
            return;
        }
        if self.rows.is_none() {
            let columns: Vec<_> = self
                .columns
                .iter()
                .filter(|column| column.enabled)
                .map(|column| column.sections.clone())
                .collect();
            self.rows = Some(languages::align(&columns));
            self.selected = 0;
            self.row_version += 1;
            self.reveal_selected = true;
        }
        self.error = None;
        self.step = Step::LineUp;
    }

    fn paste(&mut self, ui: &mut egui::Ui, busy: bool) -> Option<usize> {
        let mut draft = None;
        let mut changed = false;
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal_wrapped(|ui| {
                for column in &mut self.columns[1..] {
                    changed |= ui
                        .toggle_value(&mut column.enabled, column.role.label())
                        .changed();
                }
            });
            ui.add_space(6.0);
            let indices: Vec<_> = (0..self.columns.len())
                .filter(|&index| self.columns[index].enabled)
                .collect();
            ui.columns(indices.len(), |uis| {
                for (ui, index) in uis.iter_mut().zip(indices) {
                    ui.push_id(index, |ui| {
                        let column = &mut self.columns[index];
                        ui.strong(column.role.label());
                        let old_code = column.code.clone();
                        language_picker(ui, column);
                        if column.code != old_code {
                            column.checked = column.checked.map(|_| false);
                            if index == MAIN {
                                let new_code = column.code.clone();
                                let transliteration = &mut self.columns[TRANSLITERATION];
                                if transliteration.code == old_code {
                                    transliteration.code = new_code;
                                    transliteration.checked =
                                        transliteration.checked.map(|_| false);
                                }
                            }
                        }
                        let can_draft = !self.columns[MAIN].sections.is_empty();
                        let column = &mut self.columns[index];
                        let edited = egui::ScrollArea::vertical()
                            .max_height(290.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::multiline(&mut column.text)
                                        .id_salt("lyrics")
                                        .desired_rows(20)
                                        .desired_width(f32::INFINITY)
                                        .hint_text("Paste lyrics here"),
                                )
                                .changed()
                            })
                            .inner;
                        if edited {
                            column.parse();
                            changed = true;
                        }
                        let count = column.sections.len();
                        let noun = if count == 1 { "section" } else { "sections" };
                        ui.weak(format!("{count} {noun} detected"));
                        if index != MAIN
                            && ui
                                .add_enabled(can_draft, egui::Button::new("Draft with Smart"))
                                .clicked()
                        {
                            draft = Some(index);
                        }
                        if let Some(checked) = &mut column.checked {
                            ui.colored_label(
                                theme::SYS_YELLOW,
                                "Drafted by Smart — check it before using it",
                            );
                            ui.checkbox(checked, "Checked");
                        }
                    });
                }
            });
        });
        if changed {
            self.rows = None;
        }
        if let Some(request) = &self.request {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("Drafting {}…", self.columns[request.column].name()));
            });
        }
        if self.columns[1..].iter().any(|column| column.enabled) {
            ui.label(
                egui::RichText::new(
                    "Translating a copyrighted song may need the publisher’s permission.",
                )
                .small()
                .color(theme::TEXT_SECONDARY),
            );
        }
        draft
    }

    fn lineup(
        &mut self,
        ui: &mut egui::Ui,
        split: LyricSplit,
        format: Option<eframe::wgpu::TextureFormat>,
    ) {
        let languages = self.languages();
        let Some(rows) = &mut self.rows else { return };
        let has_row = self.selected < rows.len();
        let has_next = self.selected + 1 < rows.len();
        let can_split = rows
            .get(self.selected)
            .is_some_and(|row| row.lines.iter().any(|lines| lines.len() > 1));
        ui.horizontal_wrapped(|ui| {
            for (label, enabled, action) in [
                ("Move up", has_row && self.selected > 0, RowAction::Up),
                ("Move down", has_next, RowAction::Down),
                ("Insert above", true, RowAction::InsertAbove),
                ("Insert below", true, RowAction::InsertBelow),
                ("Delete", has_row, RowAction::Delete),
                ("Split", can_split, RowAction::Split),
                ("Merge with next", has_next, RowAction::Merge),
            ] {
                if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                    edit_rows(rows, &mut self.selected, languages.len(), action);
                    self.row_version += 1;
                    self.reveal_selected = true;
                }
            }
        });
        let reveal = std::mem::take(&mut self.reveal_selected);
        let selected = self.selected;
        egui::ScrollArea::vertical()
            .id_salt("language_rows")
            .max_height(258.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let label_width = 128.0;
                let cell_width = ((ui.available_width() - label_width) / languages.len() as f32
                    - 14.0)
                    .max(75.0);
                egui::Grid::new("alignment")
                    .num_columns(languages.len() + 1)
                    .min_col_width(0.0)
                    .spacing([8.0, 6.0])
                    .with_row_color(move |row, _| match row {
                        0 => Some(theme::BAR_BG),
                        row if row == selected + 1 => Some(theme::SELECTION),
                        _ => Some(theme::DETAIL_BG),
                    })
                    .show(ui, |ui| {
                        ui.add_sized(
                            [label_width, 22.0],
                            egui::Label::new(egui::RichText::new("Section").strong()),
                        );
                        for language in &languages {
                            ui.add_sized(
                                [cell_width, 22.0],
                                egui::Label::new(egui::RichText::new(&language.name).strong())
                                    .truncate(),
                            )
                            .on_hover_text(&language.name);
                        }
                        ui.end_row();
                        for (index, row) in rows.iter_mut().enumerate() {
                            let label = ui.add_sized(
                                [label_width, 22.0],
                                egui::TextEdit::singleline(&mut row.label)
                                    .id_salt((self.row_version, index, "label"))
                                    .hint_text("Section label"),
                            );
                            if label.clicked() || label.gained_focus() {
                                self.selected = index;
                            }
                            if reveal && index == selected {
                                label.scroll_to_me(Some(egui::Align::Center));
                            }
                            for (column, lines) in row.lines.iter_mut().enumerate() {
                                let mut text = lines.join("\n");
                                let cell = ui.add(
                                    egui::TextEdit::multiline(&mut text)
                                        .id_salt((self.row_version, index, column))
                                        .desired_width(cell_width)
                                        .desired_rows(3),
                                );
                                if cell.changed() {
                                    *lines = if text.is_empty() {
                                        Vec::new()
                                    } else {
                                        text.split('\n').map(str::to_owned).collect()
                                    };
                                }
                                if cell.clicked() || cell.gained_focus() {
                                    self.selected = index;
                                }
                            }
                            ui.end_row();
                        }
                    });
            });
        ui.separator();
        ui.strong("Slide preview");
        let width = ui.available_width().min(320.0);
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(width, width * 9.0 / 16.0), egui::Sense::hover());
        if !ui.is_rect_visible(rect) {
            return;
        }
        ui.painter().rect_filled(rect, 0.0, egui::Color32::BLACK);
        if let Some(row) = rows.get(self.selected).filter(|row| row_has_lyrics(row)) {
            let show = languages::build_song(
                self.title.trim(),
                &languages,
                std::slice::from_ref(row),
                split,
            );
            if let Some(resolved) =
                LayoutCursor::new(&show).and_then(|cursor| cursor.current(&show))
            {
                let snapshot = SlideSnapshot {
                    text: slide_preview_text(resolved.slide),
                    items: resolved.slide.items.clone(),
                    ..SlideSnapshot::default()
                };
                output_view::paint_thumbnail(ui, rect, &snapshot, format, PREVIEW_SLOT);
            }
        }
    }
}

fn language_picker(ui: &mut egui::Ui, column: &mut LyricsColumn) {
    egui::ComboBox::from_id_salt("language")
        .selected_text(column.name())
        .truncate()
        .show_ui(ui, |ui| {
            for &(code, name) in languages::LANGUAGES {
                if ui.selectable_label(code == column.code, name).clicked() {
                    column.code = code.to_owned();
                }
            }
        });
}

#[derive(Clone, Copy)]
enum RowAction {
    Up,
    Down,
    InsertAbove,
    InsertBelow,
    Delete,
    Split,
    Merge,
}

fn edit_rows(rows: &mut Vec<AlignedRow>, selected: &mut usize, columns: usize, action: RowAction) {
    let index = *selected;
    match action {
        RowAction::Up => {
            rows.swap(index, index - 1);
            *selected -= 1;
        }
        RowAction::Down => {
            rows.swap(index, index + 1);
            *selected += 1;
        }
        RowAction::InsertAbove | RowAction::InsertBelow => {
            *selected = match action {
                RowAction::InsertBelow => (index + 1).min(rows.len()),
                _ => index,
            };
            rows.insert(
                *selected,
                AlignedRow {
                    label: String::new(),
                    lines: vec![Vec::new(); columns],
                },
            );
        }
        RowAction::Delete => {
            rows.remove(index);
            *selected = index.min(rows.len().saturating_sub(1));
        }
        RowAction::Split => {
            if let Some((first, second)) = languages::split_row(&rows[index]) {
                rows[index] = first;
                rows.insert(index + 1, second);
                *selected += 1;
            }
        }
        RowAction::Merge => {
            rows[index] = languages::merge_rows(&rows[index], &rows[index + 1]);
            rows.remove(index + 1);
        }
    }
}

fn row_has_lyrics(row: &AlignedRow) -> bool {
    row.lines
        .iter()
        .flatten()
        .any(|line| !line.trim().is_empty())
}

impl ProWorshipApp {
    pub(super) fn open_song_languages(&mut self) {
        self.song_languages.open = true;
    }

    /// Preload files from the --song-languages startup option.
    pub(super) fn open_song_languages_from(&mut self, files: &[(String, &Path)]) {
        let mut window = SongLanguagesWindow {
            open: true,
            ..Default::default()
        };
        let mut errors = Vec::new();
        let mut loaded = [false; 3];
        if let Some((_, path)) = files.first() {
            window.title = path.file_stem().map_or_else(
                || "New Song".to_owned(),
                |name| name.to_string_lossy().into_owned(),
            );
        }
        for (position, (code, path)) in files.iter().enumerate() {
            let (index, code) = if position == 0 {
                (MAIN, code.as_str())
            } else if let Some(base) = code.strip_suffix("-Latn") {
                (TRANSLITERATION, base)
            } else {
                (TRANSLATION, code.as_str())
            };
            let column = &mut window.columns[index];
            if loaded[index] {
                errors.push(format!(
                    "Only one {} file can be loaded.",
                    column.role.label().to_lowercase()
                ));
                continue;
            }
            loaded[index] = true;
            column.enabled = true;
            column.code = code.to_owned();
            match std::fs::read_to_string(path) {
                Ok(text) => {
                    column.text = text;
                    column.parse();
                }
                Err(error) => errors.push(format!("Couldn't read {}. {error}", path.display())),
            }
        }
        if !loaded[TRANSLITERATION] {
            window.columns[TRANSLITERATION].code = window.columns[MAIN].code.clone();
        }
        if errors.is_empty() {
            window.line_up();
        } else {
            window.error = Some(errors.join("\n"));
        }
        self.song_languages = window;
    }

    fn start_lyrics_draft(&mut self, column: usize) {
        let window = &mut self.song_languages;
        let source: Vec<_> = window.columns[MAIN]
            .sections
            .iter()
            .map(|section| DraftSection {
                label: section.label.clone(),
                lines: section.lines.clone(),
            })
            .collect();
        let kind = if column == TRANSLITERATION {
            DraftKind::Transliteration
        } else {
            DraftKind::Translation
        };
        let prompt = lyrics_translate::prompt(
            kind,
            &window.columns[MAIN].name(),
            &window.columns[column].name(),
            &source,
        );
        match self.ai_chat.request_lyrics_draft(prompt) {
            Ok(()) => {
                window.request = Some(DraftRequest { column, source });
                window.error = None;
            }
            Err(error) => window.error = Some(error),
        }
    }

    fn poll_lyrics_draft(&mut self) {
        let reply = self.ai_chat.take_lyrics_reply();
        if reply.is_none() && self.ai_chat.lyrics_pending() {
            return;
        }
        let window = &mut self.song_languages;
        let Some(request) = window.request.take() else {
            return;
        };
        let result = match reply {
            Some(Ok(reply)) => lyrics_translate::parse_reply(&reply, &request.source)
                .map_err(|error| error.to_string()),
            Some(Err(error)) => Err(error),
            None => Err("Smart draft was cancelled.".into()),
        };
        match result {
            Ok(lines) => {
                window.columns[request.column].keep_draft(request.source, lines);
                window.rows = None;
                window.error = None;
            }
            Err(error) => window.error = Some(error),
        }
    }

    fn create_multi_language_song(&mut self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.flush_editor(),
            "Save your current show edits before continuing."
        );
        if self.song_languages.saved_id.is_none() {
            self.initialize_library()?;
            let paths = self
                .paths
                .as_ref()
                .map_err(|error| anyhow::anyhow!(error.to_string()))?;
            let window = &self.song_languages;
            let rows: Vec<_> = window
                .rows
                .as_deref()
                .unwrap_or_default()
                .iter()
                .filter(|row| row_has_lyrics(row))
                .cloned()
                .collect();
            anyhow::ensure!(!rows.is_empty(), "Add lyrics before creating the song.");
            let split = lyric_layout::song_default(&paths.config_dir);
            let mut show =
                languages::build_song(window.title.trim(), &window.languages(), &rows, split);
            let id = show.id.get_or_insert_with(super::uid).clone();
            proworship_store::register_new_show(
                paths,
                &id,
                &show,
                self.library_category.as_deref(),
            )?;
            self.song_languages.saved_id = Some(id);
        }
        self.refresh_listings()
            .context("Song saved. Couldn't refresh the Library.")?;
        let index = self
            .song_languages
            .saved_id
            .as_deref()
            .and_then(|id| self.listing_index_for_show_id(id))
            .context("Song saved. Couldn't find it in the Library.")?;
        self.library_tab = LibraryTab::Library;
        self.select(index);
        if let Some(error) = &self.load_error {
            anyhow::bail!("Song saved. {error}");
        }
        self.new_entry_open = false;
        self.show_settings = false;
        self.show_remote = false;
        self.show_pco = false;
        Ok(())
    }

    pub(super) fn song_languages_window(&mut self, ctx: &egui::Context) {
        self.poll_lyrics_draft();
        let window = &mut self.song_languages;
        if !window.open {
            return;
        }
        let limit = self
            .settings
            .as_ref()
            .map_or(DEFAULT_LINES_PER_SLIDE, |settings| {
                settings.default_lines_per_slide
            });
        let split = LyricSplit::from_limit(limit, false);
        let busy = self.ai_chat.lyrics_pending() || window.request.is_some();
        let mut open = true;
        let mut draft = None;
        let mut create = false;
        let saved = window.saved_id.is_some();
        egui::Window::new("New Multi-language Song")
            .open(&mut open)
            .default_size([1000.0, 650.0])
            .collapsible(false)
            .vscroll(true)
            .show(ctx, |ui| {
                ui.heading(match window.step {
                    Step::Paste => "Paste lyrics",
                    Step::LineUp => "Line up sections",
                });
                ui.add_enabled_ui(!saved, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Title");
                        ui.add(
                            egui::TextEdit::singleline(&mut window.title)
                                .id_salt("song_title")
                                .desired_width(350.0),
                        );
                    });
                    ui.separator();
                    match window.step {
                        Step::Paste => draft = window.paste(ui, busy),
                        Step::LineUp => window.lineup(ui, split, self.output_target_format),
                    }
                });
                if let Some(error) = &window.error {
                    ui.colored_label(theme::SYS_RED, error);
                }
                ui.separator();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if window.step == Step::Paste {
                        let line_up = egui::Button::new("Line up").fill(theme::SELECTION);
                        if ui.add_enabled(!busy && draft.is_none(), line_up).clicked() {
                            window.line_up();
                        }
                    } else {
                        let can_create = !window.title.trim().is_empty()
                            && window
                                .rows
                                .as_ref()
                                .is_some_and(|rows| rows.iter().any(row_has_lyrics));
                        let label = if saved {
                            "Select saved song"
                        } else {
                            "Create Song"
                        };
                        create = ui
                            .add_enabled(
                                saved || can_create,
                                egui::Button::new(label).fill(theme::SELECTION),
                            )
                            .on_disabled_hover_text("Add a title and lyrics first.")
                            .clicked();
                        if ui.add_enabled(!saved, egui::Button::new("Back")).clicked() {
                            window.step = Step::Paste;
                            window.error = None;
                        }
                    }
                });
            });
        window.open = open;
        if let Some(column) = draft {
            self.start_lyrics_draft(column);
        }
        if create {
            match self.create_multi_language_song() {
                Ok(()) => self.song_languages = SongLanguagesWindow::default(),
                Err(error) => self.song_languages.error = Some(format!("{error:#}")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_uses_source_labels_and_retains_padded_lines() {
        let mut column = LyricsColumn::new(LanguageRole::Translation, "en");
        column.keep_draft(
            vec![
                DraftSection {
                    label: "Verse 1".into(),
                    lines: vec!["पहली पंक्ति".into(), "दूसरी पंक्ति".into()],
                },
                DraftSection {
                    label: "Chorus".into(),
                    lines: vec!["जय हो".into()],
                },
            ],
            vec![
                vec!["First line".into(), String::new()],
                vec!["Glory".into()],
            ],
        );
        assert_eq!(column.text, "[Verse 1]\nFirst line\n\n[Chorus]\nGlory");
        assert_eq!(column.sections[0].lines, ["First line", ""]);
        assert_eq!(column.sections[1].label, "Chorus");
        assert_eq!(column.checked, Some(false));
    }

    #[test]
    fn moving_inserting_and_deleting_rows_updates_selection() {
        let verse = AlignedRow {
            label: "Verse".into(),
            lines: vec![vec!["Lyrics".into()], Vec::new()],
        };
        let mut rows = vec![verse.clone()];
        let mut selected = 0;
        edit_rows(&mut rows, &mut selected, 2, RowAction::InsertBelow);
        assert_eq!(selected, 1);
        assert_eq!(rows[selected].lines, vec![Vec::<String>::new(); 2]);
        edit_rows(&mut rows, &mut selected, 2, RowAction::Up);
        assert_eq!(selected, 0);
        assert_eq!(rows[1], verse);
        edit_rows(&mut rows, &mut selected, 2, RowAction::Delete);
        assert_eq!(rows, [verse]);
        edit_rows(&mut rows, &mut selected, 2, RowAction::Delete);
        assert!(rows.is_empty());
        edit_rows(&mut rows, &mut selected, 2, RowAction::InsertAbove);
        assert_eq!(rows.len(), 1);
        assert_eq!(selected, 0);
    }
}

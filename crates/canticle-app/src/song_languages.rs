//! Paste and line up lyrics in several languages, then save a native song.

use std::path::Path;

use anyhow::Context as _;
use canticle_ai::lyrics_translate::{self, DraftKind, DraftSection};
use canticle_compositor::transition_paint::SlideSnapshot;
use canticle_import::bilingual::BilingualSong;
use canticle_model::{
    languages::{
        self, AlignedRow, DraftReview, LanguageRole, PastedSection, SongLanguage, SongLineUp,
    },
    resplit::{LyricSplit, DEFAULT_LINES_PER_SLIDE},
    LayoutCursor, Show,
};
use eframe::egui;

use super::{
    lyric_layout, output_view, phonetic_input, slide_preview_text, theme, CanticleApp, LibraryTab,
};

const MAIN: usize = 0;
const TRANSLITERATION: usize = 1;
const TRANSLATION: usize = 2;
const PREVIEW_SLOT: usize = usize::MAX - 2;

/// Asks the window to open on a library song (show id, language code to review).
fn open_request_id() -> egui::Id {
    egui::Id::unique("song_languages_open_request")
}

impl CanticleApp {
    /// The library row's "Languages…" menu. Presenter does not edit songs, so there
    /// is no menu there.
    pub(super) fn library_row_languages_menu(
        &self,
        response: &egui::Response,
        show_id: &str,
        show_name: &str,
        delete_item: &mut Option<(String, String)>,
    ) {
        if self.shows(super::app_mode::Panel::LibraryEditing) {
            library_row_menu(response, show_id, show_name, delete_item);
        }
    }
}

/// "Add Language…" / "Review Draft…" for a library row's context menu.
fn library_row_menu(
    response: &egui::Response,
    show_id: &str,
    show_name: &str,
    delete_item: &mut Option<(String, String)>,
) {
    let show_id = show_id.to_owned();
    let show_name = show_name.to_owned();
    response.context_menu(|ui| {
        if ui.button("Languages…").clicked() {
            request_open(ui.ctx(), &show_id, None);
            ui.close();
        }
        ui.separator();
        if ui.button("Delete item…").clicked() {
            *delete_item = Some((show_id.clone(), show_name.clone()));
            ui.close();
        }
    });
}

fn request_open(ctx: &egui::Context, show_id: &str, review: Option<String>) {
    ctx.data_mut(|data| data.insert_temp(open_request_id(), (show_id.to_owned(), review)));
}

/// The small "Draft" badge shown until a Smart draft has been reviewed.
fn draft_badge(ui: &mut egui::Ui) -> egui::Response {
    ui.add(
        egui::Button::new(
            egui::RichText::new("Draft")
                .small()
                .strong()
                .color(theme::SYS_YELLOW),
        )
        .fill(theme::BAR_BG)
        .stroke(egui::Stroke::new(1.0, theme::SYS_YELLOW))
        .corner_radius(4.0)
        .sense(egui::Sense::hover()),
    )
    .on_hover_text("Drafted by Smart. Review every section before using it.")
}

const COPYRIGHT_NOTE: &str = "Translating a copyrighted song may need the publisher’s permission.";

fn copyright_note(ui: &mut egui::Ui) {
    ui.label(
        egui::RichText::new(COPYRIGHT_NOTE)
            .small()
            .color(theme::TEXT_SECONDARY),
    );
}

struct LyricsColumn {
    role: LanguageRole,
    /// Base code, without the Latin-script suffix on the transliteration.
    code: String,
    enabled: bool,
    /// Already on the song being edited: shown for reference, not re-pasted.
    fixed: bool,
    /// Changed in review, so it must be written back to the song.
    edited: bool,
    text: String,
    sections: Vec<PastedSection>,
    /// None for pasted lyrics. Otherwise records whether the draft has been checked.
    checked: Option<bool>,
    /// Sections of the draft accepted so far ([`DraftReview::fingerprints`]), saved with
    /// the song so a review can be finished after a restart.
    reviewed: Vec<String>,
}

impl LyricsColumn {
    fn new(role: LanguageRole, code: &str) -> Self {
        Self {
            role,
            code: code.into(),
            enabled: role == LanguageRole::Primary,
            fixed: false,
            edited: false,
            text: String::new(),
            sections: Vec::new(),
            checked: None,
            reviewed: Vec::new(),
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
            reviewed: if self.checked == Some(false) {
                self.reviewed.clone()
            } else {
                Vec::new()
            },
        }
    }

    fn parse(&mut self) {
        self.sections = languages::parse_sections(&self.text);
    }

    pub(super) fn snapshot(&self) -> (String, Option<bool>) {
        (self.text.clone(), self.checked)
    }

    pub(super) fn restore(&mut self, text: String, checked: Option<bool>) {
        self.text = text;
        self.parse();
        self.checked = checked;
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
        self.text = sections_text(&self.sections);
        self.checked = Some(false);
        self.reviewed.clear();
    }
}

struct DraftRequest {
    column: usize,
    source: Vec<DraftSection>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Paste,
    LineUp,
    Review,
}

/// What the window is making.
enum Target {
    /// A new song.
    New,
    /// More languages for (or a draft review of) a song in the library.
    Song { id: String, lineup: SongLineUp },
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
    target: Target,
    /// Imported multi-language songs still to confirm, after this one.
    pending: Vec<BilingualSong>,
    /// The column under review and its progress.
    review: Option<(usize, DraftReview)>,
    review_request: Option<usize>,
}

impl SongLanguagesWindow {
    pub(super) fn column_snapshot(&self, column: usize) -> Option<(String, String, Option<bool>)> {
        let column = self.columns.get(column)?;
        let (text, checked) = column.snapshot();
        Some((column.name(), text, checked))
    }

    pub(super) fn restore_column(
        &mut self,
        column: usize,
        text: String,
        checked: Option<bool>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(self.open, "Open Song Languages to restore those lyrics.");
        let column = self
            .columns
            .get_mut(column)
            .ok_or_else(|| anyhow::anyhow!("That language column is no longer open."))?;
        column.restore(text, checked);
        self.rows = None;
        Ok(())
    }

    /// Song id (when the window is tied to a library song) and the title on screen.
    pub(super) fn song_identity(&self) -> (Option<String>, String) {
        let id = self.saved_id.clone().or_else(|| match &self.target {
            Target::Song { id, .. } => Some(id.clone()),
            Target::New => None,
        });
        (id, self.title.clone())
    }

    #[cfg(test)]
    pub(super) fn open_for_test(
        &mut self,
        song_id: Option<String>,
        title: &str,
        column: usize,
        text: &str,
    ) {
        self.open = true;
        self.saved_id = song_id;
        self.title = title.into();
        if let Some(column) = self.columns.get_mut(column) {
            column.restore(text.into(), None);
        }
    }

    #[cfg(test)]
    pub(super) fn column_text(&self, column: usize) -> String {
        self.columns
            .get(column)
            .map(|column| column.snapshot().0)
            .unwrap_or_default()
    }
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
            target: Target::New,
            pending: Vec::new(),
            review: None,
            review_request: None,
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
        if let (None, Target::Song { lineup, .. }) = (&self.rows, &self.target) {
            let rows = lineup
                .rows
                .iter()
                .enumerate()
                .map(|(row, aligned)| AlignedRow {
                    label: aligned.label.clone(),
                    lines: self
                        .columns
                        .iter()
                        .filter(|column| column.enabled)
                        .map(|column| match lineup.column(&column.language().code) {
                            Some(at) if column.fixed => aligned.lines[at].clone(),
                            _ => languages::align_to_rows(&lineup.rows, &column.sections)
                                .swap_remove(row),
                        })
                        .collect(),
                })
                .collect();
            self.rows = Some(rows);
            self.selected = 0;
            self.row_version += 1;
            self.reveal_selected = true;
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

    fn from_song(id: String, title: String, lineup: SongLineUp) -> Self {
        let mut window = Self {
            open: true,
            title,
            ..Default::default()
        };
        for (at, language) in lineup.languages.iter().enumerate() {
            let column = &mut window.columns[column_index(language.role)];
            // A second language in the same role stays on the song untouched.
            if column.fixed {
                continue;
            }
            column.fixed = true;
            column.enabled = true;
            column.code = match language.role {
                LanguageRole::Transliteration => language.code.strip_suffix("-Latn"),
                _ => None,
            }
            .unwrap_or(&language.code)
            .to_owned();
            column.sections = lineup
                .rows
                .iter()
                .map(|row| PastedSection {
                    label: row.label.clone(),
                    lines: row.lines[at].clone(),
                })
                .collect();
            column.text = sections_text(&column.sections);
            column.checked = language.draft.then_some(false);
            column.reviewed.clone_from(&language.reviewed);
        }
        if !window.columns[TRANSLITERATION].fixed {
            window.columns[TRANSLITERATION].code = window.columns[MAIN].code.clone();
        }
        window.target = Target::Song { id, lineup };
        window
    }

    fn from_import(song: BilingualSong, pending: Vec<BilingualSong>) -> Self {
        let mut window = Self {
            open: true,
            title: song.title,
            pending,
            ..Default::default()
        };
        let mut loaded = [false; 3];
        let mut left_out = Vec::new();
        for imported in song.columns {
            let index = column_index(imported.role);
            if loaded[index] {
                left_out.push(languages::language_name(&imported.code).to_owned());
                continue;
            }
            loaded[index] = true;
            let column = &mut window.columns[index];
            column.enabled = true;
            column.code = imported
                .code
                .strip_suffix("-Latn")
                .unwrap_or(&imported.code)
                .to_owned();
            column.sections = imported.sections;
            column.text = sections_text(&column.sections);
        }
        if !loaded[TRANSLITERATION] {
            window.columns[TRANSLITERATION].code = window.columns[MAIN].code.clone();
        }
        window.line_up();
        if !left_out.is_empty() {
            window.error = Some(format!(
                "Left out {}: a song holds one translation and one transliteration.",
                left_out.join(", ")
            ));
        }
        window
    }

    /// Column positions in the line-up rows.
    fn position(&self, column: usize) -> Option<usize> {
        (0..self.columns.len())
            .filter(|&index| self.columns[index].enabled)
            .position(|index| index == column)
    }

    fn start_review(&mut self, column: usize) {
        if self.rows.is_none() {
            self.line_up();
        }
        let (Some(rows), Some(at)) = (&self.rows, self.position(column)) else {
            return;
        };
        let (main, cells) = review_cells(rows, at);
        let saved = &self.columns[column].reviewed;
        self.review = Some((column, DraftReview::resume(&main, &cells, saved)));
        self.step = Step::Review;
    }

    fn review_step(&mut self, ui: &mut egui::Ui) {
        let Some((column, review)) = &mut self.review else {
            return;
        };
        let column = *column;
        let at = (0..self.columns.len())
            .filter(|&index| self.columns[index].enabled)
            .position(|index| index == column);
        let (Some(rows), Some(at)) = (&mut self.rows, at) else {
            return;
        };
        if rows.is_empty() {
            ui.weak("No sections to review.");
            return;
        }
        let name = self.columns[column].name();
        let main_name = self.columns[MAIN].name();
        review.current = review.current.min(rows.len() - 1);
        ui.horizontal(|ui| {
            ui.strong(format!("Reviewing {name}"));
            if !review.is_complete() {
                draft_badge(ui);
            }
            ui.weak(format!(
                "Section {} of {} · {} left to review",
                review.current + 1,
                rows.len(),
                review.pending()
            ));
        });
        ui.add_space(6.0);
        let row = &mut rows[review.current];
        ui.horizontal(|ui| {
            ui.strong(&row.label);
            if review.reviewed[review.current] {
                ui.weak("Accepted");
            }
        });
        let mut main = row
            .lines
            .first()
            .map(|lines| lines.join("\n"))
            .unwrap_or_default();
        let mut draft = row.lines[at].join("\n");
        let mut edited = false;
        ui.columns(2, |uis| {
            uis[0].weak(&main_name);
            uis[0].add(
                egui::TextEdit::multiline(&mut main)
                    .interactive(false)
                    .id_salt(("review_main", review.current))
                    .desired_rows(8)
                    .desired_width(f32::INFINITY),
            );
            uis[1].weak(&name);
            edited = uis[1]
                .add(
                    egui::TextEdit::multiline(&mut draft)
                        .id_salt(("review_draft", review.current))
                        .desired_rows(8)
                        .desired_width(f32::INFINITY),
                )
                .changed();
        });
        if edited {
            row.lines[at] = if draft.is_empty() {
                Vec::new()
            } else {
                draft.split('\n').map(str::to_owned).collect()
            };
            self.columns[column].edited = true;
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(review.current > 0, egui::Button::new("Previous"))
                .clicked()
            {
                review.step(-1);
            }
            if ui
                .add_enabled(review.current + 1 < rows.len(), egui::Button::new("Next"))
                .clicked()
            {
                review.step(1);
            }
            ui.separator();
            if ui
                .add_enabled(
                    !review.reviewed[review.current],
                    egui::Button::new("Accept").fill(theme::SELECTION),
                )
                .clicked()
            {
                review.accept();
            }
            if ui
                .add_enabled(!review.is_complete(), egui::Button::new("Accept All"))
                .on_hover_text("Mark every remaining section as reviewed")
                .clicked()
            {
                review.accept_all();
            }
        });
        // Reviewing alone only clears the Draft flag; the lines are rewritten only when
        // they were edited (`edited`), so an untouched draft keeps its styling.
        if review.is_complete() && self.columns[column].checked == Some(false) {
            self.columns[column].checked = Some(true);
        }
        if review.is_complete() {
            ui.weak("Every section is reviewed. The Draft badge is cleared when you save.");
        } else {
            ui.weak("Accepted sections are remembered when you save, so you can finish later.");
        }
        self.record_review_progress();
        copyright_note(ui);
    }

    /// Keep the accepted sections on the column; they are saved with the song.
    fn record_review_progress(&mut self) {
        let Some((column, review)) = &self.review else {
            return;
        };
        let (Some(rows), Some(at)) = (&self.rows, self.position(*column)) else {
            return;
        };
        let (main, cells) = review_cells(rows, at);
        let progress = review.fingerprints(&main, &cells);
        self.columns[*column].reviewed = progress;
    }

    fn paste(&mut self, ui: &mut egui::Ui, busy: bool) -> Option<usize> {
        let mut draft = None;
        let mut changed = false;
        let untagged = matches!(&self.target, Target::Song { lineup, .. } if lineup.untagged);
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal_wrapped(|ui| {
                for column in self.columns[1..].iter_mut().filter(|column| !column.fixed) {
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
                        ui.horizontal(|ui| {
                            ui.strong(column.role.label());
                            if column.fixed {
                                ui.weak("on the song");
                            }
                            if column.checked == Some(false) {
                                draft_badge(ui);
                            }
                        });
                        let old_code = column.code.clone();
                        let fixed = column.fixed;
                        ui.add_enabled_ui(!fixed || (index == MAIN && untagged), |ui| {
                            language_picker(ui, column);
                        });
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
                        // MALAYALAM: "Type in English" for a Malayalam script column.
                        let typing = !fixed
                            && index != TRANSLITERATION
                            && column.code == phonetic_input::MALAYALAM
                            && phonetic_input::toggle(ui, "song_languages");
                        let edited = egui::ScrollArea::vertical()
                            .max_height(290.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                let before = column.text.chars().count();
                                let output = egui::TextEdit::multiline(&mut column.text)
                                    .interactive(!fixed)
                                    .id_salt("lyrics")
                                    .desired_rows(20)
                                    .desired_width(f32::INFINITY)
                                    .hint_text("Paste lyrics here")
                                    .show(ui);
                                let (response, word) = phonetic_input::after_edit(
                                    ui,
                                    typing,
                                    before,
                                    output,
                                    &mut column.text,
                                );
                                (response.changed(), word)
                            })
                            .inner;
                        let (mut edited, word) = edited;
                        if typing {
                            ui.horizontal(|ui| {
                                phonetic_input::hint(ui, word.as_deref());
                                if ui
                                    .small_button("Convert all")
                                    .on_hover_text("Turn every English-letter word into Malayalam")
                                    .clicked()
                                {
                                    let converted = phonetic_input::convert_all(&column.text);
                                    edited |= converted != column.text;
                                    column.text = converted;
                                }
                            });
                        }
                        if edited {
                            column.parse();
                            changed = true;
                        }
                        let count = column.sections.len();
                        let noun = if count == 1 { "section" } else { "sections" };
                        ui.weak(format!("{count} {noun} detected"));
                        if index != MAIN
                            && !fixed
                            && ui
                                .add_enabled(can_draft, egui::Button::new("Draft with Smart"))
                                .clicked()
                        {
                            draft = Some(index);
                        }
                        if column.checked == Some(false) {
                            ui.colored_label(
                                theme::SYS_YELLOW,
                                "Drafted by Smart — review it before using it",
                            );
                            if ui.button("Review Draft…").clicked() {
                                self.review_request = Some(index);
                            }
                        } else if column.checked == Some(true) {
                            ui.weak("Smart draft reviewed");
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
            copyright_note(ui);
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
        let enabled: Vec<&LyricsColumn> = self.columns.iter().filter(|c| c.enabled).collect();
        let fixed: Vec<bool> = enabled.iter().map(|column| column.fixed).collect();
        let drafts: Vec<Option<usize>> = (0..self.columns.len())
            .filter(|&index| self.columns[index].enabled)
            .map(|index| (self.columns[index].checked == Some(false)).then_some(index))
            .collect();
        let song = matches!(self.target, Target::Song { .. });
        let Some(rows) = &mut self.rows else { return };
        if song {
            // The song's sections are fixed; only the new language's lines move.
            let movable: Vec<usize> = (0..fixed.len()).filter(|&at| !fixed[at]).collect();
            ui.horizontal_wrapped(|ui| {
                let selected = self.selected;
                for (label, enabled, up) in [
                    ("Move lines up a section", selected > 0, true),
                    (
                        "Move lines down a section",
                        selected + 1 < rows.len(),
                        false,
                    ),
                ] {
                    if ui
                        .add_enabled(enabled && !movable.is_empty(), egui::Button::new(label))
                        .on_hover_text("Moves the new language's lines from this section on")
                        .clicked()
                    {
                        shift_cells(rows, &movable, selected, up);
                        self.row_version += 1;
                    }
                }
            });
        }
        let has_row = self.selected < rows.len();
        let has_next = self.selected + 1 < rows.len();
        let can_split = rows
            .get(self.selected)
            .is_some_and(|row| row.lines.iter().any(|lines| lines.len() > 1));
        if !song {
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
        }
        let mut review = None;
        for (language, draft) in languages.iter().zip(&drafts) {
            if let Some(column) = draft {
                ui.horizontal(|ui| {
                    draft_badge(ui);
                    ui.label(format!("{} was drafted by Smart.", language.name));
                    if ui.small_button("Review Draft…").clicked() {
                        review = Some(*column);
                    }
                });
            }
        }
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
                                        .interactive(!fixed[column])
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
        if review.is_some() {
            self.review_request = review;
        }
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

/// Write the window's columns into a song: new or edited languages are written in
/// place; a reviewed draft that wasn't edited only loses its Draft flag; a column with
/// no lines is left alone (its boxes stay, matching the song's language list). Returns
/// the song and whether anything changed.
fn write_columns(
    mut show: Show,
    lineup: &SongLineUp,
    columns: &[LyricsColumn],
    rows: &[AlignedRow],
) -> (Show, bool) {
    let mut lineup = lineup.clone();
    if lineup.untagged {
        if let Some(main) = lineup
            .languages
            .iter_mut()
            .find(|language| language.role == LanguageRole::Primary)
        {
            *main = columns[MAIN].language();
        }
    }
    let mut changed = false;
    for (at, column) in columns.iter().filter(|c| c.enabled).enumerate() {
        let language = column.language();
        if column.fixed && !column.edited {
            let was_draft = lineup
                .languages
                .iter()
                .any(|known| known.code == language.code && known.draft);
            let saved_progress = lineup
                .languages
                .iter()
                .find(|known| known.code == language.code)
                .map(|known| known.reviewed.as_slice());
            if was_draft && !language.draft {
                languages::set_language_draft(&mut show, &language.code, false);
                lineup.languages = languages::song_languages(&show);
                changed = true;
            } else if language.draft && saved_progress != Some(language.reviewed.as_slice()) {
                // Partly reviewed: keep which sections are done for next time.
                languages::set_language_review(&mut show, &language.code, &language.reviewed);
                lineup.languages = languages::song_languages(&show);
                changed = true;
            }
            continue;
        }
        let cells: Vec<_> = rows
            .iter()
            .map(|row| row.lines.get(at).cloned().unwrap_or_default())
            .collect();
        if cells
            .iter()
            .all(|lines| lines.iter().all(|line| line.trim().is_empty()))
        {
            continue;
        }
        show = languages::set_language_lines(&show, &lineup, &language, &cells);
        lineup.languages = languages::song_languages(&show);
        changed = true;
    }
    (show, changed)
}

/// Each row's main lyrics and the lines at column `at`, for a draft review.
fn review_cells(rows: &[AlignedRow], at: usize) -> (Vec<Vec<String>>, Vec<Vec<String>>) {
    let cell = |row: &AlignedRow, at: usize| row.lines.get(at).cloned().unwrap_or_default();
    rows.iter().map(|row| (cell(row, 0), cell(row, at))).unzip()
}

fn sections_text(sections: &[PastedSection]) -> String {
    sections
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
        .join("\n\n")
}

fn column_index(role: LanguageRole) -> usize {
    match role {
        LanguageRole::Primary => MAIN,
        LanguageRole::Transliteration => TRANSLITERATION,
        LanguageRole::Translation => TRANSLATION,
    }
}

/// Move the lines of `columns` from row `selected` on by one row: up merges the
/// selected row's lines into the row above; down leaves the selected row empty and
/// merges the overflow into the last row.
fn shift_cells(rows: &mut [AlignedRow], columns: &[usize], selected: usize, up: bool) {
    for &column in columns {
        let mut cells: Vec<Vec<String>> = rows
            .iter_mut()
            .map(|row| std::mem::take(&mut row.lines[column]))
            .collect();
        if up && selected > 0 {
            let moved = cells.remove(selected);
            cells[selected - 1].extend(moved);
            cells.push(Vec::new());
        } else if !up && selected < cells.len() {
            cells.insert(selected, Vec::new());
            let overflow = cells.pop().unwrap_or_default();
            cells.last_mut().expect("rows").extend(overflow);
        }
        for (row, cell) in rows.iter_mut().zip(cells) {
            row.lines[column] = cell;
        }
    }
}

fn row_has_lyrics(row: &AlignedRow) -> bool {
    row.lines
        .iter()
        .flatten()
        .any(|line| !line.trim().is_empty())
}

impl CanticleApp {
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

    pub(super) fn start_lyrics_draft(&mut self, column: usize) {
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
        let Some(request) = self.song_languages.request.take() else {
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
                let (label, before, checked) = self
                    .song_languages
                    .column_snapshot(request.column)
                    .unwrap_or_else(|| ("lyrics".into(), String::new(), None));
                self.song_languages.columns[request.column].keep_draft(request.source, lines);
                let after = self.song_languages.columns[request.column].text.clone();
                self.song_languages.rows = None;
                self.song_languages.error = None;
                let (song_id, title) = self.song_languages.song_identity();
                self.record_ai_change(super::ai_change_log::NewChange {
                    kind: "lyricsDraft",
                    item: label,
                    what: "Drafted lyrics".into(),
                    before: before.clone(),
                    after,
                    revert: Some(super::ai_change_log::Revert::LyricsColumn {
                        column: request.column,
                        text: before,
                        checked,
                        song_id,
                        title,
                    }),
                });
            }
            Err(error) => self.song_languages.error = Some(error),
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
            canticle_store::register_new_show(paths, &id, &show, self.library_category.as_deref())?;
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

    /// "Languages…" and "Review Draft…" beside a song's title.
    pub(super) fn song_language_buttons(
        &self,
        ui: &mut egui::Ui,
        show: &canticle_model::Show,
        show_id: &str,
    ) {
        if show.category.as_deref() == Some("scripture")
            || !canticle_model::resplit::has_lyrics(show)
        {
            return;
        }
        if ui
            .small_button("Languages…")
            .on_hover_text("Add a language to this song")
            .clicked()
        {
            request_open(ui.ctx(), show_id, None);
        }
        if let Some(draft) = languages::song_languages(show)
            .into_iter()
            .find(|language| language.draft)
        {
            draft_badge(ui);
            if ui
                .small_button("Review Draft…")
                .on_hover_text(format!("Review the Smart draft of {}", draft.name))
                .clicked()
            {
                request_open(ui.ctx(), show_id, Some(draft.code));
            }
        }
    }

    fn open_song_language_editor(&mut self, show_id: &str, review: Option<&str>) {
        let opened = (|| -> anyhow::Result<SongLanguagesWindow> {
            let paths = self
                .paths
                .as_ref()
                .map_err(|error| anyhow::anyhow!(error.to_string()))?;
            let index = self
                .listing_index_for_show_id(show_id)
                .context("This song is no longer in the Library.")?;
            let name = self.listings[index].name.clone();
            let (_, show) = canticle_store::load_show(&paths.shows_dir(), &name)?;
            let lineup =
                languages::song_lineup(&show).context("This show has no lyrics to line up.")?;
            let mut window = SongLanguagesWindow::from_song(show_id.to_owned(), name, lineup);
            if let Some(code) = review {
                let column = (0..window.columns.len()).find(|&index| {
                    window.columns[index].enabled && window.columns[index].language().code == code
                });
                if let Some(column) = column {
                    window.start_review(column);
                }
            }
            Ok(window)
        })();
        match opened {
            Ok(window) => self.song_languages = window,
            Err(error) => self.editor_error = Some(format!("Couldn't open Languages. {error:#}")),
        }
    }

    /// Imported multi-language songs open one at a time for confirmation.
    pub(super) fn open_bilingual_imports(&mut self, mut songs: Vec<BilingualSong>) {
        if songs.is_empty() {
            return;
        }
        let first = songs.remove(0);
        self.song_languages = SongLanguagesWindow::from_import(first, songs);
    }

    fn save_song_languages(&mut self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.flush_editor(),
            "Save your current show edits before continuing."
        );
        let paths = self
            .paths
            .as_ref()
            .map_err(|error| anyhow::anyhow!(error.to_string()))?
            .clone();
        let window = &self.song_languages;
        let Target::Song { id, lineup } = &window.target else {
            anyhow::bail!("No song to save to.");
        };
        let id = id.clone();
        let index = self
            .listing_index_for_show_id(&id)
            .context("This song is no longer in the Library.")?;
        let name = self.listings[index].name.clone();
        let (found, show) = canticle_store::load_show(&paths.shows_dir(), &name)?;
        anyhow::ensure!(
            found == id && languages::song_lineup(&show).as_ref() == Some(lineup),
            "This song changed while Languages was open. Close it and open Languages again."
        );
        let rows = window
            .rows
            .as_deref()
            .context("Line up the lyrics first.")?;
        let (mut show, changed) = write_columns(show, lineup, &window.columns, rows);
        anyhow::ensure!(changed, "Paste or draft a language to add first.");
        show.timestamps.modified = Some(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis()
                .try_into()?,
        );
        canticle_store::save_show(&paths.shows_dir(), &id, &name, &show)?;
        self.plan_show_cache.remove(&name);
        if self.selected == Some(index) {
            self.current_cursor = None;
            self.select(index);
        }
        Ok(())
    }

    pub(super) fn song_languages_window(&mut self, ctx: &egui::Context) {
        self.poll_lyrics_draft();
        if let Some((id, review)) =
            ctx.data_mut(|data| data.remove_temp::<(String, Option<String>)>(open_request_id()))
        {
            self.open_song_language_editor(&id, review.as_deref());
        }
        let window = &mut self.song_languages;
        if let Some(column) = window.review_request.take() {
            window.start_review(column);
        }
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
        let song = matches!(window.target, Target::Song { .. });
        let title = if song {
            "Song Languages"
        } else {
            "New Multi-language Song"
        };
        egui::Window::new(title)
            .id(egui::Id::unique("song_languages_window"))
            .open(&mut open)
            .default_size([1000.0, 650.0])
            .collapsible(false)
            .vscroll(true)
            .show(ctx, |ui| {
                ui.heading(match (window.step, song) {
                    (Step::Paste, false) => "Paste lyrics",
                    (Step::Paste, true) => "Add a language",
                    (Step::LineUp, _) => "Line up sections",
                    (Step::Review, _) => "Review Smart draft",
                });
                if !window.pending.is_empty() {
                    ui.weak(format!(
                        "{} more imported {} to confirm after this one",
                        window.pending.len(),
                        if window.pending.len() == 1 {
                            "song"
                        } else {
                            "songs"
                        }
                    ));
                }
                ui.add_enabled_ui(!saved, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Title");
                        ui.add_enabled(
                            !song,
                            egui::TextEdit::singleline(&mut window.title)
                                .id_salt("song_title")
                                .desired_width(350.0),
                        );
                    });
                    ui.separator();
                    match window.step {
                        Step::Paste => draft = window.paste(ui, busy),
                        Step::LineUp => window.lineup(ui, split, self.output_target_format),
                        Step::Review => window.review_step(ui),
                    }
                });
                if let Some(error) = &window.error {
                    ui.colored_label(theme::SYS_RED, error);
                }
                ui.separator();
                ui.with_layout(
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| match window.step {
                        Step::Paste => {
                            let line_up = egui::Button::new("Line up").fill(theme::SELECTION);
                            if ui.add_enabled(!busy && draft.is_none(), line_up).clicked() {
                                window.line_up();
                            }
                        }
                        Step::Review => {
                            if ui
                                .add(egui::Button::new("Done").fill(theme::SELECTION))
                                .clicked()
                            {
                                window.review = None;
                                window.step = Step::LineUp;
                            }
                        }
                        Step::LineUp => {
                            let can_create = !window.title.trim().is_empty()
                                && window
                                    .rows
                                    .as_ref()
                                    .is_some_and(|rows| rows.iter().any(row_has_lyrics));
                            let label = if song {
                                "Save to Song"
                            } else if saved {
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
                    },
                );
            });
        window.open = open;
        if let Some(column) = draft {
            if let Some((label, text, _)) = self.song_languages.column_snapshot(column) {
                if !text.trim().is_empty() {
                    self.pending_ai_confirm =
                        Some(super::ai_change_log::PendingAiConfirm::LyricsDraft { column, label });
                } else {
                    self.start_lyrics_draft(column);
                }
            }
        }
        if create {
            let result = if song {
                self.save_song_languages()
            } else {
                self.create_multi_language_song()
            };
            match result {
                Ok(()) => {
                    let pending = std::mem::take(&mut self.song_languages.pending);
                    self.song_languages = SongLanguagesWindow::default();
                    self.open_bilingual_imports(pending);
                }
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

    #[test]
    fn shifting_new_lines_keeps_fixed_columns_in_place() {
        let row = |label: &str, main: &str, new: &[&str]| AlignedRow {
            label: label.into(),
            lines: vec![
                vec![main.to_owned()],
                new.iter().map(|line| (*line).to_owned()).collect(),
            ],
        };
        let mut rows = vec![
            row("Verse 1", "Holy, holy, holy!", &[]),
            row(
                "Verse 2",
                "Holy, holy, holy! All the saints adore Thee",
                &["Santo"],
            ),
            row(
                "Verse 3",
                "Holy, holy, holy! Though the darkness hide Thee",
                &["Santo otra vez"],
            ),
        ];
        shift_cells(&mut rows, &[1], 1, true);
        assert_eq!(rows[0].lines[1], ["Santo"]);
        assert_eq!(rows[1].lines[1], ["Santo otra vez"]);
        assert!(rows[2].lines[1].is_empty());
        assert_eq!(
            rows[2].lines[0],
            ["Holy, holy, holy! Though the darkness hide Thee"]
        );
        shift_cells(&mut rows, &[1], 0, false);
        assert!(rows[0].lines[1].is_empty());
        assert_eq!(rows[1].lines[1], ["Santo"]);
        assert_eq!(rows[2].lines[1], ["Santo otra vez"]);
        shift_cells(&mut rows, &[1], 2, false);
        assert_eq!(
            rows[2].lines[1],
            ["Santo otra vez"],
            "overflow stays on the last row"
        );
    }

    #[test]
    fn imported_song_opens_lined_up_and_existing_song_columns_are_fixed() {
        use canticle_import::bilingual::parse_stacked;
        let song = parse_stacked(
            "[Verse 1]\n나 같은 죄인 살리신\nAmazing grace! How sweet the sound\n\n[Chorus]\n주 은혜 놀라워\nThat saved a wretch like me!",
            "Amazing Grace",
        )
        .unwrap();
        let window = SongLanguagesWindow::from_import(song.clone(), vec![song]);
        assert_eq!(window.step, Step::LineUp);
        assert_eq!(window.pending.len(), 1);
        assert_eq!(window.columns[MAIN].code, "ko");
        assert!(window.columns[TRANSLATION].enabled);
        let rows = window.rows.as_ref().unwrap();
        assert_eq!(rows[1].label, "Chorus");
        assert_eq!(rows[1].lines[1], ["That saved a wretch like me!"]);

        let languages = [
            SongLanguage {
                code: "en".into(),
                name: "English".into(),
                role: LanguageRole::Primary,
                draft: false,
                reviewed: Vec::new(),
            },
            SongLanguage {
                code: "es".into(),
                name: "Spanish".into(),
                role: LanguageRole::Translation,
                draft: true,
                reviewed: Vec::new(),
            },
        ];
        let rows = languages::align(&[
            languages::parse_sections("[Verse 1]\nHoly, holy, holy!\nLord God Almighty!"),
            languages::parse_sections("[Verse 1]\n¡Santo, santo, santo!\nSeñor omnipotente"),
        ]);
        let show =
            languages::build_song("Holy, Holy, Holy", &languages, &rows, LyricSplit::Fixed(2));
        let lineup = languages::song_lineup(&show).unwrap();
        let mut window = SongLanguagesWindow::from_song("id".into(), "Holy".into(), lineup);
        assert!(window.columns[MAIN].fixed && window.columns[TRANSLATION].fixed);
        assert_eq!(window.columns[TRANSLATION].checked, Some(false));
        assert!(!window.columns[TRANSLITERATION].enabled);
        window.start_review(TRANSLATION);
        assert_eq!(window.step, Step::Review);
        let (column, review) = window.review.as_mut().unwrap();
        assert_eq!(*column, TRANSLATION);
        assert_eq!(review.pending(), 1);
        review.accept();
        assert!(review.is_complete());
    }

    fn holy_with_spanish_draft() -> canticle_model::Show {
        let languages = [
            SongLanguage {
                code: "en".into(),
                name: "English".into(),
                role: LanguageRole::Primary,
                draft: false,
                reviewed: Vec::new(),
            },
            SongLanguage {
                code: "es".into(),
                name: "Spanish".into(),
                role: LanguageRole::Translation,
                draft: true,
                reviewed: Vec::new(),
            },
        ];
        let rows = languages::align(&[
            languages::parse_sections(
                "[Verse 1]\nHoly, holy, holy!\nLord God Almighty!\nEarly in the morning",
            ),
            languages::parse_sections(
                "[Verse 1]\n¡Santo, santo, santo!\nSeñor omnipotente\nSiempre el labio mío",
            ),
        ]);
        let mut show =
            languages::build_song("Holy, Holy, Holy", &languages, &rows, LyricSplit::Fixed(2));
        // A hand-styled line: a second, italic run.
        let first = show.layouts["default"].slides[0].id.clone();
        let line = &mut show.slides.get_mut(&first).unwrap().items[1]
            .lines
            .as_mut()
            .unwrap()[0];
        line.text[0].value = "¡Santo, ".into();
        line.text.push(canticle_model::TextRun {
            value: "santo, santo!".into(),
            style: "font-style:italic;".into(),
            custom_type: Some("emphasis".into()),
            source_dynamic_key: None,
        });
        show
    }

    #[test]
    fn reviewing_a_draft_without_edits_only_clears_the_draft_flag() {
        let show = holy_with_spanish_draft();
        let lineup = languages::song_lineup(&show).unwrap();
        let mut window = SongLanguagesWindow::from_song("id".into(), "Holy".into(), lineup.clone());
        window.start_review(TRANSLATION);
        window.review.as_mut().unwrap().1.accept_all();
        // What review_step does once every section is accepted.
        let (column, review) = window.review.as_ref().unwrap();
        assert!(review.is_complete());
        window.columns[*column].checked = Some(true);
        assert!(!window.columns[TRANSLATION].edited);

        let rows = window.rows.clone().unwrap();
        let (saved, changed) = write_columns(show.clone(), &lineup, &window.columns, &rows);
        assert!(changed);
        assert_eq!(
            saved.slides, show.slides,
            "lines, runs and spread are untouched"
        );
        let spanish = languages::song_languages(&saved);
        assert!(spanish.iter().any(|l| l.code == "es" && !l.draft));
    }

    #[test]
    fn an_emptied_column_keeps_its_boxes() {
        let show = holy_with_spanish_draft();
        let lineup = languages::song_lineup(&show).unwrap();
        let mut window = SongLanguagesWindow::from_song("id".into(), "Holy".into(), lineup.clone());
        let mut rows = window.rows.clone().unwrap_or_else(|| lineup.rows.clone());
        for row in &mut rows {
            row.lines[1].clear();
        }
        window.columns[TRANSLATION].edited = true;
        let (saved, changed) = write_columns(show.clone(), &lineup, &window.columns, &rows);
        assert!(!changed);
        assert_eq!(saved.slides, show.slides);
        let review = DraftReview::new(&[vec![], vec![]]);
        assert!(!review.is_complete(), "an empty draft is never reviewed");
    }

    fn grace_with_spanish_draft() -> canticle_model::Show {
        let languages = [
            SongLanguage {
                code: "en".into(),
                name: "English".into(),
                role: LanguageRole::Primary,
                ..Default::default()
            },
            SongLanguage {
                code: "es".into(),
                name: "Spanish".into(),
                role: LanguageRole::Translation,
                draft: true,
                ..Default::default()
            },
        ];
        let rows = languages::align(&[
            languages::parse_sections(
                "[Verse 1]\nAmazing grace! How sweet the sound\nThat saved a wretch like me!\n\n\
                 [Verse 2]\n'Twas grace that taught my heart to fear,\nAnd grace my fears relieved;",
            ),
            languages::parse_sections(
                "[Verse 1]\n¡Sublime gracia del Señor,\nque a mí, pecador, salvó!\n\n\
                 [Verse 2]\nSu gracia me enseñó a temer,\nmis dudas ahuyentó;",
            ),
        ]);
        languages::build_song("Amazing Grace", &languages, &rows, LyricSplit::Fixed(2))
    }

    #[test]
    fn partial_review_is_saved_and_resumed_after_reopening() {
        let show = grace_with_spanish_draft();
        let lineup = languages::song_lineup(&show).unwrap();
        let mut window =
            SongLanguagesWindow::from_song("id".into(), "Grace".into(), lineup.clone());
        window.start_review(TRANSLATION);
        let review = &mut window.review.as_mut().unwrap().1;
        assert_eq!(review.pending(), 2);
        review.accept();
        window.record_review_progress();
        assert_eq!(window.columns[TRANSLATION].reviewed.len(), 1);

        let rows = window.rows.clone().unwrap();
        let (saved, changed) = write_columns(show.clone(), &lineup, &window.columns, &rows);
        assert!(changed, "progress alone is worth saving");
        assert_eq!(saved.slides, show.slides, "lyrics untouched");
        let spanish = languages::song_languages(&saved)[1].clone();
        assert!(
            spanish.draft,
            "still a draft until every section is reviewed"
        );
        assert_eq!(spanish.reviewed.len(), 1);

        // Reopen from the saved file, as after a restart.
        let reloaded: canticle_model::Show =
            serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        let lineup = languages::song_lineup(&reloaded).unwrap();
        let mut window =
            SongLanguagesWindow::from_song("id".into(), "Grace".into(), lineup.clone());
        window.start_review(TRANSLATION);
        let review = &window.review.as_ref().unwrap().1;
        assert_eq!(review.reviewed, [true, false]);
        assert_eq!(review.current, 1, "opens on Verse 2");

        // Saving again with nothing new changes nothing.
        window.record_review_progress();
        let rows = window.rows.clone().unwrap();
        let (_, changed) = write_columns(reloaded.clone(), &lineup, &window.columns, &rows);
        assert!(!changed);

        // Finishing clears the flag and the progress.
        window.review.as_mut().unwrap().1.accept();
        window.record_review_progress();
        window.columns[TRANSLATION].checked = Some(true);
        let (done, changed) = write_columns(reloaded.clone(), &lineup, &window.columns, &rows);
        assert!(changed);
        let spanish = &languages::song_languages(&done)[1];
        assert!(!spanish.draft);
        assert!(spanish.reviewed.is_empty());
    }
}

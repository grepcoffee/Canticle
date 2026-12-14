//! Chord charts for the band: a song's key, transpose and capo; the stage chords view;
//! and chord sheets saved as PDF (to print) or ChordPro text, for one song or a service.
//!
//! The chords themselves live on each lyric line (see `canticle_model::chords`). The
//! audience never sees them.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use canticle_model::chord_sheet::{self, ChartRow, SheetSection, SongSheet};
use canticle_model::chords::{ChordView, Spelling};
use canticle_model::{LayoutCursor, Show};
use eframe::egui;

use super::{notice::LibraryNotice, CanticleApp};

#[derive(Clone)]
struct Dialog {
    show_id: String,
    layout_id: String,
    view: ChordView,
    status: Option<(bool, String)>,
    /// Print and save the song's transliteration (English letters) instead of its own
    /// words. Off unless the operator picks it.
    english_letters: bool,
}

#[allow(deprecated)]
fn dialog_id() -> egui::Id {
    egui::Id::new("song_chord_chart")
}

/// What to save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Export {
    Pdf,
    ChordPro,
}

impl Export {
    fn extension(self) -> &'static str {
        match self {
            Export::Pdf => "pdf",
            Export::ChordPro => "chordpro",
        }
    }
}

/// The file contents for `sheets`.
pub(super) fn export_bytes(sheets: &[SongSheet], title: &str, export: Export) -> Vec<u8> {
    match export {
        Export::Pdf => super::chord_pdf::chord_sheets_pdf(sheets, title),
        Export::ChordPro => sheets
            .iter()
            .map(SongSheet::to_chordpro)
            .collect::<Vec<_>>()
            // ChordPro's marker between songs in one file.
            .join("\n{new_song}\n")
            .into_bytes(),
    }
}

/// Shown when a chart's letters can't be drawn in the PDF.
const PDF_SCRIPT_WARNING: &str =
    "PDF can't show Arabic, Thai, Chinese, Japanese or Korean letters yet; use Save ChordPro.";

/// The sheet to print: the song's own words, or its transliteration (English letters)
/// when the operator picked that and the song has one. `false` when the PDF's fonts
/// can't draw it.
fn pdf_sheet(
    show: &Show,
    layout: Option<&str>,
    view: ChordView,
    english_letters: bool,
) -> (SongSheet, bool) {
    let sheet = english_letters
        .then(|| chord_sheet::transliteration_song_sheet(show, layout, view))
        .flatten()
        .unwrap_or_else(|| chord_sheet::song_sheet(show, layout, view));
    let fits = super::chord_pdf::sheet_fits_pdf(&sheet);
    (sheet, fits)
}

fn has_chords(sheet: &SongSheet) -> bool {
    sheet
        .sections
        .iter()
        .flat_map(|section| &section.lines)
        .any(|line| {
            line.chords
                .as_ref()
                .is_some_and(|chords| !chords.is_empty())
        })
}

/// A file name without characters Finder or other systems refuse.
fn file_stem(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '\0') || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect();
    let clean = clean.trim().trim_start_matches('.').trim();
    if clean.is_empty() {
        return "Chord Chart".into();
    }
    // File systems count bytes (255 at most), and Malayalam or Hindi letters take three
    // each; leave room for " (999)" and the extension.
    let mut stem = String::new();
    for c in clean.chars() {
        if stem.len() + c.len_utf8() > MAX_STEM_BYTES {
            break;
        }
        stem.push(c);
    }
    stem.trim_end().to_owned()
}

const MAX_STEM_BYTES: usize = 180;

/// Write to `folder` under a name that is not taken yet.
fn save_new_file(
    folder: &Path,
    stem: &str,
    extension: &str,
    bytes: &[u8],
) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(folder)?;
    for suffix in 1..1000 {
        let name = if suffix == 1 {
            format!("{stem}.{extension}")
        } else {
            format!("{stem} ({suffix}).{extension}")
        };
        let path = folder.join(name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                let written = file.write_all(bytes).and_then(|()| file.sync_all());
                drop(file);
                if let Err(error) = written {
                    // Never leave a half-written chart behind.
                    let _ = std::fs::remove_file(&path);
                    return Err(error.into());
                }
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    }
    anyhow::bail!("Too many files named {stem} in {}", folder.display())
}

fn downloads() -> anyhow::Result<PathBuf> {
    downloads_in(canticle_store::paths::home_dir())
}

/// The Downloads folder inside `home` (`HOME`, or `USERPROFILE` on Windows).
fn downloads_in(home: Option<PathBuf>) -> anyhow::Result<PathBuf> {
    let home = home.ok_or_else(|| anyhow::anyhow!("Could not find your Downloads folder."))?;
    Ok(home.join("Downloads"))
}

/// The command that opens a saved PDF (to print it), or shows a saved text file in its
/// folder: Finder on macOS, File Explorer on Windows, the file manager on Linux.
fn open_saved_command(path: &Path, export: Export) -> std::process::Command {
    let mut command = super::open_command();
    if export == Export::ChordPro {
        #[cfg(target_os = "macos")]
        command.arg("-R").arg(path);
        // Explorer only honours `/select,` when the path alone is quoted, so pass the
        // argument raw: `arg` would quote the whole token when the path has a space, and
        // an unquoted comma would split it. Windows paths can't contain `"`.
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.raw_arg(explorer_select_arg(path));
        }
        // `xdg-open` can't select a file, so open the folder it's in.
        #[cfg(not(any(target_os = "macos", windows)))]
        command.arg(path.parent().unwrap_or(path));
    } else {
        command.arg(path);
    }
    command
}

/// Explorer's "show this file" argument: `/select,"<path>"`.
#[cfg_attr(not(windows), allow(dead_code))]
fn explorer_select_arg(path: &Path) -> std::ffi::OsString {
    let mut select = std::ffi::OsString::from("/select,\"");
    select.push(path);
    select.push("\"");
    select
}

/// A chart saved to Downloads, and why it could not be opened, if it couldn't.
pub(super) struct Saved {
    path: PathBuf,
    open_error: Option<String>,
}

impl Saved {
    fn message(&self) -> String {
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        match &self.open_error {
            None => format!("Saved {name} to Downloads."),
            Some(error) => {
                format!("Saved {name} to Downloads, but could not open it ({error}). Open it from your Downloads folder.")
            }
        }
    }
}

fn save_and_open(sheets: &[SongSheet], title: &str, export: Export) -> anyhow::Result<Saved> {
    let bytes = export_bytes(sheets, title, export);
    let path = save_new_file(&downloads()?, &file_stem(title), export.extension(), &bytes)?;
    let open_error = open_saved_command(&path, export)
        .spawn()
        .err()
        .map(|error| error.to_string());
    Ok(Saved { path, open_error })
}

/// The service's songs in plan order, each in its plan arrangement and chord settings,
/// and the titles of songs the PDF can't draw (only for `Export::Pdf`).
pub(super) fn service_sheets(
    entries: impl IntoIterator<Item = (Show, Option<String>)>,
    export: Export,
) -> (Vec<SongSheet>, Vec<String>) {
    let mut sheets = Vec::new();
    let mut unprintable = Vec::new();
    for (show, layout) in entries {
        let view = chord_sheet::chord_view(&show);
        let (sheet, fits) = match export {
            Export::Pdf => pdf_sheet(&show, layout.as_deref(), view, false),
            Export::ChordPro => (
                chord_sheet::song_sheet(&show, layout.as_deref(), view),
                true,
            ),
        };
        if sheet.sections.is_empty() {
            continue;
        }
        if !fits {
            unprintable.push(sheet.title.clone());
        }
        sheets.push(sheet);
    }
    (sheets, unprintable)
}

impl CanticleApp {
    /// "Chords…" next to a song's title.
    pub(super) fn chord_chart_button(
        &self,
        ui: &mut egui::Ui,
        show: &Show,
        show_id: &str,
        layout_id: &str,
    ) {
        if show.category.as_deref() == Some("scripture")
            || !canticle_model::resplit::has_lyrics(show)
        {
            return;
        }
        if ui
            .small_button("Chords…")
            .on_hover_text("Key, transpose and capo for the band, and chord sheets to print")
            .clicked()
        {
            let dialog = Dialog {
                show_id: show_id.to_owned(),
                layout_id: layout_id.to_owned(),
                view: chord_sheet::chord_view(show),
                status: None,
                english_letters: false,
            };
            ui.ctx()
                .data_mut(|data| data.insert_temp(dialog_id(), dialog));
        }
    }

    pub(super) fn chord_chart_dialog(&mut self, ctx: &egui::Context, index: usize, show: &Show) {
        let Some(mut dialog) = ctx.data(|data| data.get_temp::<Dialog>(dialog_id())) else {
            return;
        };
        if self.listings.get(index).map(|l| l.id.as_str()) != Some(dialog.show_id.as_str()) {
            return;
        }
        let saved_view = chord_sheet::chord_view(show);
        let mut save_view = false;
        let mut export = None;
        let modal = egui::Modal::new(dialog_id()).show(ctx, |ui| {
            ui.set_width(560.0);
            ui.heading("Chords");
            let key = chord_sheet::effective_key(show);
            let has_latin = chord_sheet::transliteration_song_sheet(show, Some(&dialog.layout_id), dialog.view).is_some();
            let (sheet, printable) = pdf_sheet(
                show,
                Some(&dialog.layout_id),
                dialog.view,
                dialog.english_letters && has_latin,
            );
            if !has_chords(&sheet) {
                ui.weak("This song has no chords yet. Import a ChordPro file or PCO chart, or type chords in square brackets, like [G]Amazing grace.");
            }
            egui::Grid::new("chord_chart_settings").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label("Written key");
                ui.label(key.as_deref().unwrap_or("Not set"));
                ui.end_row();

                ui.label("Transpose");
                ui.horizontal(|ui| {
                    if ui.small_button("−").on_hover_text("Down a half step").clicked() {
                        dialog.view.transpose = (dialog.view.transpose - 1).max(-11);
                    }
                    ui.monospace(format!("{:+}", dialog.view.transpose));
                    if ui.small_button("+").on_hover_text("Up a half step").clicked() {
                        dialog.view.transpose = (dialog.view.transpose + 1).min(11);
                    }
                    if let Some(sounding) = dialog.view.sounding_key(key.as_deref()) {
                        ui.weak(format!("Sing in {sounding}"));
                    }
                });
                ui.end_row();

                ui.label("Capo");
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("chord_capo")
                        .selected_text(if dialog.view.capo == 0 { "None".to_owned() } else { format!("Fret {}", dialog.view.capo) })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut dialog.view.capo, 0, "None");
                            for fret in 1..=11 {
                                ui.selectable_value(&mut dialog.view.capo, fret, format!("Fret {fret}"));
                            }
                        });
                    if dialog.view.capo > 0 {
                        if let Some(shapes) = dialog.view.shape_key(key.as_deref()) {
                            ui.weak(format!("Play {shapes} shapes"));
                        }
                    }
                });
                ui.end_row();

                ui.label("Sharps or flats");
                egui::ComboBox::from_id_salt("chord_spelling")
                    .selected_text(dialog.view.spelling.label())
                    .show_ui(ui, |ui| {
                        for spelling in Spelling::ALL {
                            ui.selectable_value(&mut dialog.view.spelling, spelling, spelling.label());
                        }
                    });
                ui.end_row();
            });
            if has_latin {
                ui.checkbox(&mut dialog.english_letters, "Use English letters (transliteration)")
                    .on_hover_text("Print and save the song's transliteration instead of its own script");
            }
            ui.add_space(6.0);
            egui::Frame::new()
                .fill(super::theme::FIELD_BG)
                .inner_margin(8.0)
                .corner_radius(6.0)
                .show(ui, |ui| {
                    egui::ScrollArea::both().max_height(300.0).auto_shrink([false, true]).show(ui, |ui| {
                        ui.add(egui::Label::new(egui::RichText::new(sheet.to_text()).monospace()).extend());
                    });
                });
            if let Some((ok, message)) = &dialog.status {
                if *ok {
                    ui.label(message);
                } else {
                    ui.colored_label(super::theme::SYS_RED, message);
                }
            }
            if !printable {
                ui.colored_label(super::theme::SYS_ORANGE, PDF_SCRIPT_WARNING);
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let pdf = ui
                    .add_enabled(printable, egui::Button::new("Save PDF"))
                    .on_hover_text("Save to Downloads and open it to print")
                    .on_disabled_hover_text(PDF_SCRIPT_WARNING);
                if pdf.clicked() {
                    export = Some((sheet.clone(), Export::Pdf));
                }
                if ui.button("Save ChordPro").on_hover_text("Save a .chordpro text file to Downloads").clicked() {
                    export = Some((sheet.clone(), Export::ChordPro));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Done").clicked() {
                        save_view = dialog.view != saved_view;
                        ui.close();
                    }
                });
            });
        });
        if let Some((sheet, kind)) = export {
            let title = sheet.title.clone();
            dialog.status = Some(match save_and_open(&[sheet], &title, kind) {
                Ok(saved) => (saved.open_error.is_none(), saved.message()),
                Err(error) => (false, format!("Could not save the chord sheet. {error}")),
            });
        }
        if save_view {
            if let Err(error) = self.save_chord_view(index, show, dialog.view) {
                dialog.status =
                    Some((false, format!("Could not save the chord settings. {error}")));
                ctx.data_mut(|data| data.insert_temp(dialog_id(), dialog));
                return;
            }
        }
        if modal.should_close() {
            ctx.data_mut(|data| data.remove::<Dialog>(dialog_id()));
        } else {
            ctx.data_mut(|data| data.insert_temp(dialog_id(), dialog));
        }
    }

    /// Store the transpose/capo/spelling on the show file.
    fn save_chord_view(
        &mut self,
        index: usize,
        original: &Show,
        view: ChordView,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(self.flush_editor(), "Save your slide edits first.");
        let paths = self
            .paths
            .as_ref()
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let listing = self
            .listings
            .get(index)
            .ok_or_else(|| anyhow::anyhow!("The song is no longer in the library."))?;
        let (id, mut show) = canticle_store::load_show(&paths.shows_dir(), &listing.name)?;
        anyhow::ensure!(
            id == listing.id && chord_sheet::chord_view(&show) == chord_sheet::chord_view(original),
            "This song changed while Chords was open. Open Chords again."
        );
        chord_sheet::set_chord_view(&mut show, view);
        show.timestamps.modified = Some(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis()
                .try_into()?,
        );
        canticle_store::save_show(&paths.shows_dir(), &id, &listing.name, &show)?;
        self.plan_show_cache.remove(&listing.name);
        Ok(())
    }

    /// "Chord Sheets…" on a service: every song's chart in one PDF, in plan order.
    pub(super) fn chord_sheets_button(&mut self, ui: &mut egui::Ui, plan_id: &str) {
        let mut export = None;
        ui.menu_button("Chord Sheets…", |ui| {
            if ui.button("Save PDF to print").clicked() {
                export = Some(Export::Pdf);
            }
            if ui.button("Save ChordPro text").clicked() {
                export = Some(Export::ChordPro);
            }
        })
        .response
        .on_hover_text("Chords over lyrics for every song in this service");
        if let Some(export) = export {
            self.library_message = Some(match self.export_service_chords(plan_id, export) {
                Ok((saved, unprintable))
                    if unprintable.is_empty() && saved.open_error.is_none() =>
                {
                    LibraryNotice::ok(saved.message())
                }
                Ok((saved, unprintable)) if unprintable.is_empty() => {
                    LibraryNotice::warn(saved.message())
                }
                Ok((saved, unprintable)) => LibraryNotice::warn(format!(
                    "{} {} won't print right: {PDF_SCRIPT_WARNING}",
                    saved.message(),
                    unprintable.join(", ")
                )),
                Err(error) => LibraryNotice::error(format!("Could not save chord sheets. {error}")),
            });
        }
    }

    fn export_service_chords(
        &mut self,
        plan_id: &str,
        export: Export,
    ) -> anyhow::Result<(Saved, Vec<String>)> {
        let plan = self
            .projects
            .as_ref()
            .and_then(|projects| projects.projects.get(plan_id))
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("The service is no longer in the plans list."))?;
        let mut songs = Vec::new();
        for entry in &plan.shows {
            if entry.is_header() || entry.is_placeholder() || entry.is_hidden() {
                continue;
            }
            let Some(index) = self.listing_index_for_show_id(&entry.show_ref.id) else {
                continue;
            };
            let Some(show) = self.plan_show(index) else {
                continue;
            };
            if show.category.as_deref() == Some("scripture") {
                continue;
            }
            let layout = entry.layout_in(&show).map(str::to_owned);
            songs.push((show, layout));
        }
        let (sheets, unprintable) = service_sheets(songs, export);
        anyhow::ensure!(!sheets.is_empty(), "This service has no songs with lyrics.");
        let title = format!("{} chords", plan.name.trim());
        Ok((save_and_open(&sheets, &title, export)?, unprintable))
    }

    /// The stage chords view's sections for the live slide, and the next song's first
    /// section when the live song ends.
    pub(super) fn stage_chord_sections(
        show: &Show,
        layout: Option<&str>,
        position: usize,
        next_show: Option<(&Show, Option<&str>)>,
    ) -> (Option<SheetSection>, Option<SheetSection>, Option<String>) {
        let Some((current, next)) = chord_sheet::stage_sections(show, layout, position) else {
            return (None, None, None);
        };
        let next = next.or_else(|| {
            let (next_show, next_layout) = next_show?;
            let cursor = LayoutCursor::for_layout(next_show, next_layout)?;
            let first = chord_sheet::section_spans(next_show, &cursor)
                .into_iter()
                .find_map(|(_, positions)| positions.first().copied())?;
            let (mut section, _) = chord_sheet::stage_sections(next_show, next_layout, first)?;
            section.label = format!("{} · {}", next_show.name.trim(), section.label);
            Some(section)
        });
        let key =
            chord_sheet::chord_view(show).key_label(chord_sheet::effective_key(show).as_deref());
        (Some(current), next, key)
    }
}

/// Stage chords view rows: the current section large, then the next one.
pub(super) fn stage_rows(
    current: &SheetSection,
    next: Option<&SheetSection>,
    key: Option<&str>,
) -> Vec<(ChartRow, bool)> {
    let mut rows = Vec::new();
    let heading = match (current.label.is_empty(), key) {
        (false, Some(key)) => Some(format!("{}   {key}", current.label)),
        (false, None) => Some(current.label.clone()),
        (true, Some(key)) => Some(key.to_owned()),
        (true, None) => None,
    };
    if let Some(heading) = heading {
        rows.push((ChartRow::Label(heading), false));
    }
    rows.extend(
        chord_sheet::section_rows(&current.lines)
            .into_iter()
            .map(|row| (row, false)),
    );
    if let Some(next) = next {
        rows.push((ChartRow::Gap, true));
        let label = if next.label.is_empty() {
            "Next".to_owned()
        } else {
            format!("Next: {}", next.label)
        };
        rows.push((ChartRow::Label(label), true));
        rows.extend(
            chord_sheet::section_rows(&next.lines)
                .into_iter()
                .map(|row| (row, true)),
        );
    }
    rows
}

/// Paint the stage chords view into `rect`: fixed-width so chords stay over their
/// syllables, shrunk to fit, no wrapping.
pub(super) fn paint_stage_chords(
    ui: &egui::Ui,
    rect: egui::Rect,
    rows: &[(ChartRow, bool)],
    max_size: f32,
    lyric: egui::Color32,
    chord: egui::Color32,
    label: egui::Color32,
) {
    if rows.is_empty() || rect.width() < 8.0 || rect.height() < 8.0 {
        return;
    }
    let dim = |color: egui::Color32| color.gamma_multiply(0.6);
    let mut size = max_size.max(6.0);
    let galley = loop {
        let mut job = egui::text::LayoutJob::default();
        for (index, (row, is_next)) in rows.iter().enumerate() {
            let scale = if *is_next { 0.7 } else { 1.0 };
            let (text, color, bold) = match row {
                ChartRow::Label(text) | ChartRow::Title(text) | ChartRow::Info(text) => {
                    (text.as_str(), label, true)
                }
                ChartRow::Chords(text) => (text.as_str(), chord, true),
                ChartRow::Lyric(text) => (text.as_str(), lyric, false),
                ChartRow::Gap => ("", lyric, false),
            };
            let color = if *is_next { dim(color) } else { color };
            let font = if bold && !matches!(row, ChartRow::Chords(_)) {
                egui::FontId::new(size * scale * 0.8, egui::FontFamily::Name("bold".into()))
            } else {
                egui::FontId::monospace(size * scale)
            };
            let mut format = egui::TextFormat::simple(font, color);
            if matches!(row, ChartRow::Gap) {
                format.font_id = egui::FontId::monospace(size * 0.35);
            }
            let newline = if index + 1 < rows.len() { "\n" } else { "" };
            job.append(&format!("{text}{newline}"), 0.0, format);
        }
        job.wrap.max_width = f32::INFINITY;
        let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
        if (galley.size().y <= rect.height() && galley.size().x <= rect.width()) || size <= 6.0 {
            break galley;
        }
        size *= 0.92;
    };
    ui.painter()
        .with_clip_rect(rect.expand(2.0))
        .galley(rect.left_top(), galley, lyric);
}

#[cfg(test)]
mod tests {
    use super::*;
    use canticle_model::chords::line_from_chordpro;

    #[test]
    fn explorer_select_quotes_only_the_path() {
        let arg = explorer_select_arg(Path::new(
            r"C:\Users\Jane Doe\Downloads\Holy, Holy.chordpro",
        ));
        assert_eq!(
            arg.to_string_lossy(),
            r#"/select,"C:\Users\Jane Doe\Downloads\Holy, Holy.chordpro""#
        );
    }

    fn section(label: &str, lines: &[&str]) -> SheetSection {
        SheetSection {
            label: label.into(),
            lines: lines
                .iter()
                .map(|line| line_from_chordpro(line, ""))
                .collect(),
            repeat: false,
        }
    }

    fn sheet() -> SongSheet {
        SongSheet {
            title: "Holy, Holy, Holy".into(),
            artist: None,
            key: Some("D".into()),
            ccli: None,
            copyright: None,
            view: ChordView::default(),
            sections: vec![section("Verse 1", &["[D]Holy, holy, [Bm]holy"])],
        }
    }

    #[test]
    fn downloads_folder_is_inside_home_and_missing_home_is_an_error() {
        let home = PathBuf::from("home").join("singer");
        assert_eq!(
            downloads_in(Some(home.clone())).unwrap(),
            home.join("Downloads")
        );
        assert!(downloads_in(None).is_err());
    }

    #[test]
    fn saved_message_says_when_the_file_could_not_be_opened() {
        let mut saved = Saved {
            path: PathBuf::from("Downloads").join("Holy chords.pdf"),
            open_error: None,
        };
        assert_eq!(saved.message(), "Saved Holy chords.pdf to Downloads.");
        saved.open_error = Some("not found".into());
        assert!(saved.message().contains("could not open it (not found)"));
    }

    #[test]
    fn stage_rows_put_chords_above_lyrics_and_mark_the_next_section() {
        let rows = stage_rows(
            &section("Verse 1", &["A[G]mazing [C]grace"]),
            Some(&section("Chorus", &["My [C]chains are gone"])),
            Some("Key: G"),
        );
        assert_eq!(
            rows,
            [
                (ChartRow::Label("Verse 1   Key: G".into()), false),
                (ChartRow::Chords(" G      C".into()), false),
                (ChartRow::Lyric("Amazing grace".into()), false),
                (ChartRow::Gap, true),
                (ChartRow::Label("Next: Chorus".into()), true),
                (ChartRow::Chords("   C".into()), true),
                (ChartRow::Lyric("My chains are gone".into()), true),
            ]
        );
        let unlabelled = stage_rows(&section("", &["Amen"]), None, None);
        assert_eq!(unlabelled, [(ChartRow::Lyric("Amen".into()), false)]);
    }

    #[test]
    fn service_chordpro_joins_songs_with_new_song_markers() {
        let text = String::from_utf8(export_bytes(
            &[sheet(), sheet()],
            "Service",
            Export::ChordPro,
        ))
        .unwrap();
        assert_eq!(text.matches("{title: Holy, Holy, Holy}").count(), 2);
        assert!(text.contains("\n{new_song}\n"));
        assert!(text.contains("[D]Holy, holy, [Bm]holy"));
        assert!(export_bytes(&[sheet()], "Song", Export::Pdf).starts_with(b"%PDF-"));
    }

    #[test]
    fn file_names_are_safe_and_never_overwrite() {
        assert_eq!(
            file_stem("Amazing Grace / My Chains: Live"),
            "Amazing Grace - My Chains- Live"
        );
        assert_eq!(file_stem("  ..  "), "Chord Chart");
        let long = file_stem(&"പരിശുദ്ധൻ ".repeat(40));
        assert!(long.len() <= MAX_STEM_BYTES && long.len() > MAX_STEM_BYTES - 4);
        assert!(format!("{long} (999).chordpro").len() < 200);
        let dir = std::env::temp_dir().join(format!("canticle-chords-{}", std::process::id()));
        let first = save_new_file(&dir, "Song", "pdf", b"one").unwrap();
        let second = save_new_file(&dir, "Song", "pdf", b"two").unwrap();
        assert_ne!(first, second);
        assert!(second.ends_with("Song (2).pdf"));
        assert_eq!(std::fs::read(&first).unwrap(), b"one");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn has_chords_ignores_plain_lyrics() {
        assert!(has_chords(&sheet()));
        let mut plain = sheet();
        plain.sections = vec![section("Verse 1", &["Holy, holy, holy"])];
        assert!(!has_chords(&plain));
    }
}

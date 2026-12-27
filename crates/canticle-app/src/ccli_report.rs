use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use canticle_model::Show;
use eframe::egui;
use egui_extras::{Column, TableBuilder};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use time::{Date, OffsetDateTime};

use super::settings_window::{footnote, group, heading};
use super::{theme, CanticleApp};

const SETTINGS_FILE: &str = "ccli_settings.json";
const USAGE_FILE: &str = "ccli_usage.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct CcliSettings {
    reporting_enabled: bool,
    license_number: Option<String>,
}

impl Default for CcliSettings {
    fn default() -> Self {
        Self {
            reporting_enabled: true,
            license_number: None,
        }
    }
}

/// One song shown on one day. Every field is optional on disk, so an entry missing one
/// (hand edited, or from another version) doesn't stop the whole log from loading.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Usage {
    date: String,
    title: String,
    ccli_number: Option<String>,
    authors: Option<String>,
    copyright: Option<String>,
    show_id: String,
}

impl Usage {
    fn for_show(
        date: String,
        show_id: &str,
        show: &Show,
        catalog_category: Option<&str>,
    ) -> Option<Self> {
        let ccli_number = nonblank(show.meta.ccli.as_deref());
        if ccli_number.is_none()
            && ![catalog_category, show.category.as_deref()]
                .into_iter()
                .flatten()
                .any(song_category)
        {
            return None;
        }
        Some(Self {
            date,
            title: nonblank(show.meta.title.as_deref()).unwrap_or_else(|| show.name.clone()),
            ccli_number,
            authors: nonblank(show.meta.author.as_deref())
                .or_else(|| nonblank(show.meta.artist.as_deref())),
            copyright: nonblank(show.meta.copyright.as_deref()),
            show_id: show_id.into(),
        })
    }
}

fn nonblank(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn song_category(category: &str) -> bool {
    // Source-named categories used by the song-library importers and Planning Center.
    if matches!(
        category,
        "ProPresenter" | "OpenLP" | "OpenSong" | "EasyWorship" | "FreeShow" | "Planning Center"
    ) {
        return true;
    }
    let category = category.to_ascii_lowercase();
    matches!(
        category.as_str(),
        "opensong" | "openlp" | "easyworship" | "songselect"
    ) || ["song", "worship", "hymn", "music"]
        .iter()
        .any(|word| category.contains(word))
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Period {
    #[default]
    ThisMonth,
    LastMonth,
    Custom,
}

#[derive(Default)]
pub(super) struct CcliReport {
    config_dir: Option<PathBuf>,
    settings: CcliSettings,
    // None means the existing log could not be read. Keep it intact in that case.
    usage: Option<Vec<Usage>>,
    usage_dirty: bool,
    settings_error: Option<String>,
    usage_error: Option<String>,
    export_message: Option<String>,
    period: Period,
    from: String,
    to: String,
}

fn load_json<T: Default + DeserializeOwned>(path: &Path) -> Result<T> {
    match fs::read(path) {
        Ok(data) => {
            serde_json::from_slice(&data).with_context(|| format!("Invalid {}", path.display()))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(error).with_context(|| format!("Could not read {}", path.display())),
    }
}

impl CcliReport {
    /// The church's CCLI license number, if entered.
    pub(super) fn license_number(&self) -> Option<&str> {
        self.settings
            .license_number
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
    }

    pub(super) fn load(config_dir: &Path) -> Self {
        let (settings, settings_error) = match load_json(&config_dir.join(SETTINGS_FILE)) {
            Ok(settings) => (settings, None),
            Err(error) => (CcliSettings::default(), Some(format!("{error:#}"))),
        };
        let (usage, usage_error) = match load_json(&config_dir.join(USAGE_FILE)) {
            Ok(usage) => (Some(usage), None),
            Err(error) => (None, Some(format!("{error:#}"))),
        };
        Self {
            config_dir: Some(config_dir.to_owned()),
            settings,
            settings_error,
            usage,
            usage_error,
            ..Default::default()
        }
    }

    pub(super) fn reload_persisted(&mut self, config_dir: &Path) {
        let loaded = Self::load(config_dir);
        self.config_dir = loaded.config_dir;
        self.settings = loaded.settings;
        self.usage = loaded.usage;
        self.settings_error = loaded.settings_error;
        self.usage_error = loaded.usage_error;
        self.usage_dirty = false;
    }

    fn save_settings(&mut self) {
        self.settings_error = self
            .config_dir
            .as_ref()
            .context("Could not open the Canticle configuration directory")
            .and_then(|dir| {
                canticle_store::save_json_keeping_unknown(&dir.join(SETTINGS_FILE), &self.settings)
            })
            .err()
            .map(|error| format!("Could not save CCLI settings. {error:#}"));
    }

    fn save_usage(&mut self) {
        if !self.usage_dirty {
            return;
        }
        let (Some(dir), Some(usage)) = (&self.config_dir, &self.usage) else {
            return;
        };
        match canticle_store::save_json_keeping_unknown(&dir.join(USAGE_FILE), usage) {
            Ok(()) => {
                self.usage_dirty = false;
                self.usage_error = None;
            }
            Err(error) => self.usage_error = Some(format!("Could not save song usage. {error:#}")),
        }
    }

    fn needs_usage(&self, date: &str, show_id: &str) -> bool {
        self.settings.reporting_enabled
            && self.usage.as_ref().is_some_and(|usage| {
                !usage
                    .iter()
                    .any(|entry| entry.date == date && entry.show_id == show_id)
            })
    }

    fn record(&mut self, entry: Usage) {
        if self.needs_usage(&entry.date, &entry.show_id) {
            if let Some(usage) = &mut self.usage {
                usage.push(entry);
                self.usage_dirty = true;
            }
        }
        self.save_usage();
    }
}

fn local_date() -> Date {
    let now = OffsetDateTime::now_utc();
    #[cfg(unix)]
    {
        let seconds = now.unix_timestamp() as libc::time_t;
        // SAFETY: localtime_r writes to the local tm and does not retain either pointer.
        let mut local = std::mem::MaybeUninit::<libc::tm>::uninit();
        if !unsafe { libc::localtime_r(&seconds, local.as_mut_ptr()) }.is_null() {
            // SAFETY: a non-null return indicates the tm was initialized.
            let local = unsafe { local.assume_init() };
            if let Ok(month) = time::Month::try_from((local.tm_mon + 1) as u8) {
                if let Ok(date) =
                    Date::from_calendar_date(local.tm_year + 1900, month, local.tm_mday as u8)
                {
                    return date;
                }
            }
        }
    }
    now.date()
}

fn parse_date(text: &str) -> Option<Date> {
    let text = text.trim();
    if text.len() != 10 {
        return None;
    }
    Date::parse(
        text,
        time::macros::format_description!("[year]-[month]-[day]"),
    )
    .ok()
}

fn date_range(period: Period, today: Date, from: &str, to: &str) -> Option<(Date, Date)> {
    let first = today.replace_day(1).ok()?;
    match period {
        Period::ThisMonth => Some((
            first,
            today.replace_day(today.month().length(today.year())).ok()?,
        )),
        Period::LastMonth => {
            let last = first.previous_day()?;
            Some((last.replace_day(1).ok()?, last))
        }
        Period::Custom => {
            let (from, to) = (parse_date(from)?, parse_date(to)?);
            (from <= to).then_some((from, to))
        }
    }
}

struct SongTotal<'a> {
    latest: &'a Usage,
    times_used: usize,
}

fn song_totals(usage: &[Usage], from: Date, to: Date) -> Vec<SongTotal<'_>> {
    let (from, to) = (from.to_string(), to.to_string());
    let mut totals = HashMap::new();
    for entry in usage
        .iter()
        .filter(|entry| from <= entry.date && entry.date <= to)
    {
        let key = (
            entry.ccli_number.as_deref(),
            entry
                .ccli_number
                .is_none()
                .then_some(entry.show_id.as_str()),
        );
        let total = totals.entry(key).or_insert(SongTotal {
            latest: entry,
            times_used: 0,
        });
        total.times_used += 1;
        if entry.date > total.latest.date {
            total.latest = entry;
        }
    }
    let mut totals: Vec<_> = totals.into_values().collect();
    totals.sort_by(|a, b| {
        b.latest
            .date
            .cmp(&a.latest.date)
            .then_with(|| a.latest.title.cmp(&b.latest.title))
            .then_with(|| a.latest.show_id.cmp(&b.latest.show_id))
    });
    totals
}

fn csv_field(field: &str) -> String {
    if field.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_owned()
    }
}

fn csv_report(songs: &[SongTotal<'_>]) -> String {
    let mut csv = String::from("Date,Title,Authors,CCLI Song Number,Times Used\r\n");
    for song in songs {
        let entry = song.latest;
        write!(
            csv,
            "{},{},{},{},{}\r\n",
            csv_field(&entry.date),
            csv_field(&entry.title),
            csv_field(entry.authors.as_deref().unwrap_or_default()),
            csv_field(entry.ccli_number.as_deref().unwrap_or_default()),
            song.times_used,
        )
        .expect("writing a CSV row to a String");
    }
    csv
}

fn export_csv(csv: &str, from: Date, to: Date) -> Result<PathBuf> {
    let downloads = canticle_store::paths::home_dir()
        .context("Could not find your Downloads folder")?
        .join("Downloads");
    fs::create_dir_all(&downloads)?;
    let name = format!("Canticle CCLI {from} to {to}");
    for suffix in 1.. {
        let name = if suffix == 1 {
            name.clone()
        } else {
            format!("{name} ({suffix})")
        };
        let path = downloads.join(format!("{name}.csv"));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                if let Err(error) = file
                    .write_all(csv.as_bytes())
                    .and_then(|()| file.sync_all())
                {
                    drop(file);
                    let _ = fs::remove_file(&path);
                    return Err(error)
                        .with_context(|| format!("Could not write {}", path.display()));
                }
                return Ok(path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(error).with_context(|| format!("Could not open {}", path.display()))
            }
        }
    }
    unreachable!("unbounded export filename suffix")
}

fn usage_table(ui: &mut egui::Ui, songs: &[SongTotal<'_>]) {
    TableBuilder::new(ui)
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::remainder().at_least(90.0))
        .column(Column::exact(106.0))
        .column(Column::exact(85.0))
        .column(Column::exact(69.0))
        .max_scroll_height(320.0)
        .header(32.0, |mut header| {
            for title in ["Song", "CCLI #", "Last used", "Times used"] {
                header.col(|ui| {
                    ui.strong(title);
                });
            }
        })
        .body(|body| {
            body.rows(32.0, songs.len(), |mut row| {
                let song = &songs[row.index()];
                let entry = song.latest;
                row.col(|ui| {
                    let title = ui.add(egui::Label::new(&entry.title).truncate());
                    if let Some(authors) = &entry.authors {
                        title.on_hover_text(format!("{}\n{authors}", entry.title));
                    }
                });
                row.col(|ui| {
                    if let Some(number) = &entry.ccli_number {
                        ui.label(number);
                    } else {
                        ui.weak("missing CCLI #");
                    }
                });
                row.col(|ui| {
                    ui.label(&entry.date);
                });
                row.col(|ui| {
                    ui.label(song.times_used.to_string());
                });
            });
        });
}

impl CanticleApp {
    pub(crate) fn ccli_record_presented(&mut self, show_id: &str) {
        if self.capture.is_some() || !self.ccli.settings.reporting_enabled || self.practice_active()
        {
            return;
        }
        let date = local_date().to_string();
        if !self.ccli.needs_usage(&date, show_id) {
            self.ccli.save_usage();
            return;
        }
        let Ok(paths) = &self.paths else { return };
        let Some(listing) = self.listings.iter().find(|listing| listing.id == show_id) else {
            return;
        };
        let Ok((_, show)) = canticle_store::load_show(&paths.shows_dir(), &listing.name) else {
            return;
        };
        if let Some(usage) = Usage::for_show(date, show_id, &show, listing.category.as_deref()) {
            self.ccli.record(usage);
        }
    }

    pub(super) fn ccli_settings_ui(&mut self, ui: &mut egui::Ui) {
        let state = &mut self.ccli;
        let mut license = state.settings.license_number.clone().unwrap_or_default();
        let mut settings_changed = false;
        heading(ui, "Licensing");
        group(ui, |form| {
            form.row("CCLI license number", |ui| {
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut license)
                            .hint_text("e.g. 1234567")
                            .desired_width(120.0),
                    )
                    .changed()
                {
                    state.settings.license_number = nonblank(Some(&license));
                    settings_changed = true;
                }
            });
            settings_changed |= form.toggle(
                "Record live song usage",
                &mut state.settings.reporting_enabled,
            );
        });
        if settings_changed {
            state.save_settings();
        }
        if let Some(message) = &state.settings_error {
            footnote(ui, message);
        }
        footnote(
            ui,
            "The license number is also shown in song credits (Settings › General).",
        );
        let refresh_credits = settings_changed;

        heading(ui, "Song Usage");
        let today = local_date();
        group(ui, |form| {
            form.row("Report period", |ui| {
                let current = state.period;
                egui::ComboBox::from_id_salt("ccli_report_period")
                    .selected_text(match current {
                        Period::ThisMonth => "This month",
                        Period::LastMonth => "Last month",
                        Period::Custom => "Custom",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut state.period, Period::ThisMonth, "This month");
                        ui.selectable_value(&mut state.period, Period::LastMonth, "Last month");
                        ui.selectable_value(&mut state.period, Period::Custom, "Custom");
                    });
                if state.period != current {
                    state.export_message = None;
                }
            });
            if state.period == Period::Custom {
                if state.from.is_empty() && state.to.is_empty() {
                    if let Some((start, _)) = date_range(Period::ThisMonth, today, "", "") {
                        state.from = start.to_string();
                        state.to = today.to_string();
                    }
                }
                for (label, value) in [("From", &mut state.from), ("To", &mut state.to)] {
                    form.row(label, |ui| {
                        if ui
                            .add(
                                egui::TextEdit::singleline(value)
                                    .hint_text("YYYY-MM-DD")
                                    .desired_width(120.0),
                            )
                            .changed()
                        {
                            state.export_message = None;
                        }
                    });
                }
            }
        });

        let range = date_range(state.period, today, &state.from, &state.to);
        let songs = range.map_or_else(Vec::new, |(from, to)| {
            song_totals(state.usage.as_deref().unwrap_or_default(), from, to)
        });
        ui.add_space(8.0);
        let mut export = false;
        group(ui, |form| {
            if range.is_none() {
                form.row("Enter a valid date range (YYYY-MM-DD).", |_| {});
            } else if state.usage.is_none() && state.usage_error.is_some() {
                form.row("Song usage is unavailable.", |_| {});
            } else if songs.is_empty() {
                form.row("No songs logged for this period.", |_| {});
            } else {
                form.custom(|ui| {
                    ui.vertical(|ui| usage_table(ui, &songs));
                });
            }
            form.custom(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    export = ui
                        .add_enabled(!songs.is_empty(), egui::Button::new("Export CSV…"))
                        .clicked();
                });
            });
        });
        if let (true, Some((from, to))) = (export, range) {
            let csv = csv_report(&songs);
            state.export_message = Some(match export_csv(&csv, from, to) {
                Ok(path) => format!("Saved {}", path.display()),
                Err(error) => format!("Could not export the CCLI report. {error:#}"),
            });
        }
        if let Some(message) = &state.usage_error {
            ui.colored_label(theme::SYS_RED, message);
        }
        if let Some(message) = &state.export_message {
            footnote(ui, message);
        }
        footnote(ui, "Submit this report at reporting.ccli.com.");
        if refresh_credits {
            self.refresh_copyright_overlays();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    fn usage(date: &str, show_id: &str) -> Usage {
        Usage {
            date: date.into(),
            title: "Amazing Grace".into(),
            ccli_number: Some("1234567".into()),
            authors: Some("John Newton".into()),
            copyright: Some("Public Domain".into()),
            show_id: show_id.into(),
        }
    }

    #[test]
    fn records_a_show_at_most_once_per_day_and_honors_reporting_switch() {
        let mut state = CcliReport {
            usage: Some(Vec::new()),
            ..Default::default()
        };
        state.record(usage("2026-12-01", "show-a"));
        state.record(usage("2026-12-01", "show-a"));
        state.record(usage("2026-12-01", "show-b"));
        state.record(usage("2026-12-02", "show-a"));
        state.settings.reporting_enabled = false;
        state.record(usage("2026-12-03", "show-a"));
        let usage = state.usage.unwrap();
        assert_eq!(usage.len(), 3);
        assert_eq!(usage[2].date, "2026-12-02");
    }

    #[test]
    fn report_filters_inclusive_periods_and_combines_shows_with_the_same_song_number() {
        let entries = [
            usage("2026-12-31", "show-a"),
            usage("2027-01-01", "show-a"),
            usage("2027-01-07", "show-b"),
            usage("2027-01-08", "show-b"),
        ];
        let today = date!(2027 - 01 - 08);
        assert_eq!(
            date_range(Period::ThisMonth, today, "", ""),
            Some((date!(2027 - 01 - 01), date!(2027 - 01 - 31)))
        );
        assert_eq!(
            date_range(Period::LastMonth, today, "", ""),
            Some((date!(2026 - 12 - 01), date!(2026 - 12 - 31)))
        );
        let (from, to) = date_range(Period::Custom, today, "2027-01-01", "2027-01-07").unwrap();
        let totals = song_totals(&entries, from, to);
        assert_eq!(totals.len(), 1);
        assert_eq!(totals[0].times_used, 2);
        assert_eq!(totals[0].latest.date, "2027-01-07");
        assert!(date_range(Period::Custom, today, "2027-02-29", "2027-03-01").is_none());
        assert!(date_range(Period::Custom, today, "2027-01-09", "2027-01-08").is_none());
    }

    #[test]
    fn csv_escapes_delimiters_quotes_and_newlines_and_keeps_missing_number_blank() {
        let mut entry = usage("2026-12-01", "show-a");
        entry.title = "Grace, \"Amazing\"".into();
        entry.authors = Some("John Newton\nTraditional".into());
        entry.ccli_number = None;
        assert_eq!(
            csv_report(&[SongTotal { latest: &entry, times_used: 2 }]),
            "Date,Title,Authors,CCLI Song Number,Times Used\r\n2026-12-01,\"Grace, \"\"Amazing\"\"\",\"John Newton\nTraditional\",,2\r\n",
        );
    }

    #[test]
    fn usage_log_keeps_unknown_keys_and_tolerates_missing_fields() {
        let dir = std::env::temp_dir().join(format!("canticle-ccli-{}", super::super::uid()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(USAGE_FILE);
        fs::write(
            &path,
            r#"[{"date": "2026-12-01", "title": "Old", "show_id": "show-old", "venue": "Hall"}]"#,
        )
        .unwrap();
        let mut state = CcliReport::load(&dir);
        assert!(state.usage_error.is_none());
        let loaded = state.usage.as_ref().unwrap();
        assert_eq!(loaded[0].show_id, "show-old");
        assert_eq!(loaded[0].ccli_number, None, "missing fields read as empty");
        state.record(usage("2026-12-02", "show-a"));
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let reloaded = CcliReport::load(&dir);
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(
            saved[0]["venue"], "Hall",
            "a key from a newer version survives a save"
        );
        assert_eq!(saved[1]["show_id"], "show-a");
        assert_eq!(reloaded.usage.unwrap().len(), 2);
    }

    #[test]
    fn json_round_trip_preserves_settings_and_usage() {
        let dir = std::env::temp_dir().join(format!("canticle-ccli-{}", super::super::uid()));
        let mut state = CcliReport::load(&dir);
        state.record(usage("2026-12-01", "show-a"));
        state.settings = CcliSettings {
            reporting_enabled: false,
            license_number: Some("0123456".into()),
        };
        state.save_settings();
        let reloaded = CcliReport::load(&dir);
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(reloaded.settings, state.settings);
        assert_eq!(reloaded.usage, state.usage);
        assert_eq!(reloaded.usage.unwrap().len(), 1);
        assert!(
            serde_json::from_str::<CcliSettings>("{}")
                .unwrap()
                .reporting_enabled
        );
    }

    #[test]
    fn importing_and_presenting_a_song_logs_audience_usage_only() {
        let dir =
            std::env::temp_dir().join(format!("canticle-ccli-output-{}", super::super::uid()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Amazing Grace.txt");
        fs::write(&path, "Amazing Grace\n\nVerse 1\nAmazing grace, how sweet the sound\nThat saved a wretch like me\nI once was lost, but now am found\n\nCCLI Song # 1234567\nJohn Newton\nPublic Domain").unwrap();
        let mut app = CanticleApp::with_config(Some(&dir), false);
        crate::library_import::import_show(app.paths.as_ref().unwrap(), &path).unwrap();
        app.refresh_listings().unwrap();
        assert_eq!(app.listings.len(), 1);
        app.select(0);
        app.goto_slide(1);
        assert!(!dir.join(USAGE_FILE).exists());

        app.add_output_window();
        app.outputs[0].look.slide = false;
        app.assign_output_source(0, Some(0));
        assert!(!dir.join(USAGE_FILE).exists());
        app.outputs[0].look.slide = true;
        app.goto_slide(0);
        app.add_output_window();
        app.assign_output_source(1, Some(0));
        let reloaded = CcliReport::load(&dir);
        fs::remove_dir_all(dir).unwrap();

        let usage = reloaded.usage.unwrap();
        assert_eq!(usage.len(), 1);
        assert_eq!(usage[0].show_id, app.listings[0].id);
        assert_eq!(usage[0].ccli_number.as_deref(), Some("1234567"));
        assert_eq!(usage[0].authors.as_deref(), Some("John Newton"));
        assert_eq!(usage[0].copyright.as_deref(), Some("Public Domain"));
    }
}

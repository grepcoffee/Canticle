//! Library backups in the app: a daily snapshot taken in the background at launch,
//! "Back Up Now", and restore from Settings › Backups. The snapshots themselves are
//! `canticle_store::backup`.
//!
//! Nothing here blocks or interrupts a service: backups run on a background thread,
//! results only update the Backups page, and restore is refused while anything is on
//! an output.

use super::{settings_window, theme, CanticleApp, SettingsTab};
use canticle_store::backup::{self, BackupInfo, BackupReason};
use eframe::egui;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

/// Take the daily snapshot when the newest one is older than this.
const DAILY: Duration = Duration::from_secs(20 * 60 * 60);
/// How often a long-running app checks whether the daily snapshot is due.
const DAILY_CHECK_EVERY: Duration = Duration::from_secs(60 * 60);

/// Background work writing the library (a library import). A restore waits for it.
static LIBRARY_WRITERS: AtomicUsize = AtomicUsize::new(0);

/// Held while background work writes the library; a restore won't start meanwhile.
pub(super) struct LibraryWriter(());

impl LibraryWriter {
    pub(super) fn start() -> Self {
        LIBRARY_WRITERS.fetch_add(1, Ordering::SeqCst);
        Self(())
    }
}

impl Drop for LibraryWriter {
    fn drop(&mut self) {
        LIBRARY_WRITERS.fetch_sub(1, Ordering::SeqCst);
    }
}

enum OneKind {
    Song,
    Plan,
}

enum JobDone {
    Backup(anyhow::Result<BackupInfo>),
    Restore {
        chosen: u64,
        result: anyhow::Result<BackupInfo>,
    },
    RestoreOne {
        kind: OneKind,
        result: anyhow::Result<String>,
    },
}

#[derive(Default)]
pub(super) struct Backups {
    job: Option<mpsc::Receiver<JobDone>>,
    /// A restore is running: the window is covered until it finishes.
    restoring: bool,
    /// Snapshots on disk, newest first (refreshed after each job and when the page opens).
    list: Option<Vec<BackupInfo>>,
    /// Last outcome, shown on the Backups page.
    status: Option<(bool, String)>,
    /// Show the running backup's outcome as a library notice (Presenter has no
    /// Backups page).
    notify_when_done: bool,
    /// The snapshot awaiting full-library "Restore" confirmation.
    confirm: Option<BackupInfo>,
    /// Pick one song from this snapshot.
    pick_show: Option<BackupInfo>,
    /// Songs in `pick_show` (`file stem`, title), loaded when the picker opens.
    pick_list: Option<Vec<(String, String)>>,
    /// Confirm restoring one song: snapshot, file stem, title.
    confirm_one: Option<(BackupInfo, String, String)>,
    /// Pick one plan from this snapshot.
    pick_plan: Option<BackupInfo>,
    /// Plans in `pick_plan` (`id`, name).
    pick_plan_list: Option<Vec<(String, String)>>,
    /// Confirm restoring one plan: snapshot, id, name.
    confirm_one_plan: Option<(BackupInfo, String, String)>,
    last_daily_check: Option<std::time::Instant>,
}

fn when(ms: u64) -> String {
    let utc = time::OffsetDateTime::from_unix_timestamp((ms / 1000) as i64)
        .unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    let local = time::UtcOffset::current_local_offset()
        .map(|o| utc.to_offset(o))
        .unwrap_or(utc);
    let format = time::macros::format_description!("[weekday repr:short] [day padding:none] [month repr:short] [year], [hour repr:12 padding:none]:[minute] [period]");
    local.format(&format).unwrap_or_default()
}

fn size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / 1024.0 / 1024.0)
    } else {
        format!("{} KB", bytes.div_ceil(1024))
    }
}

impl CanticleApp {
    /// Anything on an output (a slide or a background): restore waits until it's clear.
    pub(super) fn anything_live(&self) -> bool {
        self.outputs
            .iter()
            .any(|o| o.slide_index.is_some() || o.background_path.is_some())
    }

    /// Per frame: start the daily snapshot once at launch and collect finished jobs.
    /// A restore is swapping the library: the window takes no input and does not close.
    pub(super) fn restore_running(&self) -> bool {
        self.backups.restoring
    }

    #[cfg(test)]
    pub(super) fn set_restoring_for_test(&mut self, restoring: bool) {
        self.backups.restoring = restoring;
    }

    /// Capture-only: show the Restoring… modal.
    pub(super) fn force_restoring_for_capture(&mut self) {
        self.backups.restoring = true;
    }

    pub(super) fn backups_tick(&mut self, ctx: &egui::Context) {
        if self.backups.restoring {
            egui::Modal::new(egui::Id::unique("restoring_backup")).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Restoring…");
                });
            });
        }
        if self.capture.is_some() {
            return;
        }
        let check_due = self
            .backups
            .last_daily_check
            .is_none_or(|at| at.elapsed() >= DAILY_CHECK_EVERY);
        if check_due && self.backups.job.is_none() {
            self.backups.last_daily_check = Some(std::time::Instant::now());
            let due = self
                .paths
                .as_ref()
                .is_ok_and(|paths| backup::newest_backup_age(paths).is_none_or(|age| age >= DAILY));
            if due {
                self.start_backup(ctx, BackupReason::Daily);
            }
        }
        self.poll_backup_job(false);
    }

    /// Collect a finished backup or restore (`wait`: block until it finishes).
    fn poll_backup_job(&mut self, wait: bool) {
        let Some(rx) = &self.backups.job else { return };
        let done = if wait {
            rx.recv().ok()
        } else {
            rx.try_recv().ok()
        };
        let Some(done) = done else {
            if wait {
                self.backups.job = None;
                self.backups.restoring = false;
            }
            return;
        };
        self.backups.job = None;
        // The page reloads this on the next draw, including a snapshot this job just took.
        self.backups.list = None;
        match done {
            JobDone::Backup(result) => {
                let status = match result {
                    Ok(info) if info.skipped.is_empty() => (
                        true,
                        format!("Backed up {} songs and {} plans.", info.shows, info.plans),
                    ),
                    Ok(info) => (
                        false,
                        format!(
                            "Backed up {} songs and {} plans, but {} files could not be read: {}",
                            info.shows,
                            info.plans,
                            info.skipped.len(),
                            info.skipped.join("; ")
                        ),
                    ),
                    Err(error) => (false, format!("The backup did not finish: {error:#}")),
                };
                if std::mem::take(&mut self.backups.notify_when_done) {
                    let (ok, text) = &status;
                    self.library_message = Some(if *ok {
                        crate::notice::LibraryNotice::ok(text.clone())
                    } else {
                        crate::notice::LibraryNotice::warn(text.clone())
                    });
                }
                self.backups.status = Some(status);
            }
            JobDone::Restore { chosen, result } => {
                self.backups.restoring = false;
                self.finish_restore(chosen, result);
            }
            JobDone::RestoreOne { kind, result } => {
                self.backups.restoring = false;
                self.finish_restore_one(kind, result);
            }
        }
    }

    pub(super) fn start_backup(&mut self, ctx: &egui::Context, reason: BackupReason) {
        if self.backups.job.is_some() {
            return;
        }
        let Ok(paths) = self.paths.as_ref().cloned() else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("library-backup".into())
            .spawn(move || {
                let _ = tx.send(JobDone::Backup(backup::create_backup(&paths, reason)));
                ctx.request_repaint();
            });
        match spawned {
            Ok(_) => {
                self.backups.status = None;
                self.backups.job = Some(rx);
            }
            Err(error) => {
                self.backups.status = Some((false, format!("Could not start the backup: {error}")))
            }
        }
    }

    pub(super) fn show_backups_in_finder(&mut self) {
        let Ok(paths) = &self.paths else { return };
        let root = backup::backup_root(paths);
        let _ = std::fs::create_dir_all(&root);
        let _ = super::open_command().arg(&root).spawn();
    }

    /// Why a restore can't run right now, if it can't.
    pub(super) fn restore_blocker(&self) -> Option<&'static str> {
        if !self.library_editing_allowed() {
            Some("Library changes are off in Presenter. Switch to Setup to restore a backup.")
        } else if self.anything_live() {
            Some("Clear all outputs first: a restore can't run while something is on screen.")
        } else if self.backups.job.is_some() {
            Some("Wait for the backup or restore to finish.")
        } else if LIBRARY_WRITERS.load(Ordering::SeqCst) > 0 || self.file_imports.active() {
            Some("Wait for the import in progress to finish.")
        } else if self
            .pco_updates
            .values()
            .any(|s| *s == super::PcoPlanStatus::Checking)
        {
            Some("Wait for Planning Center to finish updating.")
        } else {
            None
        }
    }

    /// Start restoring `chosen` on a background thread; the window is covered until it
    /// finishes and the library reloads.
    pub(super) fn restore_backup(&mut self, ctx: Option<&egui::Context>, chosen: &BackupInfo) {
        if let Some(blocker) = self.restore_blocker() {
            self.backups.status = Some((false, blocker.into()));
            return;
        }
        if !self.flush_editor_or_set_aside(false) {
            return;
        }
        let Ok(paths) = self.paths.as_ref().cloned() else {
            return;
        };
        self.editbox = None;
        self.edit_mode = false;
        let (tx, rx) = mpsc::channel();
        let (path, created, ctx) = (chosen.path.clone(), chosen.created, ctx.cloned());
        let spawned = std::thread::Builder::new()
            .name("library-restore".into())
            .spawn(move || {
                let _ = tx.send(JobDone::Restore {
                    chosen: created,
                    result: backup::restore_backup(&paths, &path),
                });
                if let Some(ctx) = ctx {
                    ctx.request_repaint();
                }
            });
        match spawned {
            Ok(_) => {
                self.backups.status = None;
                self.backups.job = Some(rx);
                self.backups.restoring = true;
            }
            Err(error) => {
                self.backups.status = Some((false, format!("Could not start the restore: {error}")))
            }
        }
    }

    fn finish_restore(&mut self, chosen: u64, result: anyhow::Result<BackupInfo>) {
        match result {
            Ok(before) => {
                self.editbox = None;
                self.edit_mode = false;
                self.selected = None;
                self.current_cursor = None;
                self.selected_plan = None;
                self.selected_plan_entry = None;
                self.plan_show_cache.clear();
                let reload = self.initialize_library();
                self.backups.status = Some(match reload {
                    Ok(()) => (true, format!("Restored the backup from {}. The library as it was just before is saved as \"{}\".", when(chosen), before.reason.label())),
                    Err(error) => (false, format!("Restored the backup from {}, but the library did not reload ({error:#}). Quit and reopen Canticle.", when(chosen))),
                });
            }
            Err(error) => {
                self.backups.status = Some((false, format!("Nothing was restored: {error:#}")))
            }
        }
    }

    /// Restore one song from `chosen` (file stem in that snapshot's Shows folder).
    fn restore_one_show(
        &mut self,
        ctx: Option<&egui::Context>,
        chosen: &BackupInfo,
        file_stem: &str,
    ) {
        if let Some(blocker) = self.restore_blocker() {
            self.backups.status = Some((false, blocker.into()));
            return;
        }
        if !self.flush_editor_or_set_aside(false) {
            return;
        }
        let Ok(paths) = self.paths.as_ref().cloned() else {
            return;
        };
        self.editbox = None;
        self.edit_mode = false;
        let (tx, rx) = mpsc::channel();
        let (path, stem, ctx) = (chosen.path.clone(), file_stem.to_owned(), ctx.cloned());
        let spawned = std::thread::Builder::new()
            .name("library-restore-one".into())
            .spawn(move || {
                let _ = tx.send(JobDone::RestoreOne {
                    kind: OneKind::Song,
                    result: backup::restore_one_show(&paths, &path, &stem),
                });
                if let Some(ctx) = ctx {
                    ctx.request_repaint();
                }
            });
        match spawned {
            Ok(_) => {
                self.backups.status = None;
                self.backups.job = Some(rx);
                self.backups.restoring = true;
            }
            Err(error) => {
                self.backups.status = Some((false, format!("Could not start the restore: {error}")))
            }
        }
    }

    fn restore_one_plan(
        &mut self,
        ctx: Option<&egui::Context>,
        chosen: &BackupInfo,
        plan_id: &str,
    ) {
        if let Some(blocker) = self.restore_blocker() {
            self.backups.status = Some((false, blocker.into()));
            return;
        }
        if !self.flush_editor_or_set_aside(false) {
            return;
        }
        let Ok(paths) = self.paths.as_ref().cloned() else {
            return;
        };
        self.editbox = None;
        self.edit_mode = false;
        let (tx, rx) = mpsc::channel();
        let (path, id, ctx) = (chosen.path.clone(), plan_id.to_owned(), ctx.cloned());
        let spawned = std::thread::Builder::new()
            .name("library-restore-one-plan".into())
            .spawn(move || {
                let _ = tx.send(JobDone::RestoreOne {
                    kind: OneKind::Plan,
                    result: backup::restore_one_plan(&paths, &path, &id),
                });
                if let Some(ctx) = ctx {
                    ctx.request_repaint();
                }
            });
        match spawned {
            Ok(_) => {
                self.backups.status = None;
                self.backups.job = Some(rx);
                self.backups.restoring = true;
            }
            Err(error) => {
                self.backups.status = Some((false, format!("Could not start the restore: {error}")))
            }
        }
    }

    fn finish_restore_one(&mut self, kind: OneKind, result: anyhow::Result<String>) {
        match result {
            Ok(name) => {
                self.plan_show_cache.clear();
                let reload = match kind {
                    OneKind::Song => self.refresh_listings(),
                    OneKind::Plan => {
                        let Ok(paths) = self.paths.as_ref() else {
                            self.backups.status = Some((false, format!("Restored \"{name}\", but the library folder could not be found.")));
                            return;
                        };
                        match canticle_store::load_projects(paths) {
                            Ok(projects) => {
                                self.projects = Some(projects);
                                Ok(())
                            }
                            Err(error) => Err(error),
                        }
                    }
                };
                let what = match kind {
                    OneKind::Song => "song",
                    OneKind::Plan => "plan",
                };
                self.backups.status = Some(match reload {
                    Ok(()) => (true, format!("Restored {what} \"{name}\". The library as it was just before is saved as \"{}\".", BackupReason::BeforeRestore.label())),
                    Err(error) => (false, format!("Restored {what} \"{name}\", but the library did not refresh ({error:#}). Quit and reopen Canticle.")),
                });
            }
            Err(error) => {
                self.backups.status = Some((false, format!("Nothing was restored: {error:#}")))
            }
        }
    }

    /// Settings › Backups.
    pub(super) fn backups_settings_page(&mut self, ui: &mut egui::Ui) {
        let Ok(paths) = self.paths.as_ref().cloned() else {
            ui.label("The library folder could not be found.");
            return;
        };
        if self.backups.list.is_none() && self.backups.job.is_none() {
            self.backups.list = Some(backup::list_backups(&paths));
        }
        let list = self.backups.list.clone().unwrap_or_default();

        ui.label(egui::RichText::new("Canticle backs up your songs, plans and setup once a day, and before a Planning Center update, an import or a restore. Media, audio and Bibles aren't included.").color(theme::TEXT_SECONDARY));
        ui.add_space(10.0);
        let working = self.backups.job.is_some();
        settings_window::group(ui, |form| {
            form.row("Back up now", |ui| {
                let label = if self.backups.restoring {
                    "Restoring…"
                } else if working {
                    "Backing up…"
                } else {
                    "Back Up Now"
                };
                if ui.add_enabled(!working, egui::Button::new(label)).clicked() {
                    self.start_backup(ui.ctx(), BackupReason::Manual);
                }
            });
            form.row("Backups folder", |ui| {
                if ui.button(super::SHOW_IN_FILE_MANAGER).clicked() {
                    self.show_backups_in_finder();
                }
            });
            form.row("Kept", |ui| {
                ui.label(
                    egui::RichText::new(
                        "7 days, 4 weeks, and the last 5 of each kind taken before an operation",
                    )
                    .color(theme::TEXT_SECONDARY),
                );
            });
        });
        if let Some((ok, status)) = &self.backups.status {
            ui.add_space(8.0);
            ui.colored_label(
                if *ok {
                    theme::SYS_GREEN
                } else {
                    theme::SYS_RED
                },
                status,
            );
        }

        ui.add_space(14.0);
        ui.label(egui::RichText::new("Restore").strong());
        ui.add_space(4.0);
        if list.is_empty() {
            let empty = if self.backups.restoring {
                "Restoring…"
            } else if working {
                "The first backup is being made…"
            } else {
                "No backups yet."
            };
            ui.label(egui::RichText::new(empty).color(theme::TEXT_SECONDARY));
            return;
        }
        let blocker = self.restore_blocker();
        let mut restore = None;
        let mut pick = None;
        let mut pick_plan = None;
        egui::ScrollArea::vertical()
            .id_salt("backups_list")
            .max_height(320.0)
            .show(ui, |ui| {
                settings_window::group(ui, |form| {
                    for info in &list {
                        form.custom(|ui| {
                            ui.vertical(|ui| {
                                ui.add_space(3.0);
                                ui.label(
                                    egui::RichText::new(when(info.created))
                                        .size(13.0)
                                        .color(theme::TEXT_PRIMARY),
                                );
                                let mut detail = format!(
                                    "{} · {} songs · {} plans · {}",
                                    info.reason.label(),
                                    info.shows,
                                    info.plans,
                                    size(info.bytes)
                                );
                                if !info.skipped.is_empty() {
                                    detail.push_str(&format!(
                                        " · {} files missing",
                                        info.skipped.len()
                                    ));
                                }
                                ui.label(
                                    egui::RichText::new(detail)
                                        .small()
                                        .color(theme::TEXT_SECONDARY),
                                );
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let plan = ui.add_enabled(
                                        blocker.is_none() && info.plans > 0,
                                        egui::Button::new("One plan…"),
                                    );
                                    let plan = match blocker {
                                        Some(why) => plan.on_disabled_hover_text(why),
                                        None if info.plans == 0 => {
                                            plan.on_disabled_hover_text("This backup has no plans.")
                                        }
                                        None => plan,
                                    };
                                    if plan.clicked() {
                                        pick_plan = Some(info.clone());
                                    }
                                    let one = ui.add_enabled(
                                        blocker.is_none() && info.shows > 0,
                                        egui::Button::new("One song…"),
                                    );
                                    let one = match blocker {
                                        Some(why) => one.on_disabled_hover_text(why),
                                        None if info.shows == 0 => {
                                            one.on_disabled_hover_text("This backup has no songs.")
                                        }
                                        None => one,
                                    };
                                    if one.clicked() {
                                        pick = Some(info.clone());
                                    }
                                    let button = ui.add_enabled(
                                        blocker.is_none(),
                                        egui::Button::new("Restore…"),
                                    );
                                    let button = match blocker {
                                        Some(why) => button.on_disabled_hover_text(why),
                                        None => button,
                                    };
                                    if button.clicked() {
                                        restore = Some(info.clone());
                                    }
                                },
                            );
                        });
                    }
                });
            });
        if let Some(why) = blocker {
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(why)
                    .small()
                    .color(theme::TEXT_SECONDARY),
            );
        }
        if restore.is_some() {
            self.backups.confirm = restore;
        }
        if let Some(info) = pick {
            self.backups.pick_list = Some(backup::list_shows_in_backup(&info.path));
            self.backups.pick_show = Some(info);
            self.backups.confirm_one = None;
            self.backups.pick_plan = None;
            self.backups.confirm_one_plan = None;
        }
        if let Some(info) = pick_plan {
            self.backups.pick_plan_list = Some(backup::list_plans_in_backup(&info.path));
            self.backups.pick_plan = Some(info);
            self.backups.confirm_one_plan = None;
            self.backups.pick_show = None;
            self.backups.confirm_one = None;
        }

        if let Some(chosen) = self.backups.confirm.clone() {
            let mut open = true;
            let mut decided = None;
            egui::Window::new("Restore this backup?").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).open(&mut open).show(ui.ctx(), |ui| {
                ui.label(format!("Your songs, plans and setup go back to how they were on {}.", when(chosen.created)));
                ui.label("Changes made since then are kept in a new backup taken first, so you can undo this by restoring that one.");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() { decided = Some(false); }
                    if ui.add_enabled(self.restore_blocker().is_none(), egui::Button::new("Restore")).clicked() { decided = Some(true); }
                });
            });
            if !open || decided == Some(false) {
                self.backups.confirm = None;
            }
            if decided == Some(true) {
                self.backups.confirm = None;
                self.restore_backup(Some(ui.ctx()), &chosen);
            }
        }

        if let Some(chosen) = self.backups.pick_show.clone() {
            let songs = self.backups.pick_list.clone().unwrap_or_default();
            let mut open = true;
            let mut selected = None;
            let mut cancel = false;
            egui::Window::new(format!("Restore one song — {}", when(chosen.created)))
                .collapsible(false)
                .resizable(true)
                .default_width(360.0)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .show(ui.ctx(), |ui| {
                    ui.label(egui::RichText::new("Only that song is put back. Plans and other songs stay as they are. A backup is taken first.").color(theme::TEXT_SECONDARY));
                    ui.add_space(8.0);
                    if songs.is_empty() {
                        ui.label("This backup has no songs.");
                    } else {
                        egui::ScrollArea::vertical().id_salt("backup_one_song").max_height(280.0).show(ui, |ui| {
                            for (stem, title) in &songs {
                                let label = if title == stem { title.clone() } else { format!("{title}  ({stem})") };
                                if ui.add_enabled(self.restore_blocker().is_none(), egui::Button::new(label).frame(false)).clicked() {
                                    selected = Some((stem.clone(), title.clone()));
                                }
                            }
                        });
                    }
                    ui.add_space(8.0);
                    if ui.button("Cancel").clicked() { cancel = true; }
                });
            if !open || cancel {
                self.backups.pick_show = None;
                self.backups.pick_list = None;
            }
            if let Some((stem, title)) = selected {
                self.backups.pick_show = None;
                self.backups.pick_list = None;
                self.backups.confirm_one = Some((chosen, stem, title));
            }
        }

        if let Some((chosen, stem, title)) = self.backups.confirm_one.clone() {
            let mut open = true;
            let mut decided = None;
            egui::Window::new("Restore this song?")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .show(ui.ctx(), |ui| {
                    ui.label(format!("Put \"{title}\" back from the backup on {}.", when(chosen.created)));
                    ui.label("If that song is already in the library, it is overwritten. A backup of the library as it is now is taken first.");
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() { decided = Some(false); }
                        if ui.add_enabled(self.restore_blocker().is_none(), egui::Button::new("Restore song")).clicked() {
                            decided = Some(true);
                        }
                    });
                });
            if !open || decided == Some(false) {
                self.backups.confirm_one = None;
            }
            if decided == Some(true) {
                self.backups.confirm_one = None;
                self.restore_one_show(Some(ui.ctx()), &chosen, &stem);
            }
        }

        if let Some(chosen) = self.backups.pick_plan.clone() {
            let plans = self.backups.pick_plan_list.clone().unwrap_or_default();
            let mut open = true;
            let mut selected = None;
            let mut cancel = false;
            egui::Window::new(format!("Restore one plan — {}", when(chosen.created)))
                .collapsible(false)
                .resizable(true)
                .default_width(360.0)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .show(ui.ctx(), |ui| {
                    ui.label(egui::RichText::new("Only that plan is put back. Songs and other plans stay as they are. A backup is taken first.").color(theme::TEXT_SECONDARY));
                    ui.add_space(8.0);
                    if plans.is_empty() {
                        ui.label("This backup has no plans.");
                    } else {
                        egui::ScrollArea::vertical().id_salt("backup_one_plan").max_height(280.0).show(ui, |ui| {
                            for (id, name) in &plans {
                                if ui.add_enabled(self.restore_blocker().is_none(), egui::Button::new(name.clone()).frame(false)).clicked() {
                                    selected = Some((id.clone(), name.clone()));
                                }
                            }
                        });
                    }
                    ui.add_space(8.0);
                    if ui.button("Cancel").clicked() { cancel = true; }
                });
            if !open || cancel {
                self.backups.pick_plan = None;
                self.backups.pick_plan_list = None;
            }
            if let Some((id, name)) = selected {
                self.backups.pick_plan = None;
                self.backups.pick_plan_list = None;
                self.backups.confirm_one_plan = Some((chosen, id, name));
            }
        }

        if let Some((chosen, id, name)) = self.backups.confirm_one_plan.clone() {
            let mut open = true;
            let mut decided = None;
            egui::Window::new("Restore this plan?")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .show(ui.ctx(), |ui| {
                    ui.label(format!("Put \"{name}\" back from the backup on {}.", when(chosen.created)));
                    ui.label("If that plan is already in the library, it is overwritten. A backup of the library as it is now is taken first.");
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() { decided = Some(false); }
                        if ui.add_enabled(self.restore_blocker().is_none(), egui::Button::new("Restore plan")).clicked() {
                            decided = Some(true);
                        }
                    });
                });
            if !open || decided == Some(false) {
                self.backups.confirm_one_plan = None;
            }
            if decided == Some(true) {
                self.backups.confirm_one_plan = None;
                self.restore_one_plan(Some(ui.ctx()), &chosen, &id);
            }
        }
    }

    /// File > Back Up Now: start a backup and show the Backups page, or in Presenter
    /// (no Settings) report progress and the outcome as a library notice.
    pub(super) fn back_up_now(&mut self, ctx: &egui::Context) {
        self.start_backup(ctx, BackupReason::Manual);
        if self.shows(super::app_mode::Panel::Settings) {
            self.open_backups_settings();
            return;
        }
        if self.backups.job.is_some() {
            self.backups.notify_when_done = true;
            self.library_message =
                Some(crate::notice::LibraryNotice::ok("Backing up the library…"));
        } else if let Some((_, text)) = &self.backups.status {
            self.library_message = Some(crate::notice::LibraryNotice::warn(text.clone()));
        }
    }

    pub(super) fn open_backups_settings(&mut self) {
        self.backups.list = None;
        self.open_settings(SettingsTab::Backups);
    }
}

/// Take a "before an operation" snapshot on the calling (background) thread. The error
/// explains that the operation did not run.
pub(super) fn backup_before(
    paths: &canticle_store::DataPaths,
    reason: BackupReason,
    what: &str,
) -> anyhow::Result<()> {
    backup::create_backup(paths, reason).map(drop).map_err(|e| {
        anyhow::anyhow!("Couldn't back up the library first, so the {what} did not run: {e:#}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library_actions;
    use canticle_store::DataPaths;

    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn app() -> (Scratch, DataPaths, CanticleApp) {
        let root = std::env::temp_dir().join(format!(
            "canticle-app-backups-{}-{}",
            std::process::id(),
            super::super::uid()
        ));
        let paths = DataPaths {
            config_dir: root.clone(),
            data_dir: root.clone(),
        };
        library_actions::initialize(&paths).unwrap();
        let app = CanticleApp::with_config(Some(&paths.config_dir), false);
        (Scratch(root), paths, app)
    }

    #[test]
    fn restore_brings_back_a_deleted_song_and_reloads_the_library() {
        let (_s, paths, mut app) = app();
        let (id, name) = library_actions::create_show(&paths, "Holy Holy Holy").unwrap();
        app.refresh_listings().unwrap();
        let snapshot = backup::create_backup(&paths, BackupReason::Manual).unwrap();
        assert_eq!(snapshot.shows, 1);

        std::fs::remove_file(paths.shows_dir().join(format!("{name}.show"))).unwrap();
        app.restore_backup(None, &snapshot);
        app.poll_backup_job(true);
        assert!(
            app.backups.status.as_ref().is_some_and(|(ok, _)| *ok),
            "{:?}",
            app.backups.status
        );
        assert!(
            app.listing_index_for_show_id(&id).is_some(),
            "the restored song is listed again"
        );
        assert!(paths.shows_dir().join(format!("{name}.show")).exists());
        let reasons: Vec<_> = backup::list_backups(&paths)
            .iter()
            .map(|b| b.reason)
            .collect();
        assert!(reasons.contains(&BackupReason::BeforeRestore));
    }

    #[test]
    fn one_plan_restore_clears_stale_copy_disables_another_start_and_refreshes_the_list() {
        let (_s, paths, mut app) = app();
        library_actions::initialize(&paths).unwrap();
        let mut projects = canticle_store::load_projects(&paths).unwrap();
        projects.projects.insert(
            "gone".into(),
            canticle_model::Project {
                id: Some("gone".into()),
                deleted: None,
                name: "Easter Sunday".into(),
                notes: None,
                created: 1,
                modified: None,
                used: None,
                parent: "default".into(),
                shows: vec![],
                timeline: None,
                archived: None,
                sections_collapsed: None,
                sections_locked: None,
                source_path: None,
                origin: None,
                extra: Default::default(),
            },
        );
        canticle_store::save_projects(&paths.config_dir, &projects).unwrap();
        let snapshot = backup::create_backup(&paths, BackupReason::Manual).unwrap();
        app.backups.status = Some((false, "The last restore failed.".into()));
        app.backups.list = Some(backup::list_backups(&paths));
        let listed = app.backups.list.as_ref().map(Vec::len);

        app.restore_one_plan(None, &snapshot, "gone");
        assert!(app.backups.job.is_some() && app.backups.restoring);
        assert!(
            app.backups.status.is_none(),
            "stale success/error copy is cleared while the job runs"
        );
        assert_eq!(
            app.backups.list.as_ref().map(Vec::len),
            listed,
            "the list stays until the job finishes"
        );
        assert!(
            app.restore_blocker()
                .is_some_and(|why| why.contains("Wait")),
            "another restore stays disabled"
        );

        app.poll_backup_job(true);
        assert!(app.backups.job.is_none());
        assert!(
            app.backups.list.is_none(),
            "a finished job asks the page to reload the snapshot list"
        );
        assert!(
            app.backups
                .status
                .as_ref()
                .is_some_and(|(ok, message)| *ok && message.contains("Easter Sunday")),
            "{:?}",
            app.backups.status
        );
    }

    #[test]
    fn restore_one_song_puts_back_only_that_song() {
        let (_s, paths, mut app) = app();
        let (keep_id, keep_name) = library_actions::create_show(&paths, "Keep Me").unwrap();
        let (gone_id, gone_name) = library_actions::create_show(&paths, "Bring Me Back").unwrap();
        app.refresh_listings().unwrap();
        let snapshot = backup::create_backup(&paths, BackupReason::Manual).unwrap();
        assert_eq!(snapshot.shows, 2);

        std::fs::remove_file(paths.shows_dir().join(format!("{gone_name}.show"))).unwrap();
        let mut catalog = canticle_store::list_shows(&paths).unwrap();
        catalog.remove(&gone_id);
        canticle_store::save_json(&paths.config_dir.join("shows.json"), &catalog).unwrap();
        std::fs::write(
            paths.shows_dir().join(format!("{keep_name}.show")),
            br#"["keep-live",{"name":"Keep Me","edited":true}]"#,
        )
        .unwrap();

        app.restore_one_show(None, &snapshot, &gone_name);
        app.poll_backup_job(true);
        assert!(
            app.backups
                .status
                .as_ref()
                .is_some_and(|(ok, m)| *ok && m.contains("Bring Me Back")),
            "{:?}",
            app.backups.status
        );
        assert!(app.listing_index_for_show_id(&gone_id).is_some());
        assert!(paths.shows_dir().join(format!("{gone_name}.show")).exists());
        assert!(app.listing_index_for_show_id(&keep_id).is_some());
        let keep_live =
            std::fs::read_to_string(paths.shows_dir().join(format!("{keep_name}.show"))).unwrap();
        assert!(
            keep_live.contains("edited"),
            "the other song was left alone: {keep_live}"
        );
    }

    #[test]
    fn restore_one_plan_puts_back_only_that_plan() {
        let (_s, paths, mut app) = app();
        library_actions::initialize(&paths).unwrap();
        let mut projects = canticle_store::load_projects(&paths).unwrap();
        projects.projects.insert(
            "gone".into(),
            canticle_model::Project {
                id: Some("gone".into()),
                deleted: None,
                name: "Easter Sunday".into(),
                notes: None,
                created: 1,
                modified: None,
                used: None,
                parent: "default".into(),
                shows: vec![],
                timeline: None,
                archived: None,
                sections_collapsed: None,
                sections_locked: None,
                source_path: None,
                origin: None,
                extra: Default::default(),
            },
        );
        projects.projects.insert(
            "keep".into(),
            canticle_model::Project {
                id: Some("keep".into()),
                deleted: None,
                name: "Keep This Plan".into(),
                notes: Some("live".into()),
                created: 2,
                modified: None,
                used: None,
                parent: "default".into(),
                shows: vec![],
                timeline: None,
                archived: None,
                sections_collapsed: None,
                sections_locked: None,
                source_path: None,
                origin: None,
                extra: Default::default(),
            },
        );
        canticle_store::save_projects(&paths.config_dir, &projects).unwrap();
        app.projects = Some(projects);
        let snapshot = backup::create_backup(&paths, BackupReason::Manual).unwrap();
        assert!(snapshot.plans >= 2);

        let mut live = canticle_store::load_projects(&paths).unwrap();
        live.projects.remove("gone");
        live.projects.get_mut("keep").unwrap().notes = Some("changed after backup".into());
        canticle_store::save_projects(&paths.config_dir, &live).unwrap();
        app.projects = Some(live);

        app.restore_one_plan(None, &snapshot, "gone");
        app.poll_backup_job(true);
        assert!(
            app.backups
                .status
                .as_ref()
                .is_some_and(|(ok, m)| *ok && m.contains("Easter Sunday")),
            "{:?}",
            app.backups.status
        );
        let restored = app.projects.as_ref().unwrap();
        assert!(restored.projects.contains_key("gone"));
        assert_eq!(
            restored.projects["keep"].notes.as_deref(),
            Some("changed after backup")
        );
    }

    #[test]
    fn restore_waits_for_a_running_import() {
        let (_s, paths, mut app) = app();
        let snapshot = backup::create_backup(&paths, BackupReason::Manual).unwrap();
        let writer = LibraryWriter::start();
        app.restore_backup(None, &snapshot);
        assert!(app
            .backups
            .status
            .as_ref()
            .is_some_and(|(ok, m)| !ok && m.contains("import")));
        assert!(app.backups.job.is_none());
        drop(writer);
    }

    #[test]
    fn a_failed_pre_operation_backup_stops_the_operation() {
        let root = std::env::temp_dir().join(format!("canticle-preop-{}", std::process::id()));
        let _s = Scratch(root.clone());
        std::fs::create_dir_all(&root).unwrap();
        // The backups folder can't be created where a file is in the way.
        std::fs::write(root.join("ProWorship Backups"), "not a folder").unwrap();
        let paths = DataPaths {
            config_dir: root.clone(),
            data_dir: root.clone(),
        };
        let error = backup_before(&paths, BackupReason::BeforeImport, "import")
            .unwrap_err()
            .to_string();
        assert!(error.contains("so the import did not run"), "{error}");
    }
}

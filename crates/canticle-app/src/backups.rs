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
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

/// Take the daily snapshot when the newest one is older than this.
const DAILY: Duration = Duration::from_secs(20 * 60 * 60);
/// How often a long-running app checks whether the daily snapshot is due.
const DAILY_CHECK_EVERY: Duration = Duration::from_secs(60 * 60);
/// After this long, a still-running extra copy is reported as still copying.
/// The copy itself keeps going; the UI never waits on the drive.
const EXTRA_COPY_SLOW: Duration = Duration::from_secs(20);
/// Canticle's own backups prefs, never FreeShow's `settings.json`.
const PREFS_FILE: &str = "proworship-backups.json";

/// Extra copies still running (tests wait for this to reach zero).
static EXTRA_COPIES: AtomicUsize = AtomicUsize::new(0);
/// Finished extra-copy outcomes, drained on the UI thread.
static EXTRA_EVENTS: std::sync::Mutex<Vec<ExtraEvent>> = std::sync::Mutex::new(Vec::new());
/// At most one extra copy in flight and one pending, so a hung drive cannot
/// pile up a queue of copies.
static EXTRA_QUEUE: std::sync::Mutex<ExtraQueue> = std::sync::Mutex::new(ExtraQueue {
    running: false,
    pending: None,
});

#[derive(Default)]
struct ExtraQueue {
    running: bool,
    pending: Option<ExtraWork>,
}

struct ExtraWork {
    paths: canticle_store::DataPaths,
    info: BackupInfo,
    chosen: PathBuf,
    library_id: String,
    generation: usize,
    ctx: Option<egui::Context>,
}

enum ExtraEvent {
    Started {
        generation: usize,
    },
    Finished {
        generation: usize,
        result: Result<u64, String>,
    },
}

/// Optional second backup folder. Off unless the operator chooses one.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
struct BackupPrefs {
    extra_folder: Option<PathBuf>,
    library_id: Option<String>,
    /// Hardware id of the computer that minted `library_id`. A copied prefs
    /// file on another Mac gets a new library id.
    machine_id: Option<String>,
}

/// Bumped when the extra folder is changed or turned off, so a copy that
/// finishes afterwards cannot report against the previous folder.
static EXTRA_GENERATION: AtomicUsize = AtomicUsize::new(1);

fn prefs_path(config_dir: &Path) -> PathBuf {
    config_dir.join(PREFS_FILE)
}

fn load_backup_prefs(config_dir: &Path) -> BackupPrefs {
    canticle_store::load_with_backup(&prefs_path(config_dir))
        .0
        .unwrap_or_default()
}

fn save_backup_prefs(config_dir: &Path, prefs: &BackupPrefs) -> anyhow::Result<()> {
    canticle_store::save_prefs(&prefs_path(config_dir), prefs)
}

fn extra_prefs_from(paths: &canticle_store::DataPaths) -> Option<(PathBuf, String)> {
    let mut prefs = load_backup_prefs(&paths.config_dir);
    let folder = prefs
        .extra_folder
        .clone()
        .filter(|p| !p.as_os_str().is_empty())?;
    let library_id = ensure_library_identity(&mut prefs);
    let _ = save_backup_prefs(&paths.config_dir, &prefs);
    Some((folder, library_id))
}

/// Keep `library_id` only when it was minted on this computer. A prefs file
/// copied by Migration Assistant or with the data folder gets a new id.
fn ensure_library_identity(prefs: &mut BackupPrefs) -> String {
    let machine = machine_fingerprint();
    let same_machine = prefs.machine_id.as_deref() == Some(machine.as_str());
    let library_id = prefs
        .library_id
        .clone()
        .filter(|id| !id.is_empty())
        .filter(|_| same_machine || prefs.machine_id.is_none())
        .unwrap_or_else(backup::new_library_id);
    prefs.library_id = Some(library_id.clone());
    prefs.machine_id = Some(machine);
    library_id
}

fn machine_fingerprint() -> String {
    machine_fingerprint_os().unwrap_or_else(|| "unknown".into())
}

#[cfg(target_os = "macos")]
fn machine_fingerprint_os() -> Option<String> {
    let output = std::process::Command::new("ioreg")
        .args(["-rd1", "-c", "IOPlatformExpertDevice"])
        .output()
        .ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    text.lines().find_map(|line| {
        let line = line.trim();
        let rest = line.strip_prefix("\"IOPlatformUUID\"")?;
        let uuid = rest.split('=').nth(1)?.trim().trim_matches('"');
        (!uuid.is_empty()).then(|| uuid.to_owned())
    })
}

#[cfg(windows)]
fn machine_fingerprint_os() -> Option<String> {
    let output = std::process::Command::new("reg")
        .args([
            "query",
            r"HKLM\SOFTWARE\Microsoft\Cryptography",
            "/v",
            "MachineGuid",
        ])
        .output()
        .ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    text.lines().find_map(|line| {
        let line = line.trim();
        line.split_whitespace()
            .last()
            .filter(|id| line.contains("MachineGuid") && !id.is_empty())
            .map(str::to_owned)
    })
}

#[cfg(not(any(target_os = "macos", windows)))]
fn machine_fingerprint_os() -> Option<String> {
    for path in ["/etc/machine-id", "/var/lib/dbus/machine-id"] {
        if let Ok(id) = std::fs::read_to_string(path) {
            let id = id.trim();
            if !id.is_empty() {
                return Some(id.to_owned());
            }
        }
    }
    None
}

fn extra_warning_text(text: &str) -> bool {
    text.contains("extra folder") || text.contains("extra copy")
}

fn bump_extra_generation() {
    EXTRA_GENERATION.fetch_add(1, Ordering::SeqCst);
    let mut queue = EXTRA_QUEUE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if queue.pending.take().is_some() {
        EXTRA_COPIES.fetch_sub(1, Ordering::SeqCst);
    }
}

fn note_extra_event(event: ExtraEvent) {
    EXTRA_EVENTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(event);
}

fn take_extra_events() -> Vec<ExtraEvent> {
    std::mem::take(
        &mut *EXTRA_EVENTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    )
}

fn run_extra_work(work: ExtraWork) {
    note_extra_event(ExtraEvent::Started {
        generation: work.generation,
    });
    if let Some(ctx) = &work.ctx {
        ctx.request_repaint();
    }
    let result = backup::mirror_backup(
        &work.info,
        &work.chosen,
        &backup::backup_root(&work.paths),
        &work.library_id,
    )
    .map(|_| work.info.created)
    .map_err(|error| {
        format!(
            "The library backup on this computer is safe, but the extra folder could not be updated: {error:#}"
        )
    });
    note_extra_event(ExtraEvent::Finished {
        generation: work.generation,
        result,
    });
    EXTRA_COPIES.fetch_sub(1, Ordering::SeqCst);
    if let Some(ctx) = work.ctx {
        ctx.request_repaint();
    }
}

fn pump_extra_queue() {
    loop {
        let next = {
            let mut queue = EXTRA_QUEUE
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match queue.pending.take() {
                Some(work) => work,
                None => {
                    queue.running = false;
                    return;
                }
            }
        };
        run_extra_work(next);
    }
}

/// After a primary snapshot succeeds, copy it to the extra folder on a worker
/// thread. Does nothing when no extra folder is set. At most one copy runs and
/// one more waits; a newer pending snapshot replaces an older one.
fn spawn_extra_copy(
    paths: canticle_store::DataPaths,
    info: BackupInfo,
    ctx: Option<egui::Context>,
) {
    let Some((chosen, library_id)) = extra_prefs_from(&paths) else {
        return;
    };
    let mut work = Some(ExtraWork {
        paths,
        info,
        chosen,
        library_id,
        generation: EXTRA_GENERATION.load(Ordering::SeqCst),
        ctx,
    });
    let start_now = {
        let mut queue = EXTRA_QUEUE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if queue.running {
            if let Some(previous) = queue.pending.replace(work.take().expect("extra copy work")) {
                EXTRA_COPIES.fetch_sub(1, Ordering::SeqCst);
                drop(previous);
            }
            EXTRA_COPIES.fetch_add(1, Ordering::SeqCst);
            false
        } else {
            queue.running = true;
            EXTRA_COPIES.fetch_add(1, Ordering::SeqCst);
            true
        }
    };
    if !start_now {
        return;
    }
    let work = work.expect("extra copy work");
    let spawned = std::thread::Builder::new()
        .name("library-backup-extra".into())
        .spawn(move || {
            run_extra_work(work);
            pump_extra_queue();
        });
    if spawned.is_err() {
        EXTRA_COPIES.fetch_sub(1, Ordering::SeqCst);
        EXTRA_QUEUE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .running = false;
        note_extra_event(ExtraEvent::Finished {
            generation: EXTRA_GENERATION.load(Ordering::SeqCst),
            result: Err(
                "The library backup on this computer is safe, but the extra copy could not start."
                    .into(),
            ),
        });
    }
}

fn newest_before_restore(paths: &canticle_store::DataPaths) -> Option<BackupInfo> {
    backup::list_backups(paths)
        .into_iter()
        .find(|b| b.reason == BackupReason::BeforeRestore)
}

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
    /// Loaded from `proworship-backups.json`. `None` until first read.
    prefs: Option<BackupPrefs>,
    /// Last extra-folder status, shown on the Backups page.
    extra_status: Option<String>,
    /// Extra-folder status is a success ("Copied at …").
    extra_ok: bool,
    /// When the current extra copy started, for the "still copying" notice.
    extra_copying_since: Option<std::time::Instant>,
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
        self.poll_backup_job(Some(ctx), false);
        self.poll_extra_events();
    }

    fn extra_folder(&mut self) -> Option<PathBuf> {
        let Ok(paths) = self.paths.as_ref() else {
            return None;
        };
        if self.backups.prefs.is_none() {
            self.backups.prefs = Some(load_backup_prefs(&paths.config_dir));
        }
        self.backups
            .prefs
            .as_ref()
            .and_then(|p| p.extra_folder.clone())
            .filter(|p| !p.as_os_str().is_empty())
    }

    fn save_extra_folder(&mut self, folder: Option<PathBuf>) {
        let Ok(paths) = self.paths.as_ref().cloned() else {
            return;
        };
        let mut prefs = self
            .backups
            .prefs
            .clone()
            .unwrap_or_else(|| load_backup_prefs(&paths.config_dir));
        prefs.extra_folder = folder;
        ensure_library_identity(&mut prefs);
        bump_extra_generation();
        match save_backup_prefs(&paths.config_dir, &prefs) {
            Ok(()) => {
                self.backups.prefs = Some(prefs);
                self.backups.extra_status = None;
                self.backups.extra_ok = false;
                self.backups.extra_copying_since = None;
                self.clear_extra_library_warning();
            }
            Err(error) => {
                self.backups.extra_ok = false;
                self.backups.extra_status =
                    Some(format!("Could not save the extra backup folder: {error:#}"));
            }
        }
    }

    fn start_extra_copy(&mut self, ctx: Option<&egui::Context>, info: &BackupInfo) {
        let Ok(paths) = self.paths.as_ref().cloned() else {
            return;
        };
        if self.extra_folder().is_none() {
            return;
        }
        self.backups.extra_ok = false;
        self.backups.extra_status = Some("Copying…".into());
        self.backups.extra_copying_since = Some(std::time::Instant::now());
        spawn_extra_copy(paths, info.clone(), ctx.cloned());
    }

    fn clear_extra_library_warning(&mut self) {
        if self
            .library_message
            .as_ref()
            .is_some_and(|notice| extra_warning_text(&notice.text))
        {
            self.library_message = None;
        }
    }

    fn poll_extra_events(&mut self) {
        let current = EXTRA_GENERATION.load(Ordering::SeqCst);
        for event in take_extra_events() {
            match event {
                ExtraEvent::Started { generation } if generation == current => {
                    self.backups.extra_ok = false;
                    self.backups.extra_status = Some("Copying…".into());
                    self.backups
                        .extra_copying_since
                        .get_or_insert_with(std::time::Instant::now);
                }
                ExtraEvent::Finished {
                    generation,
                    result: Ok(created),
                } if generation == current => {
                    self.backups.extra_copying_since = None;
                    self.backups.extra_ok = true;
                    self.backups.extra_status = Some(format!("Copied at {}", when(created)));
                    self.clear_extra_library_warning();
                }
                ExtraEvent::Finished {
                    generation,
                    result: Err(warning),
                } if generation == current => {
                    self.backups.extra_copying_since = None;
                    self.backups.extra_ok = false;
                    self.library_message =
                        Some(crate::notice::LibraryNotice::warn(warning.clone()));
                    self.backups.extra_status = Some(warning);
                }
                _ => {}
            }
        }
        if self
            .backups
            .extra_copying_since
            .is_some_and(|at| at.elapsed() >= EXTRA_COPY_SLOW)
            && EXTRA_COPIES.load(Ordering::SeqCst) > 0
        {
            self.backups.extra_ok = false;
            self.backups.extra_status = Some("Still copying to the extra folder…".into());
        }
    }

    /// Collect a finished backup or restore (`wait`: block until it finishes).
    fn poll_backup_job(&mut self, ctx: Option<&egui::Context>, wait: bool) {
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
                let copied = result.as_ref().ok().cloned();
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
                if let Some(info) = copied {
                    self.start_extra_copy(ctx, &info);
                }
            }
            JobDone::Restore { chosen, result } => {
                self.backups.restoring = false;
                self.finish_restore(ctx, chosen, result);
            }
            JobDone::RestoreOne { kind, result } => {
                self.backups.restoring = false;
                self.finish_restore_one(ctx, kind, result);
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

    fn finish_restore(
        &mut self,
        ctx: Option<&egui::Context>,
        chosen: u64,
        result: anyhow::Result<BackupInfo>,
    ) {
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
                self.start_extra_copy(ctx, &before);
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

    fn finish_restore_one(
        &mut self,
        ctx: Option<&egui::Context>,
        kind: OneKind,
        result: anyhow::Result<String>,
    ) {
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
                if let Ok(paths) = self.paths.as_ref() {
                    if let Some(before) = newest_before_restore(paths) {
                        self.start_extra_copy(ctx, &before);
                    }
                }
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
            form.row("Extra folder", |ui| {
                let live = self.anything_live();
                ui.horizontal(|ui| match self.extra_folder() {
                    Some(folder) => {
                        ui.label(
                            egui::RichText::new(folder.display().to_string())
                                .color(theme::TEXT_SECONDARY),
                        );
                        let change = ui.add_enabled(!live, egui::Button::new("Change…"));
                        let change = if live {
                            change.on_disabled_hover_text(
                                "Clear all outputs first: choosing a folder can't run while something is on screen.",
                            )
                        } else {
                            change
                        };
                        if change.clicked() {
                            self.choose_extra_folder();
                        }
                        if ui.button("Turn Off").clicked() {
                            self.save_extra_folder(None);
                        }
                    }
                    None => {
                        ui.label(egui::RichText::new("Off").color(theme::TEXT_SECONDARY));
                        let choose = ui.add_enabled(!live, egui::Button::new("Choose Folder…"));
                        let choose = if live {
                            choose.on_disabled_hover_text(
                                "Clear all outputs first: choosing a folder can't run while something is on screen.",
                            )
                        } else {
                            choose
                        };
                        if choose.clicked() {
                            self.choose_extra_folder();
                        }
                    }
                });
            });
        });
        ui.add_space(6.0);
        ui.label(
            egui::RichText::new(
                "When an extra folder is set, each backup is copied there after the copy on this computer succeeds. A missing or slow drive is reported here and never holds up the service.",
            )
            .small()
            .color(theme::TEXT_SECONDARY),
        );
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
        if let Some(status) = &self.backups.extra_status {
            ui.add_space(8.0);
            ui.colored_label(
                if self.backups.extra_ok {
                    theme::SYS_GREEN
                } else {
                    theme::SYS_ORANGE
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

    fn choose_extra_folder(&mut self) {
        match super::library_import::pick_folder("Choose an extra backup folder") {
            Ok(Some(folder)) => self.save_extra_folder(Some(folder)),
            Ok(None) => {}
            Err(error) => {
                self.backups.extra_status = Some(format!(
                    "Could not choose an extra backup folder: {error:#}"
                ));
            }
        }
    }
}

/// Take a "before an operation" snapshot on the calling (background) thread. The error
/// explains that the operation did not run.
pub(super) fn backup_before(
    paths: &canticle_store::DataPaths,
    reason: BackupReason,
    what: &str,
) -> anyhow::Result<()> {
    let info = backup::create_backup(paths, reason).map_err(|e| {
        anyhow::anyhow!("Couldn't back up the library first, so the {what} did not run: {e:#}")
    })?;
    spawn_extra_copy(paths.clone(), info, None);
    Ok(())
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
        app.poll_backup_job(None, true);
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

        app.poll_backup_job(None, true);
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
        app.poll_backup_job(None, true);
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
        app.poll_backup_job(None, true);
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

    static EXTRA_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn wait_for_extra_copies() {
        let start = std::time::Instant::now();
        while EXTRA_COPIES.load(Ordering::SeqCst) > 0 {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "extra backup copy did not finish"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn run_manual_backup(app: &mut CanticleApp) {
        let ctx = egui::Context::default();
        app.start_backup(&ctx, BackupReason::Manual);
        app.poll_backup_job(None, true);
        wait_for_extra_copies();
        app.poll_extra_events();
    }

    #[test]
    fn extra_backup_folder_is_off_by_default() {
        let _guard = EXTRA_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = take_extra_events();
        let (_s, paths, mut app) = app();
        assert!(app.extra_folder().is_none());
        assert!(!paths.config_dir.join(PREFS_FILE).exists());
        run_manual_backup(&mut app);
        assert!(backup::list_snapshots(
            &paths
                .data_dir
                .join("external-drive")
                .join("ProWorship Backups")
        )
        .is_empty());
        assert_eq!(backup::list_backups(&paths).len(), 1);
        assert!(app.backups.extra_status.is_none());
    }

    #[test]
    fn extra_folder_gets_a_copy_after_the_primary_backup() {
        let _guard = EXTRA_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = take_extra_events();
        let (_s, paths, mut app) = app();
        library_actions::create_show(&paths, "Holy Holy Holy").unwrap();
        let extra = paths.data_dir.join("external-drive");
        std::fs::create_dir_all(&extra).unwrap();
        app.save_extra_folder(Some(extra.clone()));
        run_manual_backup(&mut app);
        assert!(
            app.backups.status.as_ref().is_some_and(|(ok, _)| *ok),
            "{:?}",
            app.backups.status
        );
        assert!(
            app.backups
                .extra_status
                .as_ref()
                .is_some_and(|s| s.starts_with("Copied at ")),
            "{:?}",
            app.backups.extra_status
        );
        assert!(app.backups.extra_ok);
        let saved: BackupPrefs =
            serde_json::from_slice(&std::fs::read(paths.config_dir.join(PREFS_FILE)).unwrap())
                .unwrap();
        assert_eq!(saved.extra_folder.as_deref(), Some(extra.as_path()));
        let library_id = saved.library_id.expect("library id");
        let copies = backup::list_snapshots(&backup::extra_library_root(&extra, &library_id));
        assert_eq!(copies.len(), 1);
        assert_eq!(copies[0].shows, 1);
        assert!(copies[0].path.join("Shows/Holy Holy Holy.show").exists());
    }

    #[test]
    fn a_missing_extra_folder_warns_and_keeps_the_primary_backup() {
        let _guard = EXTRA_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = take_extra_events();
        let (_s, paths, mut app) = app();
        let missing = paths.data_dir.join("unplugged-drive");
        app.save_extra_folder(Some(missing.clone()));
        run_manual_backup(&mut app);
        assert!(
            app.backups.status.as_ref().is_some_and(|(ok, _)| *ok),
            "primary backup still succeeds: {:?}",
            app.backups.status
        );
        assert_eq!(backup::list_backups(&paths).len(), 1);
        assert!(!missing.exists());
        let warning = app.backups.extra_status.clone().unwrap_or_default();
        assert!(
            warning.contains("extra folder") && warning.contains("safe"),
            "{warning}"
        );
    }

    #[test]
    fn a_later_extra_copy_clears_a_stale_warning() {
        let _guard = EXTRA_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = take_extra_events();
        let (_s, paths, mut app) = app();
        let missing = paths.data_dir.join("unplugged-drive");
        app.save_extra_folder(Some(missing));
        run_manual_backup(&mut app);
        assert!(
            app.backups
                .extra_status
                .as_ref()
                .is_some_and(|s| s.contains("safe")),
            "{:?}",
            app.backups.extra_status
        );
        let extra = paths.data_dir.join("external-drive");
        std::fs::create_dir_all(&extra).unwrap();
        app.save_extra_folder(Some(extra));
        run_manual_backup(&mut app);
        assert!(
            app.backups
                .extra_status
                .as_ref()
                .is_some_and(|s| s.starts_with("Copied at ")),
            "{:?}",
            app.backups.extra_status
        );
        assert!(app.backups.extra_ok);
        assert!(
            app.library_message
                .as_ref()
                .is_none_or(|notice| !extra_warning_text(&notice.text)),
            "{:?}",
            app.library_message
        );
    }

    #[test]
    fn turning_the_extra_folder_off_clears_the_sidebar_warning() {
        let _guard = EXTRA_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = take_extra_events();
        let (_s, paths, mut app) = app();
        let missing = paths.data_dir.join("unplugged-drive");
        app.save_extra_folder(Some(missing));
        run_manual_backup(&mut app);
        assert!(
            app.library_message
                .as_ref()
                .is_some_and(|notice| extra_warning_text(&notice.text)),
            "{:?}",
            app.library_message
        );
        app.save_extra_folder(None);
        assert!(
            app.library_message
                .as_ref()
                .is_none_or(|notice| !extra_warning_text(&notice.text)),
            "{:?}",
            app.library_message
        );
        assert!(app.extra_folder().is_none());
        let _ = paths;
    }

    #[test]
    fn a_copied_prefs_file_mints_a_new_library_id_on_another_machine() {
        let (_s, paths, mut app) = app();
        let extra = paths.data_dir.join("external-drive");
        std::fs::create_dir_all(&extra).unwrap();
        app.save_extra_folder(Some(extra.clone()));
        let first: BackupPrefs =
            serde_json::from_slice(&std::fs::read(paths.config_dir.join(PREFS_FILE)).unwrap())
                .unwrap();
        let first_id = first.library_id.clone().expect("library id");
        assert_eq!(
            first.machine_id.as_deref(),
            Some(machine_fingerprint().as_str())
        );

        let copied = BackupPrefs {
            extra_folder: Some(extra),
            library_id: Some(first_id.clone()),
            machine_id: Some("another-mac".into()),
        };
        std::fs::write(
            paths.config_dir.join(PREFS_FILE),
            serde_json::to_vec_pretty(&copied).unwrap(),
        )
        .unwrap();
        app.backups.prefs = None;
        let loaded = extra_prefs_from(&paths).expect("extra folder");
        assert_ne!(
            loaded.1, first_id,
            "a copied prefs file gets a new library id"
        );
        let saved: BackupPrefs =
            serde_json::from_slice(&std::fs::read(paths.config_dir.join(PREFS_FILE)).unwrap())
                .unwrap();
        assert_eq!(saved.library_id.as_deref(), Some(loaded.1.as_str()));
        assert_eq!(
            saved.machine_id.as_deref(),
            Some(machine_fingerprint().as_str())
        );
    }
}

//! Library backups: dated snapshots of the songs, plans and setup files, kept in
//! `<data folder>/ProWorship Backups/`. An optional extra folder (an external drive,
//! say) can receive a copy of each finished snapshot.
//!
//! A snapshot holds `Shows/*.show`, `shows.json`, `projects.json`, `settings.json`,
//! `overlays.json`, `templates.json` and a `manifest.json` written last. It is built in a
//! hidden `.partial` folder and renamed into place, so a half-written snapshot never
//! looks like a good one. Media, audio and Bibles are not copied (they are large and
//! rarely edited). On APFS, `std::fs::copy` clones files, so a snapshot of thousands of
//! shows takes seconds and almost no disk space until the library changes.
//!
//! Extra-folder copies run only after the primary snapshot is complete. Each
//! library writes into its own subfolder and stamps `libraryId` on the copied
//! manifest, so two libraries (or a replacement machine) sharing a drive never
//! prune each other's snapshots. Pruning deletes only folders that carry a
//! Canticle `manifest.json` for that library.

use crate::paths::DataPaths;
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Setup files in the config folder that a snapshot includes.
pub const BACKED_UP_STORES: [&str; 5] = [
    "shows.json",
    "projects.json",
    "settings.json",
    "overlays.json",
    "templates.json",
];
const MANIFEST: &str = "manifest.json";
const ROOT: &str = "ProWorship Backups";
/// Never start a snapshot that would leave less than this free.
const MIN_FREE_BYTES: u64 = 500 * 1024 * 1024;
/// "Before an operation" snapshots kept for each kind of operation.
const KEEP_PER_OPERATION: usize = 5;
/// One snapshot or restore at a time in this process: the daily job, the snapshots
/// before an update or import, and restores never step on each other's folders.
static BACKUP_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// A `.partial` folder older than this was left by a crash and can go.
const STALE_PARTIAL: Duration = Duration::from_secs(60 * 60);

/// Why a snapshot was taken. Daily and manual snapshots follow the daily/weekly
/// retention; the others are "before an operation" snapshots, of which the last few are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BackupReason {
    Daily,
    Manual,
    BeforePlanningCenterUpdate,
    BeforeImport,
    BeforeRestore,
}

impl BackupReason {
    fn slug(self) -> &'static str {
        match self {
            Self::Daily => "daily",
            Self::Manual => "manual",
            Self::BeforePlanningCenterUpdate => "before-planning-center-update",
            Self::BeforeImport => "before-import",
            Self::BeforeRestore => "before-restore",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Daily => "Daily",
            Self::Manual => "Backed up by hand",
            Self::BeforePlanningCenterUpdate => "Before a Planning Center update",
            Self::BeforeImport => "Before an import",
            Self::BeforeRestore => "Before a restore",
        }
    }

    pub fn is_routine(self) -> bool {
        matches!(self, Self::Daily | Self::Manual)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    app: String,
    version: String,
    created: u64,
    reason: BackupReason,
    shows: usize,
    plans: usize,
    bytes: u64,
    /// Files that could not be copied or did not parse (e.g. FreeShow was mid-save).
    #[serde(default)]
    skipped: Vec<String>,
    /// Set on extra-folder copies so retention stays inside one library.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    library_id: Option<String>,
}

/// One snapshot on disk.
#[derive(Debug, Clone, PartialEq)]
pub struct BackupInfo {
    pub path: PathBuf,
    /// Milliseconds since the Unix epoch.
    pub created: u64,
    pub reason: BackupReason,
    pub shows: usize,
    pub plans: usize,
    pub bytes: u64,
    pub skipped: Vec<String>,
}

pub fn backup_root(paths: &DataPaths) -> PathBuf {
    paths.data_dir.join(ROOT)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// `2026-12-08 14-30-05` in local time (UTC when the offset is unknown).
fn folder_stamp(ms: u64) -> String {
    let utc = time::OffsetDateTime::from_unix_timestamp((ms / 1000) as i64)
        .unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    let local = time::UtcOffset::current_local_offset()
        .map(|o| utc.to_offset(o))
        .unwrap_or(utc);
    let format = time::macros::format_description!("[year]-[month]-[day] [hour]-[minute]-[second]");
    local.format(&format).unwrap_or_else(|_| ms.to_string())
}

/// Every complete snapshot, newest first. Folders without a readable manifest
/// (partial snapshots, anything else in the folder) are not listed.
pub fn list_backups(paths: &DataPaths) -> Vec<BackupInfo> {
    list_snapshots(&backup_root(paths))
}

/// Every complete snapshot in `root`, newest first. Folders without a readable
/// Canticle manifest are not listed, so a mixed folder (an external drive, say)
/// can hold other files beside the copies Canticle wrote.
pub fn list_snapshots(root: &Path) -> Vec<BackupInfo> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut backups: Vec<BackupInfo> = entries
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| read_backup(&e.path()))
        .collect();
    backups.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| b.path.cmp(&a.path)));
    backups
}

/// Where extra copies live inside the folder the operator chose. A folder already
/// named `ProWorship Backups` is used as-is; otherwise that name is created inside it.
pub fn extra_snapshots_root(chosen: &Path) -> PathBuf {
    match chosen.file_name().and_then(|n| n.to_str()) {
        Some(ROOT) => chosen.to_path_buf(),
        _ => chosen.join(ROOT),
    }
}

/// Extra copies for one library, under [`extra_snapshots_root`].
pub fn extra_library_root(chosen: &Path, library_id: &str) -> PathBuf {
    extra_snapshots_root(chosen).join(library_id)
}

/// A folder-safe id for one install's extra-folder copies. The app pairs this
/// with a machine fingerprint and mints a new id when the prefs file is copied
/// to another computer, so that computer never prunes the previous machine's
/// extra-folder snapshots.
pub fn new_library_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{nanos:x}-{:x}", std::process::id())
}

fn valid_library_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 80 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

fn read_backup(dir: &Path) -> Option<BackupInfo> {
    let manifest: Manifest = serde_json::from_slice(&fs::read(dir.join(MANIFEST)).ok()?).ok()?;
    (manifest.app == "Canticle").then(|| BackupInfo {
        path: dir.to_path_buf(),
        created: manifest.created,
        reason: manifest.reason,
        shows: manifest.shows,
        plans: manifest.plans,
        bytes: manifest.bytes,
        skipped: manifest.skipped,
    })
}

/// A snapshot this little ahead of the clock still counts as just taken: time sync can
/// step the clock back after a backup.
const CLOCK_SKEW_MS: u64 = 5 * 60 * 1000;

/// How long ago the newest daily or manual snapshot was taken (`None`: there is none).
/// Snapshots taken before an operation don't count: they are kept on a different rule.
/// Nor do snapshots dated in the future (the clock was set ahead when they were taken),
/// which would otherwise hold off the daily backup until that date.
pub fn newest_backup_age(paths: &DataPaths) -> Option<Duration> {
    let now = now_ms();
    let newest = list_backups(paths)
        .into_iter()
        .filter(|b| b.reason.is_routine() && b.created <= now + CLOCK_SKEW_MS)
        .map(|b| b.created)
        .max()?;
    Some(Duration::from_millis(now.saturating_sub(newest)))
}

/// Take a snapshot now, then apply retention. Safe to call from a background thread.
pub fn create_backup(paths: &DataPaths, reason: BackupReason) -> anyhow::Result<BackupInfo> {
    let _guard = BACKUP_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let info = create_backup_locked(paths, reason)?;
    prune_backups_keeping(paths, None);
    Ok(info)
}

fn create_backup_locked(paths: &DataPaths, reason: BackupReason) -> anyhow::Result<BackupInfo> {
    let root = backup_root(paths);
    fs::create_dir_all(&root).with_context(|| format!("could not create {}", root.display()))?;
    remove_partials(&root);
    if let Some(free) = free_bytes(&root) {
        anyhow::ensure!(
            free >= MIN_FREE_BYTES,
            "the disk is almost full ({} MB free), so no backup was taken",
            free / 1024 / 1024
        );
    }

    let created = now_ms();
    let name = unique_name(
        &root,
        &format!("{} {}", folder_stamp(created), reason.slug()),
    );
    let partial = root.join(format!(".{name} {}.partial", std::process::id()));
    let result = write_snapshot(paths, &partial, created, reason).and_then(|()| {
        let done = root.join(&name);
        fs::rename(&partial, &done)
            .with_context(|| format!("could not finish {}", done.display()))?;
        read_backup(&done).context("the new backup's manifest could not be read back")
    });
    if result.is_err() {
        let _ = fs::remove_dir_all(&partial);
    }
    result
}

fn unique_name(root: &Path, base: &str) -> String {
    let mut name = base.to_string();
    let mut n = 2;
    while root.join(&name).exists() {
        name = format!("{base} {n}");
        n += 1;
    }
    name
}

fn remove_partials(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age >= STALE_PARTIAL);
        if name.starts_with('.') && name.ends_with(".partial") && stale {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Copy one file and check it is complete JSON. A file caught mid-save by another app
/// is tried once more, then left out and listed in the manifest.
fn copy_checked(from: &Path, to: &Path) -> anyhow::Result<u64> {
    let mut last = None;
    for attempt in 0..2 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(200));
        }
        let result = fs::copy(from, to)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| {
                serde_json::from_slice::<serde::de::IgnoredAny>(&fs::read(to)?)
                    .context("not valid JSON")?;
                Ok(bytes)
            });
        match result {
            Ok(bytes) => return Ok(bytes),
            Err(error) => last = Some(error),
        }
    }
    let _ = fs::remove_file(to);
    Err(last.unwrap_or_else(|| anyhow::anyhow!("copy failed")))
}

fn write_snapshot(
    paths: &DataPaths,
    dir: &Path,
    created: u64,
    reason: BackupReason,
) -> anyhow::Result<()> {
    let shows_out = dir.join("Shows");
    fs::create_dir_all(&shows_out)?;
    let mut bytes = 0u64;
    let mut shows = 0usize;
    let mut skipped = Vec::new();

    match fs::read_dir(paths.shows_dir()) {
        Ok(entries) => {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !is_show_file(&name) {
                    continue;
                }
                if !entry.file_type().is_ok_and(|t| t.is_file()) {
                    skipped.push(format!("Shows/{name}: not a regular file"));
                    continue;
                }
                match copy_checked(&entry.path(), &shows_out.join(&name)) {
                    Ok(n) => {
                        bytes += n;
                        shows += 1;
                    }
                    Err(error) => skipped.push(format!("Shows/{name}: {error}")),
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error)
                .with_context(|| format!("could not read {}", paths.shows_dir().display()))
        }
    }

    let mut plans = 0usize;
    for store in BACKED_UP_STORES {
        let from = paths.config_dir.join(store);
        if !from.is_file() {
            continue;
        }
        match copy_checked(&from, &dir.join(store)) {
            Ok(n) => {
                bytes += n;
                if store == "projects.json" {
                    plans = fs::read(dir.join(store))
                        .ok()
                        .and_then(|raw| serde_json::from_slice::<serde_json::Value>(&raw).ok())
                        .and_then(|v| {
                            v.get("projects")
                                .and_then(|p| p.as_object())
                                .map(|p| p.len())
                        })
                        .unwrap_or(0);
                }
            }
            Err(error) => skipped.push(format!("{store}: {error}")),
        }
    }

    let manifest = Manifest {
        app: "Canticle".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        created,
        reason,
        shows,
        plans,
        bytes,
        skipped,
        library_id: None,
    };
    crate::atomic::save_json(&dir.join(MANIFEST), &manifest)
}

/// A song file in `Shows/`: `*.show` in any letter case (the Mac's disk ignores case),
/// not a macOS `._` metadata file.
fn is_show_file(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".show") && !name.starts_with("._")
}

/// Kept in the data folder while a restore swaps folders, so a restore interrupted by a
/// crash or power cut is put back at the next launch ([`recover_interrupted_restore`]).
const RESTORE_JOURNAL: &str = ".proworship-restore-in-progress.json";
/// Where the Shows folder that a restore replaced is kept, inside the "before restore" snapshot.
pub const REPLACED_SHOWS_FOLDER: &str = "Shows folder before restore";

#[derive(Serialize, Deserialize)]
struct RestoreJournal {
    /// The "before restore" snapshot: it holds the setup files to put back.
    before: PathBuf,
    /// The live Shows folder, moved aside.
    previous: PathBuf,
    had_shows: bool,
    stores: Vec<String>,
}

/// Retention: the newest snapshot always; for daily and manual snapshots, the newest of
/// each of the last 7 days (local time) that have one and of each of the 4 weeks before;
/// the last 5 "before an operation" snapshots of each kind. Snapshots dated in the future
/// are all kept and fill none of those places. Returns how many were removed.
pub fn prune_backups(paths: &DataPaths) -> usize {
    let _guard = BACKUP_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    prune_backups_keeping(paths, None)
}

/// `keep` is never removed (the snapshot a restore is reading from).
fn prune_backups_keeping(paths: &DataPaths, keep_also: Option<&Path>) -> usize {
    prune_snapshots_keeping(&backup_root(paths), keep_also)
}

/// Apply the same retention in `root`. Only folders [`list_snapshots`] returned
/// are candidates, so a folder Canticle did not create is never deleted.
fn prune_snapshots_keeping(root: &Path, keep_also: Option<&Path>) -> usize {
    prune_listed(list_snapshots(root), keep_also)
}

/// Retention for one library's extra-folder copies. Snapshots stamped with a
/// different `libraryId` are left alone.
fn prune_library_snapshots(root: &Path, library_id: &str, keep_also: Option<&Path>) -> usize {
    let backups = list_snapshots(root)
        .into_iter()
        .filter(|b| snapshot_library_id(&b.path).as_deref() == Some(library_id))
        .collect();
    prune_listed(backups, keep_also)
}

fn snapshot_library_id(dir: &Path) -> Option<String> {
    let manifest: Manifest = serde_json::from_slice(&fs::read(dir.join(MANIFEST)).ok()?).ok()?;
    manifest.library_id
}

fn prune_listed(backups: Vec<BackupInfo>, keep_also: Option<&Path>) -> usize {
    let mut keep = vec![false; backups.len()];
    if let Some(first) = keep.first_mut() {
        *first = true;
    }
    const DAY_SECS: i64 = 24 * 60 * 60;
    let offset = time::UtcOffset::current_local_offset()
        .map(|o| o.whole_seconds() as i64)
        .unwrap_or(0);
    let mut days = Vec::new();
    let mut weeks = Vec::new();
    let mut per_operation: std::collections::HashMap<BackupReason, usize> = Default::default();
    let now = now_ms();
    for (i, backup) in backups.iter().enumerate() {
        // Taken while the clock was set ahead: its date can't place it, and counting it
        // would push out real snapshots, including one taken just now.
        if backup.created > now {
            keep[i] = true;
            continue;
        }
        if keep_also.is_some_and(|k| k == backup.path) {
            keep[i] = true;
        }
        if backup.reason.is_routine() {
            let day = (backup.created as i64 / 1000 + offset).div_euclid(DAY_SECS);
            let week = day.div_euclid(7);
            if days.len() < 7 && !days.contains(&day) {
                days.push(day);
                keep[i] = true;
            } else if !days.contains(&day)
                && weeks.len() < 4
                && !weeks.contains(&week)
                && !days.iter().any(|d| d.div_euclid(7) == week)
            {
                weeks.push(week);
                keep[i] = true;
            }
        } else {
            let kept = per_operation.entry(backup.reason).or_default();
            if *kept < KEEP_PER_OPERATION {
                *kept += 1;
                keep[i] = true;
            }
        }
    }
    backups
        .iter()
        .zip(keep)
        .filter(|(_, k)| !k)
        .filter(|(b, _)| fs::remove_dir_all(&b.path).is_ok())
        .count()
}

/// Put a snapshot back as the library. A "before restore" snapshot of the current
/// library is taken first (and returned), so a restore can itself be undone.
///
/// The snapshot's `Shows` folder is copied next to the live one, then swapped in by
/// renaming; the setup files are replaced one by one. If anything fails part-way, the
/// previous `Shows` folder and setup files are put back. The caller must make sure
/// nothing else (a running import) is writing the library meanwhile.
pub fn restore_backup(paths: &DataPaths, backup: &Path) -> anyhow::Result<BackupInfo> {
    let _guard = BACKUP_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let chosen =
        read_backup(backup).context("that backup is incomplete or not a Canticle backup")?;
    if let Some(missing) = chosen.skipped.iter().find(|s| !s.starts_with("Shows/")) {
        anyhow::bail!("that backup is missing a setup file ({missing}), so restoring it would mix two different days");
    }
    for store in BACKED_UP_STORES {
        let file = backup.join(store);
        if file.is_file() {
            serde_json::from_slice::<serde::de::IgnoredAny>(&fs::read(&file)?)
                .with_context(|| format!("{store} in that backup is damaged"))?;
        }
    }
    let shows = paths.shows_dir();
    if fs::symlink_metadata(&shows).is_ok_and(|m| m.file_type().is_symlink()) {
        anyhow::bail!(
            "the Shows folder is a link to another place ({}); restore that folder there instead",
            shows.display()
        );
    }
    // The current library's setup files, read now so a failed restore can put them back.
    let mut current: Vec<(&str, Option<Vec<u8>>)> = Vec::new();
    for store in BACKED_UP_STORES {
        if !chosen.path.join(store).is_file() {
            continue;
        }
        match fs::read(paths.config_dir.join(store)) {
            Ok(bytes) => current.push((store, Some(bytes))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                current.push((store, None))
            }
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("could not read the current {store}, so nothing was restored")
                })
            }
        }
    }

    let before = create_backup_locked(paths, BackupReason::BeforeRestore)
        .context("could not back up the current library first, so nothing was restored")?;
    // The chosen snapshot must survive the pruning the new one triggers.
    prune_backups_keeping(paths, Some(&chosen.path));
    anyhow::ensure!(
        chosen.path.join(MANIFEST).is_file(),
        "that backup is no longer there, so nothing was restored"
    );

    let stamp = now_ms();
    let staging = paths.data_dir.join(format!(".Shows.restoring-{stamp}"));
    let previous = paths
        .data_dir
        .join(format!(".Shows.before-restore-{stamp}"));
    let staged = copy_dir(&chosen.path.join("Shows"), &staging).and_then(|count| {
        anyhow::ensure!(
            count == chosen.shows,
            "the backup should hold {} songs but {count} were found",
            chosen.shows
        );
        Ok(())
    });
    if let Err(error) = staged {
        let _ = fs::remove_dir_all(&staging);
        return Err(error.context("could not read the backup's songs, so nothing was restored"));
    }

    let had_shows = shows.exists();
    let journal = paths.data_dir.join(RESTORE_JOURNAL);
    let record = RestoreJournal {
        before: before.path.clone(),
        previous: previous.clone(),
        had_shows,
        stores: current.iter().map(|(s, _)| s.to_string()).collect(),
    };
    if let Err(error) = crate::atomic::save_json(&journal, &record) {
        let _ = fs::remove_dir_all(&staging);
        return Err(error.context("could not start the restore, so nothing was restored"));
    }
    // Undo everything done so far; returns what could not be undone.
    let undo = |shows_swapped: bool, written: &[&(&str, Option<Vec<u8>>)]| -> Vec<String> {
        let mut problems = Vec::new();
        for (store, old) in written.iter().rev() {
            let to = paths.config_dir.join(store);
            let result = match old {
                Some(bytes) => crate::atomic::save_bytes(&to, bytes),
                None => fs::remove_file(&to).map_err(Into::into),
            };
            if let Err(e) = result {
                problems.push(format!("{store}: {e}"));
            }
        }
        if shows_swapped {
            if let Err(e) = fs::rename(&shows, &staging) {
                problems.push(format!("Shows: {e}"));
            }
        }
        if had_shows && previous.exists() {
            if let Err(e) = fs::rename(&previous, &shows) {
                problems.push(format!("Shows: {e}"));
            }
        }
        let _ = fs::remove_dir_all(&staging);
        if problems.is_empty() {
            let _ = fs::remove_file(&journal);
        }
        problems
    };
    let failed = |error: anyhow::Error, problems: Vec<String>| -> anyhow::Error {
        if problems.is_empty() {
            error.context("the restore did not finish; the library was left as it was")
        } else {
            error.context(format!("the restore did not finish and could not be fully undone ({}); the library as it was is in the \"{}\" backup and will be put back when Canticle next opens", problems.join("; "), BackupReason::BeforeRestore.label()))
        }
    };

    if had_shows {
        if let Err(error) = fs::rename(&shows, &previous) {
            return Err(failed(
                anyhow::Error::from(error).context("could not move the current Shows folder aside"),
                undo(false, &[]),
            ));
        }
    }
    if let Err(error) = fs::rename(&staging, &shows) {
        return Err(failed(
            anyhow::Error::from(error).context("could not put the backup's Shows folder in place"),
            undo(false, &[]),
        ));
    }

    let mut written: Vec<&(&str, Option<Vec<u8>>)> = Vec::new();
    for entry in &current {
        let result = fs::read(chosen.path.join(entry.0))
            .map_err(anyhow::Error::from)
            .and_then(|bytes| crate::atomic::save_bytes(&paths.config_dir.join(entry.0), &bytes));
        if let Err(error) = result {
            return Err(failed(
                error.context(format!("could not restore {}", entry.0)),
                undo(true, &written),
            ));
        }
        written.push(entry);
    }
    // Nothing in the old Shows folder is deleted: it is kept with the "before restore"
    // snapshot (a rename, so no copying), including any file the snapshot left out.
    if had_shows {
        let _ = fs::rename(&previous, before.path.join(REPLACED_SHOWS_FOLDER));
    }
    let _ = fs::remove_file(&journal);
    Ok(before)
}

/// Songs in a snapshot's `Shows/` folder: `(file stem, title)`. Newest listing order is
/// the folder order; the UI sorts by title.
pub fn list_shows_in_backup(backup: &Path) -> Vec<(String, String)> {
    let Ok(entries) = fs::read_dir(backup.join("Shows")) else {
        return Vec::new();
    };
    let mut shows = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_show_file(&name) {
            continue;
        }
        let stem = Path::new(&name)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or(name);
        let title = fs::read(entry.path())
            .ok()
            .and_then(|bytes| serde_json::from_slice::<(String, serde_json::Value)>(&bytes).ok())
            .and_then(|(_, show)| show.get("name").and_then(|n| n.as_str()).map(str::to_owned))
            .unwrap_or_else(|| stem.clone());
        shows.push((stem, title));
    }
    shows.sort_by(|a, b| {
        a.1.to_lowercase()
            .cmp(&b.1.to_lowercase())
            .then_with(|| a.0.cmp(&b.0))
    });
    shows
}

/// Put one song from a snapshot back into the live library. Takes a full "before restore"
/// snapshot first. If that song's id is already in the catalog, its `.show` file is
/// overwritten in place (byte-for-byte from the snapshot). Otherwise the song is added
/// under a free filename (with a numbered suffix if needed) and registered in `shows.json`.
pub fn restore_one_show(
    paths: &DataPaths,
    backup: &Path,
    file_stem: &str,
) -> anyhow::Result<String> {
    anyhow::ensure!(
        !file_stem.is_empty()
            && !file_stem.contains('/')
            && !file_stem.contains('\\')
            && !file_stem.contains("..")
            && Path::new(file_stem)
                .file_name()
                .map(|n| n == Path::new(file_stem).as_os_str())
                .unwrap_or(false),
        "that song name is not valid"
    );
    let src = backup.join("Shows").join(format!("{file_stem}.show"));
    anyhow::ensure!(src.is_file(), "that song is not in the backup");
    let bytes = fs::read(&src).with_context(|| format!("could not read {}", src.display()))?;
    serde_json::from_slice::<serde::de::IgnoredAny>(&bytes)
        .with_context(|| format!("{file_stem}.show in that backup is damaged"))?;
    let (id, body): (String, serde_json::Value) = serde_json::from_slice(&bytes)
        .with_context(|| format!("{file_stem}.show in that backup is damaged"))?;
    anyhow::ensure!(
        !id.trim().is_empty(),
        "{file_stem}.show in that backup has no song id"
    );
    let title = body
        .get("name")
        .and_then(|n| n.as_str())
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .unwrap_or(file_stem);
    anyhow::ensure!(
        title != "."
            && title != ".."
            && !title
                .chars()
                .any(|c| c == '/' || c == '\\' || c.is_control()),
        "that song's name is not valid"
    );

    let _guard = BACKUP_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    create_backup_locked(paths, BackupReason::BeforeRestore)
        .context("could not back up the current library first, so nothing was restored")?;

    let catalog_path = paths.config_dir.join("shows.json");
    let catalog = if catalog_path.exists() {
        crate::shows::list_shows(paths)
            .context("could not read the song list, so nothing was restored")?
    } else {
        crate::shows::TrimmedShows::new()
    };

    let dest_name = if let Some(entry) = catalog.get(&id) {
        entry.name.clone()
    } else {
        unique_show_name(&catalog, &paths.shows_dir(), title)?
    };
    let dest = paths.shows_dir().join(format!("{dest_name}.show"));
    crate::atomic::save_bytes(&dest, &bytes).context("could not write the song back")?;

    if !catalog.contains_key(&id) {
        let mut catalog = catalog;
        let now = now_ms() as i64;
        let category = body
            .get("category")
            .and_then(|c| c.as_str())
            .map(str::to_owned);
        catalog.insert(
            id,
            crate::shows::TrimmedShow {
                name: dest_name.clone(),
                origin: body
                    .get("origin")
                    .and_then(|o| o.as_str())
                    .map(str::to_owned),
                category,
                timestamps: crate::shows::TrimmedTimestamps {
                    created: body
                        .get("timestamps")
                        .and_then(|t| t.get("created"))
                        .and_then(|c| c.as_i64())
                        .unwrap_or(now),
                    modified: body
                        .get("timestamps")
                        .and_then(|t| t.get("modified"))
                        .and_then(|c| c.as_i64()),
                    used: body
                        .get("timestamps")
                        .and_then(|t| t.get("used"))
                        .and_then(|c| c.as_i64()),
                    extra: Default::default(),
                },
                quick_access: body.get("quickAccess").cloned(),
                private: body.get("private").and_then(|p| p.as_bool()),
                locked: body.get("locked").and_then(|p| p.as_bool()),
                extra: Default::default(),
            },
        );
        crate::atomic::save_json(&catalog_path, &catalog)
            .context("could not update the song list")?;
    }
    Ok(dest_name)
}

fn unique_show_name(
    catalog: &crate::shows::TrimmedShows,
    shows_dir: &Path,
    title: &str,
) -> anyhow::Result<String> {
    let mut taken: std::collections::HashSet<String> =
        catalog.values().map(|e| e.name.to_lowercase()).collect();
    if let Ok(entries) = fs::read_dir(shows_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("show"))
            {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    taken.insert(stem.to_lowercase());
                }
            }
        }
    }
    let mut suffix = 1u64;
    loop {
        let name = if suffix == 1 {
            title.to_owned()
        } else {
            format!("{title} ({suffix})")
        };
        suffix = suffix
            .checked_add(1)
            .context("song name suffix exhausted")?;
        if taken.contains(&name.to_lowercase()) {
            continue;
        }
        match fs::symlink_metadata(shows_dir.join(format!("{name}.show"))) {
            Ok(_) => continue,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(name),
            Err(error) => return Err(error.into()),
        }
    }
}

/// Plans in a snapshot's `projects.json`: `(id, name)`, sorted by name.
pub fn list_plans_in_backup(backup: &Path) -> Vec<(String, String)> {
    let Ok(raw) = fs::read(backup.join("projects.json")) else {
        return Vec::new();
    };
    let Ok(file) = serde_json::from_slice::<canticle_model::ProjectsFile>(&raw) else {
        return Vec::new();
    };
    let mut plans: Vec<_> = file
        .projects
        .into_iter()
        .map(|(id, project)| (id, project.name))
        .collect();
    plans.sort_by(|a, b| {
        a.1.to_lowercase()
            .cmp(&b.1.to_lowercase())
            .then_with(|| a.0.cmp(&b.0))
    });
    plans
}

/// Put one plan from a snapshot back into the live `projects.json`. Takes a full
/// "before restore" snapshot first. Overwrites that plan id if it already exists.
pub fn restore_one_plan(paths: &DataPaths, backup: &Path, plan_id: &str) -> anyhow::Result<String> {
    anyhow::ensure!(
        !plan_id.is_empty()
            && !plan_id.contains('/')
            && !plan_id.contains('\\')
            && !plan_id.contains(".."),
        "that plan id is not valid"
    );
    let src = backup.join("projects.json");
    anyhow::ensure!(src.is_file(), "that backup has no plans file");
    let from = serde_json::from_slice::<canticle_model::ProjectsFile>(
        &fs::read(&src).with_context(|| format!("could not read {}", src.display()))?,
    )
    .context("projects.json in that backup is damaged")?;
    let plan = from
        .projects
        .get(plan_id)
        .cloned()
        .with_context(|| "that plan is not in the backup".to_string())?;
    let name = plan.name.clone();

    let _guard = BACKUP_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    create_backup_locked(paths, BackupReason::BeforeRestore)
        .context("could not back up the current library first, so nothing was restored")?;

    let projects_path = paths.config_dir.join("projects.json");
    let mut live = if projects_path.exists() {
        crate::projects::load_projects(paths)
            .context("could not read the live plans, so nothing was restored")?
    } else {
        canticle_model::ProjectsFile {
            projects: Default::default(),
            folders: from.folders.clone(),
            project_templates: Default::default(),
            extra: Default::default(),
        }
    };
    // Bring across a missing parent folder so the restored plan stays reachable in the tree.
    if let Some(folder) = from.folders.get(&plan.parent) {
        live.folders
            .entry(plan.parent.clone())
            .or_insert_with(|| folder.clone());
    }
    live.projects.insert(plan_id.to_owned(), plan);
    crate::projects::save_projects(&paths.config_dir, &live)
        .context("could not write the plan back")?;
    Ok(name)
}

/// At launch: finish undoing a restore that was interrupted (crash, power cut, Force
/// Quit) part-way, so the library is never left without its Shows folder or with songs
/// from one day and plans from another. Returns a message for the operator, if anything
/// was put back.
pub fn recover_interrupted_restore(paths: &DataPaths) -> Option<String> {
    let journal = paths.data_dir.join(RESTORE_JOURNAL);
    let record: RestoreJournal = serde_json::from_slice(&fs::read(&journal).ok()?).ok()?;
    let _guard = BACKUP_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let shows = paths.shows_dir();
    let mut problems = Vec::new();
    if record.had_shows && record.previous.exists() {
        if shows.exists() {
            let aside = paths
                .data_dir
                .join(format!(".Shows.interrupted-restore-{}", now_ms()));
            if let Err(e) = fs::rename(&shows, &aside) {
                problems.push(format!("Shows: {e}"));
            }
        }
        if !shows.exists() {
            if let Err(e) = fs::rename(&record.previous, &shows) {
                problems.push(format!("Shows: {e}"));
            }
        }
    }
    for store in &record.stores {
        let saved = record.before.join(store);
        let result = match fs::read(&saved) {
            Ok(bytes) => crate::atomic::save_bytes(&paths.config_dir.join(store), &bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        };
        if let Err(e) = result {
            problems.push(format!("{store}: {e}"));
        }
    }
    if problems.is_empty() {
        let _ = fs::remove_file(&journal);
        Some(
            "A restore was interrupted last time, so the library was put back as it was before it."
                .into(),
        )
    } else {
        Some(format!("A restore was interrupted last time and the library could not be fully put back ({}). The \"{}\" backup in Settings › Backups holds the library as it was.", problems.join("; "), BackupReason::BeforeRestore.label()))
    }
}

/// One extra-folder copy at a time, separate from [`BACKUP_LOCK`], so a slow drive
/// cannot hold up a restore or the next primary snapshot.
static EXTRA_COPY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Copy a finished primary snapshot into this library's folder under `chosen`.
/// Call only after the primary backup has succeeded. `chosen` must already exist
/// as a directory: a missing drive is an error, and nothing is created on the
/// boot disk in its place. Retention then runs only in this library's subfolder
/// and deletes only Canticle snapshots stamped with `library_id`.
pub fn mirror_backup(
    info: &BackupInfo,
    chosen: &Path,
    primary_root: &Path,
    library_id: &str,
) -> anyhow::Result<BackupInfo> {
    let _guard = EXTRA_COPY_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    anyhow::ensure!(
        valid_library_id(library_id),
        "the extra backup library id is not valid"
    );
    anyhow::ensure!(
        chosen.is_dir(),
        "the extra backup folder is missing ({})",
        chosen.display()
    );
    anyhow::ensure!(
        !paths_overlap(chosen, primary_root),
        "the extra backup folder overlaps the library backups folder"
    );
    let dest_parent = extra_snapshots_root(chosen);
    anyhow::ensure!(
        !paths_overlap(&dest_parent, primary_root),
        "the extra backup folder overlaps the library backups folder"
    );
    let dest_root = extra_library_root(chosen, library_id);
    anyhow::ensure!(
        !paths_overlap(&dest_root, primary_root),
        "the extra backup folder overlaps the library backups folder"
    );

    // Hold the primary snapshot still: copy it locally first so retention cannot
    // delete the source while the extra drive is being written.
    let staging = {
        let _guard = BACKUP_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        anyhow::ensure!(
            info.path.is_dir() && info.path.join(MANIFEST).is_file(),
            "the backup to copy is incomplete"
        );
        let staging = primary_root.join(format!(
            ".mirror-{}-{}.partial",
            std::process::id(),
            now_ms()
        ));
        copy_tree(&info.path, &staging, true)?;
        staging
    };
    let result = publish_extra_copy(info, &staging, &dest_root, library_id);
    let _ = fs::remove_dir_all(&staging);
    result
}

fn publish_extra_copy(
    info: &BackupInfo,
    staging: &Path,
    dest_root: &Path,
    library_id: &str,
) -> anyhow::Result<BackupInfo> {
    fs::create_dir_all(dest_root)
        .with_context(|| format!("could not create {}", dest_root.display()))?;
    remove_partials(dest_root);
    if let Some(free) = free_bytes(dest_root) {
        anyhow::ensure!(
            free >= MIN_FREE_BYTES,
            "the extra backup drive is almost full ({} MB free)",
            free / 1024 / 1024
        );
    }

    let name = info
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .context("the backup folder has no name")?;
    let done = dest_root.join(&name);
    if done.is_dir() {
        if let Some(existing) = read_backup(&done) {
            if existing.created == info.created
                && snapshot_library_id(&done).as_deref() == Some(library_id)
            {
                prune_library_snapshots(dest_root, library_id, Some(&done));
                return Ok(existing);
            }
        }
    }
    let dest_name = unique_name(dest_root, &name);
    let partial = dest_root.join(format!(".{dest_name} {}.partial", std::process::id()));
    let result = write_verified_copy(staging, &partial, info.shows, library_id).and_then(|()| {
        let finished = dest_root.join(&dest_name);
        fs::rename(&partial, &finished)
            .with_context(|| format!("could not finish {}", finished.display()))?;
        sync_dir(dest_root);
        let copied =
            read_backup(&finished).context("the extra backup's manifest could not be read back")?;
        anyhow::ensure!(
            copied.shows == info.shows,
            "the extra copy should hold {} songs but {} were found",
            info.shows,
            copied.shows
        );
        Ok(copied)
    });
    if result.is_err() {
        let _ = fs::remove_dir_all(&partial);
    }
    let copied = result?;
    prune_library_snapshots(dest_root, library_id, Some(&copied.path));
    Ok(copied)
}

/// Copy everything except the manifest, verify song count and file sizes, sync,
/// then write the manifest last so a half-written folder never looks complete.
fn write_verified_copy(
    from: &Path,
    to: &Path,
    expected_shows: usize,
    library_id: &str,
) -> anyhow::Result<()> {
    copy_tree(from, to, false)?;
    verify_copied_tree(from, to, expected_shows)?;
    sync_tree(to)?;
    let mut manifest: Manifest = serde_json::from_slice(
        &fs::read(from.join(MANIFEST)).context("the backup's manifest could not be read")?,
    )
    .context("the backup's manifest is damaged")?;
    anyhow::ensure!(
        manifest.app == "Canticle",
        "that backup is not a Canticle backup"
    );
    manifest.library_id = Some(library_id.to_owned());
    crate::atomic::save_json(&to.join(MANIFEST), &manifest)?;
    sync_file(&to.join(MANIFEST))?;
    sync_dir(to);
    anyhow::ensure!(
        to.join(MANIFEST).is_file(),
        "the extra copy's manifest was not written"
    );
    Ok(())
}

fn verify_copied_tree(from: &Path, to: &Path, expected_shows: usize) -> anyhow::Result<()> {
    verify_copied_sizes(from, to)?;
    let shows = count_show_files(&from.join("Shows"))?;
    anyhow::ensure!(
        shows == expected_shows,
        "the extra copy should hold {expected_shows} songs but {shows} were found"
    );
    let copied_shows = count_show_files(&to.join("Shows"))?;
    anyhow::ensure!(
        copied_shows == expected_shows,
        "the extra copy should hold {expected_shows} songs but {copied_shows} were found"
    );
    Ok(())
}

/// Size-check every copied file. Song counts are taken only from `Shows/`,
/// because a "before restore" snapshot also keeps the replaced Shows folder.
fn verify_copied_sizes(from: &Path, to: &Path) -> anyhow::Result<()> {
    for entry in fs::read_dir(from).with_context(|| format!("could not read {}", from.display()))? {
        let entry = entry?;
        let name = entry.file_name();
        if name == MANIFEST {
            continue;
        }
        let file_type = entry.file_type()?;
        let target = to.join(&name);
        if file_type.is_dir() {
            anyhow::ensure!(target.is_dir(), "missing folder {}", target.display());
            verify_copied_sizes(&entry.path(), &target)?;
        } else if file_type.is_file() {
            let source_len = entry.metadata()?.len();
            let copied = fs::metadata(&target)
                .with_context(|| format!("missing copied file {}", target.display()))?;
            anyhow::ensure!(
                copied.is_file() && copied.len() == source_len,
                "copied file {} is incomplete",
                target.display()
            );
        }
    }
    Ok(())
}

fn count_show_files(dir: &Path) -> anyhow::Result<usize> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Ok(0);
    };
    let mut shows = 0usize;
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_file() && is_show_file(&entry.file_name().to_string_lossy()) {
            shows += 1;
        }
    }
    Ok(shows)
}

/// Copy files and folders from `from` into `to`. Symbolic links are skipped so a
/// snapshot cannot pull in files from outside itself. When `include_manifest` is
/// false, `manifest.json` is left for the caller to write last.
fn copy_tree(from: &Path, to: &Path, include_manifest: bool) -> anyhow::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from).with_context(|| format!("could not read {}", from.display()))? {
        let entry = entry?;
        if !include_manifest && entry.file_name() == MANIFEST {
            continue;
        }
        let file_type = entry.file_type()?;
        let target = to.join(entry.file_name());
        if file_type.is_dir() {
            copy_tree(&entry.path(), &target, true)?;
        } else if file_type.is_file() {
            fs::copy(entry.path(), &target)
                .with_context(|| format!("could not copy {}", entry.path().display()))?;
        }
    }
    Ok(())
}

fn paths_overlap(a: &Path, b: &Path) -> bool {
    if same_file(a, b) {
        return true;
    }
    let a = real_path(a);
    let b = real_path(b);
    a == b || a.starts_with(&b) || b.starts_with(&a)
}

fn real_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| {
        path.parent()
            .and_then(|parent| fs::canonicalize(parent).ok())
            .map(|parent| parent.join(path.file_name().unwrap_or_default()))
            .unwrap_or_else(|| path.to_path_buf())
    })
}

fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(am), Ok(bm)) = (fs::metadata(a), fs::metadata(b)) {
            return am.dev() == bm.dev() && am.ino() == bm.ino();
        }
    }
    real_path(a) == real_path(b)
}

fn sync_file(path: &Path) -> anyhow::Result<()> {
    // Windows FlushFileBuffers needs a handle with write access. `File::open`
    // is read-only and returns Access is denied (os error 5).
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .and_then(|file| file.sync_all())
        .with_context(|| format!("could not sync {}", path.display()))
}

fn sync_dir(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        if let Ok(dir) = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(0x0200_0000) // FILE_FLAG_BACKUP_SEMANTICS
            .open(path)
        {
            let _ = dir.sync_all();
        }
    }
    #[cfg(not(windows))]
    if let Ok(dir) = fs::File::open(path) {
        let _ = dir.sync_all();
    }
}

fn sync_tree(path: &Path) -> anyhow::Result<()> {
    for entry in fs::read_dir(path).with_context(|| format!("could not read {}", path.display()))? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            sync_tree(&entry.path())?;
        } else if file_type.is_file() {
            sync_file(&entry.path())?;
        }
    }
    sync_dir(path);
    Ok(())
}

/// Copy the files of `from` into `to`, checking every song is complete JSON; returns how
/// many songs were copied.
fn copy_dir(from: &Path, to: &Path) -> anyhow::Result<usize> {
    fs::create_dir_all(to)?;
    let mut shows = 0;
    for entry in fs::read_dir(from).with_context(|| format!("could not read {}", from.display()))? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            let target = to.join(entry.file_name());
            fs::copy(entry.path(), &target)
                .with_context(|| format!("could not copy {}", entry.path().display()))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if is_show_file(&name) {
                serde_json::from_slice::<serde::de::IgnoredAny>(&fs::read(&target)?)
                    .with_context(|| format!("{name} in that backup is damaged"))?;
                shows += 1;
            }
        }
    }
    Ok(shows)
}

#[cfg(unix)]
fn free_bytes(path: &Path) -> Option<u64> {
    let output = std::process::Command::new("df")
        .arg("-k")
        .arg(path)
        .output()
        .ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    let available: u64 = text
        .lines()
        .nth(1)?
        .split_whitespace()
        .nth(3)?
        .parse()
        .ok()?;
    Some(available * 1024)
}

#[cfg(not(unix))]
fn free_bytes(_path: &Path) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn library(tag: &str) -> (Scratch, DataPaths) {
        let root = std::env::temp_dir().join(format!(
            "canticle-backup-{tag}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let paths = DataPaths {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
        };
        fs::create_dir_all(paths.shows_dir()).unwrap();
        fs::create_dir_all(&paths.config_dir).unwrap();
        fs::write(
            paths.shows_dir().join("Amazing Grace.show"),
            r#"["a",{"name":"Amazing Grace"}]"#,
        )
        .unwrap();
        fs::write(
            paths.shows_dir().join("Be Thou My Vision.show"),
            r#"["b",{"name":"Be Thou My Vision"}]"#,
        )
        .unwrap();
        fs::write(paths.config_dir.join("shows.json"), r#"{"a":{},"b":{}}"#).unwrap();
        fs::write(
            paths.config_dir.join("projects.json"),
            r#"{"projects":{"p1":{},"p2":{}},"folders":{}}"#,
        )
        .unwrap();
        fs::write(paths.config_dir.join("overlays.json"), r#"{}"#).unwrap();
        (Scratch(root), paths)
    }

    #[test]
    fn a_snapshot_copies_songs_and_plans_byte_for_byte() {
        let (_s, paths) = library("copy");
        let info = create_backup(&paths, BackupReason::Manual).unwrap();
        assert_eq!((info.shows, info.plans), (2, 2));
        assert!(info.skipped.is_empty());
        for name in ["Amazing Grace.show", "Be Thou My Vision.show"] {
            assert_eq!(
                fs::read(info.path.join("Shows").join(name)).unwrap(),
                fs::read(paths.shows_dir().join(name)).unwrap()
            );
        }
        assert_eq!(
            fs::read(info.path.join("projects.json")).unwrap(),
            fs::read(paths.config_dir.join("projects.json")).unwrap()
        );
        assert!(info.path.starts_with(backup_root(&paths)));
        assert_eq!(list_backups(&paths), vec![info]);
        assert!(newest_backup_age(&paths).unwrap() < Duration::from_secs(60));
    }

    #[test]
    fn a_damaged_file_is_skipped_and_listed() {
        let (_s, paths) = library("damaged");
        fs::write(
            paths.shows_dir().join("Half Saved.show"),
            r#"["c",{"name":"#,
        )
        .unwrap();
        let info = create_backup(&paths, BackupReason::Daily).unwrap();
        assert_eq!(info.shows, 2);
        assert_eq!(info.skipped.len(), 1);
        assert!(info.skipped[0].starts_with("Shows/Half Saved.show"));
        assert!(!info.path.join("Shows/Half Saved.show").exists());
    }

    /// A handle to a directory that can change its modified time. Windows opens a
    /// directory only with FILE_FLAG_BACKUP_SEMANTICS, and needs FILE_WRITE_ATTRIBUTES.
    fn open_dir(path: &Path) -> fs::File {
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .access_mode(0x0100) // FILE_WRITE_ATTRIBUTES
                .custom_flags(0x0200_0000) // FILE_FLAG_BACKUP_SEMANTICS
                .open(path)
                .unwrap()
        }
        #[cfg(not(windows))]
        fs::File::open(path).unwrap()
    }

    #[test]
    fn partial_snapshots_are_ignored_and_cleaned_up() {
        let (_s, paths) = library("partial");
        let root = backup_root(&paths);
        fs::create_dir_all(root.join(".2026-01-01 00-00-00 daily.partial/Shows")).unwrap();
        fs::create_dir_all(root.join(".another snapshot in progress.partial")).unwrap();
        let old = SystemTime::now() - Duration::from_secs(2 * 60 * 60);
        open_dir(&root.join(".2026-01-01 00-00-00 daily.partial"))
            .set_modified(old)
            .unwrap();
        fs::create_dir_all(root.join("not a backup")).unwrap();
        assert!(list_backups(&paths).is_empty());
        create_backup(&paths, BackupReason::Daily).unwrap();
        assert!(!root.join(".2026-01-01 00-00-00 daily.partial").exists());
        assert!(
            root.join(".another snapshot in progress.partial").exists(),
            "a snapshot still being made is left alone"
        );
        assert!(
            root.join("not a backup").exists(),
            "only our own folders are touched"
        );
        assert_eq!(list_backups(&paths).len(), 1);
    }

    const DAY: u64 = 24 * 60 * 60 * 1000;
    /// Wednesday 1 January 2020, in days since the Unix epoch. Retention groups weeks in
    /// seven-day blocks from the epoch (Thursday to Wednesday), so this day ends a block.
    const FIXED_DAY: u64 = 18_262;

    /// Noon, local time, on [`FIXED_DAY`]. Retention counts local days and weeks, so
    /// dating fake snapshots from the clock would change what is kept with the weekday.
    fn fixed_noon() -> u64 {
        let offset = time::UtcOffset::current_local_offset()
            .map(|o| i64::from(o.whole_seconds()))
            .unwrap_or(0);
        (FIXED_DAY * DAY + DAY / 2).saturating_add_signed(-offset * 1000)
    }

    fn fake_backup(paths: &DataPaths, name: &str, created: u64, reason: BackupReason) {
        let dir = backup_root(paths).join(name);
        fs::create_dir_all(&dir).unwrap();
        let manifest = Manifest {
            app: "Canticle".into(),
            version: "test".into(),
            created,
            reason,
            shows: 0,
            plans: 0,
            bytes: 0,
            skipped: vec![],
            library_id: None,
        };
        fs::write(dir.join(MANIFEST), serde_json::to_vec(&manifest).unwrap()).unwrap();
    }

    #[test]
    fn retention_keeps_recent_days_weeks_and_operations() {
        let (_s, paths) = library("retention");
        let today = fixed_noon();
        // Two a day for 60 days, plus 8 before-operation snapshots.
        for d in 0..60u64 {
            fake_backup(
                &paths,
                &format!("d{d} am"),
                today - d * DAY,
                BackupReason::Daily,
            );
            fake_backup(
                &paths,
                &format!("d{d} pm"),
                today - d * DAY - 1000,
                BackupReason::Manual,
            );
        }
        for n in 0..8u64 {
            fake_backup(
                &paths,
                &format!("op{n}"),
                today - n * 1000 - 500,
                BackupReason::BeforePlanningCenterUpdate,
            );
        }
        prune_backups(&paths);
        let left = list_backups(&paths);
        let routine: Vec<_> = left.iter().filter(|b| b.reason.is_routine()).collect();
        let ops = left.iter().filter(|b| !b.reason.is_routine()).count();
        assert_eq!(ops, 5);
        assert_eq!(routine.len(), 11, "7 days + 4 weeks");
        assert_eq!(
            left[0].path.file_name().unwrap(),
            "d0 am",
            "the newest is always kept"
        );
        assert!(
            routine
                .iter()
                .all(|b| b.path.to_string_lossy().ends_with(" am")),
            "the newest of each day"
        );
    }

    /// Snapshots written while the computer's clock was set ahead.
    #[test]
    fn a_future_dated_snapshot_does_not_count_as_todays_backup() {
        let (_s, paths) = library("future-age");
        let ahead = now_ms() + 30 * DAY;
        fake_backup(&paths, "ahead", ahead, BackupReason::Daily);
        assert_eq!(newest_backup_age(&paths), None);
        fake_backup(&paths, "old", now_ms() - 2 * DAY, BackupReason::Daily);
        assert!(newest_backup_age(&paths).unwrap() >= Duration::from_millis(2 * DAY));
    }

    #[test]
    fn a_snapshot_slightly_ahead_of_the_clock_counts_as_just_taken() {
        let (_s, paths) = library("skew-age");
        fake_backup(
            &paths,
            "skewed",
            now_ms() + CLOCK_SKEW_MS / 2,
            BackupReason::Daily,
        );
        assert_eq!(newest_backup_age(&paths), Some(Duration::ZERO));
    }

    #[test]
    fn future_dated_snapshots_do_not_push_out_real_ones() {
        let (_s, paths) = library("future-retention");
        let now = now_ms();
        // Enough to fill every daily, weekly and before-operation slot.
        for d in 1..=60u64 {
            fake_backup(
                &paths,
                &format!("ahead{d}"),
                now + d * DAY,
                BackupReason::Daily,
            );
        }
        for n in 1..=KEEP_PER_OPERATION as u64 {
            fake_backup(
                &paths,
                &format!("ahead-op{n}"),
                now + n * DAY,
                BackupReason::BeforeImport,
            );
        }
        let future = 60 + KEEP_PER_OPERATION;
        let daily = create_backup(&paths, BackupReason::Daily).unwrap();
        let op = create_backup(&paths, BackupReason::BeforeImport).unwrap();
        assert!(daily.path.exists(), "today's backup is kept");
        assert!(op.path.exists(), "the new before-import backup is kept");
        assert_eq!(
            list_backups(&paths).len(),
            future + 2,
            "no future-dated backup is deleted"
        );
    }

    #[test]
    fn restore_puts_the_library_back_and_can_be_undone() {
        let (_s, paths) = library("restore");
        let good = create_backup(&paths, BackupReason::Manual).unwrap();
        // Later: a song is changed, one is added, and plans are lost.
        fs::write(
            paths.shows_dir().join("Amazing Grace.show"),
            r#"["a",{"name":"Amazing Grace (edited)"}]"#,
        )
        .unwrap();
        fs::write(
            paths.shows_dir().join("New Song.show"),
            r#"["n",{"name":"New Song"}]"#,
        )
        .unwrap();
        fs::write(
            paths.config_dir.join("projects.json"),
            r#"{"projects":{},"folders":{}}"#,
        )
        .unwrap();

        let before = restore_backup(&paths, &good.path).unwrap();
        assert_eq!(before.reason, BackupReason::BeforeRestore);
        assert_eq!(
            fs::read(paths.shows_dir().join("Amazing Grace.show")).unwrap(),
            fs::read(good.path.join("Shows/Amazing Grace.show")).unwrap()
        );
        assert!(!paths.shows_dir().join("New Song.show").exists());
        assert_eq!(
            fs::read(paths.config_dir.join("projects.json")).unwrap(),
            fs::read(good.path.join("projects.json")).unwrap()
        );
        assert!(
            fs::read_dir(&paths.data_dir).unwrap().flatten().all(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                !n.starts_with(".Shows") && n != RESTORE_JOURNAL
            }),
            "no leftovers"
        );
        assert!(
            before
                .path
                .join(REPLACED_SHOWS_FOLDER)
                .join("New Song.show")
                .exists(),
            "the replaced Shows folder is kept with the before-restore snapshot"
        );

        // Undo the restore from the snapshot it took first.
        restore_backup(&paths, &before.path).unwrap();
        assert!(paths.shows_dir().join("New Song.show").exists());
        assert_eq!(
            fs::read_to_string(paths.config_dir.join("projects.json")).unwrap(),
            r#"{"projects":{},"folders":{}}"#
        );
    }

    #[test]
    fn restoring_the_oldest_kept_operation_snapshot_does_not_lose_it() {
        let (_s, paths) = library("oldest-op");
        let mut first = None;
        for _ in 0..KEEP_PER_OPERATION {
            let info = create_backup(&paths, BackupReason::BeforeRestore).unwrap();
            first.get_or_insert(info);
        }
        fs::write(
            paths.shows_dir().join("Later.show"),
            r#"["l",{"name":"Later"}]"#,
        )
        .unwrap();
        let first = first.unwrap();
        restore_backup(&paths, &first.path).unwrap();
        let mut names: Vec<_> = fs::read_dir(paths.shows_dir())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["Amazing Grace.show", "Be Thou My Vision.show"]);
    }

    #[test]
    fn restore_refuses_a_linked_shows_folder_and_a_backup_missing_a_setup_file() {
        let (_s, paths) = library("refuse-more");
        let good = create_backup(&paths, BackupReason::Manual).unwrap();
        let mut manifest: Manifest =
            serde_json::from_slice(&fs::read(good.path.join(MANIFEST)).unwrap()).unwrap();
        manifest.skipped = vec!["projects.json: not valid JSON".into()];
        let half = backup_root(&paths).join("half");
        fs::create_dir_all(&half).unwrap();
        fs::write(half.join(MANIFEST), serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert!(restore_backup(&paths, &half)
            .unwrap_err()
            .to_string()
            .contains("missing a setup file"));

        #[cfg(unix)]
        {
            let real = paths.data_dir.join("Synced Shows");
            fs::rename(paths.shows_dir(), &real).unwrap();
            std::os::unix::fs::symlink(&real, paths.shows_dir()).unwrap();
            assert!(restore_backup(&paths, &good.path)
                .unwrap_err()
                .to_string()
                .contains("link"));
            assert!(
                fs::symlink_metadata(paths.shows_dir())
                    .unwrap()
                    .file_type()
                    .is_symlink(),
                "left as it was"
            );
        }
    }

    #[test]
    fn snapshots_taken_at_the_same_time_both_finish() {
        let (_s, paths) = library("concurrent");
        let threads: Vec<_> = (0..4)
            .map(|i| {
                let paths = paths.clone();
                std::thread::spawn(move || {
                    create_backup(
                        &paths,
                        if i % 2 == 0 {
                            BackupReason::BeforeImport
                        } else {
                            BackupReason::Daily
                        },
                    )
                })
            })
            .collect();
        for t in threads {
            assert!(t.join().unwrap().is_ok());
        }
    }

    #[test]
    fn restore_keeps_every_file_of_the_replaced_shows_folder() {
        let (_s, paths) = library("keep-all");
        let good = create_backup(&paths, BackupReason::Manual).unwrap();
        fs::write(
            paths.shows_dir().join("Live.SHOW"),
            r#"["l",{"name":"Live"}]"#,
        )
        .unwrap();
        fs::write(
            paths.shows_dir().join("operator notes.txt"),
            "mic 3 is flaky",
        )
        .unwrap();
        let before = restore_backup(&paths, &good.path).unwrap();
        assert!(
            before.path.join("Shows/Live.SHOW").exists(),
            "upper-case .SHOW is backed up"
        );
        let kept = before.path.join(REPLACED_SHOWS_FOLDER);
        assert_eq!(
            fs::read_to_string(kept.join("operator notes.txt")).unwrap(),
            "mic 3 is flaky"
        );
        assert!(kept.join("Live.SHOW").exists());
        assert!(!paths.shows_dir().join("Live.SHOW").exists());
    }

    #[test]
    fn a_backup_with_a_damaged_song_is_refused() {
        let (_s, paths) = library("damaged-song");
        let good = create_backup(&paths, BackupReason::Manual).unwrap();
        fs::write(good.path.join("Shows/Amazing Grace.show"), "[\"a\",{").unwrap();
        let live = fs::read(paths.shows_dir().join("Amazing Grace.show")).unwrap();
        assert!(restore_backup(&paths, &good.path)
            .unwrap_err()
            .to_string()
            .contains("nothing was restored"));
        assert_eq!(
            fs::read(paths.shows_dir().join("Amazing Grace.show")).unwrap(),
            live
        );
        assert!(!paths.data_dir.join(RESTORE_JOURNAL).exists());
    }

    #[test]
    fn an_interrupted_restore_is_put_back_at_the_next_launch() {
        let (_s, paths) = library("interrupted");
        let original_projects = fs::read(paths.config_dir.join("projects.json")).unwrap();
        let before = create_backup(&paths, BackupReason::BeforeRestore).unwrap();
        // Simulate a crash right after the folders were swapped and one setup file written.
        let previous = paths.data_dir.join(".Shows.before-restore-1");
        fs::rename(paths.shows_dir(), &previous).unwrap();
        fs::create_dir_all(paths.shows_dir()).unwrap();
        fs::write(paths.shows_dir().join("From Backup.show"), "[]").unwrap();
        fs::write(paths.config_dir.join("projects.json"), r#"{"projects":{}}"#).unwrap();
        let record = RestoreJournal {
            before: before.path.clone(),
            previous: previous.clone(),
            had_shows: true,
            stores: vec!["projects.json".into(), "shows.json".into()],
        };
        fs::write(
            paths.data_dir.join(RESTORE_JOURNAL),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();

        let message = recover_interrupted_restore(&paths).unwrap();
        assert!(message.contains("put back"), "{message}");
        assert!(paths.shows_dir().join("Amazing Grace.show").exists());
        assert!(!paths.shows_dir().join("From Backup.show").exists());
        assert_eq!(
            fs::read(paths.config_dir.join("projects.json")).unwrap(),
            original_projects
        );
        assert!(!paths.data_dir.join(RESTORE_JOURNAL).exists());
        assert!(recover_interrupted_restore(&paths).is_none(), "only once");
    }

    #[test]
    fn a_damaged_backup_is_refused_before_anything_changes() {
        let (_s, paths) = library("refuse");
        let good = create_backup(&paths, BackupReason::Manual).unwrap();
        fs::write(good.path.join("projects.json"), "{").unwrap();
        let shows_before = fs::read(paths.shows_dir().join("Amazing Grace.show")).unwrap();
        assert!(restore_backup(&paths, &good.path).is_err());
        assert_eq!(
            fs::read(paths.shows_dir().join("Amazing Grace.show")).unwrap(),
            shows_before
        );
        assert_eq!(
            list_backups(&paths).len(),
            1,
            "no before-restore snapshot for a refused restore"
        );
        assert!(restore_backup(&paths, &backup_root(&paths).join("missing")).is_err());
    }
    #[test]
    fn restore_one_show_puts_back_a_deleted_song() {
        let (_s, paths) = library("one-show");
        fs::write(
            paths.config_dir.join("shows.json"),
            r#"{"a":{"name":"Amazing Grace","category":null,"timestamps":{"created":1}},"b":{"name":"Be Thou My Vision","category":null,"timestamps":{"created":1}}}"#,
        ).unwrap();
        let snap = create_backup(&paths, BackupReason::Manual).unwrap();
        fs::remove_file(paths.shows_dir().join("Amazing Grace.show")).unwrap();
        let mut catalog = crate::shows::list_shows(&paths).unwrap();
        catalog.remove("a");
        crate::atomic::save_json(&paths.config_dir.join("shows.json"), &catalog).unwrap();
        let name = restore_one_show(&paths, &snap.path, "Amazing Grace").unwrap();
        assert_eq!(name, "Amazing Grace");
        assert!(paths.shows_dir().join("Amazing Grace.show").exists());
        assert!(crate::shows::list_shows(&paths).unwrap().contains_key("a"));
        assert!(list_shows_in_backup(&snap.path)
            .iter()
            .any(|(stem, title)| stem == "Amazing Grace" && title == "Amazing Grace"));
    }

    #[test]
    fn restore_one_plan_puts_back_a_deleted_plan() {
        let (_s, paths) = library("one-plan");
        fs::write(
            paths.config_dir.join("projects.json"),
            r#"{"projects":{"sunday":{"name":"Sunday AM","created":1,"parent":"default","shows":[]},"midweek":{"name":"Wednesday","created":2,"parent":"default","shows":[{"id":"a"}]}},"folders":{"default":{"name":"Plans","parent":""}}}"#,
        ).unwrap();
        let snap = create_backup(&paths, BackupReason::Manual).unwrap();
        assert!(list_plans_in_backup(&snap.path)
            .iter()
            .any(|(id, name)| id == "sunday" && name == "Sunday AM"));
        let mut live = crate::projects::load_projects(&paths).unwrap();
        live.projects.remove("sunday");
        crate::projects::save_projects(&paths.config_dir, &live).unwrap();
        let name = restore_one_plan(&paths, &snap.path, "sunday").unwrap();
        assert_eq!(name, "Sunday AM");
        let restored = crate::projects::load_projects(&paths).unwrap();
        assert!(restored.projects.contains_key("sunday"));
        assert!(restored.projects.contains_key("midweek"));
        assert_eq!(
            restored.projects["midweek"].shows.len(),
            1,
            "the other plan was left alone"
        );
    }

    #[test]
    fn extra_folder_receives_a_copy_only_after_the_primary_snapshot() {
        let (_s, paths) = library("extra-copy");
        let extra = paths.data_dir.join("external-drive");
        fs::create_dir_all(&extra).unwrap();
        let info = create_backup(&paths, BackupReason::Manual).unwrap();
        assert!(
            list_snapshots(&extra_snapshots_root(&extra)).is_empty(),
            "create_backup writes only the primary folder"
        );
        let copied = mirror_backup(&info, &extra, &backup_root(&paths), "c0c0c0").unwrap();
        assert_eq!(copied.shows, info.shows);
        assert_eq!(copied.created, info.created);
        for name in ["Amazing Grace.show", "Be Thou My Vision.show"] {
            assert_eq!(
                fs::read(copied.path.join("Shows").join(name)).unwrap(),
                fs::read(info.path.join("Shows").join(name)).unwrap()
            );
        }
        assert_eq!(
            fs::read(copied.path.join("projects.json")).unwrap(),
            fs::read(info.path.join("projects.json")).unwrap()
        );
        assert_eq!(
            fs::read(copied.path.join("overlays.json")).unwrap(),
            fs::read(info.path.join("overlays.json")).unwrap()
        );
        assert!(copied
            .path
            .starts_with(extra_library_root(&extra, "c0c0c0")));
        assert_eq!(snapshot_library_id(&copied.path).as_deref(), Some("c0c0c0"));
    }

    #[test]
    fn a_missing_extra_folder_is_an_error_and_creates_nothing() {
        let (_s, paths) = library("extra-missing");
        let info = create_backup(&paths, BackupReason::Daily).unwrap();
        let missing = paths.data_dir.join("unplugged-drive");
        let error = mirror_backup(&info, &missing, &backup_root(&paths), "d1d1d1")
            .unwrap_err()
            .to_string();
        assert!(error.contains("missing"), "{error}");
        assert!(!missing.exists(), "a missing drive is not created on disk");
        assert_eq!(list_backups(&paths).len(), 1, "the primary backup stays");
    }

    #[test]
    fn extra_pruning_never_deletes_folders_canticle_did_not_create() {
        let (_s, paths) = library("extra-prune");
        let extra = paths.data_dir.join("usb");
        let parent = extra_snapshots_root(&extra);
        let root = extra_library_root(&extra, "aaa111");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&parent).unwrap();
        fs::create_dir_all(extra.join("Family Photos")).unwrap();
        fs::write(extra.join("Family Photos").join("hymn-sing.txt"), "keep").unwrap();
        fs::create_dir_all(root.join("not a backup")).unwrap();
        fs::write(root.join("not a backup").join("notes.txt"), "leave me").unwrap();
        fs::create_dir_all(parent.join("other-app")).unwrap();
        let foreign = Manifest {
            app: "OtherApp".into(),
            version: "1".into(),
            created: 1,
            reason: BackupReason::Daily,
            shows: 0,
            plans: 0,
            bytes: 0,
            skipped: vec![],
            library_id: None,
        };
        fs::write(
            parent.join("other-app").join(MANIFEST),
            serde_json::to_vec(&foreign).unwrap(),
        )
        .unwrap();

        let today = fixed_noon();
        for d in 0..20u64 {
            let dir = root.join(format!("old{d}"));
            fs::create_dir_all(&dir).unwrap();
            let manifest = Manifest {
                app: "Canticle".into(),
                version: "test".into(),
                created: today - d * DAY,
                reason: BackupReason::Daily,
                shows: 0,
                plans: 0,
                bytes: 0,
                skipped: vec![],
                library_id: Some("aaa111".into()),
            };
            fs::write(dir.join(MANIFEST), serde_json::to_vec(&manifest).unwrap()).unwrap();
        }

        let info = create_backup(&paths, BackupReason::Manual).unwrap();
        mirror_backup(&info, &extra, &backup_root(&paths), "aaa111").unwrap();

        assert!(
            extra.join("Family Photos").join("hymn-sing.txt").exists(),
            "files beside ProWorship Backups are left alone"
        );
        assert!(
            root.join("not a backup").join("notes.txt").exists(),
            "a folder without a Canticle manifest is never deleted"
        );
        assert!(
            parent.join("other-app").join(MANIFEST).exists(),
            "another app's snapshot is never deleted"
        );
        let kept = list_snapshots(&root);
        assert!(
            kept.iter().any(|b| b.created == info.created),
            "the copy just written is kept"
        );
        let mut old: Vec<_> = kept
            .iter()
            .filter(|b| b.created != info.created)
            .map(|b| b.path.file_name().unwrap().to_str().unwrap())
            .collect();
        old.sort_unstable();
        // The copy takes one of the 7 days, leaving old0 to old5; old7 and old14 are
        // the newest of the two earlier weeks.
        assert_eq!(
            old,
            ["old0", "old1", "old14", "old2", "old3", "old4", "old5", "old7"],
            "old Canticle snapshots in the extra folder are pruned"
        );
        assert!(
            !root.join("old19").exists(),
            "the oldest extra snapshot is removed"
        );
    }

    #[test]
    fn extra_folder_cannot_be_the_primary_backups_folder() {
        let (_s, paths) = library("extra-same");
        let info = create_backup(&paths, BackupReason::Manual).unwrap();
        let error = mirror_backup(&info, &backup_root(&paths), &backup_root(&paths), "e2e2e2")
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("overlaps the library backups folder")
                || error.contains("same as the library backups folder"),
            "{error}"
        );
    }

    #[test]
    fn two_libraries_sharing_an_extra_folder_do_not_prune_each_other() {
        let (_s, paths) = library("two-libs");
        let extra = paths.data_dir.join("shared-drive");
        fs::create_dir_all(&extra).unwrap();
        let other = extra_library_root(&extra, "bbb222");
        fs::create_dir_all(&other).unwrap();
        let today = fixed_noon();
        for d in 0..20u64 {
            let dir = other.join(format!("old{d}"));
            fs::create_dir_all(&dir).unwrap();
            let manifest = Manifest {
                app: "Canticle".into(),
                version: "test".into(),
                created: today - d * DAY,
                reason: BackupReason::Daily,
                shows: 0,
                plans: 0,
                bytes: 0,
                skipped: vec![],
                library_id: Some("bbb222".into()),
            };
            fs::write(dir.join(MANIFEST), serde_json::to_vec(&manifest).unwrap()).unwrap();
        }
        let info = create_backup(&paths, BackupReason::Manual).unwrap();
        mirror_backup(&info, &extra, &backup_root(&paths), "aaa111").unwrap();
        assert!(
            other.join("old19").join(MANIFEST).exists(),
            "the other library's oldest snapshot stays"
        );
        assert_eq!(list_snapshots(&other).len(), 20);
    }

    #[test]
    fn an_incomplete_extra_copy_is_not_published() {
        let (_s, paths) = library("extra-incomplete");
        let extra = paths.data_dir.join("external-drive");
        fs::create_dir_all(&extra).unwrap();
        let info = create_backup(&paths, BackupReason::Manual).unwrap();
        fs::remove_file(info.path.join("Shows/Amazing Grace.show")).unwrap();
        let error = mirror_backup(&info, &extra, &backup_root(&paths), "f3f3f3")
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("songs") || error.contains("incomplete") || error.contains("missing"),
            "{error}"
        );
        assert!(
            list_snapshots(&extra_library_root(&extra, "f3f3f3")).is_empty(),
            "a half-written extra copy is not listed as a backup"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_cannot_make_the_extra_folder_the_primary() {
        let (_s, paths) = library("extra-symlink");
        let info = create_backup(&paths, BackupReason::Manual).unwrap();
        let link = paths.data_dir.join("extra-link");
        std::os::unix::fs::symlink(backup_root(&paths), &link).unwrap();
        let error = mirror_backup(&info, &link, &backup_root(&paths), "a4a4a4")
            .unwrap_err()
            .to_string();
        assert!(error.contains("overlaps"), "{error}");
    }

    #[test]
    fn a_before_restore_snapshot_can_be_mirrored() {
        let (_s, paths) = library("extra-restore");
        let extra = paths.data_dir.join("external-drive");
        fs::create_dir_all(&extra).unwrap();
        let good = create_backup(&paths, BackupReason::Manual).unwrap();
        fs::write(
            paths.shows_dir().join("Amazing Grace.show"),
            r#"["a",{"name":"Amazing Grace (edited)"}]"#,
        )
        .unwrap();
        let before = restore_backup(&paths, &good.path).unwrap();
        assert!(
            before.path.join(REPLACED_SHOWS_FOLDER).is_dir(),
            "the replaced Shows folder is kept with the before-restore snapshot"
        );
        let copied = mirror_backup(&before, &extra, &backup_root(&paths), "b5b5b5").unwrap();
        assert_eq!(copied.shows, before.shows);
        assert!(copied.path.join("Shows/Amazing Grace.show").exists());
        assert!(
            copied.path.join(REPLACED_SHOWS_FOLDER).is_dir(),
            "the replaced Shows folder is copied too"
        );
    }
}

//! Offer to resume live state after an unclean exit.
//!
//! The live item, slide, clear-layer flags and selected plan are written atomically
//! whenever they change. Disk work runs on a worker thread so the UI never waits.
//! After a crash the next launch only *offers* "Resume where you were" in the
//! control window. Resume restores the plan, item and slide in that window and
//! never sends anything to an output. A normal quit, a snapshot older than 12
//! hours, or show/slide IDs that no longer match, offers nothing.
//!
//! There is no supervisor process and no automatic restart.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use canticle_model::{LayoutCursor, Show};
use eframe::egui;
use serde::{Deserialize, Serialize};

use super::{theme, CanticleApp, ClearLayer, LibraryNotice, LibraryTab, OutputWindow};

/// Session file in the ProWorship data folder (legacy name kept on purpose).
pub(crate) const LIVE_STATE_FILE: &str = "proworship-live-state.json";
/// Exclusive lock so two Canticle processes do not share one live-state file.
pub(crate) const LIVE_STATE_LOCK: &str = "proworship-live-state.lock";
/// Snapshots older than this are ignored, even after an unclean exit.
pub(crate) const MAX_AGE: Duration = Duration::from_secs(12 * 60 * 60);
/// Refuse to load a live-state file larger than this.
pub(crate) const MAX_STATE_BYTES: u64 = 64 * 1024;
const WRITER_IDLE: Duration = Duration::from_millis(50);

/// Clear-layer flags for the audience outputs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClearLayers {
    #[serde(default)]
    pub text: bool,
    #[serde(default)]
    pub background: bool,
    #[serde(default)]
    pub effect: bool,
}

/// What was live, and whether the process is still running.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LiveSnapshot {
    #[serde(default)]
    pub running: bool,
    #[serde(default)]
    pub saved_at_ms: u64,
    /// True once a slide or sourceless text has actually been presented.
    #[serde(default)]
    pub presented: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_id: Option<String>,
    /// Live plan entry, not the sidebar selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_entry: Option<usize>,
    /// Show id of the live plan entry, used to rematch after a reorder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_entry_show_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slide_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slide_index: Option<usize>,
    #[serde(default)]
    pub cleared: ClearLayers,
    /// Scripture or other sourceless live content. Resume never puts this on an output.
    #[serde(default)]
    pub sourceless_live: bool,
}

impl LiveSnapshot {
    /// True when something was presented and there is a plan, item or slide to restore.
    pub(crate) fn has_content(&self) -> bool {
        self.presented
            && (self.plan_id.is_some()
                || self.item_id.is_some()
                || self.slide_id.is_some()
                || self.sourceless_live)
    }

    fn same_live_fields(&self, other: &Self) -> bool {
        self.presented == other.presented
            && self.plan_id == other.plan_id
            && self.plan_entry == other.plan_entry
            && self.plan_entry_show_id == other.plan_entry_show_id
            && self.item_id == other.item_id
            && self.layout_id == other.layout_id
            && self.slide_id == other.slide_id
            && self.slide_index == other.slide_index
            && self.cleared == other.cleared
            && self.sourceless_live == other.sourceless_live
    }
}

/// Cheap fields compared every frame before any show is consulted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct CheapLiveKey {
    presented: bool,
    plan_id: Option<String>,
    plan_entry: Option<usize>,
    plan_entry_show_id: Option<String>,
    item_id: Option<String>,
    layout_id: Option<String>,
    slide_id: Option<String>,
    slide_index: Option<usize>,
    cleared: ClearLayers,
    sourceless_live: bool,
}

/// Why a saved slide cannot be shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SlideMatch {
    /// The saved slide id is still in the show.
    Found { layout_id: String, index: usize },
    /// The item exists, but that slide id is gone.
    Missing,
}

/// Result of restoring a snapshot into the control window. Outputs are never touched.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ResumeOutcome {
    pub restored_plan: bool,
    pub restored_item: bool,
    pub restored_slide: bool,
    pub notice: Option<String>,
}

/// In-memory session: persistence, the background writer, and a pending resume offer.
pub(crate) struct LiveRestore {
    persist: bool,
    background: bool,
    dir: Option<PathBuf>,
    last_queued: Option<LiveSnapshot>,
    last_cheap: Option<CheapLiveKey>,
    pending_resume: Option<LiveSnapshot>,
    /// Clears restored into the control window, reapplied when an output opens.
    restored_clears: Option<ClearLayers>,
    writer: Option<Writer>,
    lock: Option<LiveLock>,
    /// Tests can drop the app without marking a clean quit.
    leave_running_on_drop: bool,
    closed: bool,
}

impl Default for LiveRestore {
    fn default() -> Self {
        Self {
            persist: false,
            background: true,
            dir: None,
            last_queued: None,
            last_cheap: None,
            pending_resume: None,
            restored_clears: None,
            writer: None,
            lock: None,
            leave_running_on_drop: false,
            closed: false,
        }
    }
}

struct Writer {
    tx: Sender<WriterMsg>,
    join: Option<JoinHandle<()>>,
}

enum WriterMsg {
    Save(LiveSnapshot),
    Flush(Sender<()>),
    Stop,
}

enum Drain {
    Continue,
    Stop,
}

impl Writer {
    fn start(dir: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel();
        let join = thread::Builder::new()
            .name("canticle-live-restore".into())
            .spawn(move || writer_loop(dir, rx))
            .ok();
        Self { tx, join }
    }

    fn save(&self, snapshot: LiveSnapshot) {
        let _ = self.tx.send(WriterMsg::Save(snapshot));
    }

    fn flush(&self) {
        let (done_tx, done_rx) = mpsc::channel();
        if self.tx.send(WriterMsg::Flush(done_tx)).is_ok() {
            let _ = done_rx.recv_timeout(Duration::from_secs(2));
        }
    }

    fn stop(mut self) {
        let _ = self.tx.send(WriterMsg::Stop);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn drain_pending(
    dir: &Path,
    rx: &mpsc::Receiver<WriterMsg>,
    pending: &mut Option<LiveSnapshot>,
) -> Drain {
    loop {
        match rx.try_recv() {
            Ok(WriterMsg::Save(snapshot)) => *pending = Some(snapshot),
            Ok(WriterMsg::Flush(done)) => {
                if let Some(snapshot) = pending.take() {
                    let _ = save_snapshot(dir, &snapshot);
                }
                let _ = done.send(());
            }
            Ok(WriterMsg::Stop) => {
                if let Some(snapshot) = pending.take() {
                    let _ = save_snapshot(dir, &snapshot);
                }
                return Drain::Stop;
            }
            Err(TryRecvError::Empty) => return Drain::Continue,
            Err(TryRecvError::Disconnected) => {
                if let Some(snapshot) = pending.take() {
                    let _ = save_snapshot(dir, &snapshot);
                }
                return Drain::Stop;
            }
        }
    }
}

fn writer_loop(dir: PathBuf, rx: mpsc::Receiver<WriterMsg>) {
    let mut pending: Option<LiveSnapshot> = None;
    loop {
        let msg = if pending.is_some() {
            match rx.recv_timeout(WRITER_IDLE) {
                Ok(msg) => Some(msg),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match rx.recv() {
                Ok(msg) => Some(msg),
                Err(_) => break,
            }
        };
        match msg {
            Some(WriterMsg::Save(snapshot)) => {
                pending = Some(snapshot);
                if matches!(drain_pending(&dir, &rx, &mut pending), Drain::Stop) {
                    break;
                }
            }
            Some(WriterMsg::Flush(done)) => {
                if matches!(drain_pending(&dir, &rx, &mut pending), Drain::Stop) {
                    let _ = done.send(());
                    break;
                }
                if let Some(snapshot) = pending.take() {
                    let _ = save_snapshot(&dir, &snapshot);
                }
                let _ = done.send(());
            }
            Some(WriterMsg::Stop) => {
                let _ = drain_pending(&dir, &rx, &mut pending);
                if let Some(snapshot) = pending.take() {
                    let _ = save_snapshot(&dir, &snapshot);
                }
                break;
            }
            None => {
                if let Some(snapshot) = pending.take() {
                    let _ = save_snapshot(&dir, &snapshot);
                }
            }
        }
    }
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn state_path(dir: &Path) -> PathBuf {
    dir.join(LIVE_STATE_FILE)
}

pub(crate) fn lock_path(dir: &Path) -> PathBuf {
    dir.join(LIVE_STATE_LOCK)
}

/// The held session lock. Unlocked, not just closed, when given up: a process being
/// spawned has a copy of every open file until it execs, and that copy would keep it.
pub(crate) struct LiveLock(File);

impl Drop for LiveLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub(crate) fn try_lock(dir: &Path) -> Option<LiveLock> {
    open_locked(dir).map(LiveLock)
}

fn open_locked(dir: &Path) -> Option<File> {
    std::fs::create_dir_all(dir).ok()?;
    let path = lock_path(dir);
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&path)
            .ok()?;
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        (rc == 0).then_some(file)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .share_mode(0)
            .open(&path)
            .ok()
    }
    #[cfg(not(any(unix, windows)))]
    {
        OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&path)
            .ok()
    }
}

pub(crate) fn load_snapshot(dir: &Path) -> Option<LiveSnapshot> {
    let path = state_path(dir);
    let meta = std::fs::metadata(&path).ok()?;
    if meta.len() > MAX_STATE_BYTES {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub(crate) fn save_snapshot(dir: &Path, snapshot: &LiveSnapshot) -> anyhow::Result<()> {
    canticle_store::save_prefs(&state_path(dir), snapshot)
}

/// True when the snapshot is an unclean, recent save with something to restore.
pub(crate) fn snapshot_is_fresh_crash(snapshot: &LiveSnapshot, now_ms: u64) -> bool {
    if !snapshot.running || !snapshot.has_content() {
        return false;
    }
    if snapshot.saved_at_ms > now_ms {
        return false;
    }
    now_ms.saturating_sub(snapshot.saved_at_ms) <= MAX_AGE.as_millis() as u64
}

/// Find the saved slide by id. Never returns a different slide at the old index.
pub(crate) fn match_slide(
    show: &Show,
    layout_id: Option<&str>,
    slide_id: &str,
    saved_index: Option<usize>,
) -> SlideMatch {
    if slide_id.is_empty() {
        return SlideMatch::Missing;
    }
    let layout_ids: Vec<String> = layout_id
        .filter(|id| show.layouts.contains_key(*id))
        .map(|id| vec![id.to_string()])
        .unwrap_or_else(|| {
            let mut ids = Vec::new();
            if show.layouts.contains_key(&show.settings.active_layout) {
                ids.push(show.settings.active_layout.clone());
            }
            for id in show.layouts.keys() {
                if !ids.iter().any(|existing| existing == id) {
                    ids.push(id.clone());
                }
            }
            ids
        });
    for layout_id in layout_ids {
        let Some(layout) = show.layouts.get(&layout_id) else {
            continue;
        };
        if let Some(index) = saved_index {
            if layout
                .slides
                .get(index)
                .is_some_and(|slide| slide.id == slide_id)
            {
                return SlideMatch::Found { layout_id, index };
            }
        }
        if let Some(index) = layout.slides.iter().position(|slide| slide.id == slide_id) {
            return SlideMatch::Found { layout_id, index };
        }
    }
    SlideMatch::Missing
}

pub(crate) fn slide_id_at(show: &Show, cursor: &LayoutCursor, index: usize) -> Option<String> {
    cursor
        .layout(show)
        .and_then(|layout| layout.slides.get(index))
        .map(|slide| slide.id.clone())
}

/// Match a live plan entry by show id so a reordered plan does not pick the wrong item.
pub(crate) fn match_plan_entry(
    plan: &canticle_model::Project,
    saved_entry: Option<usize>,
    show_id: Option<&str>,
) -> Option<usize> {
    if let Some(show_id) = show_id.filter(|id| !id.is_empty()) {
        if let Some(index) = saved_entry {
            if plan
                .shows
                .get(index)
                .is_some_and(|entry| entry.show_ref.id == show_id)
            {
                return Some(index);
            }
        }
        return plan
            .shows
            .iter()
            .position(|entry| entry.show_ref.id == show_id);
    }
    saved_entry.filter(|&index| index < plan.shows.len())
}

impl LiveRestore {
    #[cfg(test)]
    pub(crate) fn pending_resume(&self) -> Option<&LiveSnapshot> {
        self.pending_resume.as_ref()
    }

    pub(crate) fn holds_outputs(&self) -> bool {
        self.pending_resume.is_some()
    }

    pub(crate) fn persist_enabled(&self) -> bool {
        self.persist
    }

    pub(crate) fn set_persist(&mut self, persist: bool) {
        self.persist = persist;
    }

    fn start(&mut self, dir: PathBuf, background: bool, now_ms: u64, offer: Option<LiveSnapshot>) {
        self.persist = true;
        self.background = background;
        self.dir = Some(dir.clone());
        self.closed = false;
        self.leave_running_on_drop = false;
        self.pending_resume = offer.clone();
        self.restored_clears = None;
        if background {
            self.writer = Some(Writer::start(dir.clone()));
        }
        // Mark this process running. Keep the crash snapshot until the operator
        // resumes or dismisses, so a second crash still has something to offer.
        let mut session = if let Some(snapshot) = offer {
            snapshot
        } else {
            LiveSnapshot {
                running: true,
                saved_at_ms: now_ms,
                ..LiveSnapshot::default()
            }
        };
        session.running = true;
        self.write_now(&session);
        self.last_queued = Some(session);
    }

    fn write_now(&self, snapshot: &LiveSnapshot) {
        let Some(dir) = &self.dir else { return };
        if self.background {
            if let Some(writer) = &self.writer {
                writer.save(snapshot.clone());
                return;
            }
        }
        let _ = save_snapshot(dir, snapshot);
    }

    fn queue(&mut self, mut snapshot: LiveSnapshot, now_ms: u64) {
        if !self.persist || self.pending_resume.is_some() || self.closed {
            return;
        }
        if self
            .last_queued
            .as_ref()
            .is_some_and(|last| last.same_live_fields(&snapshot) && last.running)
        {
            return;
        }
        snapshot.running = true;
        snapshot.saved_at_ms = now_ms;
        self.write_now(&snapshot);
        self.last_queued = Some(snapshot);
    }

    fn flush(&self) {
        if let Some(writer) = &self.writer {
            writer.flush();
        }
    }

    fn finish_clean(&mut self, mut snapshot: LiveSnapshot, now_ms: u64) {
        if !self.persist || self.closed {
            return;
        }
        self.flush();
        snapshot.running = false;
        snapshot.saved_at_ms = now_ms;
        if let Some(dir) = &self.dir {
            let _ = save_snapshot(dir, &snapshot);
        }
        self.closed = true;
        self.pending_resume = None;
        self.restored_clears = None;
        if let Some(writer) = self.writer.take() {
            writer.stop();
        }
        self.lock = None;
    }

    fn dismiss_resume(&mut self) {
        self.pending_resume = None;
        self.last_queued = None;
        self.last_cheap = None;
    }
}

impl Drop for LiveRestore {
    fn drop(&mut self) {
        if let Some(writer) = self.writer.take() {
            writer.stop();
        }
    }
}

impl CanticleApp {
    /// Load any crash snapshot and mark this process running. Capture runs skip this.
    pub(super) fn start_live_session(&mut self) {
        if self.capture.is_some() {
            return;
        }
        self.begin_live_session(true);
    }

    #[cfg(test)]
    pub(crate) fn start_live_session_for_test(&mut self) {
        self.begin_live_session(false);
    }

    fn begin_live_session(&mut self, background: bool) {
        let Some(dir) = self.paths.as_ref().ok().map(|p| p.config_dir.clone()) else {
            return;
        };
        let Some(lock) = try_lock(&dir) else {
            return;
        };
        self.live_restore.lock = Some(lock);
        let now = now_ms();
        let offer = load_snapshot(&dir).filter(|snapshot| self.can_offer_resume(snapshot, now));
        self.live_restore.start(dir, background, now, offer);
    }

    /// Offer only after an unclean exit, a fresh snapshot, and matching show/slide IDs.
    fn can_offer_resume(&self, snapshot: &LiveSnapshot, now_ms: u64) -> bool {
        if !snapshot_is_fresh_crash(snapshot, now_ms) {
            return false;
        }
        if let Some(item_id) = snapshot.item_id.as_deref() {
            let Some(listing) = self.listings.iter().find(|listing| listing.id == item_id) else {
                return false;
            };
            if let Some(slide_id) = snapshot.slide_id.as_deref() {
                let Ok(paths) = &self.paths else {
                    return false;
                };
                let Ok((_, show)) = canticle_store::load_show(&paths.shows_dir(), &listing.name)
                else {
                    return false;
                };
                if matches!(
                    match_slide(
                        &show,
                        snapshot.layout_id.as_deref(),
                        slide_id,
                        snapshot.slide_index
                    ),
                    SlideMatch::Missing
                ) {
                    return false;
                }
            }
            return true;
        }
        snapshot.sourceless_live
            || snapshot.plan_id.as_ref().is_some_and(|plan_id| {
                self.projects
                    .as_ref()
                    .is_some_and(|projects| projects.projects.contains_key(plan_id))
            })
    }

    /// Snapshot the current live item, slide, clears and plan; save if they changed.
    pub(crate) fn note_live_state_if_changed(&mut self) {
        if !self.live_restore.persist || self.practice_active() {
            return;
        }
        let cheap = self.cheap_live_key();
        if self.live_restore.last_cheap.as_ref() == Some(&cheap) {
            return;
        }
        if cheap.slide_index.is_some() && !cheap.cleared.text {
            self.live_restore.restored_clears = None;
        }
        let snapshot = self.snapshot_from_cheap(cheap.clone());
        self.live_restore.last_cheap = Some(cheap);
        self.live_restore.queue(snapshot, now_ms());
    }

    pub(super) fn finish_live_session_clean(&mut self) {
        if self.live_restore.leave_running_on_drop || std::thread::panicking() {
            self.live_restore.flush();
            return;
        }
        let snapshot = if self.live_restore.pending_resume.is_some() {
            self.live_restore
                .pending_resume
                .clone()
                .unwrap_or_else(|| self.capture_live_snapshot())
        } else {
            self.capture_live_snapshot()
        };
        self.live_restore.finish_clean(snapshot, now_ms());
    }

    pub(super) fn outputs_held_for_resume(&self) -> bool {
        self.live_restore.holds_outputs()
    }

    fn cheap_live_key(&self) -> CheapLiveKey {
        let live_output = self.outputs.iter().find(|output| {
            output.source.is_some()
                || output.cleared_text
                || output.cleared_background
                || output.cleared_effect
                || !output.text.trim().is_empty()
        });
        let presented = live_output.is_some() || self.plan_live_show.is_some();
        let item_id = live_output
            .and_then(|output| output.source.clone())
            .or_else(|| self.plan_live_show.clone());
        let (layout_id, slide_index, slide_id) = if let Some(output) = live_output {
            (
                output.show_layout.clone(),
                output.slide_index,
                output.slide_id.clone(),
            )
        } else if item_id.as_ref().is_some_and(|id| {
            self.selected
                .and_then(|i| self.listings.get(i))
                .is_some_and(|listing| listing.id == *id)
        }) {
            (
                self.current_cursor
                    .as_ref()
                    .map(|cursor| cursor.layout_id.clone()),
                self.current_cursor.as_ref().map(|cursor| cursor.index),
                None,
            )
        } else {
            (None, None, None)
        };
        let cleared = live_output
            .map(|output| ClearLayers {
                text: output.cleared_text
                    || (output.slide_index.is_none() && output.source.is_some()),
                background: output.cleared_background,
                effect: output.cleared_effect,
            })
            .unwrap_or_default();
        let sourceless_live = live_output
            .is_some_and(|output| output.source.is_none() && !output.text.trim().is_empty());
        let (plan_id, plan_entry, plan_entry_show_id) = self
            .plan_live_entry
            .as_ref()
            .map(|(plan, entry)| {
                let show_id = self
                    .projects
                    .as_ref()
                    .and_then(|projects| projects.projects.get(plan))
                    .and_then(|project| project.shows.get(*entry))
                    .map(|entry| entry.show_ref.id.clone());
                (Some(plan.clone()), Some(*entry), show_id)
            })
            .unwrap_or((self.selected_plan.clone(), None, None));
        CheapLiveKey {
            presented,
            plan_id,
            plan_entry,
            plan_entry_show_id,
            item_id,
            layout_id,
            slide_id,
            slide_index,
            cleared,
            sourceless_live,
        }
    }

    fn snapshot_from_cheap(&self, cheap: CheapLiveKey) -> LiveSnapshot {
        let slide_id = cheap.slide_id.clone().or_else(|| {
            let item_id = cheap.item_id.as_deref()?;
            let listing = self.listings.iter().find(|listing| listing.id == item_id)?;
            let index = cheap.slide_index?;
            let layout = cheap.layout_id.clone().or_else(|| {
                self.plan_show_cache
                    .get(&listing.name)
                    .map(|(_, show)| show.settings.active_layout.clone())
            })?;
            let cursor = LayoutCursor {
                layout_id: layout,
                index,
            };
            if let Some((_, show)) = self.plan_show_cache.get(&listing.name) {
                return slide_id_at(show, &cursor, index);
            }
            if self
                .selected
                .and_then(|i| self.listings.get(i))
                .is_some_and(|selected| selected.id == listing.id)
            {
                let show = self.load_selected_show()?;
                return slide_id_at(&show, &cursor, index);
            }
            None
        });
        LiveSnapshot {
            running: true,
            saved_at_ms: now_ms(),
            presented: cheap.presented,
            plan_id: cheap.plan_id,
            plan_entry: cheap.plan_entry,
            plan_entry_show_id: cheap.plan_entry_show_id,
            item_id: cheap.item_id,
            layout_id: cheap.layout_id,
            slide_id,
            slide_index: cheap.slide_index,
            cleared: cheap.cleared,
            sourceless_live: cheap.sourceless_live,
        }
    }

    fn capture_live_snapshot(&self) -> LiveSnapshot {
        self.snapshot_from_cheap(self.cheap_live_key())
    }

    /// Restore plan, item and slide in the control window. Never presents to outputs.
    pub(super) fn apply_live_snapshot(&mut self, snapshot: &LiveSnapshot) -> ResumeOutcome {
        let mut outcome = ResumeOutcome::default();
        if let Some(plan_id) = snapshot.plan_id.as_deref() {
            let matched = self
                .projects
                .as_ref()
                .and_then(|projects| projects.projects.get(plan_id))
                .and_then(|plan| {
                    match_plan_entry(
                        plan,
                        snapshot.plan_entry,
                        snapshot.plan_entry_show_id.as_deref(),
                    )
                });
            let plan_exists = self
                .projects
                .as_ref()
                .is_some_and(|projects| projects.projects.contains_key(plan_id));
            if plan_exists {
                self.library_tab = LibraryTab::Plans;
                self.selected_plan = Some(plan_id.to_string());
                self.selected_plan_entry = matched;
                self.plan_live_entry = matched.map(|entry| (plan_id.to_string(), entry));
                self.plan_live_item_id =
                    matched.and_then(|entry| self.ensure_plan_entry_id(plan_id, entry));
                self.plan_scroll_to = matched;
                outcome.restored_plan = true;
            } else {
                outcome.notice =
                    Some("The plan from last time is no longer in the library.".into());
            }
        }

        let Some(item_id) = snapshot.item_id.as_deref() else {
            self.live_restore.restored_clears = Some(snapshot.cleared.clone());
            return outcome;
        };

        let Some(show_index) = self.listing_index_for_show_id(item_id) else {
            outcome.notice = Some(
                "The item that was live is no longer in the library. Nothing was shown.".into(),
            );
            return outcome;
        };
        self.select(show_index);
        outcome.restored_item = true;

        let Some(slide_id) = snapshot.slide_id.as_deref() else {
            outcome.notice = Some(
                "The slide from last time could not be matched. Nothing was shown on the outputs."
                    .into(),
            );
            return outcome;
        };
        let Some(show) = self.load_selected_show() else {
            outcome.notice = Some("The item that was live could not be loaded.".into());
            return outcome;
        };
        match match_slide(
            &show,
            snapshot.layout_id.as_deref(),
            slide_id,
            snapshot.slide_index,
        ) {
            SlideMatch::Found { layout_id, index } => {
                self.current_cursor = Some(LayoutCursor { layout_id, index });
                outcome.restored_slide = true;
            }
            SlideMatch::Missing => {
                outcome.notice = Some(
                    "The slide that was live is no longer in this item. Nothing was shown on the outputs."
                        .into(),
                );
            }
        }
        self.live_restore.restored_clears = Some(snapshot.cleared.clone());
        outcome
    }

    /// Give outputs opened during the prompt a source, without presenting.
    fn arm_outputs_after_resume_prompt(&mut self, item_id: Option<&str>) {
        let source = item_id.map(str::to_owned).or_else(|| {
            self.selected
                .and_then(|i| self.listings.get(i))
                .map(|listing| listing.id.clone())
        });
        for output in &mut self.outputs {
            if output.source.is_none() {
                output.source = source.clone();
                output.slide_index = None;
                output.needs_restore = true;
            }
        }
        if let Some(cleared) = self.live_restore.restored_clears.clone() {
            self.apply_saved_clears(&cleared);
        }
    }

    fn apply_saved_clears(&mut self, cleared: &ClearLayers) {
        if cleared.background {
            self.clear_outputs(ClearLayer::Background);
        }
        if cleared.effect {
            self.clear_outputs(ClearLayer::Effect);
        }
        if cleared.text {
            self.clear_outputs(ClearLayer::Text);
        }
    }

    pub(super) fn apply_restored_clears_to_output(&mut self, index: usize) {
        let Some(cleared) = self.live_restore.restored_clears.clone() else {
            return;
        };
        let Some(output) = self.outputs.get_mut(index) else {
            return;
        };
        if cleared.background {
            output.clear(ClearLayer::Background);
        }
        if cleared.effect {
            output.clear(ClearLayer::Effect);
        }
        if cleared.text {
            output.clear(ClearLayer::Text);
        }
    }

    pub(super) fn resume_where_you_were(&mut self) {
        let Some(snapshot) = self.live_restore.pending_resume.take() else {
            return;
        };
        self.live_restore.dismiss_resume();
        let outcome = self.apply_live_snapshot(&snapshot);
        if let Some(notice) = outcome.notice {
            self.library_message = Some(LibraryNotice::warn(notice));
        }
        self.arm_outputs_after_resume_prompt(snapshot.item_id.as_deref());
        self.note_live_state_if_changed();
    }

    pub(super) fn dismiss_live_resume(&mut self) {
        self.live_restore.dismiss_resume();
        self.arm_outputs_after_resume_prompt(None);
        self.note_live_state_if_changed();
    }

    /// Control-window prompt after an unclean exit. Resume never goes live.
    pub(super) fn show_live_resume_dialog(&mut self, ctx: &egui::Context) {
        if self.live_restore.pending_resume.is_none() {
            return;
        }
        let mut resume = false;
        let mut dismiss = false;
        egui::Modal::new(egui::Id::unique("resume_live_state")).show(ctx, |ui| {
            ui.set_min_width(380.0);
            ui.heading("Resume where you were");
            ui.add_space(6.0);
            ui.label(
                "Canticle closed unexpectedly. Resume the last plan, item and slide in this window? Nothing is sent to the outputs.",
            );
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.button("Not now").clicked() {
                    dismiss = true;
                }
                let resume_btn = ui.add(
                    egui::Button::new(
                        egui::RichText::new("Resume where you were").color(theme::TEXT_PRIMARY),
                    )
                    .fill(theme::ACCENT),
                );
                if resume_btn.clicked() {
                    resume = true;
                }
            });
        });
        if resume {
            self.resume_where_you_were();
        } else if dismiss {
            self.dismiss_live_resume();
        }
    }

    #[cfg(test)]
    pub(super) fn leave_live_session_running_for_test(&mut self) {
        self.note_live_state_if_changed();
        self.live_restore.flush();
        if let Some(dir) = self.live_restore.dir.clone() {
            if let Some(mut snapshot) = load_snapshot(&dir) {
                snapshot.running = true;
                let _ = save_snapshot(&dir, &snapshot);
            }
        }
        self.live_restore.leave_running_on_drop = true;
        self.live_restore.closed = true;
        if let Some(writer) = self.live_restore.writer.take() {
            writer.stop();
        }
        self.live_restore.lock = None;
    }
}

impl OutputWindow {
    pub(super) fn reset_clear_flags(&mut self) {
        self.cleared_text = false;
        self.cleared_background = false;
        self.cleared_effect = false;
        self.cleared_slide_index = None;
        self.cleared_effect_kind = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library_actions;
    use canticle_store::DataPaths;

    fn temp_dir(tag: &str) -> PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "canticle-live-restore-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn snapshot_at(saved_at_ms: u64, running: bool) -> LiveSnapshot {
        LiveSnapshot {
            running,
            saved_at_ms,
            presented: true,
            plan_id: Some("plan-sunday".into()),
            plan_entry: Some(1),
            plan_entry_show_id: Some("show-grace".into()),
            item_id: Some("show-grace".into()),
            layout_id: Some("layout-main".into()),
            slide_id: Some("slide-verse".into()),
            slide_index: Some(1),
            cleared: ClearLayers {
                text: false,
                background: true,
                effect: false,
            },
            sourceless_live: false,
        }
    }

    fn present_second_slide(app: &mut CanticleApp, id: &str) {
        let index = app.listing_index_for_show_id(id).unwrap();
        app.select(index);
        let viewport = egui::ViewportId::from_hash_of("live-restore-output");
        app.outputs.push(OutputWindow::blank(viewport));
        app.assign_output_source(0, Some(index));
        app.goto_slide(1);
    }

    #[test]
    fn atomic_save_round_trips_live_fields() {
        let dir = temp_dir("round-trip");
        let snapshot = snapshot_at(1_000, true);
        save_snapshot(&dir, &snapshot).unwrap();
        assert_eq!(load_snapshot(&dir).as_ref(), Some(&snapshot));
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            names.iter().any(|n| n == LIVE_STATE_FILE),
            "atomic helper writes the live-state file: {names:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unclean_recent_state_is_offered_clean_or_stale_is_not() {
        let now = 100_000_000;
        assert!(snapshot_is_fresh_crash(
            &snapshot_at(now - 1_000, true),
            now
        ));
        assert!(
            !snapshot_is_fresh_crash(&snapshot_at(now - 1_000, false), now),
            "a normal quit offers nothing"
        );
        let stale = now.saturating_sub(MAX_AGE.as_millis() as u64 + 1);
        assert!(
            !snapshot_is_fresh_crash(&snapshot_at(stale, true), now),
            "state older than 12 hours offers nothing"
        );
        assert!(
            !snapshot_is_fresh_crash(&snapshot_at(now + 5_000, true), now),
            "a future timestamp is treated as expired"
        );
        let mut empty = snapshot_at(now, true);
        empty.presented = false;
        empty.plan_id = None;
        empty.item_id = None;
        empty.slide_id = None;
        assert!(!snapshot_is_fresh_crash(&empty, now));
        let mut never_presented = snapshot_at(now, true);
        never_presented.presented = false;
        assert!(
            !snapshot_is_fresh_crash(&never_presented, now),
            "nothing is offered if nothing was ever presented"
        );
    }

    #[test]
    fn oversized_state_file_is_ignored() {
        let dir = temp_dir("oversize");
        std::fs::write(state_path(&dir), vec![b'x'; (MAX_STATE_BYTES as usize) + 1]).unwrap();
        assert!(load_snapshot(&dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn writer_flush_is_not_discarded_while_draining_saves() {
        let dir = temp_dir("writer");
        let writer = Writer::start(dir.clone());
        writer.save(snapshot_at(1, true));
        writer.save(snapshot_at(2, true));
        writer.flush();
        let saved = load_snapshot(&dir).expect("flush wrote the latest save");
        assert_eq!(saved.saved_at_ms, 2);
        writer.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn slide_match_uses_id_and_never_a_different_slide() {
        let scratch = temp_dir("match");
        let paths = DataPaths {
            config_dir: scratch.clone(),
            data_dir: scratch.clone(),
        };
        library_actions::initialize(&paths).unwrap();
        let (_id, name) = library_actions::create_show_with_lyrics(
            &paths,
            "Amazing Grace",
            "Amazing grace, how sweet the sound\nThat saved a wretch like me",
            canticle_model::resplit::LyricSplit::WholeSection,
        )
        .unwrap();
        let (_, mut show) = canticle_store::load_show(&paths.shows_dir(), &name).unwrap();
        let cursor = LayoutCursor::new(&show).unwrap();
        let first = cursor.layout(&show).unwrap().slides[0].clone();
        let mut second_slide = show.slides[&first.id].clone();
        second_slide.id = Some("slide-second".into());
        show.slides.insert("slide-second".into(), second_slide);
        let mut second_ref = first.clone();
        second_ref.id = "slide-second".into();
        show.layouts
            .get_mut(&cursor.layout_id)
            .unwrap()
            .slides
            .push(second_ref);
        canticle_store::save_show(&paths.shows_dir(), &_id, &name, &show).unwrap();

        assert_eq!(
            match_slide(&show, Some(&cursor.layout_id), "slide-second", Some(1)),
            SlideMatch::Found {
                layout_id: cursor.layout_id.clone(),
                index: 1
            }
        );
        show.layouts
            .get_mut(&cursor.layout_id)
            .unwrap()
            .slides
            .swap(0, 1);
        assert_eq!(
            match_slide(&show, Some(&cursor.layout_id), "slide-second", Some(1)),
            SlideMatch::Found {
                layout_id: cursor.layout_id.clone(),
                index: 0
            }
        );
        show.layouts
            .get_mut(&cursor.layout_id)
            .unwrap()
            .slides
            .retain(|slide| slide.id != "slide-second");
        show.slides.remove("slide-second");
        assert_eq!(
            match_slide(&show, Some(&cursor.layout_id), "slide-second", Some(0)),
            SlideMatch::Missing
        );
        let _ = std::fs::remove_dir_all(&scratch);
    }

    fn app_with_live_show() -> (PathBuf, CanticleApp, String, String) {
        let dir = temp_dir("app");
        let paths = DataPaths {
            config_dir: dir.clone(),
            data_dir: dir.clone(),
        };
        library_actions::initialize(&paths).unwrap();
        let (id, name) = library_actions::create_show_with_lyrics(
            &paths,
            "Amazing Grace",
            "Amazing grace, how sweet the sound\nThat saved a wretch like me",
            canticle_model::resplit::LyricSplit::WholeSection,
        )
        .unwrap();
        let (_, mut show) = canticle_store::load_show(&paths.shows_dir(), &name).unwrap();
        let cursor = LayoutCursor::new(&show).unwrap();
        let original = cursor.layout(&show).unwrap().slides[0].clone();
        let mut next = show.slides[&original.id].clone();
        next.items[0].lines.as_mut().unwrap()[0].text[0].value =
            "Twas grace that taught my heart to fear".into();
        show.slides.insert("second".into(), next);
        let mut reference = original;
        reference.id = "second".into();
        show.layouts
            .get_mut(&cursor.layout_id)
            .unwrap()
            .slides
            .push(reference);
        canticle_store::save_show(&paths.shows_dir(), &id, &name, &show).unwrap();
        let plan = library_actions::create_plan(&paths, "Sunday").unwrap();
        library_actions::add_show_to_plan(&paths, &plan, &id).unwrap();
        let mut app = CanticleApp::with_config(Some(&dir), false);
        app.projects = Some(canticle_store::load_projects(&paths).unwrap());
        (dir, app, id, plan)
    }

    #[test]
    fn crash_offers_resume_and_never_goes_live() {
        let (dir, mut app, id, plan) = app_with_live_show();
        app.start_live_session_for_test();
        app.library_tab = LibraryTab::Plans;
        app.selected_plan = Some(plan.clone());
        app.plan_live_entry = Some((plan.clone(), 0));
        present_second_slide(&mut app, &id);
        app.clear_outputs(ClearLayer::Background);
        app.note_live_state_if_changed();
        let saved = load_snapshot(&dir).expect("saved");
        assert_eq!(saved.item_id.as_deref(), Some(id.as_str()));
        assert_eq!(saved.slide_id.as_deref(), Some("second"));
        assert_eq!(saved.plan_id.as_deref(), Some(plan.as_str()));
        assert_eq!(saved.plan_entry, Some(0));
        assert_eq!(saved.plan_entry_show_id.as_deref(), Some(id.as_str()));
        assert!(saved.presented);
        assert!(saved.cleared.background);
        app.leave_live_session_running_for_test();
        drop(app);

        let mut relaunched = CanticleApp::with_config(Some(&dir), false);
        relaunched.projects = Some(
            canticle_store::load_projects(&DataPaths {
                config_dir: dir.clone(),
                data_dir: dir.clone(),
            })
            .unwrap(),
        );
        relaunched.start_live_session_for_test();
        assert!(relaunched.live_restore.pending_resume().is_some());
        assert!(
            relaunched.outputs.is_empty(),
            "launch must not open outputs"
        );
        let viewport = egui::ViewportId::from_hash_of("live-restore-relaunch");
        relaunched.outputs.push(OutputWindow::blank(viewport));
        assert!(relaunched.outputs[0].text.is_empty());
        assert!(relaunched.outputs[0].slide_index.is_none());
        relaunched.resume_where_you_were();
        assert_eq!(relaunched.selected_plan.as_deref(), Some(plan.as_str()));
        assert_eq!(relaunched.plan_live_entry, Some((plan.clone(), 0)));
        assert_eq!(relaunched.listings[relaunched.selected.unwrap()].id, id);
        assert_eq!(relaunched.current_cursor.as_ref().unwrap().index, 1);
        assert_eq!(relaunched.outputs[0].source.as_deref(), Some(id.as_str()));
        assert!(relaunched.outputs[0].needs_restore);
        assert!(
            relaunched.outputs[0].text.is_empty() && relaunched.outputs[0].slide_index.is_none(),
            "Resume restores the control window only; outputs stay blank"
        );
        relaunched.goto_slide(1);
        assert_eq!(relaunched.outputs[0].slide_index, Some(1));
        assert!(
            relaunched.outputs[0]
                .text
                .contains("Twas grace that taught my heart to fear"),
            "{}",
            relaunched.outputs[0].text
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn not_now_arms_held_outputs_without_presenting() {
        let (dir, mut app, id, _plan) = app_with_live_show();
        app.start_live_session_for_test();
        present_second_slide(&mut app, &id);
        app.note_live_state_if_changed();
        app.leave_live_session_running_for_test();
        drop(app);

        let mut relaunched = CanticleApp::with_config(Some(&dir), false);
        relaunched.start_live_session_for_test();
        let viewport = egui::ViewportId::from_hash_of("live-restore-not-now");
        relaunched.outputs.push(OutputWindow::blank(viewport));
        assert!(relaunched.outputs[0].source.is_none());
        relaunched.dismiss_live_resume();
        assert!(relaunched.outputs[0].source.is_some());
        assert!(relaunched.outputs[0].slide_index.is_none());
        assert!(relaunched.outputs[0].needs_restore);
        assert!(relaunched.outputs[0].text.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cleared_lyrics_stay_cleared_when_an_output_opens_after_resume() {
        let (dir, mut app, id, _plan) = app_with_live_show();
        app.start_live_session_for_test();
        present_second_slide(&mut app, &id);
        app.clear_outputs(ClearLayer::Text);
        app.note_live_state_if_changed();
        let saved = load_snapshot(&dir).unwrap();
        assert!(saved.cleared.text);
        assert_eq!(saved.slide_id.as_deref(), Some("second"));
        app.leave_live_session_running_for_test();
        drop(app);

        let mut relaunched = CanticleApp::with_config(Some(&dir), false);
        relaunched.start_live_session_for_test();
        relaunched.resume_where_you_were();
        let viewport = egui::ViewportId::from_hash_of("live-restore-cleared");
        relaunched.outputs.push(OutputWindow::blank(viewport));
        let index = relaunched.listing_index_for_show_id(&id).unwrap();
        relaunched.assign_output_source(0, Some(index));
        relaunched.apply_restored_clears_to_output(0);
        assert!(relaunched.outputs[0].text.is_empty());
        assert!(relaunched.outputs[0].slide_index.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reordered_plan_restores_the_live_entry_by_show_id() {
        let (dir, mut app, id, plan) = app_with_live_show();
        let paths = DataPaths {
            config_dir: dir.clone(),
            data_dir: dir.clone(),
        };
        let (other, _) = library_actions::create_show_with_lyrics(
            &paths,
            "Holy Holy Holy",
            "Holy, holy, holy, Lord God Almighty",
            canticle_model::resplit::LyricSplit::WholeSection,
        )
        .unwrap();
        library_actions::add_show_to_plan(&paths, &plan, &other).unwrap();
        app.projects = Some(canticle_store::load_projects(&paths).unwrap());
        app.refresh_listings().unwrap();
        app.start_live_session_for_test();
        app.library_tab = LibraryTab::Plans;
        app.selected_plan = Some(plan.clone());
        app.selected_plan_entry = Some(1);
        app.plan_live_entry = Some((plan.clone(), 0));
        present_second_slide(&mut app, &id);
        app.note_live_state_if_changed();
        let saved = load_snapshot(&dir).unwrap();
        assert_eq!(saved.plan_entry, Some(0));
        assert_eq!(saved.plan_entry_show_id.as_deref(), Some(id.as_str()));
        app.leave_live_session_running_for_test();
        drop(app);

        library_actions::move_plan_item(&paths, &plan, 0, 1).unwrap();
        let mut relaunched = CanticleApp::with_config(Some(&dir), false);
        relaunched.projects = Some(canticle_store::load_projects(&paths).unwrap());
        relaunched.start_live_session_for_test();
        relaunched.resume_where_you_were();
        assert_eq!(relaunched.plan_live_entry, Some((plan, 1)));
        assert_eq!(relaunched.selected_plan_entry, Some(1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn second_instance_neither_offers_nor_writes() {
        let (dir, mut app, id, _plan) = app_with_live_show();
        app.start_live_session_for_test();
        present_second_slide(&mut app, &id);
        app.note_live_state_if_changed();
        let first = load_snapshot(&dir).unwrap();

        let mut second = CanticleApp::with_config(Some(&dir), false);
        second.start_live_session_for_test();
        assert!(second.live_restore.pending_resume().is_none());
        assert!(!second.live_restore.persist);
        second.note_live_state_if_changed();
        assert_eq!(load_snapshot(&dir).as_ref(), Some(&first));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn browsing_without_presenting_offers_nothing() {
        let (dir, mut app, id, _plan) = app_with_live_show();
        app.start_live_session_for_test();
        let index = app.listing_index_for_show_id(&id).unwrap();
        app.select(index);
        app.note_live_state_if_changed();
        let saved = load_snapshot(&dir).unwrap();
        assert!(!saved.presented);
        app.leave_live_session_running_for_test();
        drop(app);

        let mut relaunched = CanticleApp::with_config(Some(&dir), false);
        relaunched.start_live_session_for_test();
        assert!(relaunched.live_restore.pending_resume().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clean_quit_offers_nothing() {
        let (dir, mut app, id, _plan) = app_with_live_show();
        app.start_live_session_for_test();
        present_second_slide(&mut app, &id);
        app.note_live_state_if_changed();
        app.finish_live_session_clean();
        drop(app);

        let saved = load_snapshot(&dir).unwrap();
        assert!(!saved.running, "a normal quit marks the session clean");
        let mut relaunched = CanticleApp::with_config(Some(&dir), false);
        relaunched.start_live_session_for_test();
        assert!(relaunched.live_restore.pending_resume().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_crash_state_offers_nothing() {
        let (dir, mut app, id, _plan) = app_with_live_show();
        app.start_live_session_for_test();
        present_second_slide(&mut app, &id);
        app.note_live_state_if_changed();
        app.leave_live_session_running_for_test();
        drop(app);

        let mut saved = load_snapshot(&dir).unwrap();
        saved.saved_at_ms = now_ms().saturating_sub(MAX_AGE.as_millis() as u64 + 1);
        saved.running = true;
        save_snapshot(&dir, &saved).unwrap();

        let mut relaunched = CanticleApp::with_config(Some(&dir), false);
        relaunched.start_live_session_for_test();
        assert!(relaunched.live_restore.pending_resume().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_slide_id_is_not_offered() {
        let (dir, mut app, id, _plan) = app_with_live_show();
        app.start_live_session_for_test();
        present_second_slide(&mut app, &id);
        app.note_live_state_if_changed();
        app.leave_live_session_running_for_test();
        drop(app);

        let paths = DataPaths {
            config_dir: dir.clone(),
            data_dir: dir.clone(),
        };
        let name = canticle_store::list_shows(&paths)
            .unwrap()
            .get(&id)
            .map(|trimmed| trimmed.name.clone())
            .unwrap();
        let (_, mut show) = canticle_store::load_show(&paths.shows_dir(), &name).unwrap();
        let layout_id = show.settings.active_layout.clone();
        show.layouts
            .get_mut(&layout_id)
            .unwrap()
            .slides
            .retain(|slide| slide.id != "second");
        show.slides.remove("second");
        canticle_store::save_show(&paths.shows_dir(), &id, &name, &show).unwrap();

        let mut relaunched = CanticleApp::with_config(Some(&dir), false);
        relaunched.start_live_session_for_test();
        assert!(
            relaunched.live_restore.pending_resume().is_none(),
            "a missing slide id must not be offered"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_show_id_is_not_offered() {
        let (dir, mut app, id, _plan) = app_with_live_show();
        app.start_live_session_for_test();
        present_second_slide(&mut app, &id);
        app.note_live_state_if_changed();
        app.leave_live_session_running_for_test();
        drop(app);

        let paths = DataPaths {
            config_dir: dir.clone(),
            data_dir: dir.clone(),
        };
        canticle_store::delete_show(&paths, "Amazing Grace", &id).unwrap();

        let mut relaunched = CanticleApp::with_config(Some(&dir), false);
        relaunched.start_live_session_for_test();
        assert!(
            relaunched.live_restore.pending_resume().is_none(),
            "a missing show id must not be offered"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

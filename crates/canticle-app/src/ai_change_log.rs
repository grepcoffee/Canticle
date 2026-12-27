//! Local log of AI-made library and live-screen changes.
//!
//! Entries keep a short before/after summary. API keys, secrets and full prompts
//! are never written. Live Smart paths are logged here. Automatic scripture waits
//! for Show before it goes on screen.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use canticle_model::Item;
use eframe::egui;
use serde::{Deserialize, Serialize};

use super::{theme, CanticleApp};

const LOG_FILE: &str = "canticle-ai-changelog.json";
const MAX_ENTRIES: usize = 200;
const SUMMARY_LIMIT: usize = 80;
const LIVE_SAVE_DELAY: Duration = Duration::from_millis(750);
const SAVE_RETRY_BACKOFF: Duration = Duration::from_secs(5);

/// One recorded AI change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AiChange {
    pub id: String,
    pub at_ms: u64,
    pub kind: String,
    pub item: String,
    pub what: String,
    pub before: String,
    pub after: String,
    #[serde(default)]
    pub reverted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revert: Option<Revert>,
}

/// Enough state to undo a logged change when the library still matches.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub(super) enum Revert {
    SlideItems {
        show_id: String,
        show_name: String,
        slide_id: String,
        items: Vec<Item>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        after_items: Vec<Item>,
    },
    CreatedSlide {
        show_id: String,
        show_name: String,
        slide_id: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        items: Vec<Item>,
    },
    CreatedTheme {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        snapshot: Option<canticle_model::Template>,
    },
    CreatedOverlay {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        snapshot: Option<canticle_model::Overlay>,
    },
    CreatedScreen {
        name: String,
        #[serde(default)]
        id: String,
    },
    CreatedShow {
        id: String,
        name: String,
        #[serde(default)]
        fingerprint: String,
    },
    LyricsColumn {
        column: usize,
        text: String,
        checked: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        song_id: Option<String>,
        #[serde(default)]
        title: String,
    },
    SermonManifest {
        manifest: Option<canticle_ai::sermon::SermonManifest>,
        #[serde(default)]
        identity: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<canticle_ai::sermon::SermonManifest>,
    },
    Artwork {
        kind: String,
        path: Option<PathBuf>,
        mean: Option<[u8; 3]>,
    },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LogFile {
    #[serde(default)]
    entries: Vec<AiChange>,
}

/// In-memory change log, saved under the config folder.
#[derive(Debug, Default)]
pub(super) struct AiChangeLog {
    entries: Vec<AiChange>,
    saved: Vec<AiChange>,
    pub error: Option<String>,
    save_due: Option<Instant>,
}

/// Fields recorded for one change. Summaries are sanitised before they are stored.
pub(super) struct NewChange {
    pub kind: &'static str,
    pub item: String,
    pub what: String,
    pub before: String,
    pub after: String,
    pub revert: Option<Revert>,
}

/// Overwrite or delete waiting for the operator.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum PendingAiConfirm {
    LyricsDraft {
        column: usize,
        label: String,
    },
    SermonRemake,
    Artwork {
        labels: String,
    },
    RevertShow {
        log_id: String,
        id: String,
        name: String,
    },
}

impl AiChangeLog {
    pub fn load(config_dir: &Path) -> Self {
        let (file, error) = canticle_store::load_with_backup::<LogFile>(&config_dir.join(LOG_FILE));
        let entries = file.map(|file| file.entries).unwrap_or_default();
        Self {
            saved: entries.clone(),
            entries,
            error,
            save_due: None,
        }
    }

    pub fn reload_persisted(&mut self, config_dir: &Path) {
        *self = Self::load(config_dir);
    }

    pub fn entries(&self) -> &[AiChange] {
        &self.entries
    }

    pub fn record(&mut self, change: NewChange) -> &AiChange {
        let entry = AiChange {
            id: super::uid(),
            at_ms: now_ms(),
            kind: change.kind.into(),
            item: safe_summary(&change.item),
            what: safe_summary(&change.what),
            before: safe_summary(&change.before),
            after: safe_summary(&change.after),
            reverted: false,
            revert: change.revert.and_then(sanitize_revert),
        };
        if self.entries.len() == MAX_ENTRIES {
            // Frequent live-follow entries must not push out changes that can be reverted.
            let oldest = self.entries.iter().position(|e| e.revert.is_none());
            self.entries.remove(oldest.unwrap_or(0));
        }
        self.entries.push(entry);
        self.entries.last().expect("entry just pushed")
    }

    pub fn mark_reverted(&mut self, id: &str) -> bool {
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) else {
            return false;
        };
        if entry.reverted || entry.revert.is_none() {
            return false;
        }
        entry.reverted = true;
        true
    }

    pub fn save_if_changed(&mut self, config_dir: &Path) {
        if self.entries == self.saved {
            return;
        }
        let file = LogFile {
            entries: self.entries.clone(),
        };
        match canticle_store::save_with_backup(
            &config_dir.join(LOG_FILE),
            &serde_json::to_vec_pretty(&file).unwrap_or_default(),
        ) {
            Ok(()) => {
                self.saved = self.entries.clone();
                self.save_due = None;
                self.error = None;
            }
            Err(error) => {
                self.error = Some(format!("Could not save the AI change log: {error}"));
                // Keep the unsaved entries and wait before trying again, so a stuck
                // disk does not rewrite the log on every frame.
                self.save_due = Some(Instant::now() + SAVE_RETRY_BACKOFF);
            }
        }
    }

    pub fn defer_save(&mut self) {
        self.save_due = Some(Instant::now() + LIVE_SAVE_DELAY);
    }

    pub fn save_due(&self, closing: bool) -> bool {
        if self.entries == self.saved {
            return false;
        }
        closing || self.save_due.is_some_and(|due| Instant::now() >= due)
    }

    pub fn save_wait(&self) -> Option<Duration> {
        self.save_due
            .and_then(|due| due.checked_duration_since(Instant::now()))
    }
}

/// True when applying AI items would replace existing slide content.
pub(super) fn slide_overwrite(items: &[Item]) -> bool {
    items.iter().any(item_has_content)
}

pub(super) fn summarize_items(items: &[Item]) -> String {
    let text = items
        .iter()
        .flat_map(|item| item.lines.iter().flatten())
        .flat_map(|line| line.text.iter().map(|run| run.value.as_str()))
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if text.is_empty() {
        if items.is_empty() {
            "empty slide".into()
        } else {
            format!("{} items, no text", items.len())
        }
    } else {
        safe_summary(&text)
    }
}

pub(super) fn safe_summary(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return "(empty)".into();
    }
    if looks_secret(&collapsed) {
        return "[redacted]".into();
    }
    truncate(&collapsed, SUMMARY_LIMIT)
}

fn item_has_content(item: &Item) -> bool {
    item.lines
        .iter()
        .flatten()
        .any(|line| line.text.iter().any(|run| !run.value.trim().is_empty()))
        || item.media.is_some()
}

fn looks_secret(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("api key")
        || lower.contains("api_key")
        || lower.contains("authorization:")
        || lower.contains("bearer ")
        || lower.starts_with("sk-")
        || lower.contains("-----begin ")
}

fn truncate(text: &str, limit: usize) -> String {
    let mut chars = text.chars();
    let taken: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        format!("{taken}…")
    } else {
        taken
    }
}

/// Text that looks like a secret is never stored. Drop the whole revert: keeping it with
/// blanked text would erase the column when reverted ("cross bearer" is a hymn lyric).
fn sanitize_revert(revert: Revert) -> Option<Revert> {
    match &revert {
        Revert::LyricsColumn { text, .. } if looks_secret(text) => None,
        _ => Some(revert),
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn format_when(at_ms: u64) -> String {
    let seconds = (at_ms / 1000) as i64;
    match time::OffsetDateTime::from_unix_timestamp(seconds) {
        Ok(stamp) => format!(
            "{:04}-{:02}-{:02} {:02}:{:02}",
            stamp.year(),
            stamp.month() as u8,
            stamp.day(),
            stamp.hour(),
            stamp.minute()
        ),
        Err(_) => at_ms.to_string(),
    }
}

/// Confirm dialog used for AI overwrites. Returns `Some(true)` to proceed.
pub(super) fn confirm_overwrite(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    body: &str,
    confirm: &str,
) -> Option<bool> {
    let mut answer = None;
    egui::Modal::new(egui::Id::unique(id)).show(ctx, |ui| {
        ui.set_min_width(360.0);
        ui.heading(title);
        ui.add_space(6.0);
        ui.label(body);
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui.button("Cancel").clicked() {
                answer = Some(false);
            }
            if ui
                .button(egui::RichText::new(confirm).color(theme::TEXT_PRIMARY))
                .clicked()
            {
                answer = Some(true);
            }
        });
    });
    answer
}

impl CanticleApp {
    pub(super) fn record_ai_change(&mut self, change: NewChange) {
        let live = change.revert.is_none();
        self.ai_log.record(change);
        if live {
            // Song-follow and auto-scripture can fire many times a second; keep the
            // fsync and backup off the live path and write the batch shortly after.
            self.ai_log.defer_save();
        } else {
            self.save_ai_log();
        }
    }

    pub(super) fn save_ai_log(&mut self) {
        if let Ok(paths) = &self.paths {
            let dir = paths.config_dir.clone();
            self.ai_log.save_if_changed(&dir);
        }
    }

    pub(super) fn flush_ai_log_if_due(&mut self, closing: bool) {
        if self.ai_log.save_due(closing) {
            self.save_ai_log();
        }
    }

    pub(super) fn ai_change_log_ui(&mut self, ui: &mut egui::Ui) {
        ui.add_space(12.0);
        ui.label(egui::RichText::new("AI change log").strong());
        ui.label(
            egui::RichText::new(
                "AI-made library changes and live Smart actions. Keys and prompts are never stored. Revert restores a logged library change when the item is still there.",
            )
            .size(11.5)
            .color(theme::TEXT_SECONDARY),
        );
        if let Some(error) = &self.ai_log.error {
            ui.label(error);
        }
        if self.ai_log.entries().is_empty() {
            ui.label(
                egui::RichText::new("No AI changes recorded yet.").color(theme::TEXT_SECONDARY),
            );
            return;
        }
        let mut revert_id = None;
        egui::ScrollArea::vertical()
            .id_salt("ai_change_log")
            .max_height(220.0)
            .show(ui, |ui| {
                for entry in self.ai_log.entries().iter().rev() {
                    ui.group(|ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "{} · {}",
                                format_when(entry.at_ms),
                                entry.what
                            ))
                            .small()
                            .color(theme::TEXT_SECONDARY),
                        );
                        ui.label(&entry.item);
                        ui.label(
                            egui::RichText::new(format!("{} → {}", entry.before, entry.after))
                                .color(theme::TEXT_SECONDARY),
                        );
                        if entry.reverted {
                            ui.label(egui::RichText::new("Reverted").color(theme::TEXT_SECONDARY));
                        } else if entry.revert.is_some() && ui.small_button("Revert").clicked() {
                            revert_id = Some(entry.id.clone());
                        }
                    });
                }
            });
        if let Some(id) = revert_id {
            if let Err(error) = self.request_ai_revert(&id) {
                self.ai_log.error = Some(format!("Could not revert: {error}"));
            }
        }
        self.flush_ai_log_if_due(true);
    }

    pub(super) fn show_ai_confirm_dialog(&mut self, ctx: &egui::Context) {
        if let Some(pending) = self.ai_chat.pending_apply_summary() {
            match confirm_overwrite(
                ctx,
                "ai_confirm_apply_slide",
                "Replace this slide?",
                &format!(
                    "The assistant will overwrite the current slide.\nNow: {}\nAfter: {}",
                    pending.0, pending.1
                ),
                "Replace slide",
            ) {
                Some(true) => self.ai_chat.confirm_pending_apply(true),
                Some(false) => self.ai_chat.confirm_pending_apply(false),
                None => {}
            }
            if self.ai_chat.take_confirmed_apply() {
                self.apply_confirmed_ai_slide();
            }
            return;
        }
        let Some(pending) = self.pending_ai_confirm.clone() else {
            return;
        };
        let (title, body, confirm) = match &pending {
            PendingAiConfirm::LyricsDraft { label, .. } => (
                "Replace these lyrics?",
                format!("Draft with Smart will overwrite the {label} lyrics already in this column."),
                "Replace lyrics",
            ),
            PendingAiConfirm::SermonRemake => (
                "Replace the proposed slides?",
                "Make Slides Again will overwrite the sermon slides currently under review.".into(),
                "Make slides again",
            ),
            PendingAiConfirm::Artwork { labels } => (
                "Replace this artwork?",
                format!("Generating again will replace the current {labels} artwork in the sermon builder."),
                "Generate again",
            ),
            PendingAiConfirm::RevertShow { name, .. } => (
                "Delete this show?",
                format!("Reverting will delete “{name}” from the library."),
                "Delete show",
            ),
        };
        match confirm_overwrite(ctx, "ai_confirm_overwrite", title, &body, confirm) {
            Some(true) => {
                self.pending_ai_confirm = None;
                match pending {
                    PendingAiConfirm::LyricsDraft { column, .. } => self.start_lyrics_draft(column),
                    PendingAiConfirm::SermonRemake => self.make_sermon_slides(),
                    PendingAiConfirm::Artwork { .. } => self.start_confirmed_artwork(),
                    PendingAiConfirm::RevertShow { log_id, .. } => {
                        if let Err(error) = self.revert_ai_change(&log_id, true) {
                            self.ai_log.error = Some(format!("Could not revert: {error}"));
                        }
                    }
                }
            }
            Some(false) => {
                self.pending_ai_confirm = None;
                self.pending_artwork_kinds.clear();
            }
            None => {}
        }
    }

    fn request_ai_revert(&mut self, id: &str) -> anyhow::Result<()> {
        if self.refuse_library_change("revert a library change") {
            anyhow::bail!(
                "Library changes are off in Presenter. Switch to Setup to revert a library change."
            );
        }
        let Some(entry) = self
            .ai_log
            .entries()
            .iter()
            .find(|entry| entry.id == id)
            .cloned()
        else {
            anyhow::bail!("That change is no longer in the log.");
        };
        anyhow::ensure!(!entry.reverted, "That change was already reverted.");
        if let Some(Revert::CreatedShow {
            id: show_id,
            name,
            fingerprint,
        }) = entry.revert.clone()
        {
            self.ensure_ai_show_not_live(&show_id)?;
            anyhow::ensure!(
                !self.ai_show_was_edited(&show_id, &name, &fingerprint)?,
                "That show was edited after the assistant created it."
            );
            self.pending_ai_confirm = Some(PendingAiConfirm::RevertShow {
                log_id: entry.id,
                id: show_id,
                name,
            });
            return Ok(());
        }
        self.revert_ai_change(id, false)
    }

    fn revert_ai_change(&mut self, id: &str, show_confirmed: bool) -> anyhow::Result<()> {
        if self.refuse_library_change("revert a library change") {
            anyhow::bail!(
                "Library changes are off in Presenter. Switch to Setup to revert a library change."
            );
        }
        let Some(entry) = self
            .ai_log
            .entries()
            .iter()
            .find(|entry| entry.id == id)
            .cloned()
        else {
            anyhow::bail!("That change is no longer in the log.");
        };
        anyhow::ensure!(!entry.reverted, "That change was already reverted.");
        let Some(revert) = entry.revert.clone() else {
            anyhow::bail!("This change cannot be reverted from the log.");
        };
        if matches!(revert, Revert::CreatedShow { .. }) {
            anyhow::ensure!(show_confirmed, "Confirm deleting the show first.");
        }
        // Reverting can delete an item the user has edited since, so back up first.
        if let Ok(paths) = self.paths.as_ref() {
            super::backups::backup_before(
                paths,
                canticle_store::backup::BackupReason::Manual,
                "ai-revert",
            )?;
        }
        match revert {
            Revert::SlideItems {
                show_id,
                show_name,
                slide_id,
                items,
                after_items,
            } => {
                self.restore_ai_slide_items(&show_id, &show_name, &slide_id, items, &after_items)?
            }
            Revert::CreatedSlide {
                show_id,
                show_name,
                slide_id,
                items,
            } => self.remove_ai_slide(&show_id, &show_name, &slide_id, &items)?,
            Revert::CreatedTheme { id, snapshot } => {
                self.remove_ai_theme(&id, snapshot.as_ref())?
            }
            Revert::CreatedOverlay { id, snapshot } => {
                self.remove_ai_overlay(&id, snapshot.as_ref())?
            }
            Revert::CreatedScreen { name, id } => self.remove_ai_screen(&name, &id)?,
            Revert::CreatedShow {
                id,
                name,
                fingerprint,
            } => self.remove_ai_show(&id, &name, &fingerprint)?,
            Revert::LyricsColumn {
                column,
                text,
                checked,
                song_id,
                title,
            } => self.restore_ai_lyrics(column, text, checked, song_id.as_deref(), &title)?,
            Revert::SermonManifest {
                manifest,
                identity,
                after,
            } => self.restore_ai_sermon(manifest, &identity, after.as_ref())?,
            Revert::Artwork { kind, path, mean } => self.restore_ai_artwork(&kind, path, mean)?,
        }
        anyhow::ensure!(
            self.ai_log.mark_reverted(id),
            "The change was restored, but the log could not be updated."
        );
        self.save_ai_log();
        Ok(())
    }

    fn restore_ai_slide_items(
        &mut self,
        show_id: &str,
        show_name: &str,
        slide_id: &str,
        items: Vec<Item>,
        after_items: &[Item],
    ) -> anyhow::Result<()> {
        anyhow::ensure!(self.flush_editor(), "Save the current slide edits first.");
        let paths = self
            .paths
            .as_ref()
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let (id, mut show) = canticle_store::load_show(&paths.shows_dir(), show_name)?;
        anyhow::ensure!(id == show_id, "The presentation changed on disk.");
        let slide = show
            .slides
            .get_mut(slide_id)
            .ok_or_else(|| anyhow::anyhow!("That slide is no longer in the presentation."))?;
        if !after_items.is_empty() {
            anyhow::ensure!(
                slide.items == after_items,
                "That slide was edited after the assistant changed it."
            );
        }
        slide.items = items.clone();
        canticle_store::save_show(&paths.shows_dir(), show_id, show_name, &show)?;
        // Imported shows share layout id "default", so the open cursor can resolve a
        // slide in another show. Only reload the editor when this show is selected.
        if self.selected_slide_id(show_id, &show).as_deref() == Some(slide_id) {
            self.editbox = Some(super::EditboxCanvas::from_items(&items));
            self.editor_dirty = false;
        }
        self.sync_remote_state();
        Ok(())
    }

    fn remove_ai_slide(
        &mut self,
        show_id: &str,
        show_name: &str,
        slide_id: &str,
        expected_items: &[Item],
    ) -> anyhow::Result<()> {
        anyhow::ensure!(self.flush_editor(), "Save the current slide edits first.");
        let paths = self
            .paths
            .as_ref()
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let (id, mut show) = canticle_store::load_show(&paths.shows_dir(), show_name)?;
        anyhow::ensure!(id == show_id, "The presentation changed on disk.");
        let viewing = self.selected_slide_id(show_id, &show);
        if let Some(slide) = show.slides.get(slide_id) {
            if !expected_items.is_empty() {
                anyhow::ensure!(
                    slide.items == expected_items,
                    "That slide was edited after the assistant created it."
                );
            }
        }
        anyhow::ensure!(
            show.slides.remove(slide_id).is_some(),
            "That slide is no longer in the presentation."
        );
        for layout in show.layouts.values_mut() {
            layout.slides.retain(|slide| slide.id != slide_id);
        }
        canticle_store::save_show(&paths.shows_dir(), show_id, show_name, &show)?;
        self.retarget_after_slide_removed(show_id, &show, slide_id, viewing.as_deref());
        self.sync_remote_state();
        Ok(())
    }

    fn selected_slide_id(&self, show_id: &str, show: &canticle_model::Show) -> Option<String> {
        let listing = self.selected.and_then(|index| self.listings.get(index))?;
        if listing.id != show_id {
            return None;
        }
        self.current_cursor
            .as_ref()
            .and_then(|cursor| cursor.current(show))
            .map(|slide| slide.slide_data.id.clone())
    }

    fn retarget_after_slide_removed(
        &mut self,
        show_id: &str,
        show: &canticle_model::Show,
        removed_id: &str,
        viewing: Option<&str>,
    ) {
        let selected = self
            .selected
            .and_then(|index| self.listings.get(index))
            .is_some_and(|listing| listing.id == show_id);
        if !selected {
            return;
        }
        let Some(cursor) = self.current_cursor.as_mut() else {
            self.editbox = None;
            self.editor_dirty = false;
            return;
        };
        let Some(layout) = cursor.layout(show) else {
            self.current_cursor = None;
            self.editbox = None;
            self.editor_dirty = false;
            return;
        };
        if layout.slides.is_empty() {
            self.current_cursor = None;
            self.editbox = None;
            self.edit_mode = false;
            self.editor_dirty = false;
            return;
        }
        let keep_id = viewing.filter(|id| *id != removed_id);
        let index = keep_id
            .and_then(|id| layout.slides.iter().position(|slide| slide.id == id))
            .unwrap_or_else(|| cursor.index.min(layout.slides.len() - 1));
        cursor.index = index;
        if viewing == Some(removed_id) || self.editbox.is_some() {
            self.editbox = cursor
                .current(show)
                .map(|slide| super::EditboxCanvas::from_items(&slide.slide.items));
            self.editor_dirty = false;
        }
    }

    fn remove_ai_theme(
        &mut self,
        id: &str,
        snapshot: Option<&canticle_model::Template>,
    ) -> anyhow::Result<()> {
        let paths = self
            .paths
            .as_ref()
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let mut all: canticle_model::Templates = self.theme_list().into_iter().collect();
        let current = all
            .get(id)
            .ok_or_else(|| anyhow::anyhow!("That theme is no longer in the library."))?;
        if let Some(snapshot) = snapshot {
            anyhow::ensure!(
                current == snapshot,
                "That theme was edited after the assistant created it."
            );
        }
        all.remove(id);
        canticle_store::save_templates(paths, &all)?;
        self.templates = Some(all);
        Ok(())
    }

    fn remove_ai_overlay(
        &mut self,
        id: &str,
        snapshot: Option<&canticle_model::Overlay>,
    ) -> anyhow::Result<()> {
        let paths = self
            .paths
            .as_ref()
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let mut overlays = canticle_store::load_overlays(paths)?;
        let current = overlays
            .get(id)
            .ok_or_else(|| anyhow::anyhow!("That prop is no longer in the library."))?;
        if let Some(snapshot) = snapshot {
            anyhow::ensure!(
                current == snapshot,
                "That prop was edited after the assistant created it."
            );
        }
        overlays.remove(id);
        canticle_store::drawer::save_overlays(paths, &overlays)?;
        self.overlays = Some(overlays);
        Ok(())
    }

    fn remove_ai_screen(&mut self, name: &str, id: &str) -> anyhow::Result<()> {
        anyhow::ensure!(self.screens.screens.len() > 1, "Keep at least one screen.");
        let index = if !id.is_empty() {
            self.screens
                .index_of(id)
                .ok_or_else(|| anyhow::anyhow!("That screen is no longer configured."))?
        } else {
            let matches: Vec<usize> = self
                .screens
                .screens
                .iter()
                .enumerate()
                .filter(|(_, screen)| screen.name == name)
                .map(|(index, _)| index)
                .collect();
            anyhow::ensure!(
                matches.len() == 1,
                "More than one screen uses that name, so the log cannot tell which to remove."
            );
            matches[0]
        };
        let screen_id = self.screens.screens[index].id.clone();
        self.outputs.retain(|output| output.screen != screen_id);
        self.screens.screens.remove(index);
        Ok(())
    }

    fn ensure_ai_show_not_live(&self, id: &str) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self
                .outputs
                .iter()
                .any(|output| output.live_show_id() == Some(id)),
            "This item is currently on screen. Clear the outputs before deleting it."
        );
        Ok(())
    }

    fn ai_show_was_edited(&self, id: &str, name: &str, fingerprint: &str) -> anyhow::Result<bool> {
        if fingerprint.is_empty() {
            return Ok(false);
        }
        let paths = self
            .paths
            .as_ref()
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let (loaded_id, show) = canticle_store::load_show(&paths.shows_dir(), name)?;
        anyhow::ensure!(loaded_id == id, "The presentation changed on disk.");
        Ok(show_fingerprint(&show) != fingerprint)
    }

    fn remove_ai_show(&mut self, id: &str, name: &str, fingerprint: &str) -> anyhow::Result<()> {
        self.ensure_ai_show_not_live(id)?;
        let paths = self
            .paths
            .as_ref()
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        if !fingerprint.is_empty() {
            let (loaded_id, show) = canticle_store::load_show(&paths.shows_dir(), name)?;
            anyhow::ensure!(loaded_id == id, "The presentation changed on disk.");
            anyhow::ensure!(
                show_fingerprint(&show) == fingerprint,
                "That show was edited after the assistant created it."
            );
        }
        canticle_store::delete_show(paths, name, id)?;
        if self
            .selected
            .and_then(|index| self.listings.get(index))
            .is_some_and(|listing| listing.id == id)
        {
            self.edit_mode = false;
            self.editbox = None;
            self.current_cursor = None;
        }
        self.refresh_listings()?;
        Ok(())
    }

    fn restore_ai_lyrics(
        &mut self,
        column: usize,
        text: String,
        checked: Option<bool>,
        song_id: Option<&str>,
        title: &str,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.song_languages.open,
            "Open Song Languages to restore those lyrics."
        );
        let (open_id, open_title) = self.song_languages.song_identity();
        if let Some(song_id) = song_id {
            anyhow::ensure!(
                open_id.as_deref() == Some(song_id),
                "Those lyrics belong to a different song."
            );
        } else if !title.is_empty() {
            anyhow::ensure!(
                open_title == title,
                "Those lyrics belong to a different song."
            );
        } else {
            anyhow::bail!("Those lyrics are missing the song they belong to.");
        }
        self.song_languages.restore_column(column, text, checked)
    }

    fn restore_ai_sermon(
        &mut self,
        manifest: Option<canticle_ai::sermon::SermonManifest>,
        identity: &str,
        after: Option<&canticle_ai::sermon::SermonManifest>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            !identity.is_empty(),
            "That sermon change is missing the notes it belongs to."
        );
        anyhow::ensure!(
            self.sermon.identity() == identity,
            "Those slides belong to a different sermon."
        );
        if let Some(after) = after {
            anyhow::ensure!(
                self.sermon.current_manifest().as_ref() == Some(after),
                "The sermon slides were edited after the assistant proposed them."
            );
        }
        self.sermon.restore_manifest(manifest);
        Ok(())
    }

    fn restore_ai_artwork(
        &mut self,
        kind: &str,
        path: Option<PathBuf>,
        mean: Option<[u8; 3]>,
    ) -> anyhow::Result<()> {
        self.sermon
            .art
            .restore_background(artwork_kind(kind)?, path, mean);
        Ok(())
    }
}

pub(super) fn show_fingerprint(show: &canticle_model::Show) -> String {
    let mut ids: Vec<_> = show.slides.keys().cloned().collect();
    ids.sort();
    let mut parts = vec![show.name.clone(), ids.len().to_string()];
    for id in ids {
        parts.push(id.clone());
        if let Some(slide) = show.slides.get(&id) {
            parts.push(summarize_items(&slide.items));
        }
    }
    parts.join("|")
}

fn artwork_kind(kind: &str) -> anyhow::Result<canticle_ai::artwork::ArtworkKind> {
    match kind {
        "title" => Ok(canticle_ai::artwork::ArtworkKind::Title),
        "content" => Ok(canticle_ai::artwork::ArtworkKind::Content),
        "section" => Ok(canticle_ai::artwork::ArtworkKind::Section),
        _ => anyhow::bail!("Unknown artwork kind."),
    }
}

pub(super) fn artwork_kind_key(kind: canticle_ai::artwork::ArtworkKind) -> &'static str {
    match kind {
        canticle_ai::artwork::ArtworkKind::Title => "title",
        canticle_ai::artwork::ArtworkKind::Content => "content",
        canticle_ai::artwork::ArtworkKind::Section => "section",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use canticle_model::{Line, TextRun};

    fn item(text: &str) -> Item {
        Item {
            lines: Some(vec![Line {
                align: String::new(),
                text: vec![TextRun {
                    value: text.into(),
                    style: String::new(),
                    custom_type: None,
                    source_dynamic_key: None,
                }],
                chords: None,
            }]),
            style: String::new(),
            ..Item::default()
        }
    }

    #[test]
    fn summaries_are_short_and_never_keep_secrets_or_prompts() {
        assert_eq!(safe_summary("  Amazing   grace  "), "Amazing grace");
        assert_eq!(safe_summary("sk-live-secret"), "[redacted]");
        assert_eq!(safe_summary("Bearer abc.def"), "[redacted]");
        assert_eq!(safe_summary("Save an API key first"), "[redacted]");
        let long = "Holy holy holy ".repeat(20);
        let summary = safe_summary(&long);
        assert!(summary.ends_with('…'));
        assert!(summary.chars().count() <= SUMMARY_LIMIT + 1);
        assert!(!summary.to_lowercase().contains("system prompt"));
    }

    #[test]
    fn overwrite_detects_existing_slide_text() {
        assert!(!slide_overwrite(&[]));
        assert!(!slide_overwrite(&[item("   ")]));
        assert!(slide_overwrite(&[item("Amazing grace")]));
        assert_eq!(summarize_items(&[item("Amazing grace")]), "Amazing grace");
        assert_eq!(summarize_items(&[]), "empty slide");
    }

    #[test]
    fn log_round_trips_without_prompts_and_stays_bounded() {
        let dir = std::env::temp_dir().join(format!("canticle-ai-log-{}", super::super::uid()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut log = AiChangeLog::default();
        log.record(NewChange {
            kind: "applySlide",
            item: "Sunday hymns / slide 1".into(),
            what: "Replaced slide content".into(),
            before: "Amazing grace".into(),
            after: "How sweet the sound".into(),
            revert: Some(Revert::LyricsColumn {
                column: 2,
                text: "Amazing grace".into(),
                checked: None,
                song_id: Some("song-1".into()),
                title: "Amazing Grace".into(),
            }),
        });
        log.record(NewChange {
            kind: "chat",
            item: "Assistant".into(),
            what: "Should hide a key".into(),
            before: "sk-test-key".into(),
            after: "ok".into(),
            revert: None,
        });
        log.save_if_changed(&dir);
        let loaded = AiChangeLog::load(&dir);
        assert_eq!(loaded.entries.len(), 2);
        assert_eq!(loaded.entries[0].before, "Amazing grace");
        assert_eq!(loaded.entries[1].before, "[redacted]");
        let raw = std::fs::read_to_string(dir.join(LOG_FILE)).unwrap();
        assert!(!raw.contains("sk-test-key"));
        assert!(!raw.to_lowercase().contains("system prompt"));
        assert!(!raw.to_lowercase().contains("you are an ai assistant"));

        let mut bounded = AiChangeLog::default();
        for index in 0..(MAX_ENTRIES + 3) {
            bounded.record(NewChange {
                kind: "liveScripture",
                item: "John 3:16".into(),
                what: "Presented scripture".into(),
                before: format!("slide {index}"),
                after: "John 3:16".into(),
                revert: None,
            });
        }
        assert_eq!(bounded.entries.len(), MAX_ENTRIES);
        assert_eq!(bounded.entries[0].before, "slide 3");
        let id = bounded.entries[0].id.clone();
        assert!(!bounded.mark_reverted(&id));
        let revert_id = {
            bounded.record(NewChange {
                kind: "applySlide",
                item: "Hymn".into(),
                what: "Replaced slide content".into(),
                before: "Amazing grace".into(),
                after: "How sweet the sound".into(),
                revert: Some(Revert::CreatedTheme {
                    id: "theme-1".into(),
                    snapshot: None,
                }),
            });
            bounded.entries.last().unwrap().id.clone()
        };
        assert!(bounded.mark_reverted(&revert_id));
        assert!(!bounded.mark_reverted(&revert_id));
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct Scratch(std::path::PathBuf);
    impl Scratch {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("canticle-ai-revert-{}", super::super::uid()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn paths(&self) -> super::super::DataPaths {
            super::super::DataPaths {
                config_dir: self.0.clone(),
                data_dir: self.0.clone(),
            }
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn app_with_show() -> (Scratch, super::super::CanticleApp, String, String) {
        let scratch = Scratch::new();
        let paths = scratch.paths();
        super::super::library_actions::initialize(&paths).unwrap();
        let (id, name) = super::super::library_actions::create_show(&paths, "Worship").unwrap();
        let app = super::super::CanticleApp::with_config(Some(&scratch.0), false);
        (scratch, app, id, name)
    }

    fn slide_text(items: &[Item]) -> String {
        summarize_items(items)
    }

    #[test]
    fn live_log_writes_are_batched_off_the_record_path() {
        let (scratch, mut app, _, _) = app_with_show();
        app.record_ai_change(NewChange {
            kind: "liveFollow",
            item: "Amazing Grace".into(),
            what: "Followed the live song".into(),
            before: "slide 1".into(),
            after: "slide 2".into(),
            revert: None,
        });
        assert!(!scratch.0.join(LOG_FILE).exists());
        assert!(app.ai_log.save_due(false) || app.ai_log.save_wait().is_some());
        app.flush_ai_log_if_due(true);
        assert!(scratch.0.join(LOG_FILE).exists());
        let loaded = AiChangeLog::load(&scratch.0);
        assert_eq!(loaded.entries.len(), 1);
        assert_eq!(loaded.entries[0].what, "Followed the live song");
    }

    #[test]
    fn failed_deferred_save_backs_off_without_losing_entries() {
        let (scratch, mut app, _, _) = app_with_show();
        app.record_ai_change(NewChange {
            kind: "liveFollow",
            item: "Amazing Grace".into(),
            what: "Followed the live song".into(),
            before: "slide 1".into(),
            after: "slide 2".into(),
            revert: None,
        });
        std::fs::create_dir(scratch.0.join(LOG_FILE)).unwrap();
        app.ai_log.save_due = Some(Instant::now());
        app.flush_ai_log_if_due(false);
        assert!(app.ai_log.error.is_some());
        assert_eq!(app.ai_log.entries().len(), 1);
        assert!(
            !app.ai_log.save_due(false),
            "a failed save must not retry on the next frame"
        );
        let wait = app.ai_log.save_wait().expect("retry is scheduled");
        assert!(wait > Duration::from_secs(1));
        assert!(wait <= SAVE_RETRY_BACKOFF);

        app.flush_ai_log_if_due(true);
        assert_eq!(app.ai_log.entries().len(), 1, "forced flush keeps entries");
        assert!(app.ai_log.error.is_some());
    }

    #[test]
    fn presenter_library_gate_refuses_ai_revert() {
        let (scratch, mut app, id, name) = app_with_show();
        let paths = scratch.paths();
        app.record_ai_change(NewChange {
            kind: "createSlide",
            item: name.clone(),
            what: "Added a slide".into(),
            before: "no new slide".into(),
            after: "AI slide".into(),
            revert: Some(Revert::CreatedTheme {
                id: "theme-ai".into(),
                snapshot: None,
            }),
        });
        let theme = canticle_model::Template {
            name: "AI theme".into(),
            color: None,
            category: None,
            items: vec![item("Original")],
            extra: Default::default(),
        };
        app.save_theme("theme-ai", theme).unwrap();
        let log_id = app.ai_log.entries().last().unwrap().id.clone();

        app.set_app_mode(super::super::app_mode::AppMode::Presenter);
        app.volunteer_parts.library = false;
        app.volunteer_parts.settings = true;
        let error = app
            .revert_ai_change(&log_id, false)
            .unwrap_err()
            .to_string();
        assert!(error.contains("Library changes"));
        assert!(app
            .library_message
            .as_ref()
            .is_some_and(|notice| notice.text.contains("Library changes")));
        let saved = canticle_store::load_templates(&paths).unwrap();
        assert!(saved.contains_key("theme-ai"));
        let _ = (id, name);
    }

    fn show_with_default_layout(
        paths: &super::super::DataPaths,
        name: &str,
        slide_id: &str,
        text: &str,
    ) -> String {
        let (id, created) = super::super::library_actions::create_show(paths, name).unwrap();
        let (_, mut show) = canticle_store::load_show(&paths.shows_dir(), &created).unwrap();
        let old_id = show.slides.keys().next().unwrap().clone();
        let mut slide = show.slides.remove(&old_id).unwrap();
        slide.items = vec![item(text)];
        show.slides.clear();
        show.slides.insert(slide_id.into(), slide);
        let mut layout = show.layouts.values().next().unwrap().clone();
        layout.slides[0].id = slide_id.into();
        show.layouts.clear();
        show.layouts.insert("default".into(), layout);
        show.settings.active_layout = "default".into();
        canticle_store::save_show(&paths.shows_dir(), &id, &created, &show).unwrap();
        id
    }

    #[test]
    fn reverting_slide_items_does_not_reload_the_editor_for_another_default_layout_show() {
        let (scratch, mut app, _, _) = app_with_show();
        let paths = scratch.paths();
        let shared_slide = "pro6-1";
        let id_a = show_with_default_layout(&paths, "Song A", shared_slide, "Song A lyrics");
        let id_b = show_with_default_layout(&paths, "Song B", shared_slide, "Song B original");
        let (_, mut show_b) = canticle_store::load_show(&paths.shows_dir(), "Song B").unwrap();
        show_b.slides.get_mut(shared_slide).unwrap().items = vec![item("Song B AI")];
        canticle_store::save_show(&paths.shows_dir(), &id_b, "Song B", &show_b).unwrap();
        app.refresh_listings().unwrap();
        app.select(app.listing_index_for_show_id(&id_a).unwrap());
        app.edit_mode = true;
        assert_eq!(
            slide_text(app.editbox.as_ref().unwrap().items()),
            "Song A lyrics"
        );
        app.record_ai_change(NewChange {
            kind: "applySlide",
            item: "Song B / slide".into(),
            what: "Replaced slide content".into(),
            before: "Song B original".into(),
            after: "Song B AI".into(),
            revert: Some(Revert::SlideItems {
                show_id: id_b.clone(),
                show_name: "Song B".into(),
                slide_id: shared_slide.into(),
                items: vec![item("Song B original")],
                after_items: vec![item("Song B AI")],
            }),
        });
        let log_id = app.ai_log.entries().last().unwrap().id.clone();
        app.revert_ai_change(&log_id, false).unwrap();

        let (_, restored_b) = canticle_store::load_show(&paths.shows_dir(), "Song B").unwrap();
        assert_eq!(
            slide_text(&restored_b.slides[shared_slide].items),
            "Song B original"
        );
        assert_eq!(
            slide_text(app.editbox.as_ref().unwrap().items()),
            "Song A lyrics"
        );

        let mut items = app.editbox.as_ref().unwrap().items().to_vec();
        items[0].lines.as_mut().unwrap()[0].text[0].value = "Song A edited".into();
        app.editbox = Some(super::super::EditboxCanvas::from_items(&items));
        app.editor_dirty = true;
        assert!(app.flush_editor());
        let (_, saved_a) = canticle_store::load_show(&paths.shows_dir(), "Song A").unwrap();
        assert_eq!(
            slide_text(&saved_a.slides[shared_slide].items),
            "Song A edited"
        );
        let (_, saved_b) = canticle_store::load_show(&paths.shows_dir(), "Song B").unwrap();
        assert_eq!(
            slide_text(&saved_b.slides[shared_slide].items),
            "Song B original"
        );
    }

    #[test]
    fn reverting_a_created_slide_reloads_the_editor_onto_a_remaining_slide() {
        let (scratch, mut app, id, name) = app_with_show();
        let paths = scratch.paths();
        let (_, mut show) = canticle_store::load_show(&paths.shows_dir(), &name).unwrap();
        let cursor = canticle_model::LayoutCursor::new(&show).unwrap();
        let original = cursor.layout(&show).unwrap().slides[0].clone();
        let mut created = show.slides[&original.id].clone();
        created.items = vec![item("AI slide")];
        show.slides.insert("ai-slide".into(), created);
        let mut reference = original.clone();
        reference.id = "ai-slide".into();
        show.layouts
            .get_mut(&cursor.layout_id)
            .unwrap()
            .slides
            .push(reference);
        canticle_store::save_show(&paths.shows_dir(), &id, &name, &show).unwrap();
        app.refresh_listings().unwrap();
        let index = app.listing_index_for_show_id(&id).unwrap();
        app.select(index);
        app.goto_slide(1);
        app.edit_mode = true;
        app.editbox = Some(super::super::EditboxCanvas::from_items(&[item("AI slide")]));
        app.record_ai_change(NewChange {
            kind: "createSlide",
            item: name.clone(),
            what: "Added a slide".into(),
            before: "no new slide".into(),
            after: "AI slide".into(),
            revert: Some(Revert::CreatedSlide {
                show_id: id.clone(),
                show_name: name.clone(),
                slide_id: "ai-slide".into(),
                items: vec![item("AI slide")],
            }),
        });
        let log_id = app.ai_log.entries().last().unwrap().id.clone();
        app.revert_ai_change(&log_id, false).unwrap();

        let (_, show) = canticle_store::load_show(&paths.shows_dir(), &name).unwrap();
        assert!(!show.slides.contains_key("ai-slide"));
        let current = app
            .current_cursor
            .as_ref()
            .and_then(|cursor| cursor.current(&show))
            .expect("cursor should land on a remaining slide");
        assert_ne!(current.slide_data.id, "ai-slide");
        let editor_text = slide_text(app.editbox.as_ref().unwrap().items());
        assert_ne!(editor_text, "AI slide");

        let mut items = app.editbox.as_ref().unwrap().items().to_vec();
        items[0].lines.as_mut().unwrap()[0].text[0].value = "Neighbour edit".into();
        app.editbox = Some(super::super::EditboxCanvas::from_items(&items));
        app.editor_dirty = true;
        assert!(app.flush_editor());
        let (_, show) = canticle_store::load_show(&paths.shows_dir(), &name).unwrap();
        let remaining = show.slides.get(&original.id).unwrap();
        assert_eq!(slide_text(&remaining.items), "Neighbour edit");
        assert!(!show
            .slides
            .values()
            .any(|slide| slide_text(&slide.items) == "AI slide"));
    }

    #[test]
    fn reverting_a_created_slide_refuses_later_edits() {
        let (scratch, mut app, id, name) = app_with_show();
        let paths = scratch.paths();
        let (_, mut show) = canticle_store::load_show(&paths.shows_dir(), &name).unwrap();
        let cursor = canticle_model::LayoutCursor::new(&show).unwrap();
        let original = cursor.layout(&show).unwrap().slides[0].clone();
        let mut created = show.slides[&original.id].clone();
        created.items = vec![item("Edited later")];
        show.slides.insert("ai-slide".into(), created);
        let mut reference = original;
        reference.id = "ai-slide".into();
        show.layouts
            .get_mut(&cursor.layout_id)
            .unwrap()
            .slides
            .push(reference);
        canticle_store::save_show(&paths.shows_dir(), &id, &name, &show).unwrap();
        app.record_ai_change(NewChange {
            kind: "createSlide",
            item: name.clone(),
            what: "Added a slide".into(),
            before: "no new slide".into(),
            after: "AI slide".into(),
            revert: Some(Revert::CreatedSlide {
                show_id: id,
                show_name: name.clone(),
                slide_id: "ai-slide".into(),
                items: vec![item("AI slide")],
            }),
        });
        let log_id = app.ai_log.entries().last().unwrap().id.clone();
        let error = app
            .revert_ai_change(&log_id, false)
            .unwrap_err()
            .to_string();
        assert!(error.contains("edited"));
        let (_, show) = canticle_store::load_show(&paths.shows_dir(), &name).unwrap();
        assert!(show.slides.contains_key("ai-slide"));
    }

    #[test]
    fn reverting_a_created_show_requires_confirmation_and_refuses_when_live() {
        let (scratch, mut app, _, _) = app_with_show();
        let paths = scratch.paths();
        let (id, name) =
            super::super::library_actions::create_show(&paths, "Sunday Sermon").unwrap();
        app.refresh_listings().unwrap();
        let (_, show) = canticle_store::load_show(&paths.shows_dir(), &name).unwrap();
        app.record_ai_change(NewChange {
            kind: "sermonShow",
            item: name.clone(),
            what: "Created a sermon show".into(),
            before: "no show".into(),
            after: name.clone(),
            revert: Some(Revert::CreatedShow {
                id: id.clone(),
                name: name.clone(),
                fingerprint: show_fingerprint(&show),
            }),
        });
        let log_id = app.ai_log.entries().last().unwrap().id.clone();
        let index = app.listing_index_for_show_id(&id).unwrap();
        app.select(index);
        app.edit_mode = true;

        let mut output =
            super::super::OutputWindow::blank(egui::ViewportId::from_hash_of("ai-live"));
        output.source = Some(id.clone());
        output.slide_index = Some(0);
        app.outputs.push(output);
        let live = app.request_ai_revert(&log_id).unwrap_err().to_string();
        assert!(live.contains("on screen"));
        app.outputs.clear();

        app.request_ai_revert(&log_id).unwrap();
        assert!(matches!(
            app.pending_ai_confirm,
            Some(PendingAiConfirm::RevertShow { .. })
        ));
        assert!(canticle_store::load_show(&paths.shows_dir(), &name).is_ok());
        assert!(app.editbox.is_some() || app.current_cursor.is_some());

        app.revert_ai_change(&log_id, true).unwrap();
        assert!(canticle_store::load_show(&paths.shows_dir(), &name).is_err());
        assert!(app.editbox.is_none());
        assert!(app.current_cursor.is_none());
        assert!(!app.edit_mode);
    }

    #[test]
    fn lyric_and_sermon_reverts_refuse_a_different_song_or_sermon() {
        let (_scratch, mut app, _, _) = app_with_show();
        app.song_languages.open_for_test(
            Some("song-b".into()),
            "Other Song",
            2,
            "Keep these lyrics",
        );
        app.record_ai_change(NewChange {
            kind: "lyricsDraft",
            item: "Translation".into(),
            what: "Drafted lyrics".into(),
            before: "Amazing grace".into(),
            after: "How sweet".into(),
            revert: Some(Revert::LyricsColumn {
                column: 2,
                text: "Amazing grace".into(),
                checked: None,
                song_id: Some("song-a".into()),
                title: "Amazing Grace".into(),
            }),
        });
        let lyric_id = app.ai_log.entries().last().unwrap().id.clone();
        let error = app
            .revert_ai_change(&lyric_id, false)
            .unwrap_err()
            .to_string();
        assert!(error.contains("different song"));
        assert_eq!(app.song_languages.column_text(2), "Keep these lyrics");

        app.sermon.open_for_test(
            "Second sermon notes",
            Some(canticle_ai::sermon::SermonManifest {
                title: "Second".into(),
                slides: Vec::new(),
            }),
        );
        app.record_ai_change(NewChange {
            kind: "sermonSlides",
            item: "First".into(),
            what: "Proposed sermon slides".into(),
            before: "no proposed slides".into(),
            after: "1 slides, First".into(),
            revert: Some(Revert::SermonManifest {
                manifest: None,
                identity: "First sermon notes".into(),
                after: Some(canticle_ai::sermon::SermonManifest {
                    title: "First".into(),
                    slides: Vec::new(),
                }),
            }),
        });
        let sermon_id = app.ai_log.entries().last().unwrap().id.clone();
        let error = app
            .revert_ai_change(&sermon_id, false)
            .unwrap_err()
            .to_string();
        assert!(error.contains("different sermon"));
        assert_eq!(app.sermon.current_manifest().unwrap().title, "Second");
    }

    #[test]
    fn screen_revert_removes_the_recorded_screen_and_closes_its_window() {
        let (_scratch, mut app, _, _) = app_with_show();
        app.screens.screens = vec![
            super::super::screens::ScreenConfig {
                id: "keep".into(),
                name: "Audience".into(),
                ..Default::default()
            },
            super::super::screens::ScreenConfig {
                id: "ai-screen".into(),
                name: "Stream".into(),
                ..Default::default()
            },
            super::super::screens::ScreenConfig {
                id: "later".into(),
                name: "Stream".into(),
                ..Default::default()
            },
        ];
        let mut output =
            super::super::OutputWindow::blank(egui::ViewportId::from_hash_of("ai-screen-out"));
        output.screen = "ai-screen".into();
        app.outputs.push(output);
        app.record_ai_change(NewChange {
            kind: "createScreen",
            item: "Stream".into(),
            what: "Added a screen".into(),
            before: "no screen".into(),
            after: "Stream".into(),
            revert: Some(Revert::CreatedScreen {
                name: "Stream".into(),
                id: "ai-screen".into(),
            }),
        });
        let log_id = app.ai_log.entries().last().unwrap().id.clone();
        app.revert_ai_change(&log_id, false).unwrap();
        assert_eq!(
            app.screens
                .screens
                .iter()
                .map(|screen| screen.id.as_str())
                .collect::<Vec<_>>(),
            ["keep", "later"]
        );
        assert!(app.outputs.is_empty());
    }

    #[test]
    fn theme_revert_refuses_later_edits() {
        let (scratch, mut app, _, _) = app_with_show();
        let paths = scratch.paths();
        let theme = canticle_model::Template {
            name: "AI theme".into(),
            color: None,
            category: None,
            items: vec![item("Original")],
            extra: Default::default(),
        };
        app.save_theme("theme-ai", theme.clone()).unwrap();
        app.record_ai_change(NewChange {
            kind: "createTheme",
            item: "AI theme".into(),
            what: "Created a theme".into(),
            before: "no theme".into(),
            after: "Original".into(),
            revert: Some(Revert::CreatedTheme {
                id: "theme-ai".into(),
                snapshot: Some(theme),
            }),
        });
        let mut edited = app
            .theme_list()
            .into_iter()
            .find(|(id, _)| id == "theme-ai")
            .unwrap()
            .1;
        edited.items = vec![item("Edited")];
        app.save_theme("theme-ai", edited).unwrap();
        let log_id = app.ai_log.entries().last().unwrap().id.clone();
        let error = app
            .revert_ai_change(&log_id, false)
            .unwrap_err()
            .to_string();
        assert!(error.contains("edited"));
        let saved = canticle_store::load_templates(&paths).unwrap();
        assert_eq!(summarize_items(&saved["theme-ai"].items), "Edited");
    }
}

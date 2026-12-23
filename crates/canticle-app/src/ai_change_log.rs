//! Local log of AI-made library and live-screen changes.
//!
//! Entries keep a short before/after summary. API keys, secrets and full prompts
//! are never written. Live Smart paths are logged here and are not given extra
//! confirmation dialogs.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use canticle_model::Item;
use eframe::egui;
use serde::{Deserialize, Serialize};

use super::{theme, CanticleApp};

const LOG_FILE: &str = "canticle-ai-changelog.json";
const MAX_ENTRIES: usize = 200;
const SUMMARY_LIMIT: usize = 80;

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
    },
    CreatedSlide {
        show_id: String,
        show_name: String,
        slide_id: String,
    },
    CreatedTheme {
        id: String,
    },
    CreatedOverlay {
        id: String,
    },
    CreatedScreen {
        name: String,
    },
    CreatedShow {
        id: String,
        name: String,
    },
    LyricsColumn {
        column: usize,
        text: String,
        checked: Option<bool>,
    },
    SermonManifest {
        manifest: Option<canticle_ai::sermon::SermonManifest>,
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
    LyricsDraft { column: usize, label: String },
    SermonRemake,
    Artwork { labels: String },
}

impl AiChangeLog {
    pub fn load(config_dir: &Path) -> Self {
        let (file, error) = canticle_store::load_with_backup::<LogFile>(&config_dir.join(LOG_FILE));
        let entries = file.map(|file| file.entries).unwrap_or_default();
        Self {
            saved: entries.clone(),
            entries,
            error,
        }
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
                self.error = None;
            }
            Err(error) => {
                self.error = Some(format!("Could not save the AI change log: {error}"));
            }
        }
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
        self.ai_log.record(change);
        self.save_ai_log();
    }

    pub(super) fn save_ai_log(&mut self) {
        if let Ok(paths) = &self.paths {
            let dir = paths.config_dir.clone();
            self.ai_log.save_if_changed(&dir);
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
            if let Err(error) = self.revert_ai_change(&id) {
                self.ai_log.error = Some(format!("Could not revert: {error}"));
            }
        }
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
        };
        match confirm_overwrite(ctx, "ai_confirm_overwrite", title, &body, confirm) {
            Some(true) => {
                self.pending_ai_confirm = None;
                match pending {
                    PendingAiConfirm::LyricsDraft { column, .. } => self.start_lyrics_draft(column),
                    PendingAiConfirm::SermonRemake => self.make_sermon_slides(),
                    PendingAiConfirm::Artwork { .. } => self.start_confirmed_artwork(),
                }
            }
            Some(false) => {
                self.pending_ai_confirm = None;
                self.pending_artwork_kinds.clear();
            }
            None => {}
        }
    }

    fn revert_ai_change(&mut self, id: &str) -> anyhow::Result<()> {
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
            } => self.restore_ai_slide_items(&show_id, &show_name, &slide_id, items)?,
            Revert::CreatedSlide {
                show_id,
                show_name,
                slide_id,
            } => self.remove_ai_slide(&show_id, &show_name, &slide_id)?,
            Revert::CreatedTheme { id } => self.remove_ai_theme(&id)?,
            Revert::CreatedOverlay { id } => self.remove_ai_overlay(&id)?,
            Revert::CreatedScreen { name } => self.remove_ai_screen(&name)?,
            Revert::CreatedShow { id, name } => self.remove_ai_show(&id, &name)?,
            Revert::LyricsColumn {
                column,
                text,
                checked,
            } => self.restore_ai_lyrics(column, text, checked)?,
            Revert::SermonManifest { manifest } => self.restore_ai_sermon(manifest),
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
        slide.items = items.clone();
        canticle_store::save_show(&paths.shows_dir(), show_id, show_name, &show)?;
        if self
            .current_cursor
            .as_ref()
            .and_then(|cursor| cursor.current(&show))
            .is_some_and(|slide| slide.slide_data.id == slide_id)
        {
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
    ) -> anyhow::Result<()> {
        anyhow::ensure!(self.flush_editor(), "Save the current slide edits first.");
        let paths = self
            .paths
            .as_ref()
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let (id, mut show) = canticle_store::load_show(&paths.shows_dir(), show_name)?;
        anyhow::ensure!(id == show_id, "The presentation changed on disk.");
        anyhow::ensure!(
            show.slides.remove(slide_id).is_some(),
            "That slide is no longer in the presentation."
        );
        for layout in show.layouts.values_mut() {
            layout.slides.retain(|slide| slide.id != slide_id);
        }
        canticle_store::save_show(&paths.shows_dir(), show_id, show_name, &show)?;
        self.sync_remote_state();
        Ok(())
    }

    fn remove_ai_theme(&mut self, id: &str) -> anyhow::Result<()> {
        let paths = self
            .paths
            .as_ref()
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let mut all: canticle_model::Templates = self.theme_list().into_iter().collect();
        anyhow::ensure!(
            all.remove(id).is_some(),
            "That theme is no longer in the library."
        );
        canticle_store::save_templates(paths, &all)?;
        self.templates = Some(all);
        Ok(())
    }

    fn remove_ai_overlay(&mut self, id: &str) -> anyhow::Result<()> {
        let paths = self
            .paths
            .as_ref()
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let mut overlays = canticle_store::load_overlays(paths)?;
        anyhow::ensure!(
            overlays.remove(id).is_some(),
            "That prop is no longer in the library."
        );
        canticle_store::drawer::save_overlays(paths, &overlays)?;
        self.overlays = Some(overlays);
        Ok(())
    }

    fn remove_ai_screen(&mut self, name: &str) -> anyhow::Result<()> {
        let index = self
            .screens
            .screens
            .iter()
            .rposition(|screen| screen.name == name)
            .ok_or_else(|| anyhow::anyhow!("That screen is no longer configured."))?;
        self.screens.screens.remove(index);
        Ok(())
    }

    fn remove_ai_show(&mut self, id: &str, name: &str) -> anyhow::Result<()> {
        let paths = self
            .paths
            .as_ref()
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        canticle_store::delete_show(paths, name, id)?;
        self.refresh_listings()?;
        Ok(())
    }

    fn restore_ai_lyrics(
        &mut self,
        column: usize,
        text: String,
        checked: Option<bool>,
    ) -> anyhow::Result<()> {
        self.song_languages.restore_column(column, text, checked)
    }

    fn restore_ai_sermon(&mut self, manifest: Option<canticle_ai::sermon::SermonManifest>) {
        self.sermon.restore_manifest(manifest);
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
                }),
            });
            bounded.entries.last().unwrap().id.clone()
        };
        assert!(bounded.mark_reverted(&revert_id));
        assert!(!bounded.mark_reverted(&revert_id));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

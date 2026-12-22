use std::path::Path;

use canticle_model::{
    resplit::{self, LyricSplit, ResplitSong, DEFAULT_LINES_PER_SLIDE, MAX_LINES_PER_SLIDE},
    LayoutCursor, Show,
};
use eframe::egui;

use super::{library_actions, slide_preview_text, CanticleApp, EditboxCanvas, LibraryTab};

#[derive(Clone)]
struct Dialog {
    show_id: String,
    layout_id: String,
    limit: usize,
    autoflow: bool,
}

// `Id::new` is deprecated in favour of `IdSalt`, but switching would change the id's hash
// and with it the dialog state egui has already stored under this id.
#[allow(deprecated)]
fn dialog_id() -> egui::Id {
    egui::Id::new("song_lyric_layout")
}

pub(super) fn line_limit_picker(ui: &mut egui::Ui, salt: &str, value: &mut usize) -> bool {
    let before = *value;
    let label = if before == 0 {
        "Whole section".to_owned()
    } else {
        before.to_string()
    };
    egui::ComboBox::from_id_salt(salt)
        .selected_text(label)
        .show_ui(ui, |ui| {
            for count in 1..=MAX_LINES_PER_SLIDE {
                ui.selectable_value(value, count, count.to_string());
            }
            ui.selectable_value(value, 0, "Whole section");
        });
    *value != before
}

pub(super) fn song_default(config_dir: &Path) -> LyricSplit {
    let limit = canticle_store::load_settings(config_dir)
        .map_or(DEFAULT_LINES_PER_SLIDE, |s| s.default_lines_per_slide);
    LyricSplit::from_limit(limit, false)
}

impl CanticleApp {
    pub(super) fn create_native_show(
        &self,
        paths: &canticle_store::DataPaths,
        name: &str,
        category: Option<&str>,
    ) -> anyhow::Result<(String, String)> {
        if self.new_entry_lyrics.trim().is_empty() {
            return library_actions::create_show_with_lyrics_in_category(
                paths,
                name,
                "",
                LyricSplit::WholeSection,
                category,
            );
        }
        let limit = self
            .settings
            .as_ref()
            .map_or(DEFAULT_LINES_PER_SLIDE, |s| s.default_lines_per_slide);
        library_actions::create_show_with_lyrics_in_category(
            paths,
            name,
            &self.new_entry_lyrics,
            LyricSplit::from_limit(limit, false),
            category,
        )
    }

    pub(super) fn new_show_lyrics_field(&mut self, ui: &mut egui::Ui) {
        if self.library_tab != LibraryTab::Library {
            return;
        }
        if ui.small_button("New Sermon from Notes…").clicked() {
            self.open_sermon_builder();
        }
        if ui.small_button("New Multi-language Song…").clicked() {
            self.open_song_languages();
        }
        egui::CollapsingHeader::new("Add lyrics").show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut self.new_entry_lyrics)
                    .desired_rows(4)
                    .desired_width(ui.available_width())
                    .hint_text("Separate verses with a blank line"),
            );
        });
    }

    pub(super) fn lines_per_slide_button(
        &self,
        ui: &mut egui::Ui,
        show: &Show,
        show_id: &str,
        layout_id: &str,
    ) {
        if show.category.as_deref() != Some("scripture")
            && resplit::has_lyrics(show)
            && ui.button("Lines per slide…").clicked()
        {
            let limit = show
                .extra
                .get("proworshipLinesPerSlide")
                .and_then(|v| v.as_u64())
                .map(|n| n.min(MAX_LINES_PER_SLIDE as u64) as usize)
                .unwrap_or_else(|| {
                    if show.origin.as_deref() == Some("pco") {
                        self.pco_sidebar.settings.lines_per_slide
                    } else {
                        self.settings
                            .as_ref()
                            .map_or(DEFAULT_LINES_PER_SLIDE, |s| s.default_lines_per_slide)
                    }
                })
                .min(MAX_LINES_PER_SLIDE);
            let autoflow = show
                .extra
                .get("proworshipLyricAutoflow")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            ui.ctx().data_mut(|data| {
                data.insert_temp(
                    dialog_id(),
                    Dialog {
                        show_id: show_id.to_owned(),
                        layout_id: layout_id.to_owned(),
                        limit,
                        autoflow,
                    },
                )
            });
        }
    }

    pub(super) fn lines_per_slide_dialog(
        &mut self,
        ctx: &egui::Context,
        index: usize,
        show: &Show,
    ) {
        let Some(mut dialog) = ctx.data(|data| data.get_temp::<Dialog>(dialog_id())) else {
            return;
        };
        if self.listings[index].id != dialog.show_id {
            ctx.data_mut(|data| data.remove::<Dialog>(dialog_id()));
            return;
        }
        let modal = egui::Modal::new(dialog_id()).show(ctx, |ui| {
            ui.set_width(365.0);
            ui.heading("Lines per slide");
            ui.horizontal(|ui| {
                ui.label("Lines");
                line_limit_picker(ui, "song_line_limit", &mut dialog.limit);
            });
            ui.add_enabled(dialog.limit > 0, egui::Checkbox::new(&mut dialog.autoflow, "Autoflow (split at verse)"))
                .on_hover_text("Keep short sections whole and balance lines across longer sections.");
            let mut preview = resplit::resplit_song(show, LyricSplit::from_limit(dialog.limit, dialog.autoflow));
            let count = LayoutCursor::for_layout(&preview.show, Some(&dialog.layout_id))
                .map_or(0, |cursor| cursor.resolve_all(&preview.show).len());
            ui.label(format!("{count} {}", if count == 1 { "slide" } else { "slides" }));
            if preview.custom_order {
                ui.label("This song has a custom slide order. Changing lines per slide will reset it. This can't be undone.");
            }
            let mut apply = false;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                apply = ui.button("Change").clicked();
                if ui.button("Cancel").clicked() { ui.close(); }
            });
            if apply {
                preview.show.extra.insert("proworshipLinesPerSlide".into(), dialog.limit.into());
                preview.show.extra.insert("proworshipLyricAutoflow".into(), dialog.autoflow.into());
                // Close the dialog on submission so a save error can be read above the slide grid.
                self.save_lyric_layout(index, show, preview);
                ui.close();
            }
        });
        if modal.should_close() {
            ctx.data_mut(|data| data.remove::<Dialog>(dialog_id()));
        } else {
            ctx.data_mut(|data| data.insert_temp(dialog_id(), dialog));
        }
    }

    fn save_lyric_layout(&mut self, index: usize, original: &Show, mut result: ResplitSong) {
        if !self.flush_editor() {
            return;
        }
        let saved = (|| -> anyhow::Result<String> {
            let paths = self
                .paths
                .as_ref()
                .map_err(|error| anyhow::anyhow!(error.to_string()))?;
            let listing = &self.listings[index];
            let (id, current) = canticle_store::load_show(&paths.shows_dir(), &listing.name)?;
            anyhow::ensure!(
                id == listing.id && &current == original,
                "This show changed while the preview was open. Open Lines per slide again."
            );
            result.show.timestamps.modified = Some(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_millis()
                    .try_into()?,
            );
            canticle_store::save_show(&paths.shows_dir(), &id, &listing.name, &result.show)?;
            Ok(id)
        })();
        let id = match saved {
            Ok(id) => id,
            Err(error) => {
                self.editor_error = Some(format!("Could not change lines per slide. {error}"));
                return;
            }
        };
        let show = &result.show;
        let remap = |cursor: &mut LayoutCursor| {
            cursor.index = result
                .positions
                .get(&cursor.layout_id)
                .and_then(|p| p.get(cursor.index))
                .copied()
                .unwrap_or(0);
        };
        self.plan_show_cache.remove(&self.listings[index].name);
        if let Some(cursor) = self
            .current_cursor
            .as_mut()
            .filter(|_| self.selected == Some(index))
        {
            remap(cursor);
            let resolved = cursor.current(show);
            self.editor_background = resolved
                .as_ref()
                .and_then(|r| r.background)
                .and_then(|id| show.media.get(id))
                .and_then(|m| m.path.clone());
            self.editbox = resolved.map(|r| EditboxCanvas::from_items(&r.slide.items));
        }
        let look_themes = self.theme_list();
        for output in self
            .outputs
            .iter_mut()
            .filter(|o| o.source.as_deref() == Some(&id))
        {
            let Some(mut cursor) = LayoutCursor::for_layout(show, output.show_layout.as_deref())
            else {
                continue;
            };
            let Some(position) = output.slide_index else {
                continue;
            };
            cursor.index = position;
            remap(&mut cursor);
            if let Some(resolved) = cursor.current(show) {
                output.slide_index = Some(cursor.index);
                output.show_layout = Some(cursor.layout_id.clone());
                output.transition = None;
                output.text = slide_preview_text(resolved.slide);
                output.slide_items.clone_from(&resolved.slide.items);
                let look_theme = output
                    .look
                    .theme
                    .as_ref()
                    .and_then(|id| look_themes.iter().find(|(theme_id, _)| theme_id == id))
                    .map(|(_, theme)| theme.items.as_slice());
                output.native_lyrics_blocks = super::CanticleApp::native_lyrics_blocks(
                    show,
                    &cursor,
                    &output.look,
                    look_theme,
                );
                output.native_lyrics_index = Some(cursor.index);
                output.native_lyrics_previous = None;
                output.native_lyrics_started = None;
                if !output.needs_restore || output.background_path.is_some() {
                    output.background_path = resolved
                        .background
                        .and_then(|id| show.media.get(id))
                        .and_then(|m| m.path.clone());
                }
                (output.overlay_text_items, output.overlay_box_items) = self
                    .overlays
                    .as_ref()
                    .map(|overlays| super::resolve_overlay_items(overlays, resolved.overlays))
                    .unwrap_or_default();
            }
        }
        self.editor_error = None;
        self.sync_remote_state();
    }
}

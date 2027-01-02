//! Cue an unplanned song or verse during a service, present it, then return to the
//! plan slide that was live. Cueing only fills this pad: outputs, auto-advance and
//! Smart following stay on the plan until Present.

use super::{
    library_search::LibrarySearch, live_commands::LiveCommand, slide_preview_text, theme,
    CanticleApp,
};
use canticle_model::{build_scripture_show_with, Bible, LayoutCursor, Show};
use eframe::egui;

/// What the operator has cued, ready to present. Cueing never writes the plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Cued {
    Song {
        show_id: String,
        position: usize,
    },
    Verse {
        book: String,
        chapter: i64,
        start: i64,
        end: i64,
    },
}

/// Plan slide to restore after unplanned content has been live.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PlanReturn {
    pub plan_id: String,
    pub entry: usize,
    pub show_id: String,
    pub position: usize,
    pub follow_paused: bool,
    pub cleared_text: bool,
    pub cleared_background: bool,
    pub cleared_effect: bool,
}

const CUE_BIBLE_ID: &str = "canticleCueBibleId";

#[derive(Clone, Debug)]
pub(super) struct CuePad {
    pub open: bool,
    pub query: String,
    pub scripture_book: String,
    pub scripture_chapter: i64,
    pub scripture_verse_start: i64,
    pub scripture_verse_end: i64,
    pub cued: Option<Cued>,
    pub preview: Vec<String>,
    pub message: Option<String>,
    /// Show currently live from this pad, if any.
    pub live_show: Option<String>,
    pub plan_return: Option<PlanReturn>,
}

impl Default for CuePad {
    fn default() -> Self {
        Self {
            open: false,
            query: String::new(),
            scripture_book: "GEN".into(),
            scripture_chapter: 1,
            scripture_verse_start: 1,
            scripture_verse_end: 1,
            cued: None,
            preview: Vec::new(),
            message: None,
            live_show: None,
            plan_return: None,
        }
    }
}

/// Library songs matching `query`, using the same filter as the sidebar.
pub(super) fn matching_songs<'a>(
    query: &str,
    numbers: &super::song_numbers::Index,
    listings: &'a [super::ShowListing],
) -> Vec<&'a super::ShowListing> {
    let search = LibrarySearch::new(query, numbers);
    listings
        .iter()
        .filter(|listing| search.matches(&listing.id, &listing.name))
        .collect()
}

/// Parse a simple local reference such as `John 3:16` or `Psalm 23:1-2`.
pub(super) fn parse_reference(bible: &Bible, query: &str) -> Option<(String, i64, i64, i64)> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (book_part, rest) = split_book_and_ref(bible, trimmed)?;
    let book = bible.books.iter().find(|book| {
        book.name.eq_ignore_ascii_case(&book_part) || book.id.eq_ignore_ascii_case(&book_part)
    })?;
    let (chapter, start, end) = parse_chapter_verses(rest)?;
    book.chapter(chapter)?;
    Some((book.id.clone(), chapter, start, end))
}

/// Byte index in `query` after an ASCII-case-insensitive `prefix`, if `prefix` matches
/// on char boundaries. Never slices inside a multi-byte character.
fn prefix_end_ignore_ascii_case(query: &str, prefix: &str) -> Option<usize> {
    let mut query_chars = query.char_indices();
    let mut end = 0;
    for expected in prefix.chars() {
        let (index, found) = query_chars.next()?;
        if !found.eq_ignore_ascii_case(&expected) {
            return None;
        }
        end = index + found.len_utf8();
    }
    Some(end)
}

fn split_book_and_ref<'a>(bible: &Bible, query: &'a str) -> Option<(String, &'a str)> {
    let mut best: Option<(&str, usize)> = None;
    for book in &bible.books {
        for name in [book.name.as_str(), book.id.as_str()] {
            let Some(end) = prefix_end_ignore_ascii_case(query, name) else {
                continue;
            };
            if query[end..]
                .chars()
                .next()
                .is_none_or(|c| c.is_whitespace() || c.is_ascii_digit())
                && best.is_none_or(|(_, best_len)| end > best_len)
            {
                best = Some((name, end));
            }
        }
    }
    let (_, end) = best?;
    Some((query[..end].to_string(), query[end..].trim()))
}

fn parse_chapter_verses(rest: &str) -> Option<(i64, i64, i64)> {
    let rest = rest.trim();
    if rest.is_empty() {
        return None;
    }
    let (chapter_text, verse_text) = rest.split_once(':').unwrap_or((rest, "1"));
    let chapter = chapter_text.trim().parse::<i64>().ok()?;
    let verse_text = verse_text.trim();
    if let Some((start, end)) = verse_text.split_once('-') {
        let start = start.trim().parse::<i64>().ok()?;
        let end = end.trim().parse::<i64>().ok()?;
        Some((chapter, start.min(end), start.max(end)))
    } else {
        let verse = verse_text.parse::<i64>().ok()?;
        Some((chapter, verse, verse))
    }
}

/// Show files are named `<name>.show`. Windows rejects `:<>"|?*` in filenames, so a
/// scripture reference such as `John 3:16` is stored as `John 3-16`.
pub(super) fn portable_show_name(name: &str) -> String {
    let name: String = name
        .replace(['/', '\\', ':', '<', '>', '"', '|', '?', '*'], "-")
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let name = name.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if name.is_empty() {
        "Scripture".into()
    } else {
        name.to_owned()
    }
}

fn scripture_slide_texts(show: &Show) -> Vec<String> {
    preview_lines(show)
}

fn scripture_content_matches(existing: &Show, wanted: &Show, bible_id: &str) -> bool {
    if scripture_slide_texts(existing) != scripture_slide_texts(wanted) {
        return false;
    }
    match existing
        .extra
        .get(CUE_BIBLE_ID)
        .and_then(|value| value.as_str())
    {
        Some(saved) => saved == bible_id,
        None => true,
    }
}

fn preview_lines(show: &Show) -> Vec<String> {
    let Some(cursor) = LayoutCursor::new(show) else {
        return Vec::new();
    };
    (0..cursor.len(show))
        .filter_map(|i| cursor.resolve_at(show, i))
        .map(|resolved| slide_preview_text(resolved.slide))
        .collect()
}

impl CanticleApp {
    pub(super) fn toggle_cue_pad(&mut self) {
        self.cue_pad.open = !self.cue_pad.open;
        if self.cue_pad.open && self.cue_pad.scripture_book.is_empty() {
            self.cue_pad.scripture_book = self.scripture_book.clone();
        }
    }

    /// Cue a library song. Does not change outputs, auto-advance or Smart following.
    pub(super) fn cue_song(&mut self, show_id: &str, position: usize) {
        let Some(index) = self.listing_index_for_show_id(show_id) else {
            self.cue_pad.message = Some("That song is not in the library.".into());
            return;
        };
        let Some(show) = self.plan_show(index) else {
            self.cue_pad.message = Some("Could not load that song.".into());
            return;
        };
        let lines = preview_lines(&show);
        let position = position.min(lines.len().saturating_sub(1));
        self.cue_pad.cued = Some(Cued::Song {
            show_id: show_id.to_owned(),
            position,
        });
        self.cue_pad.preview = lines;
        self.cue_pad.message = None;
    }

    /// Cue a verse from the loaded local Bible. Does not insert a show or go live.
    pub(super) fn cue_verse(&mut self, book: &str, chapter: i64, start: i64, end: i64) {
        if let Err(why) = self.ready_to_send_scripture() {
            self.cue_pad.message = Some(why);
            return;
        }
        let Some((_, bible)) = &self.bible else {
            self.cue_pad.message = Some("No Bible is loaded.".into());
            return;
        };
        let start = start.min(end);
        let end = start.max(end);
        let Some(show) = build_scripture_show_with(
            bible,
            book,
            chapter,
            start..=end,
            self.split_verses.budget(),
        ) else {
            self.cue_pad.message = Some("No verses found for that reference.".into());
            return;
        };
        self.cue_pad.scripture_book = book.to_owned();
        self.cue_pad.scripture_chapter = chapter;
        self.cue_pad.scripture_verse_start = start;
        self.cue_pad.scripture_verse_end = end;
        self.cue_pad.preview = preview_lines(&show);
        self.cue_pad.cued = Some(Cued::Verse {
            book: book.to_owned(),
            chapter,
            start,
            end,
        });
        self.cue_pad.message = None;
    }

    pub(super) fn cue_from_query(&mut self) {
        if let Some((_, bible)) = &self.bible {
            if let Some((book, chapter, start, end)) = parse_reference(bible, &self.cue_pad.query) {
                self.cue_verse(&book, chapter, start, end);
                return;
            }
        }
        let query = self.cue_pad.query.clone();
        let hit = matching_songs(&query, &self.song_numbers.index, &self.listings)
            .first()
            .map(|listing| listing.id.clone());
        if let Some(id) = hit {
            self.cue_song(&id, 0);
        } else {
            self.cue_pad.message = Some("Nothing matched that search.".into());
        }
    }

    /// True while unplanned content is live and Return is still available.
    pub(super) fn cue_detour_active(&self) -> bool {
        self.cue_pad.plan_return.is_some()
    }

    /// Show currently on the preview (or first assigned) output.
    pub(super) fn following_output_source(&self) -> Option<String> {
        self.preview_output_index()
            .and_then(|i| self.outputs.get(i))
            .and_then(|output| output.source.clone())
            .or_else(|| self.outputs.iter().find_map(|output| output.source.clone()))
    }

    fn snapshot_plan_return(&self) -> Option<PlanReturn> {
        let plan_id = self
            .continuous_plan_id()
            .or_else(|| self.selected_plan.clone())?;
        let (live_plan, stored_entry) = self.plan_live_entry.clone()?;
        if live_plan != plan_id {
            return None;
        }
        let stored_entry = self
            .resolved_plan_live_index(&plan_id)
            .unwrap_or(stored_entry);
        let show_id = self.plan_live_show.clone().or_else(|| {
            self.plan_entry(&plan_id, stored_entry)
                .map(|entry| entry.show_ref.id)
        })?;
        let output = self
            .outputs
            .iter()
            .find(|output| output.source.as_deref() == Some(show_id.as_str()))
            .or_else(|| {
                self.preview_output_index()
                    .and_then(|i| self.outputs.get(i))
                    .filter(|output| output.source.as_deref() == Some(show_id.as_str()))
            });
        let position = output
            .and_then(|output| output.slide_index)
            .or_else(|| {
                let output = output?;
                let slide_id = output.slide_id.as_deref()?;
                let index = self.listing_index_for_show_id(&show_id)?;
                let show = self.plan_show_cache_or_load(index)?;
                match crate::live_restore::match_slide(
                    &show,
                    output.show_layout.as_deref(),
                    slide_id,
                    None,
                ) {
                    crate::live_restore::SlideMatch::Found { index, .. } => Some(index),
                    crate::live_restore::SlideMatch::Missing => None,
                }
            })
            .or_else(|| {
                self.selected
                    .and_then(|i| self.listings.get(i))
                    .filter(|listing| listing.id == show_id)
                    .and_then(|_| self.current_cursor.as_ref().map(|cursor| cursor.index))
            })
            .or(Some(0))?;
        let entry = self
            .projects
            .as_ref()
            .and_then(|projects| projects.projects.get(&plan_id))
            .and_then(|plan| {
                crate::live_restore::match_plan_entry(plan, Some(stored_entry), Some(&show_id))
            })
            .unwrap_or(stored_entry);
        Some(PlanReturn {
            plan_id,
            entry,
            show_id,
            position,
            follow_paused: self.song_follow.paused,
            cleared_text: output.is_some_and(|output| output.cleared_text),
            cleared_background: output.is_some_and(|output| output.cleared_background),
            cleared_effect: output.is_some_and(|output| output.cleared_effect),
        })
    }

    fn plan_show_cache_or_load(&self, show_index: usize) -> Option<Show> {
        let paths = self.paths.as_ref().ok()?;
        let name = self.listings.get(show_index)?.name.clone();
        if let Some((_, show)) = self.plan_show_cache.get(&name) {
            return Some(show.clone());
        }
        canticle_store::load_show(&paths.shows_dir(), &name)
            .ok()
            .map(|(_, show)| show)
    }

    fn retarget_outputs(&mut self, from: Option<&str>, to: &str) {
        let Some(from) = from else { return };
        if from == to {
            return;
        }
        for output in self
            .outputs
            .iter_mut()
            .filter(|output| output.source.as_deref() == Some(from))
        {
            output.source = Some(to.to_owned());
            output.slide_index = None;
            output.needs_restore = true;
            output.native_lyrics_blocks.clear();
            output.native_lyrics_index = None;
            output.native_lyrics_previous = None;
            output.native_lyrics_started = None;
        }
    }

    fn present_library_show(&mut self, show_id: &str, position: usize) {
        let Some(index) = self.listing_index_for_show_id(show_id) else {
            return;
        };
        let previous = self.following_output_source().or_else(|| {
            self.selected
                .and_then(|i| self.listings.get(i))
                .map(|listing| listing.id.clone())
        });
        self.retarget_outputs(previous.as_deref(), show_id);
        if self.selected != Some(index) {
            self.edit_mode = false;
            self.select(index);
        }
        self.cue_pad.live_show = Some(show_id.to_owned());
        self.apply_live_command(LiveCommand::Cue(position));
    }

    fn register_cued_verse(
        &mut self,
        book: &str,
        chapter: i64,
        start: i64,
        end: i64,
    ) -> Option<String> {
        let (bible_id, bible) = self.bible.as_ref()?;
        let bible_id = bible_id.clone();
        let budget = self.split_verses.budget();
        let mut show = build_scripture_show_with(bible, book, chapter, start..=end, budget)?;
        show.name = portable_show_name(&show.name);
        show.extra
            .insert(CUE_BIBLE_ID.into(), bible_id.clone().into());
        if let Some(id) = self.matching_scripture_show(&show, &bible_id) {
            return Some(id);
        }
        let paths = self.paths.as_ref().ok()?;
        let id = super::uid();
        canticle_store::register_new_show(paths, &id, &show, Some("scripture")).ok()?;
        self.refresh_listings().ok()?;
        Some(id)
    }

    fn matching_scripture_show(&self, wanted: &Show, bible_id: &str) -> Option<String> {
        let paths = self.paths.as_ref().ok()?;
        for listing in &self.listings {
            let Ok((_, existing)) = canticle_store::load_show(&paths.shows_dir(), &listing.name)
            else {
                continue;
            };
            if scripture_content_matches(&existing, wanted, bible_id) {
                return Some(listing.id.clone());
            }
        }
        None
    }

    /// Present whatever is cued. Snapshots the plan slide the first time.
    pub(super) fn present_cued(&mut self) {
        let Some(cued) = self.cue_pad.cued.clone() else {
            return;
        };
        if matches!(cued, Cued::Verse { .. }) {
            if let Err(why) = self.ready_to_send_scripture() {
                self.cue_pad.message = Some(why);
                return;
            }
        }
        if self.cue_pad.plan_return.is_none() {
            self.cue_pad.plan_return = self.snapshot_plan_return();
        }
        match cued {
            Cued::Song { show_id, position } => self.present_library_show(&show_id, position),
            Cued::Verse {
                book,
                chapter,
                start,
                end,
            } => {
                if let Some(id) = self.register_cued_verse(&book, chapter, start, end) {
                    self.present_library_show(&id, 0);
                } else {
                    self.cue_pad.message = Some("Could not present that verse.".into());
                }
            }
        }
    }

    /// Restore the plan slide saved when unplanned content went live.
    pub(super) fn return_to_plan(&mut self) {
        let Some(saved) = self.cue_pad.plan_return.clone() else {
            return;
        };
        let Some(show_index) = self.listing_index_for_show_id(&saved.show_id) else {
            self.cue_pad.message = Some("The plan song is no longer in the library.".into());
            return;
        };
        self.library_tab = super::LibraryTab::Plans;
        self.selected_plan = Some(saved.plan_id.clone());
        self.projects = self
            .paths
            .as_ref()
            .ok()
            .and_then(|paths| canticle_store::load_projects(paths).ok())
            .or_else(|| self.projects.clone());
        let entry = self
            .projects
            .as_ref()
            .and_then(|projects| projects.projects.get(&saved.plan_id))
            .and_then(|plan| {
                crate::live_restore::match_plan_entry(plan, Some(saved.entry), Some(&saved.show_id))
            })
            .unwrap_or(saved.entry);
        self.present_plan_slide(entry, show_index, saved.position);
        self.restore_plan_clears(&saved);
        self.song_follow.paused = saved.follow_paused;
        self.cue_pad.plan_return = None;
        self.cue_pad.live_show = None;
    }

    fn restore_plan_clears(&mut self, saved: &PlanReturn) {
        if saved.cleared_text {
            self.clear_outputs(super::ClearLayer::Text);
        }
        if saved.cleared_background {
            self.clear_outputs(super::ClearLayer::Background);
        }
        if saved.cleared_effect {
            self.clear_outputs(super::ClearLayer::Effect);
        }
    }

    pub(super) fn show_cue_window(&mut self, ctx: &egui::Context) {
        if !self.cue_pad.open {
            return;
        }
        let mut open = self.cue_pad.open;
        egui::Window::new("Cue")
            .open(&mut open)
            .default_width(360.0)
            .default_height(460.0)
            .frame(
                egui::Frame::window(&ctx.global_style())
                    .fill(theme::DETAIL_BG)
                    .stroke(egui::Stroke::new(1.0, theme::PRIMARY_LIGHTER)),
            )
            .show(ctx, |ui| {
                ui.label(
                    egui::RichText::new(
                        "Find a song or verse. Cueing does not change the screens.",
                    )
                    .color(theme::TEXT_SECONDARY)
                    .size(12.0),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut self.cue_pad.query)
                            .hint_text("Song, number, or John 3:16")
                            .desired_width(ui.available_width() - 64.0),
                    );
                    if ui
                        .add(egui::Button::new("Find").fill(theme::FILL_STRONG))
                        .clicked()
                        || (edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                    {
                        self.cue_from_query();
                    }
                });
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new("SONGS")
                        .size(10.5)
                        .color(theme::TEXT_TERTIARY),
                );
                let query = self.cue_pad.query.clone();
                let hits: Vec<(String, String)> =
                    matching_songs(&query, &self.song_numbers.index, &self.listings)
                        .into_iter()
                        .take(12)
                        .map(|listing| (listing.id.clone(), listing.name.clone()))
                        .collect();
                egui::ScrollArea::vertical()
                    .id_salt("cue_song_hits")
                    .max_height(120.0)
                    .show(ui, |ui| {
                        for (id, name) in hits {
                            let selected = matches!(
                                &self.cue_pad.cued,
                                Some(Cued::Song { show_id, .. }) if show_id == &id
                            );
                            if ui.selectable_label(selected, name).clicked() {
                                self.cue_song(&id, 0);
                            }
                        }
                    });
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new("VERSE")
                        .size(10.5)
                        .color(theme::TEXT_TERTIARY),
                );
                if self.bible.is_some() {
                    let books: Vec<(String, String)> = self
                        .bible
                        .as_ref()
                        .map(|(_, bible)| {
                            bible
                                .books
                                .iter()
                                .map(|book| (book.id.clone(), book.name.clone()))
                                .collect()
                        })
                        .unwrap_or_default();
                    let selected_name = books
                        .iter()
                        .find(|(id, _)| id == &self.cue_pad.scripture_book)
                        .map(|(_, name)| name.as_str())
                        .unwrap_or("Book");
                    egui::ComboBox::from_id_salt("cue_book")
                        .selected_text(selected_name)
                        .show_ui(ui, |ui| {
                            for (id, name) in &books {
                                if ui
                                    .selectable_label(self.cue_pad.scripture_book == *id, name)
                                    .clicked()
                                {
                                    self.cue_pad.scripture_book = id.clone();
                                }
                            }
                        });
                    ui.horizontal(|ui| {
                        ui.label("Chapter");
                        ui.add(
                            egui::DragValue::new(&mut self.cue_pad.scripture_chapter)
                                .range(1..=200),
                        );
                        ui.label("Verses");
                        ui.add(
                            egui::DragValue::new(&mut self.cue_pad.scripture_verse_start)
                                .range(1..=200),
                        );
                        ui.label("to");
                        ui.add(
                            egui::DragValue::new(&mut self.cue_pad.scripture_verse_end)
                                .range(1..=200),
                        );
                    });
                    if ui.button("Cue verse").clicked() {
                        let book = self.cue_pad.scripture_book.clone();
                        self.cue_verse(
                            &book,
                            self.cue_pad.scripture_chapter,
                            self.cue_pad.scripture_verse_start,
                            self.cue_pad.scripture_verse_end,
                        );
                    }
                } else {
                    ui.weak("Import a local Bible to cue a verse.");
                }
                if !self.cue_pad.preview.is_empty() {
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new("CUED").size(10.5).color(theme::ACCENT));
                    let position = match &self.cue_pad.cued {
                        Some(Cued::Song { position, .. }) => *position,
                        _ => 0,
                    };
                    for (i, line) in self.cue_pad.preview.clone().into_iter().enumerate() {
                        let selected = i == position;
                        if ui.selectable_label(selected, line).clicked() {
                            if let Some(Cued::Song { show_id, .. }) = self.cue_pad.cued.clone() {
                                self.cue_song(&show_id, i);
                            }
                        }
                    }
                }
                if let Some(message) = &self.cue_pad.message {
                    ui.colored_label(theme::SYS_ORANGE, message);
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let can_present = self.cue_pad.cued.is_some();
                    if ui
                        .add_enabled(
                            can_present,
                            egui::Button::new("Present")
                                .fill(theme::ACCENT)
                                .stroke(egui::Stroke::NONE),
                        )
                        .clicked()
                    {
                        self.apply_live_command(LiveCommand::PresentCued);
                    }
                    if ui
                        .add_enabled(
                            self.cue_pad.plan_return.is_some(),
                            egui::Button::new("Return to plan"),
                        )
                        .clicked()
                    {
                        self.apply_live_command(LiveCommand::ReturnToPlan);
                    }
                });
            });
        self.cue_pad.open = open;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library_actions::{self, add_show_to_plan, create_plan, create_show};
    use crate::{CanticleApp, LibraryTab, OutputWindow};
    use canticle_model::{Bible, BibleMetadata, Book, Chapter, Verse};
    use canticle_store::DataPaths;

    struct Scratch(std::path::PathBuf);
    impl Scratch {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("canticle-cue-{}", super::super::uid()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn paths(&self) -> DataPaths {
            DataPaths {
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

    fn two_slide_show(paths: &DataPaths, name: &str, first: &str, second: &str) -> String {
        let (id, stored) = create_show(paths, name).unwrap();
        let (_, mut show) = canticle_store::load_show(&paths.shows_dir(), &stored).unwrap();
        let cursor = LayoutCursor::new(&show).unwrap();
        let original = cursor.layout(&show).unwrap().slides[0].clone();
        show.slides.get_mut(&original.id).unwrap().items[0]
            .lines
            .as_mut()
            .unwrap()[0]
            .text[0]
            .value = first.into();
        let mut next = show.slides[&original.id].clone();
        next.items[0].lines.as_mut().unwrap()[0].text[0].value = second.into();
        show.slides.insert("second".into(), next);
        let mut reference = original;
        reference.id = "second".into();
        show.layouts
            .get_mut(&cursor.layout_id)
            .unwrap()
            .slides
            .push(reference);
        canticle_store::save_show(&paths.shows_dir(), &id, &stored, &show).unwrap();
        id
    }

    fn kjv_sample() -> Bible {
        Bible {
            name: "King James Version".into(),
            metadata: BibleMetadata::default(),
            books: vec![Book {
                number: 43,
                name: "John".into(),
                id: "JHN".into(),
                chapters: vec![Chapter {
                    number: 3,
                    verses: vec![
                        Verse {
                            number: 16,
                            text: "For God so loved the world, that he gave his only begotten Son."
                                .into(),
                        },
                        Verse {
                            number: 17,
                            text: "For God sent not his Son into the world to condemn the world."
                                .into(),
                        },
                    ],
                }],
            }],
        }
    }

    fn live_plan() -> (Scratch, CanticleApp, String, String, String) {
        let scratch = Scratch::new();
        let paths = scratch.paths();
        library_actions::initialize(&paths).unwrap();
        let plan_song = two_slide_show(
            &paths,
            "Holy, Holy, Holy",
            "Holy, holy, holy! Lord God Almighty",
            "Early in the morning our song shall rise to Thee",
        );
        let extra = two_slide_show(
            &paths,
            "Amazing Grace",
            "Amazing grace, how sweet the sound",
            "That saved a wretch like me",
        );
        let plan = create_plan(&paths, "Sunday").unwrap();
        add_show_to_plan(&paths, &plan, &plan_song).unwrap();
        let mut app = CanticleApp::with_config(Some(&scratch.0), false);
        app.outputs
            .push(OutputWindow::blank(egui::ViewportId::from_hash_of(
                "cue-output",
            )));
        app.library_tab = LibraryTab::Plans;
        app.selected_plan = Some(plan.clone());
        app.continuous_plan = true;
        app.projects = Some(canticle_store::load_projects(&paths).unwrap());
        let plan_index = app.listing_index_for_show_id(&plan_song).unwrap();
        app.select(plan_index);
        app.assign_output_source(0, Some(plan_index));
        app.present_plan_slide(0, plan_index, 0);
        app.goto_slide(1);
        app.bible = Some(("kjv".into(), kjv_sample()));
        (scratch, app, plan, plan_song, extra)
    }

    fn plan_shows(paths: &DataPaths, plan: &str) -> Vec<String> {
        canticle_store::load_projects(paths)
            .unwrap()
            .projects
            .get(plan)
            .unwrap()
            .shows
            .iter()
            .map(|entry| entry.show_ref.id.clone())
            .collect()
    }

    #[test]
    fn library_search_finds_songs_for_the_cue_pad() {
        let (_scratch, app, _, _, extra) = live_plan();
        let hits = matching_songs("amazing", &app.song_numbers.index, &app.listings);
        assert!(hits.iter().any(|listing| listing.id == extra));
        assert!(
            matching_songs("Holy", &app.song_numbers.index, &app.listings)
                .iter()
                .any(|listing| listing.name.contains("Holy"))
        );
    }

    #[test]
    fn scripture_show_names_drop_windows_filename_colons() {
        assert_eq!(portable_show_name("John 3:16"), "John 3-16");
        assert_eq!(portable_show_name("John 3:16-17"), "John 3-16-17");
        assert!(!portable_show_name("John 3:16").contains(':'));
    }

    #[test]
    fn parse_public_domain_john_reference() {
        let bible = kjv_sample();
        assert_eq!(
            parse_reference(&bible, "John 3:16"),
            Some(("JHN".into(), 3, 16, 16))
        );
        assert_eq!(
            parse_reference(&bible, "John 3:16-17"),
            Some(("JHN".into(), 3, 16, 17))
        );
    }

    #[test]
    fn cueing_a_song_leaves_outputs_auto_advance_and_smart_alone() {
        let (scratch, mut app, plan, plan_song, extra) = live_plan();
        let paths = scratch.paths();
        let before_text = app.outputs[0].text.clone();
        let before_slide = app.outputs[0].slide_index;
        let before_source = app.outputs[0].source.clone();
        let before_selected = app.selected;
        let before_plan = plan_shows(&paths, &plan);
        app.song_follow.enabled = true;
        app.song_follow.paused = false;
        let paused = app.song_follow.paused;

        // Arm a slide timer on the live plan slide, then cue without presenting.
        let listing = app.listings.iter().find(|l| l.id == plan_song).unwrap();
        let (_, mut show) = canticle_store::load_show(&paths.shows_dir(), &listing.name).unwrap();
        let layout_id = show.settings.active_layout.clone();
        show.layouts.get_mut(&layout_id).unwrap().slides[1].next_timer = Some(30.0);
        canticle_store::save_show(&paths.shows_dir(), &plan_song, &listing.name, &show).unwrap();
        app.plan_show_cache.clear();
        let ctx = egui::Context::default();
        let start = std::time::Instant::now();
        app.tick_slide_timers(&ctx, start);

        app.cue_song(&extra, 0);
        assert_eq!(app.outputs[0].text, before_text);
        assert_eq!(app.outputs[0].slide_index, before_slide);
        assert_eq!(app.outputs[0].source, before_source);
        assert_eq!(app.selected, before_selected);
        assert_eq!(app.song_follow.paused, paused);
        assert_eq!(plan_shows(&paths, &plan), before_plan);
        assert!(matches!(app.cue_pad.cued, Some(Cued::Song { .. })));

        app.tick_slide_timers(&ctx, start + std::time::Duration::from_secs(1));
        assert_eq!(
            app.outputs[0].slide_index, before_slide,
            "cueing must not restart or fire auto-advance"
        );
        assert_eq!(app.outputs[0].source.as_deref(), Some(plan_song.as_str()));
    }

    #[test]
    fn present_unplanned_song_then_return_to_the_plan_slide() {
        let (scratch, mut app, plan, plan_song, extra) = live_plan();
        let paths = scratch.paths();
        let before_plan = plan_shows(&paths, &plan);
        assert_eq!(app.outputs[0].slide_index, Some(1));
        app.cue_song(&extra, 0);
        app.apply_live_command(LiveCommand::PresentCued);
        assert_eq!(app.outputs[0].source.as_deref(), Some(extra.as_str()));
        assert!(app.outputs[0].text.contains("Amazing grace"));
        assert_eq!(plan_shows(&paths, &plan), before_plan);
        assert!(app.cue_pad.plan_return.is_some());

        app.apply_live_command(LiveCommand::ReturnToPlan);
        assert_eq!(app.outputs[0].source.as_deref(), Some(plan_song.as_str()));
        assert_eq!(app.outputs[0].slide_index, Some(1));
        assert!(app.outputs[0].text.contains("Early in the morning"));
        assert_eq!(plan_shows(&paths, &plan), before_plan);
        assert!(app.cue_pad.plan_return.is_none());
    }

    fn two_item_plan() -> (Scratch, CanticleApp, String, String, String, String) {
        let (scratch, mut app, plan, plan_song, extra) = live_plan();
        let paths = scratch.paths();
        let next = two_slide_show(
            &paths,
            "Be Thou My Vision",
            "Be Thou my vision, O Lord of my heart",
            "Naught be all else to me, save that Thou art",
        );
        add_show_to_plan(&paths, &plan, &next).unwrap();
        app.refresh_listings().unwrap();
        app.projects = Some(canticle_store::load_projects(&paths).unwrap());
        (scratch, app, plan, plan_song, extra, next)
    }

    #[test]
    fn detour_does_not_auto_advance_or_next_into_the_plan() {
        let (scratch, mut app, _, _, extra, next) = two_item_plan();
        let paths = scratch.paths();
        app.cue_song(&extra, 1);
        app.apply_live_command(LiveCommand::PresentCued);
        assert_eq!(app.outputs[0].source.as_deref(), Some(extra.as_str()));
        let listing = app.listings.iter().find(|l| l.id == extra).unwrap();
        let (_, mut show) = canticle_store::load_show(&paths.shows_dir(), &listing.name).unwrap();
        let layout_id = show.settings.active_layout.clone();
        show.layouts.get_mut(&layout_id).unwrap().slides[1].next_timer = Some(0.01);
        canticle_store::save_show(&paths.shows_dir(), &extra, &listing.name, &show).unwrap();
        app.plan_show_cache.clear();
        let ctx = egui::Context::default();
        let start = std::time::Instant::now();
        app.tick_slide_timers(&ctx, start);
        app.tick_slide_timers(&ctx, start + std::time::Duration::from_millis(50));
        assert_eq!(app.outputs[0].source.as_deref(), Some(extra.as_str()));
        assert_ne!(app.outputs[0].source.as_deref(), Some(next.as_str()));
        app.apply_live_command(LiveCommand::Next);
        assert_eq!(app.outputs[0].source.as_deref(), Some(extra.as_str()));
        assert!(app.cue_pad.plan_return.is_some());
    }

    #[test]
    fn find_with_non_ascii_query_does_not_panic() {
        let (_scratch, mut app, _, _, _) = live_plan();
        app.cue_pad.query = "Señor".into();
        app.cue_from_query();
        assert_eq!(
            parse_reference(&app.bible.as_ref().unwrap().1, "Señor"),
            None
        );
        assert!(parse_reference(&kjv_sample(), "John 3:16").is_some());
    }

    #[test]
    fn return_restores_cleared_plan_slide_even_if_another_item_is_selected() {
        let (_scratch, mut app, _, plan_song, extra) = live_plan();
        app.apply_live_command(LiveCommand::Clear(crate::ClearLayer::Text));
        assert!(app.outputs[0].cleared_text);
        assert!(app.outputs[0].slide_index.is_none());
        let extra_index = app.listing_index_for_show_id(&extra).unwrap();
        app.select(extra_index);
        app.cue_song(&extra, 0);
        app.apply_live_command(LiveCommand::PresentCued);
        assert!(app.cue_pad.plan_return.is_some());
        app.apply_live_command(LiveCommand::ReturnToPlan);
        assert_eq!(app.outputs[0].source.as_deref(), Some(plan_song.as_str()));
        assert!(app.outputs[0].cleared_text);
        assert!(app.outputs[0].text.is_empty());
        assert!(app.outputs[0].slide_index.is_none());
    }

    #[test]
    fn return_rematches_the_plan_entry_after_reorder() {
        let (scratch, mut app, plan, plan_song, extra, next) = two_item_plan();
        let paths = scratch.paths();
        app.cue_song(&extra, 0);
        app.apply_live_command(LiveCommand::PresentCued);
        library_actions::move_plan_item(&paths, &plan, 0, 1).unwrap();
        app.projects = Some(canticle_store::load_projects(&paths).unwrap());
        app.apply_live_command(LiveCommand::ReturnToPlan);
        assert_eq!(app.outputs[0].source.as_deref(), Some(plan_song.as_str()));
        assert_eq!(app.outputs[0].slide_index, Some(1));
        assert_eq!(app.plan_live_entry, Some((plan, 1)));
        let _ = next;
    }

    #[test]
    fn clicking_the_original_plan_slide_ends_the_detour() {
        let (_scratch, mut app, plan, plan_song, extra, next) = two_item_plan();
        app.cue_song(&extra, 0);
        app.apply_live_command(LiveCommand::PresentCued);
        assert!(app.cue_pad.plan_return.is_some());
        let plan_index = app.listing_index_for_show_id(&plan_song).unwrap();
        app.present_plan_slide(0, plan_index, 1);
        assert!(app.cue_pad.plan_return.is_none());
        assert_eq!(app.outputs[0].source.as_deref(), Some(plan_song.as_str()));
        app.apply_live_command(LiveCommand::Next);
        assert_eq!(app.outputs[0].source.as_deref(), Some(next.as_str()));
        assert_eq!(app.plan_live_entry, Some((plan, 1)));
    }

    #[test]
    fn plan_present_retargets_from_the_actual_output_after_reassignment() {
        let (_scratch, mut app, _, plan_song, extra, next) = two_item_plan();
        app.cue_song(&extra, 0);
        app.apply_live_command(LiveCommand::PresentCued);
        let next_index = app.listing_index_for_show_id(&next).unwrap();
        app.assign_output_source(0, Some(next_index));
        assert_eq!(app.outputs[0].source.as_deref(), Some(next.as_str()));
        let plan_index = app.listing_index_for_show_id(&plan_song).unwrap();
        app.present_plan_slide(0, plan_index, 1);
        assert_eq!(app.outputs[0].source.as_deref(), Some(plan_song.as_str()));
        assert_eq!(app.outputs[0].slide_index, Some(1));
    }

    #[test]
    fn presenting_a_verse_uses_the_current_bible_text() {
        let (scratch, mut app, _, _, _) = live_plan();
        app.cue_verse("JHN", 3, 16, 16);
        app.apply_live_command(LiveCommand::PresentCued);
        assert!(app.outputs[0].text.contains("For God so loved the world"));
        app.apply_live_command(LiveCommand::ReturnToPlan);

        let mut other = kjv_sample();
        other.name = "Webster Bible".into();
        other.books[0].chapters[0].verses[0].text =
            "For God so loved the world, that he gave his only-begotten Son, that whosoever believeth in him should not perish, but have everlasting life.".into();
        app.bible = Some(("webster".into(), other));
        app.cue_verse("JHN", 3, 16, 16);
        assert!(app
            .cue_pad
            .preview
            .iter()
            .any(|line| line.contains("whosoever believeth")));
        app.apply_live_command(LiveCommand::PresentCued);
        assert!(app.outputs[0].text.contains("whosoever believeth"));
        let _ = scratch;
    }

    #[test]
    fn cueing_a_verse_does_not_go_live_present_then_return() {
        let (scratch, mut app, plan, plan_song, _) = live_plan();
        let paths = scratch.paths();
        let before_plan = plan_shows(&paths, &plan);
        let before_text = app.outputs[0].text.clone();
        app.cue_verse("JHN", 3, 16, 16);
        assert_eq!(app.outputs[0].text, before_text);
        assert_eq!(plan_shows(&paths, &plan), before_plan);
        assert!(app
            .cue_pad
            .preview
            .iter()
            .any(|line| line.contains("For God so loved the world")));

        app.apply_live_command(LiveCommand::PresentCued);
        assert!(app.outputs[0].text.contains("For God so loved the world"));
        assert_eq!(plan_shows(&paths, &plan), before_plan);
        let verse_id = app.outputs[0].source.clone().unwrap();
        let listing = app
            .listings
            .iter()
            .find(|listing| listing.id == verse_id)
            .unwrap();
        assert!(
            !listing
                .name
                .contains([':', '<', '>', '"', '|', '?', '*', '/', '\\']),
            "cued verse show name {:?} is not a portable filename",
            listing.name
        );

        app.apply_live_command(LiveCommand::ReturnToPlan);
        assert_eq!(app.outputs[0].source.as_deref(), Some(plan_song.as_str()));
        assert_eq!(app.outputs[0].slide_index, Some(1));
        assert_eq!(plan_shows(&paths, &plan), before_plan);
    }
}

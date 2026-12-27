//! Cue an unplanned song or verse during a service, present it, then return to the
//! plan slide that was live. Cueing only fills this pad: outputs, auto-advance and
//! Smart following stay on the plan until Present.

use super::{
    library_search::LibrarySearch, live_commands::LiveCommand, slide_preview_text, theme,
    CanticleApp,
};
use canticle_model::{build_scripture_show, Bible, LayoutCursor, Show};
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
}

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

fn split_book_and_ref<'a>(bible: &Bible, query: &'a str) -> Option<(String, &'a str)> {
    let mut best: Option<(&str, usize)> = None;
    for book in &bible.books {
        for name in [book.name.as_str(), book.id.as_str()] {
            if query.len() >= name.len()
                && query[..name.len()].eq_ignore_ascii_case(name)
                && query[name.len()..]
                    .chars()
                    .next()
                    .is_none_or(|c| c.is_whitespace() || c.is_ascii_digit())
            {
                let len = name.len();
                if best.is_none_or(|(_, best_len)| len > best_len) {
                    best = Some((name, len));
                }
            }
        }
    }
    let (_, len) = best?;
    Some((query[..len].to_string(), query[len..].trim()))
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
        let Some((_, bible)) = &self.bible else {
            self.cue_pad.message = Some("No Bible is loaded.".into());
            return;
        };
        let start = start.min(end);
        let end = start.max(end);
        let Some(show) = build_scripture_show(bible, book, chapter, start..=end) else {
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

    fn snapshot_plan_return(&self) -> Option<PlanReturn> {
        let plan_id = self
            .continuous_plan_id()
            .or_else(|| self.selected_plan.clone())?;
        let (live_plan, entry) = self.plan_live_entry.clone()?;
        if live_plan != plan_id {
            return None;
        }
        let show_id = self.plan_live_show.clone()?;
        let position = self
            .outputs
            .iter()
            .find(|output| output.source.as_deref() == Some(show_id.as_str()))
            .and_then(|output| output.slide_index)
            .or_else(|| {
                self.selected
                    .and_then(|i| self.listings.get(i))
                    .filter(|listing| listing.id == show_id)
                    .and_then(|_| self.current_cursor.as_ref().map(|cursor| cursor.index))
            })?;
        Some(PlanReturn {
            plan_id,
            entry,
            show_id,
            position,
            follow_paused: self.song_follow.paused,
        })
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
        let previous = self
            .cue_pad
            .live_show
            .clone()
            .or_else(|| self.plan_live_show.clone())
            .or_else(|| {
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
        let (_, bible) = self.bible.as_ref()?;
        let show = build_scripture_show(bible, book, chapter, start..=end)?;
        if let Some(listing) = self
            .listings
            .iter()
            .find(|listing| listing.name == show.name)
        {
            return Some(listing.id.clone());
        }
        let paths = self.paths.as_ref().ok()?;
        let id = super::uid();
        canticle_store::register_new_show(paths, &id, &show, Some("scripture")).ok()?;
        self.refresh_listings().ok()?;
        Some(id)
    }

    /// Present whatever is cued. Snapshots the plan slide the first time.
    pub(super) fn present_cued(&mut self) {
        let Some(cued) = self.cue_pad.cued.clone() else {
            return;
        };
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
        self.present_plan_slide(saved.entry, show_index, saved.position);
        self.song_follow.paused = saved.follow_paused;
        self.cue_pad.plan_return = None;
        self.cue_pad.live_show = None;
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

        app.apply_live_command(LiveCommand::ReturnToPlan);
        assert_eq!(app.outputs[0].source.as_deref(), Some(plan_song.as_str()));
        assert_eq!(app.outputs[0].slide_index, Some(1));
        assert_eq!(plan_shows(&paths, &plan), before_plan);
    }
}

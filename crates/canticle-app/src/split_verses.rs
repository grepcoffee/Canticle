//! "Split long verses": the volunteer's switch, and stepping through the parts of a verse
//! that went live without becoming a show (speech, AI match, suggestion queue, online).

use std::path::Path;

use canticle_compositor::transition_paint::SlideSnapshot;
use canticle_model::verse_split::VERSE_PART_BUDGET;
use canticle_model::Item;
use serde::{Deserialize, Serialize};

use super::CanticleApp;

pub(super) const FILE: &str = "proworship-scripture.json";

const LABEL: &str = "Split long verses";

#[derive(Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Prefs {
    split_long_verses: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            split_long_verses: true,
        }
    }
}

/// One part of a live verse, ready to put back on a screen.
pub(super) struct Page {
    /// The output's text for this part, which is also how we know it is still showing.
    pub text: String,
    pub items: Vec<Item>,
}

#[derive(Default)]
pub(super) struct SplitVerses {
    prefs: Prefs,
    error: Option<String>,
    /// The parts of the last verse presented live, and the one on screen.
    live: Option<(Vec<Page>, usize)>,
}

impl SplitVerses {
    pub(super) fn load(config_dir: Option<&Path>) -> Self {
        let (prefs, error) = config_dir
            .map(|dir| canticle_store::load_with_backup::<Prefs>(&dir.join(FILE)))
            .unwrap_or_default();
        Self {
            prefs: prefs.unwrap_or_default(),
            error,
            live: None,
        }
    }

    pub(super) fn on(&self) -> bool {
        self.prefs.split_long_verses
    }

    /// The most characters a verse slide holds, or `None` to keep verses whole.
    pub(super) fn budget(&self) -> Option<usize> {
        self.on().then_some(VERSE_PART_BUDGET)
    }

    pub(super) fn set_on(&mut self, on: bool, config_dir: Option<&Path>) {
        self.prefs.split_long_verses = on;
        self.error = config_dir.and_then(|dir| {
            canticle_store::save_prefs(&dir.join(FILE), &self.prefs)
                .err()
                .map(|e| format!("Could not save this setting: {e}"))
        });
    }

    pub(super) fn set_live(&mut self, pages: Vec<Page>) {
        self.live = Some((pages, 0));
    }
}

impl CanticleApp {
    pub(super) fn set_split_long_verses(&mut self, on: bool) {
        let dir = self.paths.as_ref().ok().map(|p| p.config_dir.clone());
        self.split_verses.set_on(on, dir.as_deref());
    }

    /// The switch beside the Scripture browser.
    pub(super) fn split_verses_checkbox(&mut self, ui: &mut egui::Ui) {
        let mut on = self.split_verses.on();
        if ui
            .checkbox(&mut on, LABEL)
            .on_hover_text("A long verse becomes several slides, marked 1/2, 2/2.")
            .changed()
        {
            self.set_split_long_verses(on);
        }
        if let Some(error) = &self.split_verses.error {
            ui.colored_label(crate::theme::SYS_RED, error);
        }
    }

    /// Settings › Bible.
    pub(super) fn split_verses_settings(&mut self, ui: &mut egui::Ui) {
        use super::settings_window::{footnote, group, heading};
        heading(ui, "Verse slides");
        let mut on = self.split_verses.on();
        group(ui, |f| {
            f.toggle(LABEL, &mut on);
        });
        if on != self.split_verses.on() {
            self.set_split_long_verses(on);
        }
        footnote(ui, "A long verse becomes several slides, marked 1/2, 2/2, so people at the back can read it. Shows you already saved stay as they are.");
        if let Some(error) = &self.split_verses.error {
            ui.colored_label(crate::theme::SYS_RED, error);
        }
    }

    /// What a split verse on screen does with Previous (-1) or Next (1): `Some(true)` steps
    /// to another part, `Some(false)` is the end of the verse, where nothing may move behind
    /// it. `None` leaves the keys to the show: no split verse is up, or a screen is still
    /// following the selected show, so moving it would be seen.
    pub(super) fn verse_step(&self, delta: isize) -> Option<bool> {
        let can = self
            .online_part_step(delta)
            .or_else(|| self.local_part_step(delta))?;
        let selected = self.selected.and_then(|i| self.listings.get(i));
        let followed = selected.is_some_and(|show| {
            self.outputs
                .iter()
                .any(|o| o.source.as_deref() == Some(show.id.as_str()))
        });
        (can || !followed).then_some(can)
    }

    fn local_part_step(&self, delta: isize) -> Option<bool> {
        let (pages, index) = self.split_verses.live.as_ref()?;
        let shown = &pages.get(*index)?.text;
        let on_screen = self
            .outputs
            .iter()
            .any(|o| o.source.is_none() && !o.cleared_text && o.text == *shown);
        let can = index
            .checked_add_signed(delta)
            .is_some_and(|n| n < pages.len());
        (pages.len() > 1 && on_screen).then_some(can)
    }

    /// Whether an on-screen Previous or Next button should answer. `otherwise` is what the
    /// show alone would say.
    pub(super) fn transport_enabled(&self, delta: isize, otherwise: bool) -> bool {
        self.verse_step(delta).unwrap_or(otherwise)
    }

    /// Moves the live split verse one part, once [`Self::verse_step`] has said there is one.
    pub(super) fn step_verse_part(&mut self, delta: isize) {
        if self.online_part_step(delta) == Some(true) {
            self.step_online_session(delta);
            return;
        }
        let Some((pages, index)) = &mut self.split_verses.live else {
            return;
        };
        let Some(next) = index.checked_add_signed(delta).filter(|n| *n < pages.len()) else {
            return;
        };
        for output in &mut self.outputs {
            if output.source.is_none() && !output.cleared_text && output.text == pages[*index].text
            {
                output.text.clone_from(&pages[next].text);
                output.slide_items.clone_from(&pages[next].items);
                output.transition = None;
            }
        }
        *index = next;
        self.note_manual_live();
    }

    /// What Next does to a live split verse, for the preview. `None` leaves Next to the
    /// show, `Some(None)` is the last part, where Next holds.
    pub(super) fn verse_next(&self) -> Option<Option<SlideSnapshot>> {
        if !self.verse_step(1)? {
            return Some(None);
        }
        // The same choice of passage or local verse as `step_verse_part`.
        let (shown, text, items) = if self.online_part_step(1) == Some(true) {
            let (text, items) = self.online_part(1)?;
            (self.online_part(0)?.0, text, items)
        } else {
            let (pages, index) = self.split_verses.live.as_ref()?;
            let next = pages.get(index + 1)?;
            let shown = pages.get(*index)?.text.clone();
            (shown, next.text.clone(), next.items.clone())
        };
        let showing =
            |o: &&super::OutputWindow| o.source.is_none() && !o.cleared_text && o.text == shown;
        // The previewed screen when it shows the verse, else the first that does.
        let output = self
            .preview_output_index()
            .and_then(|i| self.outputs.get(i))
            .filter(showing)
            .or_else(|| self.outputs.iter().find(showing));
        Some(Some(SlideSnapshot {
            text,
            items,
            // Stepping leaves the background as it is.
            background_path: output.and_then(|o| o.background_path.clone()),
            overlay_text_items: Vec::new(),
            overlay_box_items: Vec::new(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::super::live_commands::LiveCommand;
    use super::super::CanticleApp;
    use super::super::ClearLayer;
    use super::*;
    use canticle_model::{Bible, BibleMetadata, Book, Chapter, Verse};

    const FIRST: &str = "Then were the king's scribes called at that time in the third month, on the three and twentieth day thereof; and it was written according to all that Mordecai commanded";
    const SECOND: &str = "unto the Jews, and to the lieutenants, and the deputies and rulers of the provinces which are from India unto Ethiopia, an hundred twenty and seven provinces.";

    fn long_verse() -> String {
        format!("{FIRST}. {SECOND}")
    }

    fn app() -> (CanticleApp, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "canticle-split-{}-{}",
            std::process::id(),
            super::super::uid()
        ));
        let mut app = CanticleApp::with_config(Some(&dir), false);
        let bible = Bible {
            name: "Test Bible".into(),
            metadata: BibleMetadata::default(),
            books: vec![Book {
                id: "EST".into(),
                number: 17,
                name: "Esther".into(),
                chapters: vec![Chapter {
                    number: 8,
                    verses: vec![Verse {
                        number: 9,
                        text: long_verse(),
                    }],
                }],
            }],
        };
        app.bible = Some(("test-bible".into(), bible));
        app.outputs.push(super::super::OutputWindow::blank(
            egui::ViewportId::from_hash_of("split"),
        ));
        (app, dir)
    }

    fn spoken() -> canticle_ai::scripture::ScriptureMatch {
        canticle_ai::scripture::ScriptureMatch {
            book_id: "EST".into(),
            chapter: 8,
            verse_start: 9,
            verse_end: 9,
            reference: "Esther 8:9".into(),
            confidence: 98,
            kind: canticle_ai::scripture::MatchKind::Reference,
        }
    }

    fn live(app: &CanticleApp) -> &str {
        &app.outputs[0].text
    }

    #[test]
    fn on_unless_the_volunteer_turns_it_off_and_the_choice_is_kept() {
        let (mut app, dir) = app();
        assert!(app.split_verses.on());
        std::fs::create_dir_all(&dir).unwrap();
        app.split_verses.set_on(false, Some(&dir));
        assert!(!app.split_verses.on());
        assert!(!SplitVerses::load(Some(&dir)).on());
        assert!(dir.join(FILE).exists());
    }

    #[test]
    fn a_spoken_long_verse_steps_through_its_parts() {
        let (mut app, _dir) = app();
        app.present_scripture(&spoken());
        let first = format!("{FIRST}.\nEsther 8:9 (1/2)");
        let second = format!("{SECOND}\nEsther 8:9 (2/2)");
        assert_eq!(live(&app), first);
        assert_eq!(app.outputs[0].slide_items.len(), 2);

        app.apply_live_command(LiveCommand::Next);
        assert_eq!(live(&app), second);
        let shown = &app.outputs[0].slide_items[1].lines.as_ref().unwrap()[0].text[0].value;
        assert_eq!(shown, "Esther 8:9 (2/2)");

        app.apply_live_command(LiveCommand::Previous);
        assert_eq!(live(&app), first);
    }

    #[test]
    fn next_does_not_bring_back_a_cleared_verse() {
        let (mut app, _dir) = app();
        app.present_scripture(&spoken());
        app.apply_live_command(LiveCommand::Clear(ClearLayer::Text));
        app.apply_live_command(LiveCommand::Next);
        assert_eq!(live(&app), "");
    }

    #[test]
    fn with_splitting_off_the_spoken_verse_is_whole() {
        let (mut app, _dir) = app();
        app.split_verses.set_on(false, None);
        app.present_scripture(&spoken());
        assert_eq!(live(&app), format!("{}\nEsther 8:9", long_verse()));
    }

    #[test]
    fn inserting_and_quick_lookup_make_one_slide_per_part() {
        for (on, slides) in [(true, 2), (false, 1)] {
            let (mut app, _dir) = app();
            app.split_verses.set_on(on, None);
            app.scripture_book = "EST".into();
            app.scripture_chapter = 8;
            app.scripture_verse_start = 9;
            app.scripture_verse_end = 9;
            let message = app.insert_scripture_show();
            assert!(message.contains(&format!("({slides} slides)")), "{message}");
            // Windows refuses `:` in a filename, so the saved show must not carry one.
            assert!(message.starts_with("Added Esther 8-9 "), "{message}");
            app.cue_verse("EST", 8, 9, 9);
            assert_eq!(app.cue_pad.preview.len(), slides);
        }
    }

    fn online_passage() -> super::super::youversion::LoadedPassage {
        super::super::youversion::LoadedPassage {
            bible_id: 1,
            passage_id: "EST.8.9".into(),
            bible_label: "KJV".into(),
            reference: "Esther 8:9".into(),
            text: long_verse(),
            attribution: Some("Public domain".into()),
        }
    }

    /// Present, clear, present again: the new slide must step like the first one did, and
    /// the show hidden behind it must stay put.
    fn clear_then_present_steps(present: impl Fn(&mut CanticleApp)) {
        for clear in [
            LiveCommand::Clear(ClearLayer::Text),
            LiveCommand::Clear(ClearLayer::All),
            LiveCommand::ClearAll,
        ] {
            let (mut app, _dir) = app();
            select_two_slide_show(&mut app);
            present(&mut app);
            app.apply_live_command(clear);
            present(&mut app);
            assert!(live(&app).ends_with("(1/2)"), "{}", live(&app));
            app.apply_live_command(LiveCommand::Next);
            assert!(live(&app).ends_with("(2/2)"), "{clear:?}: {}", live(&app));
            app.apply_live_command(LiveCommand::Previous);
            assert!(live(&app).ends_with("(1/2)"), "{clear:?}: {}", live(&app));
            assert_eq!(cursor(&app), 0, "{clear:?}");
            assert!(!app.outputs[0].cleared_text, "{clear:?}");
        }
    }

    #[test]
    fn a_verse_presented_after_clear_steps_with_next_and_previous() {
        clear_then_present_steps(|app| {
            app.present_scripture(&spoken());
        });
    }

    #[test]
    fn a_passage_presented_after_clear_steps_with_next_and_previous() {
        clear_then_present_steps(|app| app.present_online(online_passage()));
    }

    #[test]
    fn a_local_verse_does_not_keep_the_online_passages_attribution() {
        let (mut app, _dir) = app();
        app.present_online(online_passage());
        app.present_scripture(&spoken());
        assert!(app.outputs[0].copyright_text_items.is_empty());
        assert!(!app.online_session_live());
    }

    #[test]
    fn a_long_online_passage_steps_with_next_and_previous() {
        let (mut app, _dir) = app();
        app.present_online(super::super::youversion::LoadedPassage {
            bible_id: 1,
            passage_id: "EST.8.9".into(),
            bible_label: "KJV".into(),
            reference: "Esther 8:9".into(),
            text: long_verse(),
            attribution: Some("Public domain".into()),
        });
        let first = format!("{FIRST}.\nEsther 8:9 (KJV) (1/2)");
        assert_eq!(live(&app), first);
        app.apply_live_command(LiveCommand::Next);
        assert_eq!(live(&app), format!("{SECOND}\nEsther 8:9 (KJV) (2/2)"));
        app.apply_live_command(LiveCommand::Previous);
        assert_eq!(live(&app), first);
    }

    #[test]
    fn stepping_a_passage_leaves_a_screen_with_other_content_alone() {
        let (mut app, _dir) = app();
        app.outputs.push(super::super::OutputWindow::blank(
            egui::ViewportId::from_hash_of("split-second"),
        ));
        select_two_slide_show(&mut app);
        app.present_online(super::super::youversion::LoadedPassage {
            bible_id: 1,
            passage_id: "EST.8.9".into(),
            bible_label: "KJV".into(),
            reference: "Esther 8:9".into(),
            text: long_verse(),
            attribution: Some("Public domain".into()),
        });
        app.assign_output_source(1, app.selected);
        let first = format!("{FIRST}.\nEsther 8:9 (KJV) (1/2)");
        let second = format!("{SECOND}\nEsther 8:9 (KJV) (2/2)");
        assert_eq!(live(&app), first);
        let other = |app: &CanticleApp| {
            let o = &app.outputs[1];
            (
                o.source.clone(),
                o.slide_index,
                o.text.clone(),
                o.copyright_text_items.len(),
            )
        };
        let before = other(&app);
        assert!(before.0.is_some());

        // The keys, the remote and the iPad all arrive as these commands.
        app.apply_live_command(LiveCommand::Next);
        assert_eq!(live(&app), second);
        assert_eq!(other(&app), before);
        app.apply_live_command(LiveCommand::Previous);
        assert_eq!(live(&app), first);
        assert_eq!(other(&app), before);

        // The arrows beside Present call this directly.
        app.step_online_session(1);
        assert_eq!(live(&app), second);
        assert_eq!(other(&app), before);
        app.step_online_session(-1);
        assert_eq!(live(&app), first);
        assert_eq!(other(&app), before);
    }

    fn select_two_slide_show(app: &mut CanticleApp) {
        let paths = app.paths.as_ref().unwrap().clone();
        crate::library_actions::initialize(&paths).unwrap();
        let (id, name) = crate::library_actions::create_show(&paths, "Worship").unwrap();
        two_slides(&paths, &id, &name);
        app.refresh_listings().unwrap();
        app.select(app.listing_index_for_show_id(&id).unwrap());
        app.assign_output_source(0, app.selected);
    }

    fn two_slides(paths: &canticle_store::DataPaths, id: &str, name: &str) {
        let (_, mut show) = canticle_store::load_show(&paths.shows_dir(), name).unwrap();
        let cursor = canticle_model::LayoutCursor::new(&show).unwrap();
        let mut second = cursor.layout(&show).unwrap().slides[0].clone();
        let slide = show.slides[&second.id].clone();
        second.id = "second".into();
        show.slides.insert("second".into(), slide);
        show.layouts
            .get_mut(&cursor.layout_id)
            .unwrap()
            .slides
            .push(second);
        canticle_store::save_show(&paths.shows_dir(), id, name, &show).unwrap();
    }

    fn cursor(app: &CanticleApp) -> usize {
        app.current_cursor.as_ref().unwrap().index
    }

    #[test]
    fn the_ends_of_a_live_split_verse_move_nothing_hidden() {
        for (start, command, part) in [
            (0, LiveCommand::Next, "(2/2)"),
            (1, LiveCommand::Previous, "(1/2)"),
        ] {
            let (mut app, _dir) = app();
            select_two_slide_show(&mut app);
            app.goto_slide(start);
            app.present_scripture(&spoken());
            for _ in 0..3 {
                app.apply_live_command(command);
            }
            assert!(live(&app).ends_with(part), "{}", live(&app));
            assert_eq!(cursor(&app), start, "{command:?}");
        }
    }

    #[test]
    fn the_last_part_does_not_advance_a_continuous_plan_behind_the_verse() {
        let (mut app, _dir) = app();
        let paths = app.paths.as_ref().unwrap().clone();
        crate::library_actions::initialize(&paths).unwrap();
        let plan = crate::library_actions::create_plan(&paths, "Sunday").unwrap();
        let ids: Vec<_> = ["First song", "Second song"]
            .into_iter()
            .map(|title| {
                let (id, name) = crate::library_actions::create_show(&paths, title).unwrap();
                two_slides(&paths, &id, &name);
                crate::library_actions::add_show_to_plan(&paths, &plan, &id).unwrap();
                id
            })
            .collect();
        app.refresh_listings().unwrap();
        app.library_tab = crate::LibraryTab::Plans;
        app.selected_plan = Some(plan.clone());
        app.continuous_plan = true;
        app.projects = Some(canticle_store::load_projects(&paths).unwrap());
        let first = app.listing_index_for_show_id(&ids[0]).unwrap();
        app.select(first);
        app.assign_output_source(0, Some(first));
        app.present_plan_slide(0, first, 0);
        app.goto_slide(1);
        app.present_scripture(&spoken());
        app.apply_live_command(LiveCommand::Next);
        app.apply_live_command(LiveCommand::Next);
        assert_eq!(app.selected, Some(first));
        assert_eq!(app.plan_live_entry, Some((plan, 0)));
        assert_eq!(cursor(&app), 1);
    }

    #[test]
    fn a_one_slide_spoken_verse_leaves_next_as_it_was() {
        let (mut app, _dir) = app();
        select_two_slide_show(&mut app);
        app.split_verses.set_on(false, None);
        app.present_scripture(&spoken());
        app.apply_live_command(LiveCommand::Next);
        assert_eq!(cursor(&app), 1);
    }

    #[test]
    fn on_screen_buttons_answer_when_the_verse_has_a_part_that_way() {
        let (mut app, _dir) = app();
        // No show is selected, so the show alone would leave both buttons off.
        app.present_scripture(&spoken());
        assert!(app.transport_enabled(1, false));
        assert!(!app.transport_enabled(-1, false));
        app.apply_live_command(LiveCommand::Next);
        assert!(app.transport_enabled(-1, false));
        assert!(!app.transport_enabled(1, true), "nothing left to step to");
        app.apply_live_command(LiveCommand::Clear(ClearLayer::Text));
        assert!(app.transport_enabled(1, true));
        assert!(!app.transport_enabled(-1, false));
    }

    #[test]
    fn on_screen_buttons_answer_for_a_split_online_passage() {
        let (mut app, _dir) = app();
        app.present_online(super::super::youversion::LoadedPassage {
            bible_id: 1,
            passage_id: "EST.8.9".into(),
            bible_label: "KJV".into(),
            reference: "Esther 8:9".into(),
            text: long_verse(),
            attribution: Some("Public domain".into()),
        });
        assert!(app.transport_enabled(1, false));
        assert!(!app.transport_enabled(-1, true));
    }

    /// Smart shows scripture by itself and has already done so, so a hand-made change
    /// must hold it.
    fn smart_on_automatic(app: &mut CanticleApp) {
        app.smart.engine.settings.scripture = crate::smart::Confidence::High;
        app.smart.engine.settings.scripture_live = crate::smart::ScriptureLive::Automatic;
        app.smart.engine.note_confirmed_live();
    }

    fn another_match() -> canticle_ai::scripture::ScriptureMatch {
        canticle_ai::scripture::ScriptureMatch {
            reference: "John 3:16".into(),
            ..spoken()
        }
    }

    fn held(app: &CanticleApp) -> bool {
        !app.smart
            .engine
            .should_auto_present(&another_match(), std::time::Instant::now())
    }

    #[test]
    fn a_manual_step_gets_the_same_safeguards_as_any_manual_change() {
        type Step = fn(&mut CanticleApp);
        let next: Step = |app| app.apply_live_command(LiveCommand::Next);
        let previous: Step = |app| app.apply_live_command(LiveCommand::Previous);
        let remote: Step = |app| {
            app.apply_remote_command(canticle_remote_server::RemoteCommand {
                action: canticle_remote_server::RemoteAction::Next,
                item_scope: None,
            })
        };
        let arrow_next: Step = |app| app.step_online_session(1);
        let arrow_previous: Step = |app| app.step_online_session(-1);
        let local: fn(&mut CanticleApp) = |app| {
            app.present_scripture(&spoken());
        };
        let online: fn(&mut CanticleApp) = |app| app.present_online(online_passage());

        for (name, present, setup, step) in [
            ("local next", local, None, next),
            ("local previous", local, Some(next), previous),
            ("local remote", local, None, remote),
            ("online next", online, None, next),
            ("online previous", online, Some(next), previous),
            ("online remote", online, None, remote),
            ("online arrow next", online, None, arrow_next),
            (
                "online arrow previous",
                online,
                Some(arrow_next),
                arrow_previous,
            ),
        ] {
            let (mut app, _dir) = app();
            present(&mut app);
            if let Some(setup) = setup {
                setup(&mut app);
            }
            smart_on_automatic(&mut app);
            app.ai_chat.set_found_for_test(crate::ai_chat::LlmMatch {
                kind: "scripture".into(),
                content: "John 3:16".into(),
                confidence: 98,
            });
            app.offer_pending_scripture(&another_match());
            let before = live(&app).to_owned();
            assert!(!held(&app), "{name}");

            step(&mut app);
            assert_ne!(live(&app), before, "{name}");
            assert!(held(&app), "{name}: no manual hold");
            assert!(app.smart.pending.is_none(), "{name}: card left up");
            assert!(app.llm_poll().is_none(), "{name}: detection left active");
        }
    }

    #[test]
    fn a_step_that_moves_nothing_does_not_hold_smart() {
        for present in [
            (|app| {
                app.present_scripture(&spoken());
            }) as fn(&mut CanticleApp),
            |app| app.present_online(online_passage()),
        ] {
            let (mut app, _dir) = app();
            present(&mut app);
            smart_on_automatic(&mut app);
            app.apply_live_command(LiveCommand::Previous);
            app.step_online_session(-1);
            assert!(!held(&app));
        }
    }

    fn preview_text(app: &mut CanticleApp) -> Option<String> {
        match app.next_preview() {
            crate::next_slide::NextPreview::Slide { snapshot, .. } => Some(snapshot.text),
            crate::next_slide::NextPreview::End => None,
            other => panic!("unexpected preview {other:?}"),
        }
    }

    #[test]
    fn the_next_preview_shows_what_next_will_put_on_screen() {
        for present in [
            (|app| {
                app.present_scripture(&spoken());
            }) as fn(&mut CanticleApp),
            |app| app.present_online(online_passage()),
        ] {
            let (mut app, _dir) = app();
            select_two_slide_show(&mut app);
            present(&mut app);

            let previewed = preview_text(&mut app).expect("part two is next");
            assert!(previewed.ends_with("(2/2)"), "{previewed}");
            // No song card or plan row is next while Next steps the verse.
            assert!(app.next_present_target().is_none());
            let items = match app.next_preview() {
                crate::next_slide::NextPreview::Slide { snapshot, .. } => snapshot.items,
                other => panic!("unexpected preview {other:?}"),
            };

            app.apply_live_command(LiveCommand::Next);
            assert_eq!(live(&app), previewed);
            assert_eq!(app.outputs[0].slide_items, items);

            // Next holds on the last part, so nothing is coming.
            assert_eq!(preview_text(&mut app), None);
            assert!(app.next_present_target().is_none());
        }
    }

    #[test]
    fn the_next_preview_returns_to_the_show_once_the_verse_is_gone() {
        let (mut app, _dir) = app();
        select_two_slide_show(&mut app);
        app.present_scripture(&spoken());
        app.apply_live_command(LiveCommand::Clear(ClearLayer::Text));
        assert!(app.next_present_target().is_some());
        assert!(!preview_text(&mut app).unwrap().contains("(2/2)"));
    }
}

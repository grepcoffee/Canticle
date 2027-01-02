//! "Split long verses": the volunteer's switch, and stepping through the parts of a verse
//! that went live without becoming a show (speech, AI match, suggestion queue, online).

use std::path::Path;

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

    /// Next or Previous within a split verse that is live. False when there is no further
    /// part that way, or the verse is no longer on screen, so the key does what it always did.
    pub(super) fn step_verse_part(&mut self, delta: isize) -> bool {
        if self.step_online_part(delta) {
            return true;
        }
        let Some((pages, index)) = &mut self.split_verses.live else {
            return false;
        };
        let Some(next) = index.checked_add_signed(delta).filter(|n| *n < pages.len()) else {
            return false;
        };
        let mut stepped = false;
        for output in &mut self.outputs {
            if output.source.is_none() && !output.cleared_text && output.text == pages[*index].text
            {
                output.text.clone_from(&pages[next].text);
                output.slide_items.clone_from(&pages[next].items);
                output.transition = None;
                stepped = true;
            }
        }
        if stepped {
            *index = next;
        }
        stepped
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
            app.cue_verse("EST", 8, 9, 9);
            assert_eq!(app.cue_pad.preview.len(), slides);
        }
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
}

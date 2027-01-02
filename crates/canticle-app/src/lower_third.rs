//! Lower thirds for livestreams. Canticle serves a transparent web page with the live
//! slide's words as a lower-third band (`canticle_remote_server::lower_third`), for OBS
//! or vMix to add as a Browser Source, so a stream gets the lyrics or scripture without a
//! capture card.
//!
//! The feed follows the same output as the lyrics feeds (the first configured screen)
//! and takes its raw words, before that screen's Look, so its own line limit and style
//! apply. Settings live in `proworship-lower-third.json`.

use super::settings_window::{footnote, group, heading};
use super::{theme, CanticleApp};
use canticle_model::{Item, ItemType, SCRIPTURE_REFERENCE_KEY};
use canticle_remote_server::lower_third::{
    self as feed, LowerThirdFeed, LowerThirdFrame, LowerThirdLook, LowerThirdPosition,
    LOWER_THIRD_PATH, LOWER_THIRD_PORT,
};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const SETTINGS_FILE: &str = "proworship-lower-third.json";
/// Marks the reference text box a theme adds to scripture slides (`themes::presets`).
const THEME_REFERENCE_KEY: &str = "proworshipThemeReference";
const FONT_SIZES: std::ops::RangeInclusive<u32> = 24..=120;
const MAX_LINES: std::ops::RangeInclusive<u32> = 1..=4;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Settings {
    pub(super) enabled: bool,
    /// The link token in the Browser Source URL; a new one stops old links.
    pub(super) token: String,
    pub(super) look: LowerThirdLook,
    pub(super) position: LowerThirdPosition,
    /// Pixels on a 1080-pixel-high frame.
    pub(super) font_size: u32,
    pub(super) max_lines: u32,
    pub(super) show_reference: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            token: String::new(),
            look: LowerThirdLook::Band,
            position: LowerThirdPosition::Bottom,
            font_size: 48,
            max_lines: 2,
            show_reference: true,
        }
    }
}

impl Settings {
    /// Brings hand-edited or older values back into range.
    fn normalized(mut self) -> Self {
        self.font_size = self.font_size.clamp(*FONT_SIZES.start(), *FONT_SIZES.end());
        self.max_lines = self.max_lines.clamp(*MAX_LINES.start(), *MAX_LINES.end());
        self
    }
}

/// The live slide's words and scripture reference, before formatting.
#[derive(Debug, Default, PartialEq)]
pub(super) struct SlideWords {
    pub(super) body: String,
    pub(super) reference: Option<String>,
}

fn is_text(item: &Item) -> bool {
    matches!(item.item_type, None | Some(ItemType::Text))
}

fn item_text(item: &Item) -> String {
    item.lines
        .iter()
        .flatten()
        .map(|line| {
            line.text
                .iter()
                .map(|run| run.value.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The words of a slide (its text boxes, or its plain `text` when it has none) and its
/// scripture reference: stored on the verse's text box, or the reference box a theme
/// added (which is left out of the words).
pub(super) fn slide_words(text: &str, items: &[Item]) -> SlideWords {
    let tagged = items
        .iter()
        .find_map(|item| item.extra.get(SCRIPTURE_REFERENCE_KEY)?.as_str())
        .map(str::to_owned);
    let mut theme_reference = None;
    let mut body = Vec::new();
    for item in items.iter().filter(|item| is_text(item)) {
        let words = item_text(item);
        if item.extra.contains_key(THEME_REFERENCE_KEY) {
            theme_reference.get_or_insert(words);
        } else if !words.trim().is_empty() {
            body.push(words);
        }
    }
    let body = if items.is_empty() {
        text.to_owned()
    } else {
        body.join("\n")
    };
    let reference = tagged
        .or(theme_reference)
        .map(|r| r.trim().to_owned())
        .filter(|r| !r.is_empty());
    SlideWords { body, reference }
}

/// Splits `body` into at most `max_lines` lines: the slide's own lines when they fit,
/// otherwise all its words re-wrapped into `max_lines` lines of about equal length.
/// Blank lines and repeated spaces are dropped, and so is a line that only repeats the
/// `reference` (shown separately).
pub(super) fn format_lines(body: &str, max_lines: usize, reference: Option<&str>) -> Vec<String> {
    let max_lines = max_lines.max(1);
    let lines: Vec<String> = body
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .filter(|line| reference.is_none_or(|r| !line.eq_ignore_ascii_case(r.trim())))
        .collect();
    if lines.len() <= max_lines {
        return lines;
    }
    let words: Vec<&str> = lines.iter().flat_map(|line| line.split(' ')).collect();
    let total: usize = words.iter().map(|w| w.chars().count()).sum::<usize>() + words.len() - 1;
    let target = total.div_ceil(max_lines);
    let mut out = Vec::with_capacity(max_lines);
    let mut current = String::new();
    for word in words {
        let len = current.chars().count();
        if len > 0 && len + 1 + word.chars().count() > target && out.len() + 1 < max_lines {
            out.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    out.push(current);
    out
}

/// What the page shows for `words` with `settings`.
pub(super) fn build_frame(words: &SlideWords, settings: &Settings) -> LowerThirdFrame {
    let reference = words.reference.as_deref();
    let lines = format_lines(&words.body, settings.max_lines as usize, reference);
    LowerThirdFrame {
        reference: reference
            .filter(|_| settings.show_reference && !lines.is_empty())
            .map(str::to_owned),
        lines,
        look: settings.look,
        position: settings.position,
        font_size: settings.font_size,
        max_lines: settings.max_lines,
    }
}

/// The page's address for `host` with `token`.
pub(super) fn feed_url(host: &str, token: &str) -> String {
    format!("http://{host}:{LOWER_THIRD_PORT}{LOWER_THIRD_PATH}?token={token}")
}

fn look_label(look: LowerThirdLook) -> &'static str {
    match look {
        LowerThirdLook::Band => "Band",
        LowerThirdLook::Shadow => "Text with shadow",
        LowerThirdLook::Minimal => "Minimal",
    }
}

fn position_label(position: LowerThirdPosition) -> &'static str {
    match position {
        LowerThirdPosition::Bottom => "Bottom",
        LowerThirdPosition::Top => "Top",
    }
}

struct FeedServer {
    feed: Arc<LowerThirdFeed>,
    task: tokio::task::JoinHandle<()>,
}

#[derive(Default)]
pub(super) struct LowerThird {
    settings: Settings,
    saved: Settings,
    path: Option<PathBuf>,
    save_error: Option<String>,
    server: Option<FeedServer>,
    /// Why the server could not start; it is not retried until settings change.
    server_error: Option<String>,
}

impl LowerThird {
    pub(crate) fn server_running(&self) -> bool {
        self.server.is_some()
    }

    #[cfg(test)]
    pub(crate) fn set_enabled_for_test(&mut self, enabled: bool) {
        self.settings.enabled = enabled;
    }

    pub(super) fn load(config_dir: &Path) -> Self {
        let path = config_dir.join(SETTINGS_FILE);
        let (settings, warning) = canticle_store::load_with_backup::<Settings>(&path);
        let settings = settings.unwrap_or_default().normalized();
        Self {
            saved: settings.clone(),
            settings,
            path: Some(path),
            save_error: warning,
            ..Default::default()
        }
    }

    /// Reload saved lower-third settings without stopping the feed.
    pub(super) fn reload_persisted(&mut self, config_dir: &Path) {
        let loaded = Self::load(config_dir);
        self.settings = loaded.settings;
        self.saved = loaded.saved;
        self.path = loaded.path;
        self.save_error = loaded.save_error;
    }

    fn save_if_changed(&mut self) {
        if self.settings == self.saved {
            return;
        }
        self.saved = self.settings.clone();
        let Some(path) = &self.path else { return };
        self.save_error = canticle_store::save_prefs(path, &self.settings)
            .err()
            .map(|e| format!("Could not save lower third settings ({e})"));
    }

    fn stop(&mut self, runtime: Option<&tokio::runtime::Runtime>) {
        let Some(server) = self.server.take() else {
            return;
        };
        server.feed.shutdown();
        server.task.abort();
        if let Some(runtime) = runtime {
            // Waits for the listener to close, so turning it back on can bind the port.
            let _ = runtime.block_on(server.task);
        }
    }

    fn start(&mut self, runtime: &tokio::runtime::Runtime, frame: LowerThirdFrame) {
        let listener = std::net::TcpListener::bind(("0.0.0.0", LOWER_THIRD_PORT)).and_then(|l| {
            l.set_nonblocking(true)?;
            let _guard = runtime.enter();
            tokio::net::TcpListener::from_std(l)
        });
        let listener = match listener {
            Ok(listener) => listener,
            Err(e) => {
                self.server_error = Some(format!("Could not open port {LOWER_THIRD_PORT}: {e}"));
                return;
            }
        };
        let feed = LowerThirdFeed::new(self.settings.token.clone(), frame);
        let serve = feed::serve_listener(listener, feed.clone());
        let task = runtime.spawn(async move {
            if let Err(e) = serve.await {
                eprintln!("lower third feed stopped: {e}");
            }
        });
        self.server_error = None;
        self.server = Some(FeedServer { feed, task });
    }
}

impl CanticleApp {
    fn lower_third_frame(&self) -> LowerThirdFrame {
        let words = self
            .lyrics_feed_output()
            .map(|index| &self.outputs[index])
            .map(|output| {
                // Same language choice as the screen's Look, so bilingual songs
                // don't mix languages on the stream.
                let items = canticle_model::english_letters::compose_for_look(
                    &output.slide_items,
                    &output.look.languages,
                    output.look.english_letters,
                    // The feed re-wraps every word into its own line count.
                    Default::default(),
                );
                slide_words(&output.text, &items)
            })
            .unwrap_or_default();
        build_frame(&words, &self.lower_third.settings)
    }

    /// Starts or stops the feed to match its settings, and sends the live words.
    pub(crate) fn lower_third_tick(&mut self) {
        let wanted = self.lower_third.settings.enabled
            && !self.remote_disabled_by_flag
            && self.capture.is_none()
            && self.allow_output(crate::practice::OutputPath::LowerThird);
        if !wanted {
            self.lower_third.stop(self._remote_runtime.as_ref());
            return;
        }
        if !feed::is_valid_token(&self.lower_third.settings.token) {
            self.lower_third.settings.token = feed::generate_token();
            self.lower_third.save_if_changed();
        }
        let frame = self.lower_third_frame();
        if let Some(server) = &self.lower_third.server {
            server.feed.push(frame);
        } else if self.lower_third.server_error.is_none() {
            match &self._remote_runtime {
                Some(runtime) => self.lower_third.start(runtime, frame),
                None => {
                    self.lower_third.server_error =
                        Some("Could not start the background runtime.".into())
                }
            }
        }
    }

    /// Stops the feed on quit.
    pub(super) fn lower_third_shutdown(&mut self) {
        self.lower_third.stop(self._remote_runtime.as_ref());
    }

    fn lower_third_urls(&self) -> Vec<(String, &'static str)> {
        let token = &self.lower_third.settings.token;
        let mut urls: Vec<_> = super::local_lan_addresses()
            .into_iter()
            .map(|ip| {
                (
                    feed_url(&ip.to_string(), token),
                    "OBS or vMix on any computer here",
                )
            })
            .collect();
        urls.push((feed_url("127.0.0.1", token), "OBS on this computer"));
        urls
    }

    /// Settings › Remote Control › Lower third for livestream.
    pub(super) fn lower_third_settings(&mut self, ui: &mut egui::Ui) {
        heading(ui, "Lower third for livestream");
        let before = self.lower_third.settings.clone();
        let mut new_link = false;
        let urls = self.lower_third_urls();
        let status = match (&self.lower_third.server, &self.lower_third.server_error) {
            _ if self.remote_disabled_by_flag => (
                "Off for this session (--no-remote)".to_owned(),
                theme::TEXT_SECONDARY,
            ),
            (Some(_), _) => ("Running".to_owned(), theme::SYS_GREEN),
            (None, Some(error)) => (error.clone(), theme::SYS_RED),
            (None, None) => ("Stopped".to_owned(), theme::TEXT_SECONDARY),
        };
        let settings = &mut self.lower_third.settings;
        group(ui, |form| {
            form.toggle("Lower third feed (OBS, vMix)", &mut settings.enabled);
            if !settings.enabled {
                return;
            }
            form.row("Look", |ui| {
                egui::ComboBox::from_id_salt("lower_third_look")
                    .selected_text(look_label(settings.look))
                    .show_ui(ui, |ui| {
                        for look in [
                            LowerThirdLook::Band,
                            LowerThirdLook::Shadow,
                            LowerThirdLook::Minimal,
                        ] {
                            ui.selectable_value(&mut settings.look, look, look_label(look));
                        }
                    });
            });
            form.row("Position", |ui| {
                egui::ComboBox::from_id_salt("lower_third_position")
                    .selected_text(position_label(settings.position))
                    .show_ui(ui, |ui| {
                        for position in [LowerThirdPosition::Bottom, LowerThirdPosition::Top] {
                            ui.selectable_value(
                                &mut settings.position,
                                position,
                                position_label(position),
                            );
                        }
                    });
            });
            form.row("Text size", |ui| {
                ui.add(egui::Slider::new(&mut settings.font_size, FONT_SIZES).suffix(" px"));
            });
            form.row("Most lines", |ui| {
                ui.add(egui::Slider::new(&mut settings.max_lines, MAX_LINES));
            });
            form.toggle("Show scripture reference", &mut settings.show_reference);
            for (i, (url, hint)) in urls.iter().enumerate() {
                form.row(if i == 0 { "Browser Source URL" } else { "" }, |ui| {
                    if ui.button("Copy").on_hover_text(*hint).clicked() {
                        ui.ctx().copy_text(url.clone());
                    }
                    ui.label(
                        egui::RichText::new(url)
                            .monospace()
                            .size(11.0)
                            .color(theme::TEXT_PRIMARY),
                    )
                    .on_hover_text(*hint);
                });
            }
            form.row("Status", |ui| {
                new_link = ui
                    .button("New link")
                    .on_hover_text("Stops every copy of the old link.")
                    .clicked();
                ui.label(egui::RichText::new(&status.0).color(status.1));
            });
        });
        if settings.enabled {
            footnote(ui, "In OBS: add Browser Source, paste this URL, 1920x1080. In vMix: add Input › Web Browser with the same URL.");
            footnote(ui, "Shows the words on the first screen, on a see-through background. Anyone on your network with the link can see the words, but cannot change anything. New link stops old copies.");
        }
        if let Some(error) = &self.lower_third.save_error {
            ui.colored_label(theme::SYS_RED, error);
        }

        let settings = &mut self.lower_third.settings;
        if new_link {
            settings.token = feed::generate_token();
            if let Some(server) = &self.lower_third.server {
                server.feed.set_token(settings.token.clone());
            }
        }
        if settings.enabled != before.enabled {
            // Turning it on (again) retries a port that was busy.
            self.lower_third.server_error = None;
        }
        self.lower_third.save_if_changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use canticle_model::{Line, TextRun};

    fn text_item(text: &str) -> Item {
        Item {
            lines: Some(
                text.lines()
                    .map(|line| Line {
                        align: String::new(),
                        text: vec![TextRun {
                            value: line.to_owned(),
                            style: String::new(),
                            custom_type: None,
                            source_dynamic_key: None,
                        }],
                        chords: None,
                    })
                    .collect(),
            ),
            ..Default::default()
        }
    }

    #[test]
    fn feed_follows_the_screens_language_choice() {
        use canticle_model::languages::{compose_for_output, LANGUAGE_KEY};
        let mut english = text_item("Amazing grace, how sweet the sound");
        english.extra.insert(LANGUAGE_KEY.into(), "en".into());
        english.style = "left:0px;top:0px;width:1920px;height:540px;".into();
        let mut spanish = text_item("Sublime gracia del Señor");
        spanish.extra.insert(LANGUAGE_KEY.into(), "es".into());
        spanish.style = "left:0px;top:540px;width:1920px;height:540px;".into();
        let items = compose_for_output(&[english, spanish], &["es".into()]);
        let words = slide_words("", &items);
        assert_eq!(words.body, "Sublime gracia del Señor");
    }

    const HOLY: &str =
        "Holy, holy, holy! Lord God Almighty!\nEarly in the morning our song shall rise to Thee";

    #[test]
    fn lines_that_fit_are_kept_as_they_are() {
        assert_eq!(
            format_lines(HOLY, 2, None),
            [
                "Holy, holy, holy! Lord God Almighty!",
                "Early in the morning our song shall rise to Thee"
            ]
        );
    }

    #[test]
    fn blank_lines_and_extra_spaces_are_dropped() {
        assert_eq!(
            format_lines("  Amazing   grace \n\n  how sweet the sound  \n", 2, None),
            ["Amazing grace", "how sweet the sound"]
        );
        assert!(format_lines(" \n \n", 2, None).is_empty());
    }

    #[test]
    fn too_many_lines_are_rewrapped_into_balanced_lines() {
        let four = "Amazing grace\nhow sweet the sound\nthat saved a wretch\nlike me";
        let two = format_lines(four, 2, None);
        assert_eq!(two.len(), 2);
        assert_eq!(
            two.join(" "),
            "Amazing grace how sweet the sound that saved a wretch like me"
        );
        let (a, b) = (two[0].len() as i64, two[1].len() as i64);
        assert!((a - b).abs() <= 12, "{two:?}");

        let one = format_lines(four, 1, None);
        assert_eq!(
            one,
            ["Amazing grace how sweet the sound that saved a wretch like me"]
        );
        assert_eq!(format_lines(four, 0, None).len(), 1, "zero means one line");
    }

    #[test]
    fn rewrapping_never_makes_more_lines_than_asked() {
        let many = (1..=40)
            .map(|n| format!("word{n}"))
            .collect::<Vec<_>>()
            .join("\n");
        for max in 1..=4 {
            let lines = format_lines(&many, max, None);
            assert_eq!(lines.len(), max);
            assert!(lines.iter().all(|line| !line.is_empty()));
        }
    }

    #[test]
    fn a_line_repeating_the_reference_is_left_out() {
        assert_eq!(
            format_lines(
                "For God so loved the world\njohn 3:16",
                2,
                Some("John 3:16")
            ),
            ["For God so loved the world"]
        );
    }

    #[test]
    fn song_slides_have_no_reference() {
        let words = slide_words("", &[text_item("Amazing grace\nhow sweet the sound")]);
        assert_eq!(words.body, "Amazing grace\nhow sweet the sound");
        assert_eq!(words.reference, None);
    }

    #[test]
    fn plain_text_is_used_when_the_slide_has_no_text_boxes() {
        let words = slide_words("Welcome", &[]);
        assert_eq!(words.body, "Welcome");
    }

    #[test]
    fn the_reference_comes_from_the_verse_text_box() {
        let mut verse = text_item("In the beginning God created the heaven and the earth.");
        verse
            .extra
            .insert(SCRIPTURE_REFERENCE_KEY.into(), "Genesis 1:1".into());
        let words = slide_words("", &[verse]);
        assert_eq!(words.reference.as_deref(), Some("Genesis 1:1"));
        assert_eq!(
            words.body,
            "In the beginning God created the heaven and the earth."
        );
    }

    #[test]
    fn a_theme_reference_box_becomes_the_reference_not_the_words() {
        let verse = text_item("The LORD is my shepherd; I shall not want.");
        let mut reference = text_item("Psalm 23:1");
        reference
            .extra
            .insert(THEME_REFERENCE_KEY.into(), true.into());
        let media = Item {
            item_type: Some(ItemType::Media),
            ..text_item("not words")
        };
        let words = slide_words("", &[verse, reference, media]);
        assert_eq!(words.body, "The LORD is my shepherd; I shall not want.");
        assert_eq!(words.reference.as_deref(), Some("Psalm 23:1"));
    }

    #[test]
    fn frames_carry_the_style_and_honour_show_reference() {
        let words = SlideWords {
            body: "For God so loved the world".into(),
            reference: Some("John 3:16".into()),
        };
        let mut settings = Settings {
            look: LowerThirdLook::Minimal,
            position: LowerThirdPosition::Top,
            font_size: 60,
            max_lines: 3,
            ..Default::default()
        };
        let frame = build_frame(&words, &settings);
        assert_eq!(frame.lines, ["For God so loved the world"]);
        assert_eq!(frame.reference.as_deref(), Some("John 3:16"));
        assert_eq!(frame.look, LowerThirdLook::Minimal);
        assert_eq!(frame.position, LowerThirdPosition::Top);
        assert_eq!((frame.font_size, frame.max_lines), (60, 3));

        settings.show_reference = false;
        assert_eq!(build_frame(&words, &settings).reference, None);
    }

    #[test]
    fn a_cleared_slide_hides_the_band_and_its_reference() {
        let words = SlideWords {
            body: String::new(),
            reference: Some("John 3:16".into()),
        };
        let frame = build_frame(&words, &Settings::default());
        assert!(frame.lines.is_empty());
        assert_eq!(frame.reference, None);
    }

    #[test]
    fn settings_round_trip_through_the_file() {
        let dir = std::env::temp_dir().join(format!("canticle-lower-third-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let fresh = LowerThird::load(&dir);
        assert_eq!(fresh.settings, Settings::default(), "defaults with no file");
        assert!(!fresh.settings.enabled, "off until turned on");

        let mut state = fresh;
        state.settings = Settings {
            enabled: true,
            token: feed::generate_token(),
            look: LowerThirdLook::Shadow,
            position: LowerThirdPosition::Top,
            font_size: 72,
            max_lines: 3,
            show_reference: false,
        };
        state.save_if_changed();
        assert_eq!(state.save_error, None);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join(SETTINGS_FILE)).unwrap()).unwrap();
        assert_eq!(saved["look"], "shadow");
        assert_eq!(saved["fontSize"], 72);
        assert_eq!(saved["showReference"], false);

        let reloaded = LowerThird::load(&dir);
        assert_eq!(reloaded.settings, state.settings);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn out_of_range_values_in_the_file_are_clamped() {
        let settings: Settings =
            serde_json::from_str(r#"{"fontSize": 999, "maxLines": 0, "look": "band"}"#).unwrap();
        let settings = settings.normalized();
        assert_eq!(settings.font_size, *FONT_SIZES.end());
        assert_eq!(settings.max_lines, 1);
        assert!(settings.show_reference, "missing keys take defaults");
    }

    #[test]
    fn the_url_points_at_the_feed_page_with_the_token() {
        assert_eq!(
            feed_url("192.168.1.20", "abc"),
            "http://192.168.1.20:5511/lower-third?token=abc"
        );
    }
}

//! Song credits on screen: title, writers, ©, CCLI Song # and the church's CCLI
//! Licence #, drawn over the audience output on the slides the church chooses (CCLI
//! licences ask for this on at least the first or last slide of each song).
//!
//! The text comes from the show's FreeShow-compatible `meta` (filled by Planning Center,
//! SongSelect and other imports). Shows without any credit information show nothing.

use canticle_compositor::overlay_paint::{OverlayAlign, OverlayTextItem};
use canticle_model::ShowMeta;
use serde::{Deserialize, Serialize};

const FILE: &str = "copyright_display.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ShowOn {
    FirstSlide,
    LastSlide,
    FirstAndLast,
    AllSlides,
}

impl ShowOn {
    pub(super) const ALL: [ShowOn; 4] = [
        ShowOn::FirstSlide,
        ShowOn::LastSlide,
        ShowOn::FirstAndLast,
        ShowOn::AllSlides,
    ];
    pub(super) fn label(self) -> &'static str {
        match self {
            ShowOn::FirstSlide => "First slide",
            ShowOn::LastSlide => "Last slide",
            ShowOn::FirstAndLast => "First and last slides",
            ShowOn::AllSlides => "Every slide",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Position {
    BottomLeft,
    BottomCenter,
    BottomRight,
    TopLeft,
    TopRight,
}

impl Position {
    pub(super) const ALL: [Position; 5] = [
        Position::BottomLeft,
        Position::BottomCenter,
        Position::BottomRight,
        Position::TopLeft,
        Position::TopRight,
    ];
    pub(super) fn label(self) -> &'static str {
        match self {
            Position::BottomLeft => "Bottom left",
            Position::BottomCenter => "Bottom center",
            Position::BottomRight => "Bottom right",
            Position::TopLeft => "Top left",
            Position::TopRight => "Top right",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct CopyrightSettings {
    pub enabled: bool,
    pub show_on: ShowOn,
    pub position: Position,
    /// Text size in px on the 1920×1080 canvas.
    pub size_px: f32,
    pub include_title: bool,
    /// The church's CCLI Copyright Licence number, shown as "CCLI License # …".
    pub license_number: String,
}

impl Default for CopyrightSettings {
    fn default() -> Self {
        CopyrightSettings {
            enabled: true,
            show_on: ShowOn::FirstSlide,
            position: Position::BottomLeft,
            size_px: 24.0,
            include_title: true,
            license_number: String::new(),
        }
    }
}

/// Settings plus the copy last written to disk.
#[derive(Default)]
pub(super) struct CopyrightDisplay {
    pub settings: CopyrightSettings,
    saved: CopyrightSettings,
}

impl CopyrightDisplay {
    pub(super) fn load(config_dir: Option<&std::path::Path>) -> Self {
        let (settings, warning) = config_dir.map_or((None, None), |dir| {
            canticle_store::load_with_backup::<CopyrightSettings>(&dir.join(FILE))
        });
        if let Some(warning) = warning {
            eprintln!("{warning}");
        }
        let settings = settings.unwrap_or_default();
        CopyrightDisplay {
            saved: settings.clone(),
            settings,
        }
    }

    pub(super) fn reload_persisted(&mut self, config_dir: Option<&std::path::Path>) {
        *self = Self::load(config_dir);
    }

    /// True when the settings changed since the last save (callers refresh outputs).
    pub(super) fn save_if_changed(&mut self, config_dir: Option<&std::path::Path>) -> bool {
        if self.settings == self.saved {
            return false;
        }
        if let Some(dir) = config_dir {
            let _ = canticle_store::save_prefs(&dir.join(FILE), &self.settings);
        }
        self.saved = self.settings.clone();
        true
    }
}

fn clean(value: &Option<String>) -> Option<&str> {
    value.as_deref().map(str::trim).filter(|v| !v.is_empty())
}

/// The credit text for a show, or `None` when it has no credit information at all.
/// Line 1: title and writers. Line 2: ©, CCLI Song #, CCLI License #.
pub(super) fn credit_text(
    meta: &ShowMeta,
    show_name: &str,
    settings: &CopyrightSettings,
) -> Option<String> {
    let writers = clean(&meta.author)
        .or(clean(&meta.composer))
        .or(clean(&meta.artist));
    let copyright = clean(&meta.copyright);
    let ccli = clean(&meta.ccli);
    if writers.is_none() && copyright.is_none() && ccli.is_none() {
        return None;
    }
    let title = clean(&meta.title).unwrap_or(show_name.trim());
    let first = match (settings.include_title && !title.is_empty(), writers) {
        (true, Some(w)) => format!("“{title}” — {w}"),
        (true, None) => format!("“{title}”"),
        (false, Some(w)) => w.to_string(),
        (false, None) => String::new(),
    };
    let mut second = Vec::new();
    if let Some(c) = copyright {
        let lower = c.to_lowercase();
        second.push(
            if c.starts_with('©') || lower.starts_with("copyright") || lower.starts_with("(c)") {
                c.to_string()
            } else {
                format!("© {c}")
            },
        );
    }
    if let Some(n) = ccli {
        second.push(format!("CCLI Song # {n}"));
    }
    let license = settings.license_number.trim();
    if !license.is_empty() {
        second.push(format!("CCLI License # {license}"));
    }
    let lines: Vec<String> = [first, second.join("  ·  ")]
        .into_iter()
        .filter(|l| !l.is_empty())
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// Whether the credit belongs on layout position `index` of a show with `len` slides.
pub(super) fn shows_on(show_on: ShowOn, index: usize, len: usize) -> bool {
    let last = len.saturating_sub(1);
    match show_on {
        ShowOn::FirstSlide => index == 0,
        ShowOn::LastSlide => index == last,
        ShowOn::FirstAndLast => index == 0 || index == last,
        ShowOn::AllSlides => true,
    }
}

/// The overlay item that draws `text` (fractions of the 1920×1080 canvas).
pub(super) fn credit_items(text: &str, settings: &CopyrightSettings) -> Vec<OverlayTextItem> {
    let size = settings.size_px.clamp(12.0, 72.0);
    let lines = text.lines().count().max(1) as f32;
    let height = (size * 1.25 * lines + 8.0) / 1080.0;
    let (margin_x, margin_y) = (48.0 / 1920.0, 32.0 / 1080.0);
    let width = 1.0 - 2.0 * margin_x;
    let top = match settings.position {
        Position::TopLeft | Position::TopRight => margin_y,
        _ => 1.0 - margin_y - height,
    };
    let align = match settings.position {
        Position::BottomLeft | Position::TopLeft => OverlayAlign::Left,
        Position::BottomCenter => OverlayAlign::Center,
        Position::BottomRight | Position::TopRight => OverlayAlign::Right,
    };
    vec![OverlayTextItem {
        text: text.to_string(),
        box_fraction: (margin_x, top, width, height),
        color: [235, 235, 235],
        font_size_fraction: size / 1080.0,
        align,
    }]
}

/// Everything above for one slide of one show: what an output should overlay.
pub(super) fn items_for_slide(
    meta: &ShowMeta,
    show_name: &str,
    index: usize,
    len: usize,
    settings: &CopyrightSettings,
) -> Vec<OverlayTextItem> {
    if !settings.enabled || !shows_on(settings.show_on, index, len) {
        return Vec::new();
    }
    credit_text(meta, show_name, settings)
        .map(|text| credit_items(&text, settings))
        .unwrap_or_default()
}

impl super::CanticleApp {
    /// Settings → General → "Song Credits".
    pub(super) fn copyright_settings_ui(&mut self, ui: &mut eframe::egui::Ui) {
        use super::settings_window::{footnote, group, heading};
        use eframe::egui;
        let settings = &mut self.copyright.settings;
        heading(ui, "Song Credits");
        group(ui, |f| {
            f.toggle("Show song credits on screen", &mut settings.enabled);
            f.row("Show on", |ui| {
                egui::ComboBox::from_id_salt("copyright_show_on")
                    .selected_text(settings.show_on.label())
                    .show_ui(ui, |ui| {
                        for option in ShowOn::ALL {
                            ui.selectable_value(&mut settings.show_on, option, option.label());
                        }
                    });
            });
            f.row("Position", |ui| {
                egui::ComboBox::from_id_salt("copyright_position")
                    .selected_text(settings.position.label())
                    .show_ui(ui, |ui| {
                        for option in Position::ALL {
                            ui.selectable_value(&mut settings.position, option, option.label());
                        }
                    });
            });
            f.row("Text size", |ui| {
                ui.add(egui::Slider::new(&mut settings.size_px, 14.0..=48.0).suffix(" px"));
            });
            f.toggle("Include song title", &mut settings.include_title);
        });
        footnote(ui, "Shows the song's title, writers, copyright and CCLI Song # on the audience screen. The details come from Planning Center, SongSelect and other imports; songs without them show nothing. The CCLI License # comes from Settings › CCLI.");
        let config_dir = self.paths.as_ref().ok().map(|p| p.config_dir.clone());
        if self.copyright.save_if_changed(config_dir.as_deref()) {
            self.refresh_copyright_overlays();
        }
    }

    /// Credit settings with the license number from the CCLI page (older copies kept it here).
    pub(super) fn copyright_settings(&self) -> CopyrightSettings {
        let mut settings = self.copyright.settings.clone();
        if let Some(license) = self.ccli.license_number() {
            settings.license_number = license.to_owned();
        }
        settings
    }

    /// Recompute the credit overlay of every output showing a show (after a settings change).
    pub(super) fn refresh_copyright_overlays(&mut self) {
        let Ok(paths) = &self.paths else { return };
        let shows_dir = paths.shows_dir();
        let settings = self.copyright_settings();
        let names: std::collections::HashMap<String, String> = self
            .listings
            .iter()
            .map(|l| (l.id.clone(), l.name.clone()))
            .collect();
        for output in &mut self.outputs {
            output.copyright_text_items.clear();
            let (Some(id), Some(index)) = (output.source.clone(), output.slide_index) else {
                continue;
            };
            let Some(name) = names.get(&id) else { continue };
            let Ok((_, show)) = canticle_store::load_show(&shows_dir, name) else {
                continue;
            };
            let layout = output
                .show_layout
                .clone()
                .unwrap_or_else(|| show.settings.active_layout.clone());
            let len = show
                .layouts
                .get(&layout)
                .map(|l| l.slides.len())
                .unwrap_or(0);
            output.copyright_text_items = items_for_slide(&show.meta, name, index, len, &settings);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta() -> ShowMeta {
        ShowMeta {
            title: Some("Amazing Grace".into()),
            author: Some("John Newton".into()),
            copyright: Some("Public Domain".into()),
            ccli: Some("22025".into()),
            ..Default::default()
        }
    }

    #[test]
    fn credit_has_title_writers_copyright_and_numbers() {
        let settings = CopyrightSettings {
            license_number: "1234567".into(),
            ..Default::default()
        };
        assert_eq!(
            credit_text(&meta(), "Amazing Grace", &settings).unwrap(),
            "“Amazing Grace” — John Newton\n© Public Domain  ·  CCLI Song # 22025  ·  CCLI License # 1234567"
        );
    }

    #[test]
    fn existing_copyright_symbol_is_not_doubled_and_title_can_be_left_out() {
        let mut m = meta();
        m.copyright = Some("© 1779 Public Domain".into());
        let settings = CopyrightSettings {
            include_title: false,
            ..Default::default()
        };
        assert_eq!(
            credit_text(&m, "x", &settings).unwrap(),
            "John Newton\n© 1779 Public Domain  ·  CCLI Song # 22025"
        );
    }

    #[test]
    fn shows_without_credit_information_show_nothing() {
        let m = ShowMeta {
            title: Some("Welcome".into()),
            ..Default::default()
        };
        assert_eq!(
            credit_text(&m, "Welcome", &CopyrightSettings::default()),
            None
        );
        assert!(items_for_slide(&m, "Welcome", 0, 3, &CopyrightSettings::default()).is_empty());
    }

    #[test]
    fn slide_choice() {
        assert!(shows_on(ShowOn::FirstSlide, 0, 5) && !shows_on(ShowOn::FirstSlide, 4, 5));
        assert!(shows_on(ShowOn::LastSlide, 4, 5) && !shows_on(ShowOn::LastSlide, 0, 5));
        assert!(
            shows_on(ShowOn::FirstAndLast, 0, 5)
                && shows_on(ShowOn::FirstAndLast, 4, 5)
                && !shows_on(ShowOn::FirstAndLast, 2, 5)
        );
        assert!((0..5).all(|i| shows_on(ShowOn::AllSlides, i, 5)));
        assert!(
            shows_on(ShowOn::LastSlide, 0, 1),
            "a one-slide song shows it on its only slide"
        );
    }

    #[test]
    fn disabled_shows_nothing_and_position_sets_box_and_alignment() {
        let off = CopyrightSettings {
            enabled: false,
            ..Default::default()
        };
        assert!(items_for_slide(&meta(), "x", 0, 3, &off).is_empty());

        let bottom_right = CopyrightSettings {
            position: Position::BottomRight,
            ..Default::default()
        };
        let item = &items_for_slide(&meta(), "x", 0, 3, &bottom_right)[0];
        assert_eq!(item.align, OverlayAlign::Right);
        assert!(
            item.box_fraction.1 > 0.8,
            "bottom positions sit near the bottom edge"
        );
        let top_left = CopyrightSettings {
            position: Position::TopLeft,
            ..Default::default()
        };
        let item = &items_for_slide(&meta(), "x", 0, 3, &top_left)[0];
        assert_eq!(item.align, OverlayAlign::Left);
        assert!(item.box_fraction.1 < 0.1);
    }

    #[test]
    fn settings_round_trip_and_fill_missing_fields() {
        let settings = CopyrightSettings {
            show_on: ShowOn::FirstAndLast,
            position: Position::BottomCenter,
            license_number: "42".into(),
            ..Default::default()
        };
        let json = serde_json::to_string(&settings).unwrap();
        assert_eq!(
            serde_json::from_str::<CopyrightSettings>(&json).unwrap(),
            settings
        );
        let partial: CopyrightSettings =
            serde_json::from_str(r#"{"show_on":"all_slides"}"#).unwrap();
        assert_eq!(partial.show_on, ShowOn::AllSlides);
        assert!(partial.enabled);
    }
}

//! Procedural projector and TV test patterns for setting up audience outputs.
//!
//! Patterns are drawn with egui, with no image assets. Showing a pattern covers the
//! live picture without changing it, so hiding the pattern restores exactly what was
//! on the screens. Going live, clearing, turning Audience off, or putting other live
//! content on screen also ends the pattern.

use super::{theme, CanticleApp};
use eframe::egui;

/// The patterns offered for projector and TV setup.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pattern {
    /// Grid, outer border and centre circle: cropping, overscan and aspect.
    #[default]
    AlignmentGrid,
    ColourBars,
    Grayscale,
    SolidWhite,
    SolidBlack,
}

impl Pattern {
    pub const ALL: [Pattern; 5] = [
        Pattern::AlignmentGrid,
        Pattern::ColourBars,
        Pattern::Grayscale,
        Pattern::SolidWhite,
        Pattern::SolidBlack,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Pattern::AlignmentGrid => "Alignment grid",
            Pattern::ColourBars => "Colour bars",
            Pattern::Grayscale => "Grayscale steps",
            Pattern::SolidWhite => "Solid white",
            Pattern::SolidBlack => "Solid black",
        }
    }
}

/// Which audience outputs show the pattern.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Target {
    #[default]
    All,
    /// One configured screen, by its stable id.
    Screen(String),
}

/// Session state for the test-pattern tool. Not saved: it is a setup aid, not a Look.
#[derive(Clone, Debug, Default)]
pub struct Session {
    pub pattern: Pattern,
    pub target: Target,
    active: Option<Active>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Active {
    pattern: Pattern,
    target: Target,
}

impl Session {
    /// The pattern on `screen_id` right now, for the output process.
    pub fn pattern_on(&self, screen_id: &str) -> Option<Pattern> {
        self.active_pattern().filter(|_| self.applies_to(screen_id))
    }

    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub fn show(&mut self) {
        self.active = Some(Active {
            pattern: self.pattern,
            target: self.target.clone(),
        });
    }

    pub fn hide(&mut self) {
        self.active = None;
    }

    /// Going live or clearing ends the pattern so the room sees the service again.
    pub fn end_for_live_or_clear(&mut self) {
        self.hide();
    }

    /// Drop a chosen screen that is no longer configured.
    pub fn retain_known_screens(&mut self, ids: impl IntoIterator<Item = impl AsRef<str>>) {
        let Target::Screen(id) = &self.target else {
            return;
        };
        let id = id.clone();
        if ids.into_iter().any(|known| known.as_ref() == id) {
            return;
        }
        self.target = Target::All;
        if let Some(active) = &mut self.active {
            if matches!(&active.target, Target::Screen(chosen) if chosen == &id) {
                active.target = Target::All;
            }
        }
    }

    pub fn applies_to(&self, screen_id: &str) -> bool {
        match &self.active {
            Some(active) => target_covers(&active.target, screen_id),
            None => false,
        }
    }

    pub fn active_pattern(&self) -> Option<Pattern> {
        self.active.as_ref().map(|active| active.pattern)
    }

    /// NDI captures the first open non-virtual audience window. The stream should
    /// show the same pattern that window is showing, and the live picture otherwise.
    #[cfg(test)]
    pub fn ndi_shows_pattern(&self, ndi_screen_id: Option<&str>) -> bool {
        ndi_screen_id.is_some_and(|id| self.applies_to(id))
    }
}

fn target_covers(target: &Target, screen_id: &str) -> bool {
    match target {
        Target::All => true,
        Target::Screen(id) => id == screen_id,
    }
}

/// Caption painted on every pattern: screen name, resolution, and pattern name.
pub fn caption(name: &str, width: u32, height: u32, pattern: Pattern) -> String {
    format!("{name}  ·  {width}×{height}  ·  {}", pattern.label())
}

/// Pixel size of a painted rectangle, using the current display scale.
pub fn pixel_size(ui: &egui::Ui, rect: egui::Rect) -> (u32, u32) {
    let scale = ui.ctx().pixels_per_point();
    let size = rect.size() * scale;
    (
        size.x.round().max(1.0) as u32,
        size.y.round().max(1.0) as u32,
    )
}

/// Cover `rect` with `pattern`, labelled with the screen name and resolution.
pub fn paint(
    ui: &egui::Ui,
    rect: egui::Rect,
    pattern: Pattern,
    name: &str,
    width: u32,
    height: u32,
) {
    if !rect.is_positive() {
        return;
    }
    let painter = ui.painter().with_clip_rect(rect);
    match pattern {
        Pattern::AlignmentGrid => paint_alignment(&painter, rect),
        Pattern::ColourBars => paint_colour_bars(&painter, rect),
        Pattern::Grayscale => paint_grayscale(&painter, rect),
        Pattern::SolidWhite => {
            painter.rect_filled(rect, 0.0, egui::Color32::WHITE);
        }
        Pattern::SolidBlack => {
            painter.rect_filled(rect, 0.0, egui::Color32::BLACK);
        }
    }
    paint_caption(
        &painter,
        rect,
        &caption(name, width, height, pattern),
        pattern,
    );
}

fn paint_alignment(painter: &egui::Painter, rect: egui::Rect) {
    painter.rect_filled(rect, 0.0, egui::Color32::from_rgb(0x12, 0x12, 0x14));
    let cols = 16;
    let rows = 9;
    let grid = egui::Stroke::new(1.0, egui::Color32::from_rgb(0x5a, 0x5a, 0x60));
    for i in 1..cols {
        let x = rect.left() + rect.width() * (i as f32) / (cols as f32);
        painter.line_segment(
            [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
            grid,
        );
    }
    for i in 1..rows {
        let y = rect.top() + rect.height() * (i as f32) / (rows as f32);
        painter.line_segment(
            [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
            grid,
        );
    }
    // Outer border sits on the edge so overscan or cropping clips it.
    painter.rect_stroke(
        rect,
        0.0,
        egui::Stroke::new(4.0, egui::Color32::WHITE),
        egui::StrokeKind::Inside,
    );
    // 5% action-safe inset.
    let inset = rect.shrink2(egui::vec2(rect.width() * 0.05, rect.height() * 0.05));
    painter.rect_stroke(
        inset,
        0.0,
        egui::Stroke::new(1.5, egui::Color32::from_rgb(0xc8, 0xc8, 0xcc)),
        egui::StrokeKind::Inside,
    );
    let radius = rect.width().min(rect.height()) * 0.22;
    painter.circle_stroke(
        rect.center(),
        radius,
        egui::Stroke::new(2.0, egui::Color32::WHITE),
    );
    let arm = radius * 0.35;
    let cross = egui::Stroke::new(1.5, egui::Color32::WHITE);
    painter.line_segment(
        [
            rect.center() - egui::vec2(arm, 0.0),
            rect.center() + egui::vec2(arm, 0.0),
        ],
        cross,
    );
    painter.line_segment(
        [
            rect.center() - egui::vec2(0.0, arm),
            rect.center() + egui::vec2(0.0, arm),
        ],
        cross,
    );
    paint_corner_marks(painter, rect);
}

fn paint_corner_marks(painter: &egui::Painter, rect: egui::Rect) {
    let len = (rect.width().min(rect.height()) * 0.06).clamp(12.0, 48.0);
    let stroke = egui::Stroke::new(3.0, egui::Color32::from_rgb(0xff, 0xd6, 0x0a));
    let corners = [
        (rect.left_top(), egui::vec2(len, 0.0), egui::vec2(0.0, len)),
        (
            rect.right_top(),
            egui::vec2(-len, 0.0),
            egui::vec2(0.0, len),
        ),
        (
            rect.left_bottom(),
            egui::vec2(len, 0.0),
            egui::vec2(0.0, -len),
        ),
        (
            rect.right_bottom(),
            egui::vec2(-len, 0.0),
            egui::vec2(0.0, -len),
        ),
    ];
    for (origin, dx, dy) in corners {
        painter.line_segment([origin, origin + dx], stroke);
        painter.line_segment([origin, origin + dy], stroke);
    }
}

/// Eight vertical bars: white, yellow, cyan, green, magenta, red, blue, black.
pub const COLOUR_BARS: [egui::Color32; 8] = [
    egui::Color32::WHITE,
    egui::Color32::from_rgb(255, 255, 0),
    egui::Color32::from_rgb(0, 255, 255),
    egui::Color32::from_rgb(0, 255, 0),
    egui::Color32::from_rgb(255, 0, 255),
    egui::Color32::from_rgb(255, 0, 0),
    egui::Color32::from_rgb(0, 0, 255),
    egui::Color32::BLACK,
];

fn paint_colour_bars(painter: &egui::Painter, rect: egui::Rect) {
    let n = COLOUR_BARS.len() as f32;
    for (i, color) in COLOUR_BARS.iter().enumerate() {
        let left = rect.left() + rect.width() * (i as f32) / n;
        let right = rect.left() + rect.width() * ((i + 1) as f32) / n;
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(left, rect.top()),
                egui::pos2(right, rect.bottom()),
            ),
            0.0,
            *color,
        );
    }
}

pub const GRAYSCALE_STEPS: usize = 11;

fn paint_grayscale(painter: &egui::Painter, rect: egui::Rect) {
    let n = GRAYSCALE_STEPS as f32;
    for i in 0..GRAYSCALE_STEPS {
        let value = ((i * 255) / (GRAYSCALE_STEPS - 1)) as u8;
        let left = rect.left() + rect.width() * (i as f32) / n;
        let right = rect.left() + rect.width() * ((i + 1) as f32) / n;
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(left, rect.top()),
                egui::pos2(right, rect.bottom()),
            ),
            0.0,
            egui::Color32::from_gray(value),
        );
    }
}

fn paint_caption(painter: &egui::Painter, rect: egui::Rect, text: &str, pattern: Pattern) {
    let font = egui::FontId::proportional((rect.height() * 0.045).clamp(14.0, 36.0));
    let (fill, ink) = match pattern {
        Pattern::SolidWhite => (egui::Color32::from_black_alpha(200), egui::Color32::WHITE),
        Pattern::SolidBlack => (egui::Color32::from_white_alpha(220), egui::Color32::BLACK),
        _ => (egui::Color32::from_black_alpha(190), egui::Color32::WHITE),
    };
    let galley = painter.layout_no_wrap(text.to_owned(), font, ink);
    let pad = egui::vec2(14.0, 8.0);
    let size = galley.size() + pad * 2.0;
    let plate = egui::Rect::from_center_size(
        egui::pos2(
            rect.center().x,
            rect.bottom() - size.y * 0.5 - rect.height() * 0.04,
        ),
        size,
    );
    painter.rect_filled(plate, 6.0, fill);
    painter.galley(plate.min + pad, galley, ink);
}

/// Pattern, target and Show / Hide, used from Configure Screens and Settings › Screens.
pub fn controls_ui(app: &mut CanticleApp, ui: &mut egui::Ui) {
    app.screen_test
        .retain_known_screens(app.screens.screens.iter().map(|s| s.id.as_str()));
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new("Test pattern")
                .color(theme::TEXT_SECONDARY)
                .size(12.0),
        );
        egui::ComboBox::from_id_salt("screen_test_pattern")
            .selected_text(app.screen_test.pattern.label())
            .show_ui(ui, |ui| {
                for pattern in Pattern::ALL {
                    ui.selectable_value(&mut app.screen_test.pattern, pattern, pattern.label());
                }
            });
        let selected = match &app.screen_test.target {
            Target::All => "All screens".to_owned(),
            Target::Screen(id) => app
                .screens
                .by_id(id)
                .map(|s| s.name.clone())
                .unwrap_or_else(|| "All screens".to_owned()),
        };
        egui::ComboBox::from_id_salt("screen_test_target")
            .selected_text(selected)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut app.screen_test.target, Target::All, "All screens");
                for screen in &app.screens.screens {
                    ui.selectable_value(
                        &mut app.screen_test.target,
                        Target::Screen(screen.id.clone()),
                        &screen.name,
                    );
                }
            });
        let showing = app.screen_test.is_active();
        let can_show = !app.outputs.is_empty();
        if ui
            .add_enabled(showing || can_show, egui::Button::new(if showing {
                "Hide Test Pattern"
            } else {
                "Show Test Pattern"
            }))
            .on_hover_text(if can_show {
                "Cover the chosen screens with a setup pattern. Hide, go live, or clear to restore what was on screen."
            } else {
                "Turn on Audience first so a screen can show the pattern."
            })
            .clicked()
        {
            if showing {
                app.screen_test.hide();
            } else {
                if app.outputs.is_empty() {
                    app.open_all_screens();
                }
                app.screen_test.show();
            }
        }
        if app.screen_test.is_active() {
            // Changing pattern or target while showing updates the live overlay.
            app.screen_test.show();
        }
    });
}

/// Paint a pattern the control process chose for this screen (the output host).
pub fn paint_pattern(ui: &egui::Ui, rect: egui::Rect, pattern: Pattern, name: &str) {
    let (width, height) = pixel_size(ui, rect);
    paint(ui, rect, pattern, name, width, height);
}

/// Paint the active pattern on this audience output, if it is targeted.
pub fn paint_on_output(
    session: &Session,
    ui: &egui::Ui,
    rect: egui::Rect,
    screen_id: &str,
    name: &str,
) {
    let Some(pattern) = session.active_pattern() else {
        return;
    };
    if !session.applies_to(screen_id) {
        return;
    }
    paint_pattern(ui, rect, pattern, name);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pattern_has_a_label() {
        let labels: Vec<_> = Pattern::ALL.iter().map(|p| p.label()).collect();
        assert_eq!(
            labels,
            [
                "Alignment grid",
                "Colour bars",
                "Grayscale steps",
                "Solid white",
                "Solid black"
            ]
        );
    }

    #[test]
    fn caption_includes_name_resolution_and_pattern() {
        assert_eq!(
            caption("Projector", 1920, 1080, Pattern::AlignmentGrid),
            "Projector  ·  1920×1080  ·  Alignment grid"
        );
    }

    #[test]
    fn hiding_clears_the_overlay_without_changing_the_chosen_pattern() {
        let mut session = Session {
            pattern: Pattern::ColourBars,
            target: Target::All,
            ..Session::default()
        };
        session.show();
        assert!(session.is_active());
        assert_eq!(session.active_pattern(), Some(Pattern::ColourBars));
        session.hide();
        assert!(!session.is_active());
        assert_eq!(session.pattern, Pattern::ColourBars);
        assert!(!session.applies_to("screen-a"));
    }

    #[test]
    fn a_single_target_covers_only_that_screen() {
        let mut session = Session {
            target: Target::Screen("lobby".into()),
            ..Session::default()
        };
        session.show();
        assert!(session.applies_to("lobby"));
        assert!(!session.applies_to("projector"));
        session.target = Target::All;
        session.show();
        assert!(session.applies_to("projector"));
        assert!(session.applies_to("lobby"));
    }

    #[test]
    fn going_live_or_clearing_ends_the_pattern() {
        let mut session = Session::default();
        session.show();
        session.end_for_live_or_clear();
        assert!(!session.is_active());
        session.show();
        session.end_for_live_or_clear();
        assert!(!session.is_active());
    }

    #[test]
    fn ndi_follows_the_pattern_on_its_source_screen() {
        let mut session = Session {
            target: Target::Screen("stream".into()),
            ..Session::default()
        };
        session.show();
        assert!(session.ndi_shows_pattern(Some("stream")));
        assert!(!session.ndi_shows_pattern(Some("projector")));
        assert!(!session.ndi_shows_pattern(None));
        session.target = Target::All;
        session.show();
        assert!(session.ndi_shows_pattern(Some("projector")));
        session.hide();
        assert!(!session.ndi_shows_pattern(Some("projector")));
    }

    #[test]
    fn a_missing_target_falls_back_to_all_screens() {
        let mut session = Session {
            target: Target::Screen("gone".into()),
            ..Session::default()
        };
        session.show();
        session.retain_known_screens(["audience"]);
        assert_eq!(session.target, Target::All);
        assert!(session.applies_to("audience"));
    }

    #[test]
    fn colour_bars_and_grayscale_use_even_steps() {
        assert_eq!(COLOUR_BARS.len(), 8);
        assert_eq!(GRAYSCALE_STEPS, 11);
        assert_eq!(COLOUR_BARS[0], egui::Color32::WHITE);
        assert_eq!(COLOUR_BARS[7], egui::Color32::BLACK);
    }

    #[test]
    fn painting_each_pattern_does_not_panic() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(640.0, 360.0));
            for pattern in Pattern::ALL {
                paint(ui, rect, pattern, "Audience", 1920, 1080);
            }
        });
        output.textures_delta.clear();
    }

    fn app_with_live_slide() -> (std::path::PathBuf, crate::CanticleApp) {
        let dir = std::env::temp_dir().join(format!(
            "canticle-screen-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let paths = crate::DataPaths {
            config_dir: dir.clone(),
            data_dir: dir.clone(),
        };
        crate::library_actions::initialize(&paths).unwrap();
        let (id, name) = crate::library_actions::create_show(&paths, "Amazing Grace").unwrap();
        let (_, mut show) = canticle_store::load_show(&paths.shows_dir(), &name).unwrap();
        let cursor = canticle_model::LayoutCursor::new(&show).unwrap();
        let original = cursor.layout(&show).unwrap().slides[0].clone();
        show.slides.get_mut(&original.id).unwrap().items[0]
            .lines
            .as_mut()
            .unwrap()[0]
            .text[0]
            .value = "Amazing grace, how sweet the sound".into();
        let mut next = show.slides[&original.id].clone();
        next.items[0].lines.as_mut().unwrap()[0].text[0].value =
            "That saved a wretch like me".into();
        show.slides.insert("second".into(), next);
        let mut reference = original;
        reference.id = "second".into();
        show.layouts
            .get_mut(&cursor.layout_id)
            .unwrap()
            .slides
            .push(reference);
        canticle_store::save_show(&paths.shows_dir(), &id, &name, &show).unwrap();
        let mut app = crate::CanticleApp::with_config(Some(&dir), false);
        app.open_all_screens();
        app.goto_slide(0);
        app.assign_output_source(0, app.selected);
        (dir, app)
    }

    #[test]
    fn hiding_the_pattern_leaves_the_live_slide_unchanged() {
        let (dir, mut app) = app_with_live_slide();
        let live_text = app.outputs[0].text.clone();
        let live_index = app.outputs[0].slide_index;
        app.screen_test.pattern = Pattern::SolidWhite;
        app.screen_test.show();
        assert!(app.screen_test.is_active());
        assert_eq!(app.outputs[0].text, live_text);
        app.screen_test.hide();
        assert!(!app.screen_test.is_active());
        assert_eq!(app.outputs[0].text, live_text);
        assert_eq!(app.outputs[0].slide_index, live_index);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn going_live_ends_the_pattern_and_shows_the_new_slide() {
        let (dir, mut app) = app_with_live_slide();
        app.screen_test.show();
        app.goto_slide(1);
        assert!(!app.screen_test.is_active());
        assert_eq!(app.outputs[0].slide_index, Some(1));
        assert!(app.outputs[0].text.contains("wretch"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn clearing_ends_the_pattern_and_empties_the_slide() {
        let (dir, mut app) = app_with_live_slide();
        app.screen_test.show();
        app.clear_everything();
        assert!(!app.screen_test.is_active());
        assert_eq!(app.outputs[0].slide_index, None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ndi_source_screen_matches_the_pattern_target() {
        let (dir, mut app) = app_with_live_slide();
        let screen_id = app.outputs[0].screen.clone();
        app.screen_test.target = Target::Screen(screen_id.clone());
        app.screen_test.show();
        let ndi = app.ndi_output_viewport();
        let ndi_screen = ndi.and_then(|viewport| {
            app.outputs
                .iter()
                .find(|output| output.id == viewport)
                .map(|output| output.screen.clone())
        });
        assert!(app.screen_test.ndi_shows_pattern(ndi_screen.as_deref()));
        app.screen_test.target = Target::Screen("some-other-screen".into());
        app.screen_test.show();
        assert!(!app.screen_test.ndi_shows_pattern(ndi_screen.as_deref()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn turning_audience_off_ends_the_pattern_so_it_does_not_return() {
        let (dir, mut app) = app_with_live_slide();
        app.screen_test.show();
        assert!(app.screen_test.is_active());
        app.turn_off_audience();
        assert!(app.outputs.is_empty());
        assert!(!app.screen_test.is_active());
        app.open_all_screens();
        assert!(!app.outputs.is_empty());
        assert!(
            !app.screen_test.is_active(),
            "turning Audience back on must not show the old pattern"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn starting_a_prop_message_countdown_or_visual_ends_the_pattern() {
        let (dir, mut app) = app_with_live_slide();

        app.overlays.get_or_insert_with(Default::default).insert(
            "logo".into(),
            canticle_model::Overlay {
                name: "Logo".into(),
                color: None,
                category: None,
                items: Vec::new(),
                extra: Default::default(),
            },
        );
        app.screen_test.show();
        app.toggle_prop("logo");
        assert!(
            !app.screen_test.is_active(),
            "showing a prop ends the pattern"
        );
        app.toggle_prop("logo");

        assert!(
            !app.rp.data.messages.is_empty(),
            "starter messages are available"
        );
        app.screen_test.show();
        app.show_audience_message(0);
        assert!(
            !app.screen_test.is_active(),
            "an audience message ends the pattern"
        );
        app.clear_messages();

        assert!(
            !app.rp.data.timers.is_empty(),
            "starter countdowns are available"
        );
        app.screen_test.show();
        app.toggle_timer_for_live(0);
        assert!(
            !app.screen_test.is_active(),
            "starting a countdown ends the pattern"
        );

        app.visuals_deck = canticle_model::VisualsDeck::default();
        app.visuals_deck.clips.push(canticle_model::VisualClip {
            id: "clip-1".into(),
            layer_id: "layer-1".into(),
            column_id: "column-1".into(),
            path: "/first.png".into(),
            name: "first".into(),
            arena: None,
            effects: Vec::new(),
        });
        app.screen_test.show();
        app.apply_visuals_action(crate::visuals::VisualsAction::TriggerClip("clip-1".into()));
        assert!(
            !app.screen_test.is_active(),
            "starting a visuals clip ends the pattern"
        );
        assert!(app.visuals_live.is_active());
        let _ = std::fs::remove_dir_all(dir);
    }
}

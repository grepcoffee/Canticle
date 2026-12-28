//! What crosses the pipe between the control process and the output host: one JSON
//! value per line. A [`Scene`] is everything the audience windows show, complete on its
//! own, so only the newest one ever matters.

use std::time::Duration;

use canticle_compositor::{
    effects_paint::EffectKind, layer_capture::TextLayer, overlay_paint::OverlayBoxItem,
    overlay_paint::OverlayTextItem, transition_geometry::TransitionKind,
    transition_paint::SlideSnapshot, video_health::LiveVideoFailure,
    visuals_paint::VisualLayerFrame,
};
use eframe::egui;
use serde::{Deserialize, Serialize};

use super::{from_wall_ms, wall_ms};
use crate::{
    countdowns::Countdown, draw, lyrics_feeds::SyphonReport, ndi_output::NdiReport, output_view,
    screen_test, screens, stage_layouts::StageLayout, stage_view::StageSnapshot,
    visuals::LayerFade, OutputWindow,
};

#[derive(Serialize, Deserialize)]
pub(crate) enum ToHost {
    /// The number of the scene on the next line.
    Seq(u64),
    Scene(Box<Scene>),
    /// Control is closing the output windows: exit. End of input without this means
    /// control died, and the windows stay.
    Quit,
    /// Answer with `Alive`: finds a host that hangs while nothing on screen changes.
    Ping,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
pub(crate) enum FromHost {
    /// An output window has painted this scene (the first one means the host draws).
    Shown { seq: u64 },
    /// A scene with no window to paint (Syphon alone) was taken. It does not mean the
    /// host can draw.
    Taken { seq: u64 },
    /// A line from control could not be read, so the screens may be out of date.
    Unreadable,
    /// The keyboard should go back to control.
    Focus,
    /// A key pressed in an output window, for control to act on as if typed there.
    Key {
        key: egui::Key,
        modifiers: egui::Modifiers,
    },
    /// The answer to `Ping`, from the thread that draws.
    Alive,
    /// The operator closed an output window.
    Closed { id: u64 },
    /// How NDI, Syphon and video decoding are doing, sent when it changes.
    Feeds(Box<Feeds>),
}

#[derive(Serialize, Deserialize, Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Feeds {
    pub ndi: NdiReport,
    /// `None` while the host was not asked to publish.
    pub syphon: Option<SyphonReport>,
    /// Videos the host cannot play. Its decoders are not control's.
    pub video_failures: Vec<LiveVideoFailure>,
}

#[derive(Serialize, Deserialize, Default, PartialEq)]
pub(crate) struct Scene {
    pub windows: Vec<WindowScene>,
    pub stage: StageScene,
    pub visuals: Vec<VisualLayerFrame>,
    /// The crossfades in `visuals` that are still under way.
    pub fades: Vec<LayerFade>,
    pub override_slide_backgrounds: bool,
    pub draw: Option<draw::WireFrame>,
    /// Centre of control's window in display points, so a host does not cover the
    /// display the operator is on.
    pub operator: Option<egui::Pos2>,
    /// Set while the host sends NDI.
    pub ndi: Option<NdiFeed>,
    /// Set while the host publishes Syphon.
    pub syphon: Option<SyphonFeed>,
}

impl Scene {
    /// Whether a host has anything to do: a window to show, or Syphon, which needs none.
    /// NDI captures an audience window, so alone it is not enough.
    pub(crate) fn needs_host(&self) -> bool {
        !self.windows.is_empty() || !self.stage.windows.is_empty() || self.syphon.is_some()
    }
}

#[derive(Serialize, Deserialize, PartialEq)]
pub(crate) struct NdiFeed {
    /// The audience window to send, as in [`WindowScene::id`]; none open, no sender.
    pub window: Option<u64>,
    pub name: String,
    pub fps: u32,
}

/// The lyrics-only Syphon layer, rendered offscreen, so it needs no window.
#[derive(Serialize, Deserialize, PartialEq)]
pub(crate) struct SyphonFeed {
    pub name: String,
    pub size: [u32; 2],
    pub layer: TextLayer,
}

#[derive(Serialize, Deserialize, PartialEq)]
pub(crate) struct WindowScene {
    /// The control process's `output_resource_key` for this output.
    pub id: u64,
    pub title: String,
    pub placement: Option<screens::Placement>,
    /// Test pattern covering this screen, and the screen's name printed on it.
    pub test_pattern: Option<(screen_test::Pattern, String)>,
    /// Set while Identify Screens is running.
    pub identify: Option<Identify>,
    pub output: OutputState,
}

/// The screen number and name Identify paints over an audience window.
#[derive(Serialize, Deserialize, PartialEq, Clone)]
pub(crate) struct Identify {
    pub number: usize,
    pub config: screens::ScreenConfig,
    /// Wall-clock end, so it goes away even while control is stuck.
    pub until_ms: u64,
}

/// The stage windows. They share one snapshot of what is live.
#[derive(Serialize, Deserialize, Default, PartialEq)]
pub(crate) struct StageScene {
    pub windows: Vec<StageWindow>,
    pub snapshot: StageSnapshot,
    /// What the "Audience Screen Preview" item shows.
    pub preview: Option<OutputState>,
}

#[derive(Serialize, Deserialize, PartialEq)]
pub(crate) struct StageWindow {
    pub id: u64,
    pub title: String,
    pub placement: screens::Placement,
    pub layout: StageLayout,
}

#[derive(Serialize, Deserialize, PartialEq)]
pub(crate) struct TransitionState {
    kind: TransitionKind,
    easing: String,
    /// Wall-clock start, so it keeps running (and is not replayed) across processes.
    started_ms: u64,
    duration_ms: u64,
    outgoing: SlideSnapshot,
    outgoing_native_lyrics: Option<output_view::NativeLyricsTextSnapshot>,
}

/// The fields of an [`OutputWindow`] that painting reads.
#[derive(Serialize, Deserialize, PartialEq)]
pub(crate) struct OutputState {
    source: Option<String>,
    slide_index: Option<usize>,
    show_layout: Option<String>,
    text: String,
    slide_items: Vec<canticle_model::Item>,
    slide_is_song: bool,
    bg: [u8; 4],
    effect: EffectKind,
    background_path: Option<String>,
    overlay_text_items: Vec<OverlayTextItem>,
    overlay_box_items: Vec<OverlayBoxItem>,
    transition: Option<TransitionState>,
    global_text_items: Vec<OverlayTextItem>,
    global_box_items: Vec<OverlayBoxItem>,
    message_text_items: Vec<OverlayTextItem>,
    message_box_items: Vec<OverlayBoxItem>,
    countdowns: Vec<Countdown>,
    look: screens::Look,
    look_theme: Option<Vec<canticle_model::Item>>,
    native_lyrics_theme: Option<Vec<canticle_model::Item>>,
    copyright_text_items: Vec<OverlayTextItem>,
    native_lyrics_blocks: Vec<String>,
    native_lyrics_suppressed: Vec<bool>,
    native_lyrics_index: Option<usize>,
    native_lyrics_previous: Option<usize>,
    native_lyrics_started_ms: Option<u64>,
    native_lyrics_effect: String,
}

impl OutputState {
    pub(crate) fn of(output: &OutputWindow) -> Self {
        // Every field is named so that adding one to `OutputWindow` fails to compile
        // here until it is either sent or deliberately left behind.
        let OutputWindow {
            id: _,
            screen: _,
            source,
            slide_index,
            slide_id: _,
            show_layout,
            needs_restore: _,
            text,
            slide_items,
            slide_is_song,
            bg,
            effect,
            background_path,
            overlay_text_items,
            overlay_box_items,
            transition,
            global_text_items,
            global_box_items,
            message_text_items,
            message_box_items,
            countdowns,
            look,
            look_theme,
            native_lyrics_theme,
            source_theme_id: _,
            copyright_text_items,
            native_lyrics_blocks,
            native_lyrics_suppressed,
            native_lyrics_index,
            native_lyrics_previous,
            native_lyrics_started,
            native_lyrics_effect,
            cleared_text: _,
            cleared_background: _,
            cleared_effect: _,
            cleared_slide_index: _,
            cleared_effect_kind: _,
        } = output;
        OutputState {
            source: source.clone(),
            slide_index: *slide_index,
            show_layout: show_layout.clone(),
            text: text.clone(),
            slide_items: slide_items.clone(),
            slide_is_song: *slide_is_song,
            bg: bg.to_array(),
            effect: *effect,
            background_path: background_path.clone(),
            overlay_text_items: overlay_text_items.clone(),
            overlay_box_items: overlay_box_items.clone(),
            transition: transition.as_ref().map(|t| TransitionState {
                kind: t.kind,
                easing: t.easing.clone(),
                started_ms: wall_ms(t.started),
                duration_ms: t.duration.as_millis() as u64,
                outgoing: t.outgoing.clone(),
                outgoing_native_lyrics: t.outgoing_native_lyrics.clone(),
            }),
            global_text_items: global_text_items.clone(),
            global_box_items: global_box_items.clone(),
            message_text_items: message_text_items.clone(),
            message_box_items: message_box_items.clone(),
            countdowns: countdowns.clone(),
            look: look.clone(),
            look_theme: look_theme.clone(),
            native_lyrics_theme: native_lyrics_theme.clone(),
            copyright_text_items: copyright_text_items.clone(),
            native_lyrics_blocks: native_lyrics_blocks.clone(),
            native_lyrics_suppressed: native_lyrics_suppressed.clone(),
            native_lyrics_index: *native_lyrics_index,
            native_lyrics_previous: *native_lyrics_previous,
            native_lyrics_started_ms: native_lyrics_started.map(wall_ms),
            native_lyrics_effect: native_lyrics_effect.clone(),
        }
    }

    /// The same output, rebuilt in the host for `output_view` to paint.
    pub(crate) fn window(&self, id: egui::ViewportId) -> OutputWindow {
        OutputWindow {
            source: self.source.clone(),
            slide_index: self.slide_index,
            show_layout: self.show_layout.clone(),
            text: self.text.clone(),
            slide_items: self.slide_items.clone(),
            slide_is_song: self.slide_is_song,
            bg: {
                let [r, g, b, a] = self.bg;
                egui::Color32::from_rgba_premultiplied(r, g, b, a)
            },
            effect: self.effect,
            background_path: self.background_path.clone(),
            overlay_text_items: self.overlay_text_items.clone(),
            overlay_box_items: self.overlay_box_items.clone(),
            transition: self.transition.as_ref().map(|t| crate::ActiveTransition {
                kind: t.kind,
                easing: t.easing.clone(),
                started: from_wall_ms(t.started_ms),
                duration: Duration::from_millis(t.duration_ms),
                outgoing: t.outgoing.clone(),
                outgoing_native_lyrics: t.outgoing_native_lyrics.clone(),
            }),
            global_text_items: self.global_text_items.clone(),
            global_box_items: self.global_box_items.clone(),
            message_text_items: self.message_text_items.clone(),
            message_box_items: self.message_box_items.clone(),
            countdowns: self.countdowns.clone(),
            look: self.look.clone(),
            look_theme: self.look_theme.clone(),
            native_lyrics_theme: self.native_lyrics_theme.clone(),
            copyright_text_items: self.copyright_text_items.clone(),
            native_lyrics_blocks: self.native_lyrics_blocks.clone(),
            native_lyrics_suppressed: self.native_lyrics_suppressed.clone(),
            native_lyrics_index: self.native_lyrics_index,
            native_lyrics_previous: self.native_lyrics_previous,
            native_lyrics_started: self.native_lyrics_started_ms.map(from_wall_ms),
            native_lyrics_effect: self.native_lyrics_effect.clone(),
            ..OutputWindow::blank(id)
        }
    }
}

pub(crate) fn line<T: Serialize>(message: &T) -> Option<String> {
    let mut text = serde_json::to_string(message).ok()?;
    text.push('\n');
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn live_output() -> OutputWindow {
        let mut output = OutputWindow::blank(egui::ViewportId::from_hash_of("out"));
        output.source = Some("amazing-grace".into());
        output.slide_index = Some(2);
        output.text = "Amazing grace, how sweet the sound".into();
        output.slide_items = vec![serde_json::from_value(serde_json::json!({
            "style": "left:0px;",
            "lines": [{"align": "", "text": [{"style": "font-size:100px;",
                "value": "Amazing grace,\nhow sweet the sound"}]}]
        }))
        .unwrap()];
        output.slide_is_song = true;
        output.bg = egui::Color32::from_rgb(10, 20, 30);
        output.effect = EffectKind::Snow;
        output.background_path = Some("/media/loop.mp4".into());
        output.copyright_text_items = vec![OverlayTextItem {
            text: "Public domain".into(),
            box_fraction: (0.1, 0.9, 0.8, 0.05),
            color: [255, 255, 255],
            font_size_fraction: 0.02,
            align: Default::default(),
        }];
        output.countdowns = vec![Countdown {
            name: "Service".into(),
            value: "4:59".into(),
            template: crate::countdowns::Template::Corner,
            clock: None,
        }];
        output.look.max_lines = 2;
        output.transition = Some(crate::ActiveTransition {
            kind: TransitionKind::all()[1],
            easing: "linear".into(),
            started: Instant::now(),
            duration: Duration::from_millis(800),
            outgoing: SlideSnapshot {
                text: "T'was grace".into(),
                ..Default::default()
            },
            outgoing_native_lyrics: None,
        });
        output
    }

    #[test]
    fn a_scene_survives_the_pipe_and_rebuilds_the_same_output() {
        let original = live_output();
        let scene = Scene {
            windows: vec![WindowScene {
                id: 7,
                title: "Canticle Main".into(),
                placement: None,
                test_pattern: Some((screen_test::Pattern::ColourBars, "Main".into())),
                identify: None,
                output: OutputState::of(&original),
            }],
            ..Default::default()
        };
        let sent = line(&ToHost::Scene(Box::new(scene))).unwrap();
        assert_eq!(sent.matches('\n').count(), 1, "one message is one line");
        let ToHost::Scene(received) = serde_json::from_str(&sent).unwrap() else {
            panic!("not a scene");
        };
        let rebuilt = received.windows[0].output.window(original.id);
        assert!(OutputState::of(&rebuilt) == OutputState::of(&original));
        assert_eq!(rebuilt.text, original.text);
        assert_eq!(rebuilt.slide_items, original.slide_items);
        assert_eq!(rebuilt.background_path, original.background_path);
        assert_eq!(rebuilt.bg, original.bg);
        assert_eq!(rebuilt.look, original.look);
        let transition = rebuilt.transition.expect("transition");
        assert_eq!(transition.duration, Duration::from_millis(800));
        assert!(transition.started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn an_unchanged_output_serialises_identically_so_it_is_not_resent() {
        let output = live_output();
        let first = serde_json::to_string(&OutputState::of(&output)).unwrap();
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(
            first,
            serde_json::to_string(&OutputState::of(&output)).unwrap()
        );
    }

    #[test]
    fn a_cleared_output_sends_nothing_of_the_old_slide() {
        let mut output = live_output();
        output.clear(crate::ClearLayer::All);
        let sent = serde_json::to_string(&OutputState::of(&output)).unwrap();
        assert!(!sent.contains("Amazing grace"));
        assert!(!sent.contains("loop.mp4"));
    }
}

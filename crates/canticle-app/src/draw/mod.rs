//! Draw: live marks over the audience output (pen, highlighter, shapes, word highlight,
//! spotlight, laser).
//!
//! The operator draws on the preview with the mouse or trackpad (the Draw button above
//! the preview, or the D key). Phones and tablets draw from the Remote's `/draw` page
//! when Settings › Remote Control allows it. Both go through the validated `Board`.
//!
//! Marks follow the slide on the preview's output: they are painted on every audience
//! output showing that slide and on the preview, never on the stage display, and they
//! clear on the next slide. Turning Draw off clears them too.

pub(super) mod model;
mod paint;
mod toolbar;

use std::sync::Arc;
use std::time::{Duration, Instant};

use canticle_compositor::scene_paint::words::WordBox;
use eframe::egui;
use serde::{Deserialize, Serialize};

use model::{Board, Ink, Laser, Mark, Op, Point, Source, SpotSize, StrokeTool, Thickness, Tool};

use super::CanticleApp;

const SETTINGS_FILE: &str = "proworship-draw.json";
/// Phone batches waiting for the UI thread; more are refused with 503.
const REMOTE_QUEUE_CAPACITY: usize = 32;
/// Phone batches applied per frame.
const REMOTE_BATCHES_PER_FRAME: usize = 8;
/// How often phones' view of the marks is refreshed while something changes.
const VIEW_PUSH_INTERVAL: Duration = Duration::from_millis(100);
/// How often the slide's text is re-read for word boxes while the slide stays the same
/// (a live edit); a new slide is read at once. Re-reading builds the output's layers, so
/// it is not done every frame.
const WORDS_RECHECK: Duration = Duration::from_millis(250);
/// Pointer movement (canvas fraction) below which a stroke point is skipped.
const MIN_STEP: f32 = 0.002;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct DrawSettings {
    /// Phones and tablets may draw from the Remote's Draw page. Off by default.
    #[serde(rename = "phoneDrawing")]
    pub(super) phone_drawing: bool,
}

/// Which slide marks belong to: the preview output's show, layout and slide.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(super) struct SlideKey {
    source: Option<String>,
    layout: Option<String>,
    index: Option<usize>,
}

impl SlideKey {
    fn of(output: &super::OutputWindow) -> Self {
        SlideKey {
            source: output.source.clone(),
            layout: output.show_layout.clone(),
            index: output.slide_index,
        }
    }

    /// Whether `output` (or no output) shows this slide, without allocating.
    fn matches(&self, output: Option<&super::OutputWindow>) -> bool {
        match output {
            Some(o) => {
                self.index == o.slide_index
                    && self.source == o.source
                    && self.layout == o.show_layout
            }
            None => *self == SlideKey::default(),
        }
    }

    fn label(&self) -> String {
        format!(
            "{}|{}|{}",
            self.source.as_deref().unwrap_or(""),
            self.layout.as_deref().unwrap_or(""),
            self.index.map_or(String::new(), |i| i.to_string())
        )
    }
}

/// What outputs paint: shared through egui's context so output windows (which only see
/// their own `OutputWindow`) can find it.
#[derive(Clone, Debug, Default)]
struct DrawFrame {
    key: SlideKey,
    marks: Vec<Mark>,
    lasers: Vec<Laser>,
}

fn frame_id() -> egui::Id {
    egui::Id::unique("canticle_draw_frame")
}

/// The published marks in a form that can cross to the output process.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct WireFrame {
    key: SlideKey,
    marks: Vec<Mark>,
    /// Position, colour and start (wall-clock ms) of each fading laser dot.
    lasers: Vec<(Point, [u8; 3], u64)>,
}

/// What outputs paint right now, for the output process.
pub(super) fn wire_frame(ctx: &egui::Context) -> Option<WireFrame> {
    let frame = ctx.data(|d| d.get_temp::<Arc<DrawFrame>>(frame_id()))?;
    Some(WireFrame {
        key: frame.key.clone(),
        marks: frame.marks.clone(),
        lasers: frame
            .lasers
            .iter()
            .map(|l| (l.at, l.color, super::output_host::wall_ms(l.since)))
            .collect(),
    })
}

/// Make `frame` what `paint_output` draws in this process.
pub(super) fn install_wire_frame(ctx: &egui::Context, frame: Option<&WireFrame>) {
    let frame = frame.map_or_else(DrawFrame::default, |frame| DrawFrame {
        key: frame.key.clone(),
        marks: frame.marks.clone(),
        lasers: frame
            .lasers
            .iter()
            .map(|&(at, color, since)| Laser {
                at,
                color,
                since: super::output_host::from_wall_ms(since),
            })
            .collect(),
    });
    ctx.data_mut(|d| d.insert_temp(frame_id(), Arc::new(frame)));
}

/// A drag in progress on the preview.
#[derive(Clone, Copy, Debug)]
struct Gesture {
    id: u64,
    tool: Tool,
    start: Point,
    last: Point,
}

struct RemoteLink {
    hub: Arc<canticle_remote_server::Hub>,
    rx: tokio::sync::mpsc::Receiver<canticle_remote_server::draw::DrawBatch>,
    /// Last phone batch applied; phones drop their own copy of marks up to it.
    applied: u64,
    /// (board revision, words revision, applied batch, slide revision, live item) last pushed.
    pushed: Option<(u64, u64, u64, u64, Option<String>)>,
    pushed_at: Option<Instant>,
}

#[derive(Default)]
pub(super) struct DrawState {
    /// The operator's Draw mode: the preview takes the mouse and shows the toolbar.
    pub(super) on: bool,
    tool: Tool,
    ink: Ink,
    thickness: Thickness,
    spot: SpotSize,
    board: Board,
    slide: Option<SlideKey>,
    /// Live remote item id last pushed with the draw view.
    item_id: Option<String>,
    /// Bumped when `slide` changes, so per-frame checks compare a number, not the key.
    slide_rev: u64,
    words: Vec<WordBox>,
    /// `words`' rectangles, kept with them so each frame does not rebuild the list.
    word_rects: Vec<[f32; 4]>,
    words_input: Option<(u64, Vec<canticle_model::Item>)>,
    words_checked_at: Option<Instant>,
    words_job: Option<std::sync::mpsc::Receiver<Vec<WordBox>>>,
    /// Bumped when `words` changes.
    words_rev: u64,
    next_id: u64,
    gesture: Option<Gesture>,
    settings: DrawSettings,
    settings_loaded: bool,
    settings_error: Option<String>,
    remote: Option<RemoteLink>,
    /// (board revision, slide revision) last handed to the outputs.
    published: Option<(u64, u64)>,
}

impl DrawState {
    fn set_words(&mut self, words: Vec<WordBox>) {
        self.word_rects.clear();
        self.word_rects.extend(words.iter().map(|w| w.rect));
        self.words = words;
        self.words_rev += 1;
    }

    fn apply_local(&mut self, op: Op) -> bool {
        self.board
            .apply(Source::Local, op, &self.word_rects, Instant::now())
    }

    fn ink(&self) -> String {
        self.ink.name().to_owned()
    }

    /// Turns Draw mode on or off; off clears every mark.
    pub(super) fn set_on(&mut self, on: bool) {
        self.on = on;
        self.gesture = None;
        if !on {
            self.board.clear();
        }
    }

    pub(super) fn undo(&mut self) {
        self.board.undo();
    }

    pub(super) fn clear(&mut self) {
        self.board.clear();
    }

    fn active(&self) -> bool {
        self.on || self.settings.phone_drawing
    }

    /// The JSON phones see: the slide's word boxes and every kept mark.
    fn view_json(&self, key: &SlideKey, text: &str, applied: u64) -> String {
        let words: Vec<_> = self
            .words
            .iter()
            .map(|w| serde_json::json!({"t": w.text, "r": w.rect}))
            .collect();
        let marks: Vec<&Mark> = self.board.marks().collect();
        serde_json::json!({
            "seq": applied,
            "key": key.label(),
            "text": text,
            "item": self.item_id,
            "words": words,
            "marks": marks,
        })
        .to_string()
    }

    /// Starts, continues or ends a preview gesture. `pos` is where the pointer is on the
    /// canvas while the button is down; `None` once it is released.
    fn pointer(&mut self, pos: Option<Point>) {
        let Some(pos) = pos else {
            self.gesture = None;
            return;
        };
        let color = self.ink();
        let width = self.thickness.width();
        let started = self.gesture.is_none();
        let gesture = *self.gesture.get_or_insert_with(|| {
            self.next_id += 1;
            Gesture {
                id: self.next_id,
                tool: self.tool,
                start: pos,
                last: pos,
            }
        });
        let moved = (pos[0] - gesture.last[0]).hypot(pos[1] - gesture.last[1]) >= MIN_STEP;
        if !started && !moved {
            return;
        }
        if let Some(g) = &mut self.gesture {
            g.last = pos;
        }
        let op = match gesture.tool {
            Tool::Pen | Tool::Highlighter => Op::Stroke {
                id: gesture.id,
                tool: if gesture.tool == Tool::Pen {
                    StrokeTool::Pen
                } else {
                    StrokeTool::Highlighter
                },
                color,
                width,
                points: vec![pos],
            },
            Tool::Word if started => Op::Word {
                x: pos[0],
                y: pos[1],
                color,
            },
            Tool::Word => return,
            Tool::Spotlight => Op::Spot {
                x: pos[0],
                y: pos[1],
                size: self.spot,
            },
            Tool::Laser => Op::Laser {
                x: pos[0],
                y: pos[1],
                color,
            },
            Tool::Line | Tool::Arrow | Tool::Box | Tool::Ellipse if started => return,
            tool => Op::Shape {
                id: gesture.id,
                shape: tool.shape().unwrap_or(model::ShapeKind::Line),
                color,
                width,
                from: gesture.start,
                to: pos,
            },
        };
        self.apply_local(op);
    }
}

fn load_settings(config_dir: &std::path::Path) -> (DrawSettings, Option<String>) {
    let (settings, warning) =
        canticle_store::load_with_backup::<DrawSettings>(&config_dir.join(SETTINGS_FILE));
    (settings.unwrap_or_default(), warning)
}

impl CanticleApp {
    pub(super) fn reload_draw_settings(&mut self, config_dir: &std::path::Path) {
        let (settings, warning) = load_settings(config_dir);
        self.draw.settings = settings;
        self.draw.settings_error = warning;
        self.draw.settings_loaded = true;
    }

    /// Once a frame, before outputs paint: the D shortcut, clearing on slide change,
    /// phone batches, and handing the marks to every output.
    pub(super) fn draw_tick(&mut self, ctx: &egui::Context) {
        if !self.draw.settings_loaded {
            self.draw.settings_loaded = true;
            if let Ok(paths) = &self.paths {
                let (settings, warning) = load_settings(&paths.config_dir);
                self.draw.settings = settings;
                self.draw.settings_error = warning;
            }
        }
        if !self.edit_mode
            && !self.show_settings
            && !ctx.text_edit_focused()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::D))
        {
            let on = !self.draw.on;
            self.draw.set_on(on);
        }

        let preview = self.preview_output_index();
        let output = preview.and_then(|i| self.outputs.get(i));
        if !self
            .draw
            .slide
            .as_ref()
            .is_some_and(|key| key.matches(output))
        {
            self.draw.slide = Some(output.map(SlideKey::of).unwrap_or_default());
            self.draw.slide_rev += 1;
            self.draw.board.clear();
            self.draw.gesture = None;
        }
        let now = Instant::now();
        if self.draw.active() {
            self.refresh_words(preview, now);
        }
        self.draw_remote(ctx, preview);

        let fading = self.draw.board.prune_lasers(now);
        let state = (self.draw.board.revision(), self.draw.slide_rev);
        if fading || self.draw.published != Some(state) {
            self.draw.published = Some(state);
            let frame = DrawFrame {
                key: self.draw.slide.clone().unwrap_or_default(),
                marks: self.draw.board.marks().cloned().collect(),
                lasers: self.draw.board.lasers().to_vec(),
            };
            ctx.data_mut(|d| d.insert_temp(frame_id(), Arc::new(frame)));
        }
        if fading {
            ctx.request_repaint();
        }
    }

    /// Word boxes for the slide, worked out on a background thread (shaping text the
    /// first time scans the system fonts).
    /// Reads the slide's text again on a new slide, or every `WORDS_RECHECK` otherwise.
    fn refresh_words(&mut self, preview: Option<usize>, now: Instant) {
        let draw = &mut self.draw;
        if let Some(rx) = &draw.words_job {
            match rx.try_recv() {
                Ok(words) => {
                    draw.set_words(words);
                    draw.words_job = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => draw.words_job = None,
            }
        }
        let new_slide = draw
            .words_input
            .as_ref()
            .is_none_or(|(rev, _)| *rev != draw.slide_rev);
        let due = draw
            .words_checked_at
            .is_none_or(|at| now.saturating_duration_since(at) >= WORDS_RECHECK);
        if !new_slide && !due {
            return;
        }
        draw.words_checked_at = Some(now);
        let items = preview
            .and_then(|i| self.outputs.get(i))
            .map(super::output_view::live_items)
            .unwrap_or_default();
        let input = (draw.slide_rev, items);
        if draw.words_input.as_ref() == Some(&input) {
            return;
        }
        draw.set_words(Vec::new());
        let (tx, rx) = std::sync::mpsc::channel();
        let items = input.1.clone();
        draw.words_input = Some(input);
        draw.words_job = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(canticle_compositor::scene_paint::words::word_boxes(&items));
        });
    }

    #[cfg(test)]
    pub(super) fn apply_scoped_draw_for_test(
        &mut self,
        item_scope: Option<String>,
        ops: Vec<serde_json::Value>,
    ) {
        if !self.allow_output(super::practice::OutputPath::PhoneRemote) {
            return;
        }
        let live_scope = self.remote_item_id();
        let scope_ok = item_scope
            .as_deref()
            .is_none_or(|scope| live_scope.as_deref() == Some(scope));
        if scope_ok {
            self.draw
                .board
                .apply_json(Source::Remote, &ops, &self.draw.word_rects, Instant::now());
        }
    }

    #[cfg(test)]
    pub(super) fn draw_mark_count(&self) -> usize {
        self.draw.board.marks().count()
    }

    fn draw_remote(&mut self, ctx: &egui::Context, preview: Option<usize>) {
        let restoring = self.restore_running();
        let Some(server) = &self.remote_server else {
            self.draw.remote = None;
            return;
        };
        if !self
            .draw
            .remote
            .as_ref()
            .is_some_and(|link| Arc::ptr_eq(&link.hub, &server.hub))
        {
            let wake = ctx.clone();
            server
                .hub
                .set_draw_waker(Arc::new(move || wake.request_repaint()));
            self.draw.remote = Some(RemoteLink {
                rx: server.hub.draw_batches(REMOTE_QUEUE_CAPACITY),
                hub: server.hub.clone(),
                applied: 0,
                pushed: None,
                pushed_at: None,
            });
        }
        let enabled = self.draw.settings.phone_drawing;
        if self.draw.remote.is_none() {
            return;
        }
        if let Some(link) = &self.draw.remote {
            link.hub.set_draw_enabled(enabled);
        }
        let live_scope = self.remote_item_id();
        self.draw.item_id = live_scope.clone();
        let practice_block = !self.allow_output(super::practice::OutputPath::PhoneRemote);
        let draw = &mut self.draw;
        let Some(link) = &mut draw.remote else {
            return;
        };
        for _ in 0..REMOTE_BATCHES_PER_FRAME {
            let Ok(batch) = link.rx.try_recv() else { break };
            let scope_ok = batch
                .item_scope
                .as_deref()
                .is_none_or(|scope| live_scope.as_deref() == Some(scope));
            if enabled && !restoring && !practice_block && scope_ok {
                draw.board
                    .apply_json(Source::Remote, &batch.ops, &draw.word_rects, Instant::now());
            }
            link.applied = batch.seq;
        }
        if !enabled || practice_block {
            return;
        }
        let state = (
            draw.board.revision(),
            draw.words_rev,
            link.applied,
            draw.slide_rev,
            draw.item_id.clone(),
        );
        let due = link
            .pushed_at
            .is_none_or(|at| at.elapsed() >= VIEW_PUSH_INTERVAL);
        if link.pushed.as_ref() != Some(&state) && due {
            let applied = link.applied;
            let hub = link.hub.clone();
            link.pushed = Some(state);
            link.pushed_at = Some(Instant::now());
            let text = preview
                .and_then(|i| self.outputs.get(i))
                .map_or("", |o| o.text.as_str());
            let key = draw.slide.clone().unwrap_or_default();
            hub.push_draw_view(draw.view_json(&key, text, applied));
        }
    }

    /// The Draw toggle and toolbar around the preview, and drawing on it. `area` is the
    /// preview's whole row, with free space above and below the picture.
    pub(super) fn draw_preview(
        &mut self,
        ui: &mut egui::Ui,
        preview: egui::Rect,
        area: egui::Rect,
    ) {
        let top = egui::Rect::from_min_max(
            egui::pos2(preview.left(), area.top()),
            egui::pos2(preview.right(), preview.top()),
        );
        let bottom = egui::Rect::from_min_max(
            egui::pos2(preview.left(), preview.bottom()),
            egui::pos2(preview.right(), area.bottom()),
        );
        toolbar::show(ui, &mut self.draw, top, bottom);
        if !self.draw.on {
            return;
        }
        let response = ui.interact(
            preview,
            ui.scope_id().with("draw_on_preview"),
            egui::Sense::click_and_drag(),
        );
        let canvas = paint::canvas_rect(preview);
        let pos = response
            .is_pointer_button_down_on()
            .then(|| response.interact_pointer_pos())
            .flatten()
            .map(|p| paint::to_canvas(canvas, p));
        self.draw.pointer(pos);
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        ui.painter().rect_stroke(
            preview,
            0.0,
            egui::Stroke::new(1.5, super::theme::ACCENT),
            egui::StrokeKind::Inside,
        );
    }

    /// Settings › Remote Control: allow drawing from phones, and where to open it.
    pub(super) fn draw_remote_settings(&mut self, ui: &mut egui::Ui) {
        use super::settings_window::{footnote, group, heading, switch};
        heading(ui, "Drawing");
        let mut allowed = self.draw.settings.phone_drawing;
        let mut toggled = false;
        group(ui, |f| {
            f.row("Allow drawing from phones", |ui| {
                toggled = switch(ui, &mut allowed).changed();
            });
        });
        let address = super::remote_urls(self.remote_listen_port())
            .into_iter()
            .next()
            .map_or("/draw".to_owned(), |url| format!("{url}/draw"));
        footnote(ui, &format!("Draw on the audience screen from a phone or tablet: open {address} and enter the same PIN. Marks clear on the next slide. The stage display never shows them."));
        if let Some(error) = &self.draw.settings_error {
            ui.colored_label(super::theme::SYS_RED, error);
        }
        if toggled {
            self.draw.settings.phone_drawing = allowed;
            if let Ok(paths) = &self.paths {
                self.draw.settings_error = canticle_store::save_prefs(
                    &paths.config_dir.join(SETTINGS_FILE),
                    &self.draw.settings,
                )
                .err()
                .map(|e| format!("Could not save the drawing setting: {e}"));
            }
            if !allowed {
                self.draw.board.clear();
            }
        }
    }
}

/// True when this audience output is showing Draw marks or lasers. Lasers fade, and a
/// stroke can grow between NDI frames, so the feed treats that as a live picture.
pub(super) fn marks_visible_on_output(ctx: &egui::Context, output: &super::OutputWindow) -> bool {
    ctx.data(|d| d.get_temp::<Arc<DrawFrame>>(frame_id()))
        .is_some_and(|frame| {
            frame.key.matches(Some(output)) && (!frame.marks.is_empty() || !frame.lasers.is_empty())
        })
}

/// Paints the marks on an audience output or the preview, when it shows the slide the
/// marks belong to. Not called for the stage display.
pub(super) fn paint_output(ui: &egui::Ui, rect: egui::Rect, output: &super::OutputWindow) {
    let Some(frame) = ui.ctx().data(|d| d.get_temp::<Arc<DrawFrame>>(frame_id())) else {
        return;
    };
    if !frame.key.matches(Some(output)) {
        return;
    }
    if paint::paint(
        ui.painter(),
        rect,
        &frame.marks,
        &frame.lasers,
        Instant::now(),
    ) {
        ui.ctx().request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragging_with_the_pen_makes_one_growing_stroke() {
        let mut draw = DrawState::default();
        draw.set_on(true);
        draw.pointer(Some([0.1, 0.1]));
        draw.pointer(Some([0.1005, 0.1])); // too small a step
        draw.pointer(Some([0.2, 0.2]));
        draw.pointer(None);
        draw.pointer(Some([0.5, 0.5]));
        draw.pointer(None);
        let marks: Vec<_> = draw.board.marks().collect();
        assert_eq!(marks.len(), 2);
        assert!(
            matches!(marks[0], Mark::Stroke { points, highlighter: false, .. } if points.len() == 2)
        );
    }

    #[test]
    fn a_shape_appears_once_the_pointer_moves_and_follows_it() {
        let mut draw = DrawState {
            tool: Tool::Arrow,
            ink: Ink::Red,
            ..Default::default()
        };
        draw.pointer(Some([0.1, 0.1]));
        assert_eq!(draw.board.marks().count(), 0);
        draw.pointer(Some([0.3, 0.3]));
        draw.pointer(Some([0.6, 0.2]));
        draw.pointer(None);
        let marks: Vec<_> = draw.board.marks().collect();
        assert_eq!(marks.len(), 1);
        assert!(
            matches!(marks[0], Mark::Shape { shape: model::ShapeKind::Arrow, from, to, color, .. }
            if *from == [0.1, 0.1] && *to == [0.6, 0.2] && *color == Ink::Red.rgb())
        );
    }

    #[test]
    fn word_taps_toggle_using_the_slides_word_boxes() {
        let mut draw = DrawState {
            tool: Tool::Word,
            ..Default::default()
        };
        draw.set_words(vec![WordBox {
            text: "grace".into(),
            rect: [0.4, 0.4, 0.2, 0.1],
        }]);
        draw.pointer(Some([0.5, 0.45]));
        draw.pointer(Some([0.55, 0.45])); // dragging doesn't toggle again
        draw.pointer(None);
        assert_eq!(draw.board.marks().count(), 1);
        draw.pointer(Some([0.5, 0.45]));
        draw.pointer(None);
        assert_eq!(draw.board.marks().count(), 0);
    }

    #[test]
    fn turning_draw_off_clears_the_marks() {
        let mut draw = DrawState::default();
        draw.set_on(true);
        draw.pointer(Some([0.5, 0.5]));
        draw.pointer(None);
        assert!(!draw.board.is_empty());
        draw.set_on(false);
        assert!(draw.board.is_empty());
    }

    #[test]
    fn slide_keys_match_outputs_without_building_a_new_key() {
        let mut output =
            super::super::OutputWindow::blank(egui::ViewportId::from_hash_of("draw-key-test"));
        let output = &mut output;
        output.source = Some("show".into());
        output.slide_index = Some(3);
        let key = SlideKey::of(output);
        assert!(key.matches(Some(output)));
        output.slide_index = Some(4);
        assert!(!key.matches(Some(output)));
        assert!(SlideKey::default().matches(None));
        assert!(!key.matches(None));
    }

    #[test]
    fn the_phone_view_lists_words_marks_and_the_last_applied_batch() {
        let mut draw = DrawState {
            words: vec![WordBox {
                text: "Holy".into(),
                rect: [0.1, 0.2, 0.1, 0.05],
            }],
            ..Default::default()
        };
        draw.pointer(Some([0.5, 0.5]));
        let key = SlideKey {
            source: Some("show".into()),
            layout: None,
            index: Some(2),
        };
        let view: serde_json::Value =
            serde_json::from_str(&draw.view_json(&key, "Holy holy", 7)).unwrap();
        assert_eq!(view["seq"], 7);
        assert_eq!(view["key"], "show||2");
        assert_eq!(view["words"][0]["t"], "Holy");
        assert_eq!(view["marks"][0]["kind"], "stroke");
    }

    #[test]
    fn drawing_settings_are_off_by_default_and_keep_unknown_keys() {
        let dir = std::env::temp_dir().join(format!("canticle-draw-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(load_settings(&dir).0, DrawSettings::default());
        assert!(!DrawSettings::default().phone_drawing);
        let path = dir.join(SETTINGS_FILE);
        std::fs::write(&path, r#"{"phoneDrawing":true,"fromTheFuture":1}"#).unwrap();
        let (settings, warning) = load_settings(&dir);
        assert!(settings.phone_drawing && warning.is_none());
        canticle_store::save_prefs(&path, &settings).unwrap();
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(saved["fromTheFuture"], 1);
        assert_eq!(saved["phoneDrawing"], true);
    }
}

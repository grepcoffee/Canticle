//! Draw's marks and the operations that change them. Pure and GPU-free.
//!
//! Every position is a fraction of the 16:9 slide canvas (0–1 on both axes), so the
//! same marks land in the same place on the operator preview, every audience output
//! and a phone. Operations come from the operator's mouse or from phones; both go
//! through `Board::apply`, which validates and clamps every field first.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// A stroke keeps at most this many points; later points are dropped.
pub const MAX_POINTS_PER_STROKE: usize = 400;
/// A phone may send at most this many operations in one request.
pub const MAX_OPS_PER_BATCH: usize = 200;
/// Marks on one slide; past this, new marks are refused until Undo or Clear.
pub const MAX_MARKS: usize = 300;
pub const MIN_WIDTH: f32 = 1.0;
pub const MAX_WIDTH: f32 = 30.0;
/// Highlighter ink opacity and how much wider than the pen it draws.
pub const HIGHLIGHTER_ALPHA: f32 = 0.4;
pub const HIGHLIGHTER_SCALE: f32 = 3.5;
/// Fill opacity of a word highlight.
pub const WORD_ALPHA: f32 = 0.5;
/// How dark the spotlight makes everything outside its circle.
pub const SPOT_DIM: f32 = 0.72;
/// A laser dot fades out over this long and is never kept.
pub const LASER_FADE: Duration = Duration::from_millis(900);
const MAX_LASERS: usize = 64;

pub type Point = [f32; 2];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    #[default]
    Pen,
    Highlighter,
    Word,
    Spotlight,
    Line,
    Arrow,
    Box,
    Ellipse,
    Laser,
}

impl Tool {
    pub const ALL: [Tool; 9] = [
        Tool::Pen,
        Tool::Highlighter,
        Tool::Word,
        Tool::Spotlight,
        Tool::Line,
        Tool::Arrow,
        Tool::Box,
        Tool::Ellipse,
        Tool::Laser,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Tool::Pen => "Pen",
            Tool::Highlighter => "Highlighter",
            Tool::Word => "Highlight a word (tap it again to remove)",
            Tool::Spotlight => "Spotlight",
            Tool::Line => "Line",
            Tool::Arrow => "Arrow",
            Tool::Box => "Box",
            Tool::Ellipse => "Circle",
            Tool::Laser => "Laser pointer (fades, not kept)",
        }
    }

    pub fn shape(self) -> Option<ShapeKind> {
        match self {
            Tool::Line => Some(ShapeKind::Line),
            Tool::Arrow => Some(ShapeKind::Arrow),
            Tool::Box => Some(ShapeKind::Box),
            Tool::Ellipse => Some(ShapeKind::Ellipse),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ink {
    #[default]
    Yellow,
    Red,
    Green,
    Blue,
    White,
}

impl Ink {
    pub const ALL: [Ink; 5] = [Ink::Yellow, Ink::Red, Ink::Green, Ink::Blue, Ink::White];

    pub fn rgb(self) -> [u8; 3] {
        match self {
            Ink::Yellow => [0xFF, 0xD6, 0x0A],
            Ink::Red => [0xFF, 0x45, 0x3A],
            Ink::Green => [0x32, 0xD7, 0x4B],
            Ink::Blue => [0x2F, 0x8C, 0xFF],
            Ink::White => [0xFF, 0xFF, 0xFF],
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Ink::Yellow => "yellow",
            Ink::Red => "red",
            Ink::Green => "green",
            Ink::Blue => "blue",
            Ink::White => "white",
        }
    }
}

/// A colour from the wire: a palette name or `#rrggbb`.
pub fn parse_color(value: &str) -> Option<[u8; 3]> {
    let value = value.trim();
    if let Some(ink) = Ink::ALL
        .into_iter()
        .find(|ink| ink.name().eq_ignore_ascii_case(value))
    {
        return Some(ink.rgb());
    }
    let hex = value.strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Thickness {
    Thin,
    #[default]
    Medium,
    Thick,
}

impl Thickness {
    pub const ALL: [Thickness; 3] = [Thickness::Thin, Thickness::Medium, Thickness::Thick];

    pub fn width(self) -> f32 {
        match self {
            Thickness::Thin => 3.0,
            Thickness::Medium => 6.0,
            Thickness::Thick => 11.0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Thickness::Thin => "Thin",
            Thickness::Medium => "Medium",
            Thickness::Thick => "Thick",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpotSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl SpotSize {
    pub const ALL: [SpotSize; 3] = [SpotSize::Small, SpotSize::Medium, SpotSize::Large];

    /// Radius as a fraction of the canvas width.
    pub fn radius(self) -> f32 {
        match self {
            SpotSize::Small => 0.07,
            SpotSize::Medium => 0.12,
            SpotSize::Large => 0.20,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SpotSize::Small => "Small spotlight",
            SpotSize::Medium => "Medium spotlight",
            SpotSize::Large => "Large spotlight",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShapeKind {
    Line,
    Arrow,
    Box,
    Ellipse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StrokeTool {
    Pen,
    Highlighter,
}

/// A mark that stays on the slide until Undo, Clear or the next slide.
#[derive(Deserialize, Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Mark {
    Stroke {
        highlighter: bool,
        color: [u8; 3],
        width: f32,
        points: Vec<Point>,
    },
    Shape {
        shape: ShapeKind,
        color: [u8; 3],
        width: f32,
        from: Point,
        to: Point,
    },
    /// A translucent box over one word; `word` indexes the slide's word boxes.
    Word {
        word: usize,
        color: [u8; 3],
        rect: [f32; 4],
    },
    /// Dims everything outside a circle; `radius` is a fraction of the canvas width.
    Spot { center: Point, radius: f32 },
}

/// One operation, as phones send it (JSON with an `op` field) and the preview makes it.
/// `id` names a stroke or shape so later operations can extend or reshape it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    Stroke {
        id: u64,
        tool: StrokeTool,
        color: String,
        width: f32,
        points: Vec<Point>,
    },
    Shape {
        id: u64,
        shape: ShapeKind,
        color: String,
        width: f32,
        from: Point,
        to: Point,
    },
    Word {
        x: f32,
        y: f32,
        color: String,
    },
    Laser {
        x: f32,
        y: f32,
        color: String,
    },
    Spot {
        x: f32,
        y: f32,
        size: SpotSize,
    },
    SpotOff,
    Remove {
        id: u64,
    },
    Undo,
    Clear,
}

impl Op {
    /// Reads one operation from JSON; `None` when it is malformed or unknown.
    pub fn from_json(value: &serde_json::Value) -> Option<Op> {
        Op::deserialize(value).ok()
    }
}

/// Who made a mark; ids from the preview and from phones never collide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Local,
    Remote,
}

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    key: Option<(Source, u64)>,
    mark: Mark,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Laser {
    pub at: Point,
    pub color: [u8; 3],
    pub since: Instant,
}

impl Laser {
    /// 1 when fresh, 0 once `LASER_FADE` has passed.
    pub fn alpha(&self, now: Instant) -> f32 {
        let age = now.saturating_duration_since(self.since).as_secs_f32();
        (1.0 - age / LASER_FADE.as_secs_f32()).clamp(0.0, 1.0)
    }
}

/// The marks on the current slide.
#[derive(Clone, Debug, Default)]
pub struct Board {
    entries: Vec<Entry>,
    lasers: Vec<Laser>,
    /// Bumped on every change to the kept marks.
    revision: u64,
}

fn finite_point(p: Point) -> Option<Point> {
    (p[0].is_finite() && p[1].is_finite()).then(|| [p[0].clamp(0.0, 1.0), p[1].clamp(0.0, 1.0)])
}

fn clamp_width(width: f32) -> Option<f32> {
    width.is_finite().then(|| width.clamp(MIN_WIDTH, MAX_WIDTH))
}

fn contains(rect: &[f32; 4], p: Point, pad: f32) -> bool {
    let [x, y, w, h] = *rect;
    p[0] >= x - pad && p[0] <= x + w + pad && p[1] >= y - pad && p[1] <= y + h + pad
}

impl Board {
    pub fn marks(&self) -> impl Iterator<Item = &Mark> {
        self.entries.iter().map(|e| &e.mark)
    }

    pub fn lasers(&self) -> &[Laser] {
        &self.lasers
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.lasers.is_empty()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn changed(&mut self) -> bool {
        self.revision += 1;
        true
    }

    /// Removes every mark and laser dot. Returns whether anything was there.
    pub fn clear(&mut self) -> bool {
        let had = !self.is_empty();
        self.entries.clear();
        self.lasers.clear();
        had && self.changed()
    }

    pub fn undo(&mut self) -> bool {
        self.entries.pop().is_some() && self.changed()
    }

    /// Drops faded laser dots; true while any is still showing.
    pub fn prune_lasers(&mut self, now: Instant) -> bool {
        self.lasers.retain(|laser| laser.alpha(now) > 0.0);
        !self.lasers.is_empty()
    }

    fn find(&self, key: (Source, u64)) -> Option<usize> {
        self.entries.iter().rposition(|e| e.key == Some(key))
    }

    fn push(&mut self, key: Option<(Source, u64)>, mark: Mark) -> bool {
        if self.entries.len() >= MAX_MARKS {
            return false;
        }
        self.entries.push(Entry { key, mark });
        self.changed()
    }

    /// Applies one operation after validating it. `words` are the current slide's word
    /// boxes (for word highlights). Returns whether the kept marks or lasers changed.
    pub fn apply(&mut self, source: Source, op: Op, words: &[[f32; 4]], now: Instant) -> bool {
        match op {
            Op::Stroke {
                id,
                tool,
                color,
                width,
                points,
            } => {
                let (Some(color), Some(width)) = (parse_color(&color), clamp_width(width)) else {
                    return false;
                };
                let mut points: Vec<Point> = points
                    .into_iter()
                    .take(MAX_POINTS_PER_STROKE)
                    .filter_map(finite_point)
                    .collect();
                if points.is_empty() {
                    return false;
                }
                let key = (source, id);
                if let Some(index) = self.find(key) {
                    if let Mark::Stroke { points: kept, .. } = &mut self.entries[index].mark {
                        let room = MAX_POINTS_PER_STROKE.saturating_sub(kept.len());
                        if room == 0 {
                            return false;
                        }
                        points.truncate(room);
                        kept.extend(points);
                        return self.changed();
                    }
                    return false;
                }
                self.push(
                    Some(key),
                    Mark::Stroke {
                        highlighter: tool == StrokeTool::Highlighter,
                        color,
                        width,
                        points,
                    },
                )
            }
            Op::Shape {
                id,
                shape,
                color,
                width,
                from,
                to,
            } => {
                let (Some(color), Some(width), Some(from), Some(to)) = (
                    parse_color(&color),
                    clamp_width(width),
                    finite_point(from),
                    finite_point(to),
                ) else {
                    return false;
                };
                let mark = Mark::Shape {
                    shape,
                    color,
                    width,
                    from,
                    to,
                };
                let key = (source, id);
                match self.find(key) {
                    Some(index) if matches!(self.entries[index].mark, Mark::Shape { .. }) => {
                        if self.entries[index].mark == mark {
                            return false;
                        }
                        self.entries[index].mark = mark;
                        self.changed()
                    }
                    Some(_) => false,
                    None => self.push(Some(key), mark),
                }
            }
            Op::Word { x, y, color } => {
                let (Some(color), Some(at)) = (parse_color(&color), finite_point([x, y])) else {
                    return false;
                };
                // The word under the point, else one within a small reach of it.
                let Some(word) = words
                    .iter()
                    .position(|rect| contains(rect, at, 0.0))
                    .or_else(|| words.iter().position(|rect| contains(rect, at, 0.01)))
                else {
                    return false;
                };
                if let Some(index) = self
                    .entries
                    .iter()
                    .position(|e| matches!(e.mark, Mark::Word { word: w, .. } if w == word))
                {
                    self.entries.remove(index);
                    return self.changed();
                }
                let rect = words[word];
                if !rect.iter().all(|v| v.is_finite()) {
                    return false;
                }
                self.push(None, Mark::Word { word, color, rect })
            }
            Op::Laser { x, y, color } => {
                let (Some(color), Some(at)) = (parse_color(&color), finite_point([x, y])) else {
                    return false;
                };
                if self.lasers.len() >= MAX_LASERS {
                    self.lasers.remove(0);
                }
                self.lasers.push(Laser {
                    at,
                    color,
                    since: now,
                });
                true
            }
            Op::Spot { x, y, size } => {
                let Some(center) = finite_point([x, y]) else {
                    return false;
                };
                let mark = Mark::Spot {
                    center,
                    radius: size.radius(),
                };
                match self
                    .entries
                    .iter()
                    .position(|e| matches!(e.mark, Mark::Spot { .. }))
                {
                    Some(index) if self.entries[index].mark == mark => false,
                    Some(index) => {
                        self.entries[index].mark = mark;
                        self.changed()
                    }
                    None => self.push(None, mark),
                }
            }
            Op::SpotOff => {
                let before = self.entries.len();
                self.entries
                    .retain(|e| !matches!(e.mark, Mark::Spot { .. }));
                self.entries.len() != before && self.changed()
            }
            Op::Remove { id } => {
                let before = self.entries.len();
                self.entries.retain(|e| e.key != Some((source, id)));
                self.entries.len() != before && self.changed()
            }
            // Phones undo with `Remove { id }`, naming their own stroke. A bare Undo from a
            // phone (an older page) takes back only the newest phone mark, never one made
            // on the preview.
            Op::Undo => match source {
                Source::Local => self.undo(),
                Source::Remote => match self
                    .entries
                    .iter()
                    .rposition(|e| matches!(e.key, Some((Source::Remote, _))))
                {
                    Some(index) => {
                        self.entries.remove(index);
                        self.changed()
                    }
                    None => false,
                },
            },
            Op::Clear => self.clear(),
        }
    }

    /// Applies a phone's batch: at most `MAX_OPS_PER_BATCH` operations, each checked;
    /// malformed ones are skipped. Returns how many changed something.
    pub fn apply_json(
        &mut self,
        source: Source,
        ops: &[serde_json::Value],
        words: &[[f32; 4]],
        now: Instant,
    ) -> usize {
        ops.iter()
            .take(MAX_OPS_PER_BATCH)
            .filter_map(Op::from_json)
            .filter(|op| self.apply(source, op.clone(), words, now))
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn stroke(id: u64, points: Vec<Point>) -> Op {
        Op::Stroke {
            id,
            tool: StrokeTool::Pen,
            color: "yellow".into(),
            width: 6.0,
            points,
        }
    }

    fn now() -> Instant {
        Instant::now()
    }

    const WORDS: [[f32; 4]; 2] = [[0.1, 0.4, 0.2, 0.1], [0.35, 0.4, 0.15, 0.1]];

    #[test]
    fn strokes_with_the_same_id_grow_and_others_start_new_marks() {
        let mut board = Board::default();
        let t = now();
        assert!(board.apply(Source::Local, stroke(1, vec![[0.1, 0.1]]), &[], t));
        assert!(board.apply(
            Source::Local,
            stroke(1, vec![[0.2, 0.2], [0.3, 0.3]]),
            &[],
            t
        ));
        assert!(board.apply(Source::Remote, stroke(1, vec![[0.5, 0.5]]), &[], t));
        let marks: Vec<_> = board.marks().collect();
        assert_eq!(marks.len(), 2, "a phone's id 1 is not the preview's id 1");
        match marks[0] {
            Mark::Stroke { points, .. } => assert_eq!(points.len(), 3),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_stroke_is_capped_at_its_point_limit() {
        let mut board = Board::default();
        let t = now();
        let many = vec![[0.5, 0.5]; MAX_POINTS_PER_STROKE + 50];
        assert!(board.apply(Source::Local, stroke(7, many), &[], t));
        assert!(!board.apply(Source::Local, stroke(7, vec![[0.1, 0.1]]), &[], t));
        let Some(Mark::Stroke { points, .. }) = board.marks().next() else {
            panic!()
        };
        assert_eq!(points.len(), MAX_POINTS_PER_STROKE);
    }

    #[test]
    fn coordinates_and_widths_are_clamped_and_bad_values_refused() {
        let mut board = Board::default();
        let t = now();
        let op = Op::Stroke {
            id: 1,
            tool: StrokeTool::Highlighter,
            color: "#00ff00".into(),
            width: 500.0,
            points: vec![[-3.0, 0.5], [f32::NAN, 0.2], [2.0, 9.0]],
        };
        assert!(board.apply(Source::Remote, op, &[], t));
        let Some(Mark::Stroke {
            highlighter,
            color,
            width,
            points,
        }) = board.marks().next()
        else {
            panic!()
        };
        assert!(highlighter);
        assert_eq!(*color, [0, 255, 0]);
        assert_eq!(*width, MAX_WIDTH);
        assert_eq!(points, &vec![[0.0, 0.5], [1.0, 1.0]]);

        let bad_color = Op::Laser {
            x: 0.5,
            y: 0.5,
            color: "url(evil)".into(),
        };
        assert!(!board.apply(Source::Remote, bad_color, &[], t));
        let bad_width = Op::Shape {
            id: 2,
            shape: ShapeKind::Box,
            color: "red".into(),
            width: f32::INFINITY,
            from: [0.1, 0.1],
            to: [0.2, 0.2],
        };
        assert!(!board.apply(Source::Remote, bad_width, &[], t));
        let thin = Op::Shape {
            id: 3,
            shape: ShapeKind::Box,
            color: "red".into(),
            width: 0.0,
            from: [0.1, 0.1],
            to: [0.2, 0.2],
        };
        assert!(board.apply(Source::Remote, thin, &[], t));
        assert!(
            matches!(board.marks().last(), Some(Mark::Shape { width, .. }) if *width == MIN_WIDTH)
        );
    }

    #[test]
    fn colours_parse_names_and_hex_only() {
        assert_eq!(parse_color("Yellow"), Some(Ink::Yellow.rgb()));
        assert_eq!(parse_color("#FFFFFF"), Some([255, 255, 255]));
        assert_eq!(parse_color("#fff"), None);
        assert_eq!(parse_color("#gggggg"), None);
        assert_eq!(parse_color("#ééé"), None);
        assert_eq!(parse_color("pink"), None);
    }

    #[test]
    fn a_shape_with_the_same_id_is_reshaped_while_dragging() {
        let mut board = Board::default();
        let t = now();
        let shape = |to| Op::Shape {
            id: 4,
            shape: ShapeKind::Arrow,
            color: "white".into(),
            width: 3.0,
            from: [0.1, 0.1],
            to,
        };
        assert!(board.apply(Source::Local, shape([0.2, 0.2]), &[], t));
        assert!(board.apply(Source::Local, shape([0.6, 0.4]), &[], t));
        assert!(!board.apply(Source::Local, shape([0.6, 0.4]), &[], t));
        assert_eq!(board.marks().count(), 1);
        assert!(matches!(board.marks().next(), Some(Mark::Shape { to, .. }) if *to == [0.6, 0.4]));
    }

    #[test]
    fn tapping_a_word_highlights_it_and_tapping_again_removes_it() {
        let mut board = Board::default();
        let t = now();
        let tap = |x| Op::Word {
            x,
            y: 0.45,
            color: "yellow".into(),
        };
        assert!(board.apply(Source::Remote, tap(0.4), &WORDS, t));
        assert!(
            matches!(board.marks().next(), Some(Mark::Word { word: 1, rect, .. }) if *rect == WORDS[1])
        );
        assert!(board.apply(Source::Local, tap(0.45), &WORDS, t));
        assert!(board.is_empty());
        assert!(
            !board.apply(Source::Local, tap(0.9), &WORDS, t),
            "no word there"
        );
        assert!(
            !board.apply(Source::Local, tap(0.4), &[], t),
            "slide has no words"
        );
    }

    #[test]
    fn one_spotlight_moves_and_resizes_and_can_be_turned_off() {
        let mut board = Board::default();
        let t = now();
        let spot = |x, size| Op::Spot { x, y: 0.5, size };
        assert!(board.apply(Source::Local, spot(0.3, SpotSize::Small), &[], t));
        assert!(board.apply(Source::Local, spot(0.6, SpotSize::Large), &[], t));
        assert_eq!(board.marks().count(), 1);
        assert!(
            matches!(board.marks().next(), Some(Mark::Spot { center, radius }) if *center == [0.6, 0.5] && *radius == 0.20)
        );
        assert!(board.apply(Source::Local, Op::SpotOff, &[], t));
        assert!(!board.apply(Source::Local, Op::SpotOff, &[], t));
    }

    #[test]
    fn laser_dots_fade_and_are_never_kept() {
        let mut board = Board::default();
        let t = now();
        let laser = Op::Laser {
            x: 0.5,
            y: 0.5,
            color: "red".into(),
        };
        let revision = board.revision();
        assert!(board.apply(Source::Remote, laser, &[], t));
        assert_eq!(board.revision(), revision, "lasers don't change kept marks");
        assert_eq!(board.marks().count(), 0);
        assert!(board.lasers()[0].alpha(t + Duration::from_millis(450)) > 0.4);
        assert!(board.prune_lasers(t + Duration::from_millis(100)));
        assert!(!board.prune_lasers(t + LASER_FADE));
        assert!(board.is_empty());
    }

    #[test]
    fn undo_remove_and_clear() {
        let mut board = Board::default();
        let t = now();
        board.apply(Source::Local, stroke(1, vec![[0.1, 0.1]]), &[], t);
        board.apply(Source::Remote, stroke(2, vec![[0.2, 0.2]]), &[], t);
        board.apply(Source::Remote, stroke(3, vec![[0.3, 0.3]]), &[], t);
        assert!(board.apply(Source::Remote, Op::Undo, &[], t));
        assert_eq!(board.marks().count(), 2);
        assert!(
            !board.apply(Source::Remote, Op::Remove { id: 1 }, &[], t),
            "not the phone's"
        );
        assert!(board.apply(Source::Remote, Op::Remove { id: 2 }, &[], t));
        assert_eq!(board.marks().count(), 1);
        assert!(board.apply(Source::Remote, Op::Clear, &[], t));
        assert!(board.is_empty());
        assert!(!board.undo() && !board.clear());
    }

    #[test]
    fn a_phone_undo_never_takes_back_a_preview_mark() {
        let mut board = Board::default();
        let t = now();
        board.apply(Source::Remote, stroke(5, vec![[0.1, 0.1]]), &[], t);
        board.apply(Source::Local, stroke(6, vec![[0.2, 0.2]]), &[], t);
        // Removing by id takes the phone's stroke even though a newer mark is on top.
        assert!(board.apply(Source::Remote, Op::Remove { id: 5 }, &[], t));
        assert_eq!(board.marks().count(), 1);
        // A bare undo from a phone has no phone mark left to take back.
        assert!(!board.apply(Source::Remote, Op::Undo, &[], t));
        assert_eq!(board.marks().count(), 1);
        let op = Op::from_json(&json!({"op": "remove", "id": 6})).unwrap();
        assert_eq!(op, Op::Remove { id: 6 });
    }

    #[test]
    fn marks_beyond_the_limit_are_refused() {
        let mut board = Board::default();
        let t = now();
        for id in 0..MAX_MARKS as u64 {
            assert!(board.apply(Source::Local, stroke(id, vec![[0.5, 0.5]]), &[], t));
        }
        assert!(!board.apply(Source::Local, stroke(9_999, vec![[0.5, 0.5]]), &[], t));
        assert_eq!(board.marks().count(), MAX_MARKS);
    }

    #[test]
    fn phone_batches_skip_bad_ops_and_stop_at_the_batch_limit() {
        let mut board = Board::default();
        let t = now();
        let ops = vec![
            json!({"op": "stroke", "id": 1, "tool": "pen", "color": "red", "width": 3, "points": [[0.1, 0.2]]}),
            json!({"op": "stroke", "id": 2, "tool": "spray", "color": "red", "width": 3, "points": [[0.1, 0.2]]}),
            json!({"op": "format_disk"}),
            json!("not an object"),
            json!({"op": "shape", "id": 3, "shape": "ellipse", "color": "#ffffff", "width": 6, "from": [0.1, 0.1], "to": [0.4, 0.3]}),
            json!({"op": "spot", "x": 0.5, "y": 0.5, "size": "large"}),
            json!({"op": "undo"}),
        ];
        assert_eq!(board.apply_json(Source::Remote, &ops, &[], t), 4);
        assert_eq!(board.marks().count(), 2);

        let flood: Vec<_> = (0..MAX_OPS_PER_BATCH as u64 + 20)
            .map(|id| json!({"op": "stroke", "id": id, "tool": "pen", "color": "red", "width": 3, "points": [[0.5, 0.5]]}))
            .collect();
        let mut board = Board::default();
        assert_eq!(
            board.apply_json(Source::Remote, &flood, &[], t),
            MAX_OPS_PER_BATCH
        );
    }

    #[test]
    fn marks_serialise_for_the_phone() {
        let mut board = Board::default();
        board.apply(Source::Local, stroke(1, vec![[0.25, 0.5]]), &[], now());
        let json = serde_json::to_value(board.marks().collect::<Vec<_>>()).unwrap();
        assert_eq!(json[0]["kind"], "stroke");
        assert_eq!(json[0]["points"][0][0], 0.25);
    }
}

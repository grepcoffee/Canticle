use std::time::{Duration, Instant};

use canticle_model::{LayoutCursor, Show};
use eframe::egui;

use super::{right_panel::RightTab, theme, CanticleApp};

pub(super) struct AudioClock<'a> {
    pub path: &'a str,
    pub position: f64,
    pub duration: Option<f64>,
    pub paused: bool,
    pub finished: bool,
}

const TRACKS: &str = "proworshipTimingTracks";
const MODES: &str = "proworshipAdvanceModes";

/// How an arrangement moves on by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AdvanceMode {
    /// Smart listens and moves with the singing (slide timers only run while it isn't listening).
    Smart,
    /// Slide timers or a recorded audio track.
    Timed,
}

/// The arrangement's chosen mode. Unset: timed when it has timers or a track, otherwise Smart.
pub(super) fn advance_mode(show: &Show, layout: &str) -> AdvanceMode {
    match show
        .extra
        .get(MODES)
        .and_then(|modes| modes.get(layout))
        .and_then(|mode| mode.as_str())
    {
        Some("smart") => AdvanceMode::Smart,
        Some("timed") => AdvanceMode::Timed,
        _ if timing_track(show, layout).is_some()
            || show
                .layouts
                .get(layout)
                .is_some_and(|l| l.slides.iter().any(|s| s.next_timer.is_some())) =>
        {
            AdvanceMode::Timed
        }
        _ => AdvanceMode::Smart,
    }
}

/// Whether Smart is following the singing, and what the Auto-Advance window offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Listening {
    /// Smart features are off.
    SmartOff,
    /// Smart is on, but "Follow songs" is off in Settings › Smart.
    FollowOff,
    /// Not listening yet.
    Ready,
    /// Listening, but following was paused (the operator took over).
    Paused,
    /// Listening and following.
    Following,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ListenAction {
    Start,
    Stop,
    Resume,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    show: String,
    layout: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LiveSlide {
    target: Target,
    position: usize,
    entry: Option<(String, usize)>,
}

#[derive(Default)]
pub(super) struct AutoAdvance {
    live: Vec<(LiveSlide, Option<SlideTimer>)>,
    editor: Option<Editor>,
    armed: Option<Target>,
    take: Option<Take>,
    replay: Option<Replay>,
    status: Option<String>,
}

#[derive(Clone, Copy)]
struct SlideTimer {
    started: Instant,
    duration: Duration,
    fired: bool,
}

impl SlideTimer {
    fn new(started: Instant, seconds: f64) -> Option<Self> {
        let duration = Duration::try_from_secs_f64(seconds)
            .ok()
            .filter(|d| !d.is_zero())?;
        Some(Self {
            started,
            duration,
            fired: false,
        })
    }

    fn progress(&self, now: Instant) -> f32 {
        (now.saturating_duration_since(self.started).as_secs_f64() / self.duration.as_secs_f64())
            .clamp(0.0, 1.0) as f32
    }

    fn tick(&mut self, now: Instant) -> bool {
        if self.fired || now.saturating_duration_since(self.started) < self.duration {
            return false;
        }
        self.fired = true;
        true
    }
}

struct Editor {
    target: Target,
    selected: Vec<usize>,
    batch: f64,
}

struct Take {
    target: Target,
    track: String,
    slides: Vec<(usize, String)>,
    /// Absolute audio positions at which each slide began. A take starts at audio zero.
    starts: Vec<f64>,
    total: Option<f64>,
}

impl Take {
    fn current(&self) -> usize {
        self.slides[self.starts.len() - 1].0
    }

    fn next(&mut self, at: f64) -> Option<usize> {
        let &(next, _) = self.slides.get(self.starts.len())?;
        if !at.is_finite() || at <= self.starts.last().copied().unwrap_or_default() {
            return None;
        }
        self.starts.push(at);
        Some(next)
    }

    fn timings(&self) -> Option<Vec<(usize, Option<f64>)>> {
        if self.starts.len() != self.slides.len() {
            return None;
        }
        let ends = self
            .starts
            .iter()
            .copied()
            .skip(1)
            .map(Some)
            .chain([self.total]);
        Some(
            self.slides
                .iter()
                .zip(self.starts.iter().zip(ends))
                .map(|((position, _), (start, end))| {
                    (
                        *position,
                        end.map(|end| end - start).filter(|seconds| *seconds > 0.0),
                    )
                })
                .collect(),
        )
    }
}

struct Replay {
    target: Target,
    track: String,
    cues: Vec<(usize, f64)>,
    end: Option<f64>,
    current: usize,
}

impl Replay {
    fn new(target: Target, track: String, show: &Show, cursor: &LayoutCursor) -> Option<Self> {
        let mut cues = Vec::new();
        let mut start = Some(0.0);
        for (position, _) in timed_positions(show, cursor) {
            let Some(at) = start else { break };
            cues.push((position, at));
            start = cursor
                .resolve_at(show, position)?
                .slide_data
                .next_timer
                .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
                .map(|seconds| at + seconds);
        }
        let current = cues.first()?.0;
        Some(Self {
            target,
            track,
            cues,
            end: start,
            current,
        })
    }

    fn position(&self, time: f64) -> usize {
        self.cues[self
            .cues
            .partition_point(|&(_, start)| start <= time)
            .saturating_sub(1)]
        .0
    }

    fn progress(&self, position: usize, time: f64) -> Option<f32> {
        let index = self.cues.iter().position(|&(p, _)| p == position)?;
        let start = self.cues[index].1;
        let end = self.cues.get(index + 1).map(|&(_, cue)| cue).or(self.end)?;
        Some(((time - start) / (end - start)).clamp(0.0, 1.0) as f32)
    }
}

fn timing_track<'a>(show: &'a Show, layout: &str) -> Option<&'a str> {
    show.extra
        .get(TRACKS)?
        .get(layout)?
        .as_str()
        .filter(|path| !path.is_empty())
}

fn timed_positions(show: &Show, cursor: &LayoutCursor) -> Vec<(usize, String)> {
    (0..cursor.len(show))
        .filter_map(|position| {
            let resolved = cursor.resolve_at(show, position)?;
            (resolved.slide_data.disabled != Some(true))
                .then(|| (position, resolved.slide_data.id.clone()))
        })
        .collect()
}

pub(super) fn paint_progress(ui: &egui::Ui, rect: egui::Rect, progress: Option<f32>) {
    let Some(progress) = progress else { return };
    let min = rect.left_bottom() - egui::vec2(0.0, 4.0);
    let track = egui::Rect::from_min_size(min, egui::vec2(rect.width(), 4.0));
    ui.painter()
        .rect_filled(track, 0.0, egui::Color32::from_black_alpha(170));
    ui.painter().rect_filled(
        egui::Rect::from_min_size(min, egui::vec2(rect.width() * progress, 4.0)),
        0.0,
        theme::ACCENT,
    );
}

impl CanticleApp {
    fn selected_timing_target(&self) -> Option<Target> {
        let listing = self.listings.get(self.selected?)?;
        let cursor = self.current_cursor.as_ref()?;
        Some(Target {
            show: listing.id.clone(),
            layout: cursor.layout_id.clone(),
        })
    }

    fn live_service_slides(&self) -> Vec<LiveSlide> {
        let mut live = Vec::new();
        let entry = |show: &str| {
            if self.cue_detour_active() {
                return None;
            }
            self.plan_live_entry
                .clone()
                .filter(|_| self.plan_live_show.as_deref() == Some(show))
        };
        for output in &self.outputs {
            if let (Some(show), Some(layout), Some(position)) =
                (&output.source, &output.show_layout, output.slide_index)
            {
                let slide = LiveSlide {
                    target: Target {
                        show: show.clone(),
                        layout: layout.clone(),
                    },
                    position,
                    entry: entry(show),
                };
                if !live.contains(&slide) {
                    live.push(slide);
                }
            }
        }
        if self.outputs.is_empty() && !self.stage.screens.is_empty() {
            if let (Some(target), Some(cursor)) =
                (self.selected_timing_target(), self.current_cursor.as_ref())
            {
                live.push(LiveSlide {
                    entry: entry(&target.show),
                    target,
                    position: cursor.index,
                });
            }
        }
        live
    }

    fn listening_state(&self) -> Listening {
        if !self.smart.engine.settings.enabled {
            Listening::SmartOff
        } else if !self.song_follow.enabled {
            Listening::FollowOff
        } else if self.smart.stt.listener.is_none() {
            Listening::Ready
        } else if self.song_follow.paused {
            Listening::Paused
        } else {
            Listening::Following
        }
    }

    fn listen_action(&mut self, action: ListenAction) {
        match action {
            ListenAction::Start => {
                self.smart.engine.settings.enabled = true;
                self.song_follow.enabled = true;
                self.song_follow.paused = false;
                if self.smart.stt.listener.is_none() {
                    // Starts listening, or opens Settings › Smart to get the speech model.
                    self.smart_live_toggle_listening();
                }
            }
            ListenAction::Stop => {
                if self.smart.stt.listener.is_some() {
                    self.smart_toggle_listening();
                }
            }
            ListenAction::Resume => {
                if self.song_follow.paused {
                    self.song_follow_toggle_pause();
                }
            }
        }
    }

    fn load_timing_show(&mut self, target: &Target) -> Option<Show> {
        let index = self.listing_index_for_show_id(&target.show)?;
        self.plan_show(index)
    }

    pub(super) fn tick_auto_advance(&mut self, ctx: &egui::Context) {
        // Timers must not change what is live while a restore swaps the library.
        if self.restore_running() {
            return;
        }
        self.tick_timing_audio(ctx);
        self.rp.clear_finished_audio();
        self.tick_slide_timers(ctx, Instant::now());
    }

    pub(super) fn tick_slide_timers(&mut self, ctx: &egui::Context, now: Instant) {
        let live = self.live_service_slides();
        let smart_listening = self.smart_follows_songs();
        self.auto_advance
            .live
            .retain(|(slide, _)| live.contains(slide));
        for slide in live {
            if self
                .auto_advance
                .live
                .iter()
                .any(|(known, _)| *known == slide)
            {
                continue;
            }
            let timer = self
                .load_timing_show(&slide.target)
                .filter(|show| timing_track(show, &slide.target.layout).is_none())
                .filter(|show| {
                    !smart_listening
                        || advance_mode(show, &slide.target.layout) == AdvanceMode::Timed
                })
                .and_then(|show| {
                    let entry = show
                        .layouts
                        .get(&slide.target.layout)?
                        .slides
                        .get(slide.position)?;
                    if entry.disabled == Some(true) {
                        return None;
                    }
                    SlideTimer::new(now, entry.next_timer?)
                });
            self.auto_advance.live.push((slide, timer));
        }
        let mut due = Vec::new();
        for (slide, timer) in &mut self.auto_advance.live {
            let Some(timer) = timer else { continue };
            if self
                .auto_advance
                .take
                .as_ref()
                .is_some_and(|take| take.target == slide.target)
            {
                continue;
            }
            if timer.tick(now) {
                due.push(slide.clone());
            } else if !timer.fired {
                let remaining = timer
                    .duration
                    .saturating_sub(now.saturating_duration_since(timer.started));
                ctx.request_repaint_after(Duration::from_millis(40).min(remaining));
            }
        }
        if !due.is_empty() {
            ctx.request_repaint();
        }
        for slide in due {
            if !self.live_service_slides().contains(&slide) {
                continue;
            }
            let Some(show) = self.load_timing_show(&slide.target) else {
                continue;
            };
            let cursor = LayoutCursor {
                index: slide.position,
                layout_id: slide.target.layout.clone(),
            };
            if let Some((position, _)) = timed_positions(&show, &cursor)
                .into_iter()
                .find(|(i, _)| *i > slide.position)
            {
                self.present_timed_slide(&slide.target, &show, &cursor, position);
            } else {
                self.advance_timed_plan(slide.entry);
            }
        }
    }

    fn advance_timed_plan(&mut self, entry: Option<(String, usize)>) {
        let Some((plan, entry)) =
            entry.filter(|(plan, _)| self.continuous_plan_id().as_deref() == Some(plan))
        else {
            return;
        };
        let end = self
            .projects
            .as_ref()
            .and_then(|p| p.projects.get(&plan))
            .map_or(0, |p| p.shows.len());
        if let Some((next, show_index, _, cursor)) =
            self.playable_plan_slide(&plan, entry + 1..end, true)
        {
            self.plan_scroll_to = Some(next);
            self.present_plan_slide(next, show_index, cursor.index);
        }
    }

    fn present_timed_slide(
        &mut self,
        target: &Target,
        show: &Show,
        cursor: &LayoutCursor,
        position: usize,
    ) -> bool {
        if self.selected_timing_target().as_ref() == Some(target)
            && !self.flush_editor_or_set_aside(false)
        {
            return false;
        }
        if self.outputs.is_empty()
            && !self.stage.screens.is_empty()
            && self.selected_timing_target().as_ref() == Some(target)
        {
            self.goto_slide(position);
            return self
                .current_cursor
                .as_ref()
                .is_some_and(|cursor| cursor.index == position);
        }
        self.present_show_slide(&target.show, show, cursor, position, false)
    }

    pub(super) fn timing_progress(&self, show: &str, layout: &str, position: usize) -> Option<f32> {
        let matches = |target: &Target| target.show == show && target.layout == layout;
        if let Some(replay) = self
            .auto_advance
            .replay
            .as_ref()
            .filter(|r| matches(&r.target) && r.current == position)
        {
            return replay.progress(position, self.rp.audio_clock()?.position);
        }
        if self
            .auto_advance
            .take
            .as_ref()
            .is_some_and(|take| matches(&take.target))
        {
            return None;
        }
        self.auto_advance
            .live
            .iter()
            .find(|(slide, _)| matches(&slide.target) && slide.position == position)
            .and_then(|(_, timer)| timer.filter(|timer| !timer.fired))
            .map(|timer| timer.progress(Instant::now()))
    }

    pub(super) fn open_timing_editor(&mut self, show: String, cursor: &LayoutCursor) {
        self.auto_advance.editor = Some(Editor {
            target: Target {
                show,
                layout: cursor.layout_id.clone(),
            },
            selected: vec![cursor.index],
            batch: 5.0,
        });
        self.auto_advance.status = None;
    }

    pub(super) fn show_timing_window(&mut self, ctx: &egui::Context) {
        let Some(mut editor) = self.auto_advance.editor.take() else {
            return;
        };
        let Some(show) = self.load_timing_show(&editor.target) else {
            return;
        };
        let cursor = LayoutCursor {
            index: 0,
            layout_id: editor.target.layout.clone(),
        };
        let mut open = true;
        let mut changes = Vec::new();
        let mut arm = false;
        let mut unlink = false;
        let mut mode_change = None;
        let mut listen = None;
        let listening = self.listening_state();
        let model_ready = self.smart.stt.model == Some(canticle_stt::ModelIntegrity::Ok);
        let listen_error = self.smart.stt.error.clone();
        egui::Window::new("Auto-Advance").open(&mut open).default_width(455.0).show(ctx, |ui| {
            ui.heading(&show.name);
            if let Some(layout) = cursor.layout(&show) { ui.weak(&layout.name); }
            let mode = advance_mode(&show, &editor.target.layout);
            ui.horizontal(|ui| {
                ui.label("Advance");
                if ui.radio(mode == AdvanceMode::Smart, "Follow singing (Smart)").clicked() && mode != AdvanceMode::Smart { mode_change = Some(AdvanceMode::Smart); }
                if ui.radio(mode == AdvanceMode::Timed, "Timed").clicked() && mode != AdvanceMode::Timed { mode_change = Some(AdvanceMode::Timed); }
            });
            if mode == AdvanceMode::Smart {
                ui.weak("Smart listens to the room and moves to the slide being sung. With Continuous on, it moves into the next plan item when it hears that item's first line.");
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    let (status, color) = match listening {
                        Listening::Following => ("\u{25cf} Listening and following the singing", theme::SYS_GREEN),
                        Listening::Paused => ("\u{25cf} Listening, but following is paused (you moved the slide)", theme::SYS_YELLOW),
                        Listening::Ready => ("\u{25cb} Not listening", theme::TEXT_SECONDARY),
                        Listening::FollowOff => ("\u{25cb} Follow songs is off in Settings \u{203a} Smart", theme::TEXT_SECONDARY),
                        Listening::SmartOff => ("\u{25cb} Smart features are off", theme::TEXT_SECONDARY),
                    };
                    ui.colored_label(color, status);
                });
                ui.horizontal(|ui| {
                    match listening {
                        Listening::Following => {
                            if ui.button("Stop Listening").clicked() { listen = Some(ListenAction::Stop); }
                        }
                        Listening::Paused => {
                            if ui.button("Resume Following").clicked() { listen = Some(ListenAction::Resume); }
                            if ui.button("Stop Listening").clicked() { listen = Some(ListenAction::Stop); }
                        }
                        Listening::Ready if !model_ready => {
                            if ui.button("Set Up Listening\u{2026}").on_hover_text("Download the on-device speech model in Settings \u{203a} Smart").clicked() { listen = Some(ListenAction::Start); }
                        }
                        _ => {
                            let label = match listening {
                                Listening::SmartOff => "Turn On Smart and Start Listening",
                                Listening::FollowOff => "Follow Songs and Start Listening",
                                _ => "Start Listening",
                            };
                            if ui.button(label).on_hover_text("Uses this computer's microphone or the input chosen in the Smart drawer. Audio stays on this computer.").clicked() { listen = Some(ListenAction::Start); }
                        }
                    }
                });
                if let Some(error) = &listen_error {
                    ui.colored_label(theme::SYS_RED, error);
                }
            }
            ui.separator();
            if let Some(track) = timing_track(&show, &editor.target.layout) {
                let name = std::path::Path::new(track).file_name().and_then(|n| n.to_str()).unwrap_or(track);
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("Follows {name}"));
                    unlink = ui.small_button("Unlink track").on_hover_text("Keep these times and start each timer when its slide goes live.").clicked();
                });
            }
            let positions = timed_positions(&show, &cursor);
            let mut timers = |ui: &mut egui::Ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("Auto-advance every");
                ui.add(egui::DragValue::new(&mut editor.batch).range(0.0..=86_400.0).speed(0.1).suffix(" s"));
                let count = editor.selected.len();
                if ui.add_enabled(count > 0, egui::Button::new(format!("Apply Auto-Advance to {count} {}", if count == 1 { "item" } else { "items" }))).clicked() {
                    changes = editor.selected.iter().map(|&position| (position, (editor.batch > 0.0).then_some(editor.batch))).collect();
                }
            });
            ui.horizontal(|ui| {
                if ui.small_button("Select all").clicked() { editor.selected = positions.iter().map(|(i, _)| *i).collect(); }
                if ui.small_button("Deselect all").clicked() { editor.selected.clear(); }
                ui.weak("0 s turns auto-advance off.");
            });
            egui::ScrollArea::vertical().max_height(310.0).show(ui, |ui| {
                for (position, _) in &positions {
                    let Some(resolved) = cursor.resolve_at(&show, *position) else { continue };
                    ui.push_id(position, |ui| {
                        ui.horizontal(|ui| {
                            let mut selected = editor.selected.contains(position);
                            if ui.checkbox(&mut selected, format!("{}", position + 1)).changed() {
                                editor.selected.retain(|p| p != position);
                                if selected { editor.selected.push(*position); }
                            }
                            let text = super::slide_preview_text(resolved.slide);
                            let title = super::slide_group_label(resolved.slide)
                                .or_else(|| text.lines().find(|line| !line.trim().is_empty())).unwrap_or("Slide");
                            let width = (ui.available_width() - 94.0).max(35.0);
                            ui.add_sized([width, 19.0], egui::Label::new(title).truncate());
                            let mut seconds = resolved.slide_data.next_timer.unwrap_or(0.0);
                            if ui.add(egui::DragValue::new(&mut seconds).range(0.0..=86_400.0).speed(0.1).fixed_decimals(2).suffix(" s")).changed() {
                                changes.push((*position, (seconds > 0.0).then_some(seconds)));
                            }
                        });
                    });
                }
            });
            };
            if mode == AdvanceMode::Smart {
                egui::CollapsingHeader::new("Backup timers")
                    .id_salt("auto_advance_backup")
                    .show(ui, |ui| {
                        ui.weak("Used only while Smart isn't listening.");
                        timers(ui);
                    });
            } else {
                timers(ui);
            }
            ui.separator();
            let ready = self.selected_timing_target().as_ref() == Some(&editor.target) && self.can_record_slide_timings();
            arm = ui.add_enabled(ready, egui::Button::new("Record Timings…"))
                .on_disabled_hover_text("Present this show in the arrangement first, then open its timing controls.").clicked();
            if let Some(status) = &self.auto_advance.status { ui.label(status); }
        });
        if !changes.is_empty() || unlink || mode_change.is_some() {
            self.auto_advance.status = match self.write_timings(
                &editor.target,
                &changes,
                unlink.then_some(None),
                None,
                mode_change,
            ) {
                Ok(()) => None,
                Err(error) => Some(format!("Could not save timings: {error}")),
            };
        }
        if let Some(action) = listen {
            self.listen_action(action);
        }
        if arm {
            self.arm_timings(editor.target.clone());
        } else if open {
            self.auto_advance.editor = Some(editor);
        }
    }

    fn write_timings(
        &mut self,
        target: &Target,
        changes: &[(usize, Option<f64>)],
        track: Option<Option<&str>>,
        expected: Option<&[(usize, String)]>,
        mode: Option<AdvanceMode>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(self.flush_editor(), "Save the current slide edits first");
        let paths = self
            .paths
            .as_ref()
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let listing = self
            .listings
            .iter()
            .find(|listing| listing.id == target.show)
            .ok_or_else(|| anyhow::anyhow!("Show is no longer in the library"))?;
        let (id, mut show) = canticle_store::load_show(&paths.shows_dir(), &listing.name)?;
        anyhow::ensure!(id == target.show, "Show identity changed on disk");
        let cursor = LayoutCursor {
            index: 0,
            layout_id: target.layout.clone(),
        };
        if let Some(expected) = expected {
            anyhow::ensure!(
                timed_positions(&show, &cursor) == expected,
                "Arrangement changed during recording"
            );
        }
        let layout = show
            .layouts
            .get_mut(&target.layout)
            .ok_or_else(|| anyhow::anyhow!("Arrangement is unavailable"))?;
        for &(position, seconds) in changes {
            let entry = layout
                .slides
                .get_mut(position)
                .ok_or_else(|| anyhow::anyhow!("Slide {} is unavailable", position + 1))?;
            entry.next_timer = seconds;
        }
        if let Some(track) = track {
            let mut tracks = show
                .extra
                .remove(TRACKS)
                .and_then(|value| value.as_object().cloned())
                .unwrap_or_default();
            if let Some(track) = track {
                tracks.insert(target.layout.clone(), serde_json::Value::from(track));
            } else {
                tracks.remove(&target.layout);
            }
            if !tracks.is_empty() {
                show.extra
                    .insert(TRACKS.into(), serde_json::Value::Object(tracks));
            }
        }
        if let Some(mode) = mode {
            let mut modes = show
                .extra
                .remove(MODES)
                .and_then(|value| value.as_object().cloned())
                .unwrap_or_default();
            let value = match mode {
                AdvanceMode::Smart => "smart",
                AdvanceMode::Timed => "timed",
            };
            modes.insert(target.layout.clone(), serde_json::Value::from(value));
            show.extra
                .insert(MODES.into(), serde_json::Value::Object(modes));
        }
        show.timestamps.modified = Some(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis() as i64,
        );
        canticle_store::save_show(&paths.shows_dir(), &id, &listing.name, &show)?;
        self.plan_show_cache.remove(&listing.name);
        self.auto_advance
            .live
            .retain(|(slide, _)| slide.target != *target);
        if self
            .auto_advance
            .replay
            .as_ref()
            .is_some_and(|replay| replay.target == *target)
        {
            self.auto_advance.replay = None;
        }
        Ok(())
    }

    fn can_record_slide_timings(&self) -> bool {
        !self.edit_mode
            && self.auto_advance.take.is_none()
            && self.auto_advance.armed.is_none()
            && self.selected_timing_target().is_some_and(|target| {
                self.live_service_slides()
                    .iter()
                    .any(|slide| slide.target == target)
            })
    }

    fn arm_timings(&mut self, target: Target) {
        self.auto_advance.armed = Some(target);
        self.auto_advance.status = None;
        self.rp.tab = RightTab::Audio;
        if let Some(index) = self.rp.playing_audio_index() {
            self.play_service_audio(index);
        }
    }

    pub(super) fn timing_audio_controls(&mut self, ui: &mut egui::Ui) {
        if let Some(take) = &self.auto_advance.take {
            let complete = take.timings().is_some();
            let number = take.starts.len();
            let total = take.slides.len();
            ui.label(format!("Recording timings · slide {number} / {total}"));
            ui.horizontal_wrapped(|ui| {
                let playing = self.rp.audio_clock().is_some_and(|clock| !clock.paused && !clock.finished);
                if ui.add_enabled(playing && !complete, egui::Button::new("Next Slide")).clicked() {
                    self.record_next_slide();
                }
                if ui.add_enabled(complete, egui::Button::new("Save Timings")).clicked() {
                    self.save_take();
                }
                if ui.button("Cancel").clicked() {
                    self.auto_advance.take = None;
                    self.auto_advance.status = None;
                }
            });
        } else if self.auto_advance.armed.is_some() {
            ui.label("Choose an audio track to start recording.");
            if ui.small_button("Cancel").clicked() {
                self.auto_advance.armed = None;
                self.auto_advance.status = None;
            }
        } else if ui.add_enabled(self.can_record_slide_timings(), egui::Button::new("Record Timings…"))
            .on_hover_text("Starts at the first slide when the track starts. Press → or Next Slide to capture each change.").clicked() {
            if let Some(target) = self.selected_timing_target() { self.arm_timings(target); }
        }
        if let Some(status) = &self.auto_advance.status {
            ui.label(status);
        }
    }

    pub(crate) fn play_service_audio(&mut self, index: usize) {
        if self.refuse_output(crate::practice::OutputPath::Audio) {
            return;
        }
        if self.recording_slide_timings() {
            self.auto_advance.status =
                Some("Save or cancel this take before starting another track.".into());
            return;
        }
        let Some(path) = self.rp.data.audio.get(index).map(|item| item.path.clone()) else {
            return;
        };
        if !self.rp.prepare_audio(index) {
            return;
        }
        self.attach_timing_to_audio(path);
        self.rp.resume_audio();
    }

    fn attach_timing_to_audio(&mut self, path: String) {
        self.auto_advance.replay = None;
        let armed = self.auto_advance.armed.take();
        let recording = armed.is_some();
        let Some(target) = armed.or_else(|| self.selected_timing_target()) else {
            return;
        };
        let Some(show) = self.load_timing_show(&target) else {
            return;
        };
        let cursor = LayoutCursor {
            index: 0,
            layout_id: target.layout.clone(),
        };
        if recording {
            let slides = timed_positions(&show, &cursor);
            let Some(&(first, _)) = slides.first() else {
                self.auto_advance.status = Some("This arrangement has no slides to record.".into());
                return;
            };
            if !self.start_timed_show(&target, first) {
                self.auto_advance.status =
                    Some("Present the show on an output before recording.".into());
                return;
            }
            self.auto_advance.take = Some(Take {
                target,
                track: path,
                slides,
                starts: vec![0.0],
                total: self.rp.audio_clock().and_then(|clock| clock.duration),
            });
        } else if self.auto_advance.take.is_none()
            && timing_track(&show, &target.layout) == Some(path.as_str())
        {
            let Some(replay) = Replay::new(target, path, &show, &cursor) else {
                return;
            };
            if self.start_timed_show(&replay.target, replay.current) {
                self.auto_advance.replay = Some(replay);
            }
        }
    }

    fn start_timed_show(&mut self, target: &Target, position: usize) -> bool {
        if !self.flush_editor_or_set_aside(false)
            || self.selected_timing_target().as_ref() != Some(target)
        {
            return false;
        }
        self.goto_slide(position);
        self.live_service_slides()
            .iter()
            .any(|slide| slide.target == *target && slide.position == position)
    }

    /// Auto-Advance timings are being recorded: Next records the next slide's time.
    pub(super) fn recording_timings(&self) -> bool {
        self.auto_advance.take.is_some()
    }

    /// Handle the operator's Next while the recorder owns the selected show.
    pub(super) fn record_next_slide(&mut self) -> bool {
        let Some(mut take) = self.auto_advance.take.take() else {
            return false;
        };
        let handles = self.selected_timing_target().as_ref() == Some(&take.target);
        if handles {
            let current = self.current_cursor.as_ref().map(|cursor| cursor.index);
            let clock = self
                .rp
                .audio_clock()
                .filter(|clock| clock.path == take.track && !clock.paused && !clock.finished);
            if current != Some(take.current()) {
                self.auto_advance.status =
                    Some("Return to the recorded slide to continue this take.".into());
            } else if let Some(clock) = clock {
                if let Some(next) = take.next(clock.position) {
                    self.goto_slide(next);
                    if self
                        .current_cursor
                        .as_ref()
                        .is_some_and(|cursor| cursor.index == next)
                    {
                        self.auto_advance.status = None;
                    } else {
                        take.starts.pop();
                    }
                }
            } else {
                self.auto_advance.status =
                    Some("Play the recording track to capture the next slide.".into());
            }
        }
        self.auto_advance.take = Some(take);
        handles
    }

    fn save_take(&mut self) {
        let Some(take) = self.auto_advance.take.take() else {
            return;
        };
        let Some(timings) = take.timings() else {
            self.auto_advance.take = Some(take);
            return;
        };
        match self.write_timings(
            &take.target,
            &timings,
            Some(Some(&take.track)),
            Some(&take.slides),
            Some(AdvanceMode::Timed),
        ) {
            Ok(()) => {
                self.auto_advance.status =
                    Some("Slide timings saved. Play this track again to run them.".into())
            }
            Err(error) => {
                self.auto_advance.take = Some(take);
                self.auto_advance.status = Some(format!("Could not save timings: {error}"));
            }
        }
    }

    fn tick_timing_audio(&mut self, ctx: &egui::Context) {
        if let Some(take) = &mut self.auto_advance.take {
            if let Some(clock) = self
                .rp
                .audio_clock()
                .filter(|clock| clock.path == take.track && clock.finished)
            {
                take.total = take.total.or(Some(clock.position));
                if take.timings().is_some() {
                    self.save_take();
                } else {
                    self.auto_advance.status = Some(
                        "The track ended before all slides were recorded. Cancel to try again."
                            .into(),
                    );
                }
            }
            return;
        }
        let Some(mut replay) = self.auto_advance.replay.take() else {
            return;
        };
        let Some(clock) = self
            .rp
            .audio_clock()
            .filter(|clock| clock.path == replay.track)
        else {
            return;
        };
        let live = self
            .live_service_slides()
            .into_iter()
            .find(|slide| slide.target == replay.target);
        let Some(live) = live else { return };
        let finished = clock.finished;
        if !clock.paused {
            let time = if finished {
                clock.duration.unwrap_or(clock.position)
            } else {
                clock.position
            };
            let next = replay.position(time);
            if next != replay.current {
                let Some(show) = self.load_timing_show(&replay.target) else {
                    return;
                };
                let cursor = LayoutCursor {
                    index: replay.current,
                    layout_id: replay.target.layout.clone(),
                };
                if self.present_timed_slide(&replay.target, &show, &cursor, next) {
                    replay.current = next;
                }
            }
            if replay.end.is_some_and(|end| time >= end) {
                self.advance_timed_plan(live.entry);
                return;
            }
            if finished {
                return;
            }
            ctx.request_repaint_after(Duration::from_millis(35));
        }
        self.auto_advance.replay = Some(replay);
    }

    pub(super) fn manual_slide_interrupts_replay(&mut self, show: &str) {
        if self
            .auto_advance
            .replay
            .as_ref()
            .is_some_and(|replay| replay.target.show == show)
        {
            self.auto_advance.replay = None;
        }
    }

    pub(super) fn recording_slide_timings(&self) -> bool {
        self.auto_advance.take.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_live_timer_advances_once_after_its_delay() {
        let start = Instant::now();
        for invalid in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(SlideTimer::new(start, invalid).is_none());
        }
        let mut timer = SlideTimer::new(start, 1.5).unwrap();
        assert!(!timer.tick(start + Duration::from_millis(1499)));
        assert_eq!(timer.progress(start + Duration::from_millis(750)), 0.5);
        assert!(timer.tick(start + Duration::from_millis(1500)));
        assert!(!timer.tick(start + Duration::from_secs(2)));
    }

    #[test]
    fn recording_measures_audio_intervals_and_replay_uses_absolute_cues() {
        let target = Target {
            show: "song".into(),
            layout: "layout".into(),
        };
        let mut take = Take {
            target: target.clone(),
            track: "track.wav".into(),
            total: Some(12.0),
            slides: vec![(0, "a".into()), (2, "b".into()), (3, "c".into())],
            starts: vec![0.0],
        };
        assert_eq!(take.next(0.0), None);
        assert_eq!(take.next(3.5), Some(2));
        assert_eq!(take.next(3.5), None);
        assert!(take.timings().is_none());
        assert_eq!(take.next(8.0), Some(3));
        assert_eq!(
            take.timings().unwrap(),
            vec![(0, Some(3.5)), (2, Some(4.5)), (3, Some(4.0))]
        );

        let replay = Replay {
            target,
            track: take.track,
            cues: vec![(0, 0.0), (2, 3.5), (3, 8.0)],
            end: take.total,
            current: 0,
        };
        assert_eq!(replay.position(3.499), 0);
        assert_eq!(replay.position(3.5), 2);
        assert_eq!(replay.position(3.5), 2, "paused audio gives the same cue");
        assert_eq!(replay.position(8.0), 3);
        assert_eq!(replay.position(1.0), 0, "backwards seek");
        assert_eq!(replay.progress(3, 10.0), Some(0.5));
    }

    #[test]
    fn next_marker_is_hidden_while_recording_timings() {
        let dir =
            std::env::temp_dir().join(format!("canticle-next-marker-{}", super::super::uid()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = super::super::CanticleApp::with_config(Some(&dir), false);
        assert!(!app.recording_timings());
        assert!(!app.next_marker_hidden());
        app.auto_advance.take = Some(Take {
            target: Target {
                show: "song".into(),
                layout: "layout".into(),
            },
            track: "track.wav".into(),
            total: None,
            slides: vec![(0, "a".into()), (1, "b".into())],
            starts: vec![0.0],
        });
        assert!(app.recording_timings());
        assert!(
            app.next_marker_hidden(),
            "Next records instead of advancing"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}

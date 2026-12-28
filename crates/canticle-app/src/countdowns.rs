use std::time::{Duration, Instant};

use eframe::egui;
use serde::{Deserialize, Serialize};

use super::{
    right_panel::TimerKind,
    stage_layouts::{fitted_text, Align},
    CanticleApp,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Template {
    Center,
    LowerThird,
    #[default]
    Corner,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Screen {
    Audience,
    #[default]
    Stage,
    Both,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum AtZero {
    #[default]
    Hold,
    Clear,
    FirstPlanItem,
}

#[derive(Debug, Clone, Default)]
pub(super) struct TimerRun {
    started: Option<Instant>,
    accumulated: Duration,
    /// Set once on start, so pausing a time-of-day timer freezes the same countdown.
    duration: Option<Duration>,
    finished: bool,
}

fn seconds_to_time(hour: u32, minute: u32, now_of_day: u32) -> u32 {
    const DAY: u32 = 24 * 60 * 60;
    let target = hour.min(23) * 3600 + minute.min(59) * 60;
    (DAY + target - now_of_day % DAY) % DAY
}

fn initial_duration(kind: &TimerKind, now_of_day: u32) -> Option<Duration> {
    let seconds = match *kind {
        TimerKind::Countdown { seconds } => seconds,
        TimerKind::CountdownTo { hour, minute } => seconds_to_time(hour, minute, now_of_day),
        TimerKind::Elapsed => return None,
    };
    Some(Duration::from_secs(seconds.into()))
}

impl TimerRun {
    fn elapsed(&self, now: Instant) -> Duration {
        self.accumulated
            + self
                .started
                .map_or(Duration::ZERO, |start| now.saturating_duration_since(start))
    }

    pub fn running(&self) -> bool {
        self.started.is_some()
    }

    /// When a running countdown reaches zero.
    pub fn ends_at(&self) -> Option<Instant> {
        let left = self.duration?.saturating_sub(self.accumulated);
        self.started?.checked_add(left)
    }

    /// The instant a running count-up would have started had it never paused.
    pub fn counting_from(&self) -> Option<Instant> {
        self.started?.checked_sub(self.accumulated)
    }

    pub fn visible(&self) -> bool {
        self.running() || self.finished || !self.accumulated.is_zero() || self.duration.is_some()
    }

    pub fn toggle(&mut self, kind: &TimerKind, now_of_day: u32, now: Instant) {
        if let Some(start) = self.started.take() {
            self.accumulated += now.saturating_duration_since(start);
            return;
        }
        if self.finished {
            self.reset();
        }
        if self.duration.is_none() {
            self.duration = initial_duration(kind, now_of_day);
        }
        self.started = Some(now);
    }

    pub fn seconds(&self, kind: &TimerKind, now_of_day: u32, now: Instant) -> u64 {
        let duration = self.duration.or_else(|| initial_duration(kind, now_of_day));
        duration.map_or_else(
            || self.elapsed(now).as_secs(),
            |duration| {
                let remaining = duration.saturating_sub(self.elapsed(now));
                remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0)
            },
        )
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn rewind(&mut self, kind: &TimerKind, now_of_day: u32, now: Instant) {
        let running = self.running();
        let visible = self.visible();
        self.reset();
        if visible {
            self.duration = initial_duration(kind, now_of_day);
        }
        if running {
            self.started = Some(now);
        }
    }

    /// Returns the completion action at most once per start. Holding stops the timer at zero.
    pub fn tick(&mut self, now: Instant, action: AtZero) -> Option<AtZero> {
        let duration = self.duration?;
        if !self.running() || self.elapsed(now) < duration {
            return None;
        }
        match action {
            AtZero::Hold => {
                self.started = None;
                self.accumulated = duration;
                self.finished = true;
            }
            AtZero::Clear | AtZero::FirstPlanItem => self.reset(),
        }
        Some(action)
    }
}

pub(super) fn display_time(seconds: u64) -> String {
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

pub(super) fn edit_options(
    ui: &mut egui::Ui,
    template: &mut Template,
    screen: &mut Screen,
    at_zero: &mut AtZero,
) {
    choice(
        ui,
        "Screen",
        screen,
        &[
            (Screen::Audience, "Audience"),
            (Screen::Stage, "Stage"),
            (Screen::Both, "Both"),
        ],
    );
    choice(
        ui,
        "Template",
        template,
        &[
            (Template::Center, "Big centered numbers"),
            (Template::LowerThird, "Lower third"),
            (Template::Corner, "Corner"),
        ],
    );
    choice(
        ui,
        "At zero",
        at_zero,
        &[
            (AtZero::Hold, "Hold at 0:00"),
            (AtZero::Clear, "Clear"),
            (AtZero::FirstPlanItem, "Go to first plan item"),
        ],
    );
}

fn choice<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut T,
    choices: &[(T, &str)],
) {
    ui.horizontal(|ui| {
        ui.label(label);
        let current = choices
            .iter()
            .find(|(option, _)| option == value)
            .map(|(_, name)| *name)
            .unwrap_or_default();
        egui::ComboBox::from_id_salt(label)
            .selected_text(current)
            .show_ui(ui, |ui| {
                for &(option, name) in choices {
                    ui.selectable_value(value, option, name);
                }
            });
    });
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub(super) struct Countdown {
    pub name: String,
    pub value: String,
    pub template: Template,
    /// Set while the timer runs, so the output process can keep counting while this
    /// one is blocked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<CountdownClock>,
}

/// When a running countdown reaches zero, and what happens to it there.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq)]
pub(super) struct CountdownClock {
    /// Wall-clock milliseconds.
    pub ends_ms: u64,
    /// Gone at zero ("Clear", "Go to first plan item") rather than held at 0:00.
    pub clear: bool,
}

/// Height of the lower-third countdown band, as a fraction of the canvas.
const LOWER_THIRD_HEIGHT: f32 = 0.19;

/// Top of the lower-third countdown band. `band_top` is where a message band starts
/// (as a fraction of the canvas) when one is showing; the countdown then sits just above
/// it, so the two never overlap.
fn lower_third_top(band_top: Option<f32>) -> f32 {
    let resting = 0.77;
    match band_top {
        Some(top) => (top - LOWER_THIRD_HEIGHT - 0.01).min(resting),
        None => resting,
    }
}

pub(super) fn paint(
    ui: &mut egui::Ui,
    canvas: egui::Rect,
    countdowns: &[Countdown],
    message_band_top: Option<f32>,
) {
    if !canvas.is_positive() {
        return;
    }
    for template in [Template::Center, Template::LowerThird, Template::Corner] {
        let matching: Vec<_> = countdowns
            .iter()
            .filter(|c| c.template == template)
            .collect();
        if matching.is_empty() {
            continue;
        }
        let (x, y, width, height) = match template {
            Template::Center => (0.16, 0.27, 0.68, 0.42),
            Template::LowerThird => (
                0.04,
                lower_third_top(message_band_top),
                0.92,
                LOWER_THIRD_HEIGHT,
            ),
            Template::Corner => (0.70, 0.04, 0.27, 0.20),
        };
        let base = canvas.min + egui::vec2(canvas.width() * x, canvas.height() * y);
        let row_height = canvas.height() * height / matching.len() as f32;
        for (index, countdown) in matching.into_iter().enumerate() {
            let min = base + egui::vec2(0.0, index as f32 * row_height);
            let row = egui::Rect::from_min_size(
                min,
                egui::vec2(canvas.width() * width, row_height * 0.94),
            );
            ui.painter()
                .rect_filled(row, 3.0, egui::Color32::from_black_alpha(228));
            let title = egui::Rect::from_min_max(
                row.min,
                egui::pos2(row.right(), row.top() + row.height() * 0.31),
            );
            let value = egui::Rect::from_min_max(egui::pos2(row.left(), title.bottom()), row.max);
            fitted_text(
                ui,
                title.shrink2(egui::vec2(3.0, 0.0)),
                &countdown.name,
                title.height() * 0.72,
                egui::Color32::LIGHT_GRAY,
                Align::Center,
                false,
            );
            fitted_text(
                ui,
                value,
                &countdown.value,
                value.height() * 0.83,
                egui::Color32::WHITE,
                Align::Center,
                true,
            );
        }
    }
}

impl CanticleApp {
    pub(super) fn tick_countdowns(&mut self, ctx: &egui::Context) {
        if self.rp.tick_timers(ctx) {
            self.present_first_plan_item();
        }
        if self.outputs.is_empty() {
            return;
        }
        let countdowns = self.rp.visible_countdowns(Screen::Audience);
        for output in &mut self.outputs {
            if output.countdowns != countdowns {
                output.countdowns.clone_from(&countdowns);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lower_third_countdown_clears_message_bands() {
        assert_eq!(lower_third_top(None), 0.77);
        for band in [
            super::super::team_messages::BANNER_TOP,
            super::super::messages::BAND_Y,
        ] {
            assert!(lower_third_top(Some(band)) + LOWER_THIRD_HEIGHT < band);
        }
    }

    #[test]
    fn time_of_day_survives_midnight_and_pause() {
        let zero = Instant::now();
        let kind = TimerKind::CountdownTo { hour: 0, minute: 1 };
        let before_midnight = 23 * 3600 + 59 * 60 + 30;
        let mut run = TimerRun::default();
        run.toggle(&kind, before_midnight, zero);
        assert_eq!(run.seconds(&kind, before_midnight, zero), 90);
        let after = zero + Duration::from_secs(35);
        run.toggle(&kind, 5, after);
        assert_eq!(run.seconds(&kind, 20, after + Duration::from_secs(15)), 55);
        run.toggle(&kind, 20, after + Duration::from_secs(15));
        assert_eq!(
            run.tick(zero + Duration::from_secs(105), AtZero::Hold),
            Some(AtZero::Hold)
        );
        assert_eq!(run.seconds(&kind, 75, zero + Duration::from_secs(105)), 0);
    }

    #[test]
    fn each_action_fires_once_and_hold_stays_visible() {
        for action in [AtZero::Hold, AtZero::Clear, AtZero::FirstPlanItem] {
            let now = Instant::now();
            let end = now + Duration::from_secs(2);
            let kind = TimerKind::Countdown { seconds: 2 };
            let mut run = TimerRun::default();
            assert_eq!(run.tick(end, action), None);
            run.toggle(&kind, 0, now);
            assert_eq!(run.tick(now + Duration::from_secs(1), action), None);
            assert_eq!(run.tick(end, action), Some(action));
            assert_eq!(run.tick(end, action), None);
            assert!(!run.running());
            assert_eq!(run.visible(), action == AtZero::Hold);
            run.toggle(&kind, 0, end);
            assert_eq!(run.seconds(&kind, 0, end), 2);
        }
    }
}

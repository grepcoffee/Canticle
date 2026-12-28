//! Team messenger: the booth talks to the stage, and phones talk to the booth.
//!
//! - Stage messages: the operator types a short message or taps a quick message ("Wrap
//!   up", "One more chorus") and it shows on the stage screens only - never the audience
//!   output. It can flash, and hide itself after a set time or stay until cleared. Layouts
//!   with a Stage Message item show it there; layouts without one get a banner.
//! - Phones: band, pastor and volunteers send short messages from the Remote's Messages
//!   page (behind the Remote PIN; length and rate limits live in
//!   `canticle_remote_server::team`). They pop up as a toast and go in the log, and the
//!   booth can reply to every phone or put a message on the stage.
//! - A log of the last `LOG_LIMIT` messages (this session only). Quick messages, flash
//!   and auto-hide are saved in `proworship-stage-messages.json`.

use super::{stage_view, theme, CanticleApp};
use canticle_remote_server::team::{self, TeamMessage};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const FILE: &str = "proworship-stage-messages.json";
pub(super) const LOG_LIMIT: usize = 50;
/// Longest stage message, in characters (the same limit phones have).
pub(super) const MAX_CHARS: usize = team::MAX_TEXT_CHARS;
const MAX_PRESETS: usize = 24;
const TOAST_TIME: Duration = Duration::from_secs(8);
/// Longest auto-hide, so a typo in the file cannot pin a message for days.
const MAX_AUTO_HIDE_SECS: u32 = 3600;
pub(super) const DEFAULT_PRESETS: [&str; 6] = [
    "Wrap up",
    "One more chorus",
    "Speed up",
    "Slow down",
    "Mic check",
    "Look here",
];
/// Each flash blink phase (bright, then dark) lasts this long.
const FLASH_PHASE: Duration = Duration::from_millis(400);
/// "Flash briefly" stops blinking after this long.
const FLASH_BRIEFLY_FOR: Duration = Duration::from_millis(3000);
/// Quick-message edits are saved once they have been still this long, not per keystroke.
const SAVE_DELAY: Duration = Duration::from_millis(800);
/// Top of the stage banner, as a fraction of the canvas height.
pub(super) const BANNER_TOP: f32 = 0.8;
/// Auto-hide choices in seconds; 0 keeps the message until it is cleared.
const AUTO_HIDE_CHOICES: [u32; 5] = [0, 10, 30, 60, 120];

/// How a stage message flashes when it appears.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Flash {
    Off,
    /// Blinks for the first few seconds.
    #[default]
    Briefly,
    /// Blinks until it is hidden.
    Keep,
}

impl Flash {
    const ALL: [Flash; 3] = [Flash::Off, Flash::Briefly, Flash::Keep];

    fn label(self) -> &'static str {
        match self {
            Flash::Off => "No flash",
            Flash::Briefly => "Flash briefly",
            Flash::Keep => "Keep flashing",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct StageMessagePrefs {
    pub presets: Vec<String>,
    pub flash: Flash,
    /// Hide the stage message after this many seconds; 0 keeps it until cleared.
    pub auto_hide_secs: u32,
}

impl Default for StageMessagePrefs {
    fn default() -> Self {
        StageMessagePrefs {
            presets: DEFAULT_PRESETS.iter().map(|p| p.to_string()).collect(),
            flash: Flash::default(),
            auto_hide_secs: 0,
        }
    }
}

impl StageMessagePrefs {
    /// Presets cleaned to one short line each, without blanks or repeats, at most
    /// `MAX_PRESETS`; auto-hide capped at `MAX_AUTO_HIDE_SECS`.
    pub fn normalized(mut self) -> Self {
        let mut presets: Vec<String> = Vec::new();
        for preset in &self.presets {
            if let Ok(text) = clean(preset) {
                if !presets.iter().any(|p| p.eq_ignore_ascii_case(&text)) {
                    presets.push(text);
                }
            }
        }
        presets.truncate(MAX_PRESETS);
        self.presets = presets;
        self.auto_hide_secs = self.auto_hide_secs.min(MAX_AUTO_HIDE_SECS);
        self
    }
}

/// A stage or reply message cleaned to one line of at most `MAX_CHARS` characters.
pub(super) fn clean(text: &str) -> Result<String, team::TextError> {
    team::clean_text(text, MAX_CHARS)
}

/// Whether a message shown at `shown_at` should have hidden itself by `now`.
pub(super) fn expired(shown_at: Instant, auto_hide_secs: u32, now: Instant) -> bool {
    auto_hide_secs > 0
        && now.saturating_duration_since(shown_at) >= Duration::from_secs(auto_hide_secs.into())
}

/// Whole seconds until the message hides itself, rounded up; None when it stays.
pub(super) fn seconds_left(shown_at: Instant, auto_hide_secs: u32, now: Instant) -> Option<u64> {
    if auto_hide_secs == 0 {
        return None;
    }
    let total = Duration::from_secs(auto_hide_secs.into());
    let left = total.saturating_sub(now.saturating_duration_since(shown_at));
    Some(left.as_millis().div_ceil(1000) as u64)
}

/// Whether the message is in its bright phase `elapsed` after it appeared.
pub(super) fn flash_phase(flash: Flash, elapsed: Duration) -> bool {
    let bright = (elapsed.as_millis() / FLASH_PHASE.as_millis()).is_multiple_of(2);
    match flash {
        Flash::Off => false,
        Flash::Briefly => elapsed < FLASH_BRIEFLY_FOR && bright,
        Flash::Keep => bright,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LogKind {
    /// A phone wrote to the booth.
    FromPhone,
    /// The booth replied to the phones.
    ToPhones,
    /// The booth showed it on the stage screens.
    ToStage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LogEntry {
    pub kind: LogKind,
    pub from: String,
    pub text: String,
    /// Local "h:mm" when it happened.
    pub time: String,
}

#[derive(Default)]
pub(super) struct TeamMessenger {
    pub prefs: StageMessagePrefs,
    saved: StageMessagePrefs,
    persist: bool,
    /// When `prefs` last changed and what it was then; saving waits for `SAVE_DELAY`.
    pending: Option<(StageMessagePrefs, Instant)>,
    pub error: Option<String>,
    /// Newest first.
    pub log: VecDeque<LogEntry>,
    toast: Option<(LogEntry, Instant)>,
    /// When the stage message now showing appeared.
    shown_at: Option<Instant>,
    was_shown: bool,
    pub(crate) reply: String,
    new_preset: String,
}

impl TeamMessenger {
    pub fn load(config_dir: &std::path::Path) -> Self {
        let (prefs, error) =
            canticle_store::load_with_backup::<StageMessagePrefs>(&config_dir.join(FILE));
        let prefs = prefs.unwrap_or_default().normalized();
        TeamMessenger {
            saved: prefs.clone(),
            prefs,
            persist: true,
            error,
            ..Default::default()
        }
    }

    pub fn reload_persisted(&mut self, config_dir: &std::path::Path) {
        let persist = self.persist;
        let (prefs, error) =
            canticle_store::load_with_backup::<StageMessagePrefs>(&config_dir.join(FILE));
        let prefs = prefs.unwrap_or_default().normalized();
        self.saved = prefs.clone();
        self.prefs = prefs;
        self.error = error;
        self.persist = persist;
        self.pending = None;
    }

    pub fn save_if_changed(&mut self, config_dir: Option<&std::path::Path>) {
        self.save_if_settled(config_dir, Instant::now());
    }

    /// Saves any changed prefs now (the app is closing).
    pub fn save_now(&mut self, config_dir: Option<&std::path::Path>) {
        if self.persist && self.prefs != self.saved {
            self.write(config_dir);
        }
    }

    /// How long until a waiting save is due; None when nothing is waiting.
    pub fn save_due_in(&self) -> Option<Duration> {
        let (_, since) = self.pending.as_ref()?;
        Some(SAVE_DELAY.saturating_sub(since.elapsed()))
    }

    /// Saves changed prefs once they have stayed the same for `SAVE_DELAY`, so typing in
    /// a quick message does not write the file on every keystroke.
    fn save_if_settled(&mut self, config_dir: Option<&std::path::Path>, now: Instant) {
        if !self.persist || self.prefs == self.saved {
            self.pending = None;
            return;
        }
        match &self.pending {
            Some((seen, since)) if *seen == self.prefs => {
                if now.saturating_duration_since(*since) < SAVE_DELAY {
                    return;
                }
            }
            _ => {
                self.pending = Some((self.prefs.clone(), now));
                return;
            }
        }
        self.write(config_dir);
    }

    fn write(&mut self, config_dir: Option<&std::path::Path>) {
        self.pending = None;
        if let Some(dir) = config_dir {
            if let Err(e) = canticle_store::save_prefs(&dir.join(FILE), &self.prefs) {
                self.error = Some(format!("Could not save quick messages: {e}"));
                return;
            }
        }
        self.saved = self.prefs.clone();
    }

    pub fn record(&mut self, kind: LogKind, from: &str, text: &str, time: String) -> LogEntry {
        let entry = LogEntry {
            kind,
            from: from.to_owned(),
            text: text.to_owned(),
            time,
        };
        self.log.push_front(entry.clone());
        self.log.truncate(LOG_LIMIT);
        entry
    }

    /// Restarts the flash and auto-hide clock (the message was just shown).
    pub fn mark_shown(&mut self, now: Instant) {
        self.shown_at = Some(now);
        self.was_shown = true;
    }

    /// Follows the stage message's shown state; true when it should hide now.
    pub fn tick_stage(&mut self, shown: bool, now: Instant) -> bool {
        if shown && !self.was_shown {
            self.shown_at = Some(now);
        }
        if !shown {
            self.shown_at = None;
        }
        self.was_shown = shown;
        shown
            && self
                .shown_at
                .is_some_and(|at| expired(at, self.prefs.auto_hide_secs, now))
    }

    pub fn flash_on(&self, now: Instant) -> bool {
        self.shown_at
            .is_some_and(|at| flash_phase(self.prefs.flash, now.saturating_duration_since(at)))
    }

    fn seconds_left(&self, now: Instant) -> Option<u64> {
        seconds_left(self.shown_at?, self.prefs.auto_hide_secs, now)
    }
}

/// What the output process needs to keep a stage message flashing, and to hide it
/// on time, while this process is blocked. Wall-clock milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(super) struct MessageClock {
    pub shown_ms: u64,
    pub flash: Flash,
    pub hide_ms: Option<u64>,
}

/// A banner across the bottom of a stage layout that has no Stage Message item, so the
/// message is never missed. Graphite while flashing, dark otherwise.
pub(super) fn paint_banner(ui: &egui::Ui, canvas: egui::Rect, text: &str, flash: bool) {
    let band = egui::Rect::from_min_max(
        egui::pos2(canvas.left(), canvas.top() + canvas.height() * BANNER_TOP),
        canvas.max,
    );
    let (fill, ink) = if flash {
        (theme::ACCENT, egui::Color32::from_rgb(0x11, 0x11, 0x13))
    } else {
        (
            egui::Color32::from_rgb(0x1c, 0x1c, 0x1e),
            egui::Color32::WHITE,
        )
    };
    ui.painter().rect_filled(band, 0.0, fill);
    super::stage_layouts::fitted_text(
        ui,
        band.shrink2(egui::vec2(canvas.width() * 0.04, band.height() * 0.12)),
        text,
        canvas.height() * 0.09,
        ink,
        super::stage_layouts::Align::Center,
        false,
    );
}

impl CanticleApp {
    /// Each frame: takes new phone messages, hides an expired stage message, and shows
    /// the newest phone message as a toast.
    pub(super) fn team_messages_tick(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let incoming = self
            .remote_server
            .as_ref()
            .map(|server| server.hub.take_team_messages())
            .unwrap_or_default();
        self.receive_team_messages(incoming, now);
        if self.stage.team.tick_stage(self.stage.message_shown, now) {
            self.stage.show_message(false);
        }
        if !self.stage_in_main {
            self.team_toast(ctx, now);
        }
    }

    pub(super) fn receive_team_messages(&mut self, messages: Vec<TeamMessage>, now: Instant) {
        for message in messages {
            let entry = self.stage.team.record(
                LogKind::FromPhone,
                &message.from,
                &message.text,
                stage_view::clock_text(),
            );
            self.stage.team.toast = Some((entry, now));
        }
    }

    /// Shows `text` on the stage screens (only), restarting flash and auto-hide.
    pub(super) fn show_stage_message(&mut self, text: &str) -> Result<(), team::TextError> {
        let text = clean(text)?;
        self.stage.message = text.clone();
        self.stage.show_message(true);
        self.stage.team.mark_shown(Instant::now());
        self.stage
            .team
            .record(LogKind::ToStage, "Booth", &text, stage_view::clock_text());
        Ok(())
    }

    /// The stage message for the stage snapshot, with this messenger's flash setting.
    pub(super) fn stage_message_state(&self) -> (Option<String>, bool) {
        let (message, _) = self.stage.message_state();
        let flash = message.is_some() && self.stage.team.flash_on(Instant::now());
        (message, flash)
    }

    pub(super) fn stage_message_clock(&self) -> Option<MessageClock> {
        self.stage.message_state().0?;
        let team = &self.stage.team;
        let shown_ms = super::output_host::wall_ms(team.shown_at?);
        let hide_after = u64::from(team.prefs.auto_hide_secs) * 1000;
        Some(MessageClock {
            shown_ms,
            flash: team.prefs.flash,
            hide_ms: (hide_after > 0).then(|| shown_ms + hide_after),
        })
    }

    pub(crate) fn send_booth_reply(&mut self) {
        if self.refuse_output(crate::practice::OutputPath::PhoneRemote) {
            return;
        }
        let Some(server) = &self.remote_server else {
            return;
        };
        #[cfg(test)]
        {
            self.practice.booth_replies_sent += 1;
        }
        match server.hub.send_booth_message(&self.stage.team.reply) {
            Ok(sent) => {
                self.stage.team.reply.clear();
                self.stage.team.error = None;
                self.stage.team.record(
                    LogKind::ToPhones,
                    &sent.from,
                    &sent.text,
                    stage_view::clock_text(),
                );
            }
            Err(e) => self.stage.team.error = Some(e.to_string()),
        }
    }

    fn team_toast(&mut self, ctx: &egui::Context, now: Instant) {
        let Some((entry, at)) = self.stage.team.toast.clone() else {
            return;
        };
        if now.saturating_duration_since(at) >= TOAST_TIME {
            self.stage.team.toast = None;
            return;
        }
        let mut to_stage = false;
        let mut dismiss = false;
        egui::Area::new(egui::Id::unique("team_message_toast"))
            .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-16.0, 56.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_max_width(300.0);
                        ui.label(
                            egui::RichText::new(format!("{} · {}", entry.from, entry.time))
                                .size(11.5)
                                .color(theme::TEXT_SECONDARY),
                        );
                        ui.add(
                            egui::Label::new(egui::RichText::new(&entry.text).size(15.0)).wrap(),
                        );
                        ui.horizontal(|ui| {
                            to_stage = ui.button("Show on stage").clicked();
                            dismiss = ui.button("Dismiss").clicked();
                        });
                    });
            });
        if to_stage {
            let _ = self.show_stage_message(&entry.text);
        }
        if to_stage || dismiss {
            self.stage.team.toast = None;
        }
    }

    /// Stage tab: stage message with quick messages, then messages from phones.
    pub(super) fn stage_message_panel(&mut self, ui: &mut egui::Ui) {
        let heading = |ui: &mut egui::Ui, text: &str| {
            ui.label(
                egui::RichText::new(text)
                    .size(11.5)
                    .strong()
                    .color(egui::Color32::from_gray(0xc8)),
            );
        };
        let now = Instant::now();
        heading(ui, "STAGE MESSAGE");
        let typed = ui.add(
            egui::TextEdit::singleline(&mut self.stage.message)
                .hint_text("Message for the people on stage")
                .char_limit(MAX_CHARS)
                .desired_width(f32::INFINITY),
        );
        let enter = typed.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let mut show: Option<String> = None;
        ui.horizontal(|ui| {
            let shown = self.stage.message_shown;
            let can_show = clean(&self.stage.message).is_ok();
            if ui
                .add_enabled(can_show, egui::Button::selectable(shown, "Show on Stage"))
                .clicked()
                || (enter && can_show)
            {
                show = Some(self.stage.message.clone());
            }
            if ui.add_enabled(shown, egui::Button::new("Clear")).clicked() {
                self.stage.show_message(false);
            }
            if shown {
                if let Some(left) = self.stage.team.seconds_left(now) {
                    ui.weak(format!("hides in {left}s"));
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for preset in &self.stage.team.prefs.presets {
                if ui.button(preset).clicked() {
                    show = Some(preset.clone());
                }
            }
        });
        if let Some(text) = show {
            let _ = self.show_stage_message(&text);
        }
        let prefs = &mut self.stage.team.prefs;
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("stage_message_flash")
                .selected_text(prefs.flash.label())
                .show_ui(ui, |ui| {
                    for flash in Flash::ALL {
                        ui.selectable_value(&mut prefs.flash, flash, flash.label());
                    }
                });
            let hide_label = |secs: u32| match secs {
                0 => "Until cleared".to_owned(),
                s => format!("Hide after {s}s"),
            };
            egui::ComboBox::from_id_salt("stage_message_auto_hide")
                .selected_text(hide_label(prefs.auto_hide_secs))
                .show_ui(ui, |ui| {
                    for secs in AUTO_HIDE_CHOICES {
                        ui.selectable_value(&mut prefs.auto_hide_secs, secs, hide_label(secs));
                    }
                });
        });
        egui::CollapsingHeader::new("Edit quick messages")
            .id_salt("stage_message_presets")
            .show(ui, |ui| self.presets_editor(ui));
        ui.weak("Shows on stage screens only, never on the audience screen.");

        ui.add_space(12.0);
        heading(ui, "TEAM MESSAGES");
        let remote_on = self.remote_server.is_some();
        if remote_on {
            ui.weak("Phones paired with the Remote can send messages from its Messages page.");
        } else {
            ui.weak("Turn on Remote Control in Settings so phones can message the booth.");
        }
        let reply = ui.add_enabled(
            remote_on,
            egui::TextEdit::singleline(&mut self.stage.team.reply)
                .hint_text("Reply to phones")
                .char_limit(MAX_CHARS)
                .desired_width(f32::INFINITY),
        );
        let enter = reply.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if ui
            .add_enabled(
                remote_on && clean(&self.stage.team.reply).is_ok(),
                egui::Button::new("Send to Phones"),
            )
            .clicked()
            || (enter && remote_on)
        {
            self.send_booth_reply();
        }
        if let Some(error) = &self.stage.team.error {
            ui.label(
                egui::RichText::new(error)
                    .size(11.0)
                    .color(theme::TEXT_SECONDARY),
            );
        }
        if self.stage.team.log.is_empty() {
            ui.weak("No messages yet.");
            return;
        }
        let mut to_stage = None;
        egui::ScrollArea::vertical()
            .id_salt("team_message_log")
            .max_height(220.0)
            .show(ui, |ui| {
                for (n, entry) in self.stage.team.log.iter().enumerate() {
                    let who = match entry.kind {
                        LogKind::FromPhone => entry.from.clone(),
                        LogKind::ToPhones => "Booth → phones".to_owned(),
                        LogKind::ToStage => "Booth → stage".to_owned(),
                    };
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!("{}  {who}", entry.time))
                                .size(11.0)
                                .color(theme::TEXT_SECONDARY),
                        );
                        if entry.kind == LogKind::FromPhone
                            && ui.small_button("Show on stage").clicked()
                        {
                            to_stage = Some(n);
                        }
                    });
                    ui.add(egui::Label::new(&entry.text).wrap());
                    ui.add_space(4.0);
                }
            });
        if let Some(n) = to_stage {
            let text = self.stage.team.log[n].text.clone();
            let _ = self.show_stage_message(&text);
        }
    }

    fn presets_editor(&mut self, ui: &mut egui::Ui) {
        let team = &mut self.stage.team;
        let mut remove = None;
        for (n, preset) in team.prefs.presets.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(preset)
                        .char_limit(MAX_CHARS)
                        .desired_width(ui.available_width() - 70.0),
                );
                if ui.small_button("Remove").clicked() {
                    remove = Some(n);
                }
            });
        }
        if let Some(n) = remove {
            team.prefs.presets.remove(n);
        }
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut team.new_preset)
                    .hint_text("New quick message")
                    .char_limit(MAX_CHARS)
                    .desired_width(ui.available_width() - 70.0),
            );
            let full = team.prefs.presets.len() >= MAX_PRESETS;
            if ui
                .add_enabled(
                    !full && clean(&team.new_preset).is_ok(),
                    egui::Button::new("Add"),
                )
                .clicked()
            {
                team.prefs
                    .presets
                    .push(std::mem::take(&mut team.new_preset));
            }
        });
        if ui.small_button("Reset to defaults").clicked() {
            team.prefs.presets = StageMessagePrefs::default().presets;
        }
        // Edits are cleaned once the field loses focus, so typing a space still works.
        if !ui.ctx().memory(|m| m.focused().is_some()) {
            let normalized = team.prefs.clone().normalized();
            if normalized != team.prefs {
                team.prefs = normalized;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_messages_are_one_short_line() {
        assert_eq!(clean("  Wrap\nup  ").as_deref(), Ok("Wrap up"));
        assert_eq!(clean("   "), Err(team::TextError::Empty));
        assert!(clean(&"a".repeat(MAX_CHARS)).is_ok());
        assert_eq!(
            clean(&"a".repeat(MAX_CHARS + 1)),
            Err(team::TextError::TooLong { max: MAX_CHARS })
        );
    }

    #[test]
    fn presets_round_trip_through_the_file() {
        let dir = std::env::temp_dir().join(format!(
            "canticle-stage-messages-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let fresh = TeamMessenger::load(&dir);
        assert_eq!(fresh.prefs, StageMessagePrefs::default());
        assert_eq!(fresh.prefs.presets[0], "Wrap up");

        let mut team = fresh;
        team.prefs.presets = vec!["Bridge again".into(), "Key change".into()];
        team.prefs.flash = Flash::Keep;
        team.prefs.auto_hide_secs = 30;
        let t = Instant::now();
        team.save_if_settled(Some(&dir), t);
        assert!(!dir.join(FILE).exists(), "waits for edits to settle");
        team.save_if_settled(Some(&dir), t + SAVE_DELAY);
        assert!(team.error.is_none());
        assert!(dir.join("proworship-stage-messages.json").exists());

        let loaded = TeamMessenger::load(&dir);
        assert_eq!(loaded.prefs, team.prefs);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn typing_restarts_the_save_delay() {
        let dir = std::env::temp_dir().join(format!(
            "canticle-stage-messages-debounce-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut team = TeamMessenger::load(&dir);
        let t = Instant::now();
        let step = SAVE_DELAY / 2;
        for (n, word) in ["W", "Wa", "Wai", "Wait"].into_iter().enumerate() {
            team.prefs.presets[0] = word.into();
            team.save_if_settled(Some(&dir), t + step * n as u32);
            assert!(!dir.join(FILE).exists(), "still typing");
        }
        team.save_if_settled(Some(&dir), t + step * 3 + SAVE_DELAY);
        assert_eq!(TeamMessenger::load(&dir).prefs.presets[0], "Wait");
        // Quitting saves a change that has not settled yet.
        team.prefs.presets[0] = "Wait here".into();
        team.save_if_settled(Some(&dir), t + step * 10);
        assert!(team.save_due_in().is_some());
        team.save_now(Some(&dir));
        assert!(team.save_due_in().is_none());
        assert_eq!(TeamMessenger::load(&dir).prefs.presets[0], "Wait here");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn older_or_hand_edited_files_are_cleaned() {
        let prefs: StageMessagePrefs = serde_json::from_str(
            r#"{"presets":["  Wrap  up ","wrap up","", "Look here"],"autoHideSecs":999999}"#,
        )
        .unwrap();
        let prefs = prefs.normalized();
        assert_eq!(prefs.presets, vec!["Wrap up", "Look here"]);
        assert_eq!(prefs.flash, Flash::Briefly);
        assert_eq!(prefs.auto_hide_secs, MAX_AUTO_HIDE_SECS);
        let empty: StageMessagePrefs = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, StageMessagePrefs::default());
    }

    #[test]
    fn messages_expire_only_when_auto_hide_is_set() {
        let t = Instant::now();
        assert!(!expired(t, 0, t + Duration::from_secs(100_000)));
        assert!(!expired(t, 10, t + Duration::from_millis(9_999)));
        assert!(expired(t, 10, t + Duration::from_secs(10)));
        assert_eq!(seconds_left(t, 0, t), None);
        assert_eq!(seconds_left(t, 10, t), Some(10));
        assert_eq!(
            seconds_left(t, 10, t + Duration::from_millis(9_100)),
            Some(1)
        );
        assert_eq!(seconds_left(t, 10, t + Duration::from_secs(60)), Some(0));
    }

    #[test]
    fn tick_hides_after_the_auto_hide_time_and_restarts_on_show() {
        let mut team = TeamMessenger::default();
        team.prefs.auto_hide_secs = 10;
        let t = Instant::now();
        assert!(!team.tick_stage(true, t));
        assert!(!team.tick_stage(true, t + Duration::from_secs(9)));
        // Shown again (a new message): the clock restarts.
        team.mark_shown(t + Duration::from_secs(9));
        assert!(!team.tick_stage(true, t + Duration::from_secs(18)));
        assert!(team.tick_stage(true, t + Duration::from_secs(19)));
        // Hidden, then shown elsewhere: the clock starts from that show.
        assert!(!team.tick_stage(false, t + Duration::from_secs(20)));
        assert!(!team.tick_stage(true, t + Duration::from_secs(100)));
        assert!(team.tick_stage(true, t + Duration::from_secs(110)));
        team.prefs.auto_hide_secs = 0;
        assert!(!team.tick_stage(true, t + Duration::from_secs(10_000)));
    }

    #[test]
    fn flash_modes() {
        let ms = Duration::from_millis;
        assert!(!flash_phase(Flash::Off, ms(0)));
        assert!(flash_phase(Flash::Briefly, ms(0)));
        assert!(!flash_phase(Flash::Briefly, ms(400)));
        assert!(flash_phase(Flash::Briefly, ms(800)));
        assert!(!flash_phase(Flash::Briefly, ms(3_200)));
        assert!(flash_phase(Flash::Keep, ms(60_000)));
        assert!(!flash_phase(Flash::Keep, ms(60_400)));
        assert!(flash_phase(Flash::Keep, ms(60_800)));
    }

    #[test]
    fn stage_messages_never_reach_the_audience_output() {
        let mut app = CanticleApp::new();
        app.show_stage_message("  One more chorus ").unwrap();
        app.refresh_global_overlays();
        assert!(app.outputs.iter().all(|o| o.message_text_items.is_empty()));
        assert_eq!(
            app.stage_snapshot().message.as_deref(),
            Some("One more chorus")
        );
        assert_eq!(app.stage.team.log[0].kind, LogKind::ToStage);
        assert!(app.show_stage_message(" ").is_err());
    }

    #[test]
    fn phone_messages_are_logged_and_toasted() {
        let mut app = CanticleApp::new();
        let message = TeamMessage {
            id: 1,
            from: "Bass".into(),
            text: "<b>Ready</b>".into(),
            sent_at_ms: 0,
            direction: team::Direction::ToBooth,
        };
        app.receive_team_messages(vec![message], Instant::now());
        let entry = &app.stage.team.log[0];
        assert_eq!(
            (entry.kind, entry.from.as_str()),
            (LogKind::FromPhone, "Bass")
        );
        assert_eq!(entry.text, "<b>Ready</b>", "shown as plain text");
        assert!(app.stage.team.toast.is_some());
        // Without the Remote running there is nowhere to reply to.
        app.stage.team.reply = "Thanks".into();
        app.send_booth_reply();
        assert_eq!(app.stage.team.log.len(), 1);
    }

    #[test]
    fn the_log_keeps_the_newest_fifty() {
        let mut team = TeamMessenger::default();
        for n in 0..LOG_LIMIT + 5 {
            team.record(LogKind::FromPhone, "Drums", &format!("m{n}"), "7:00".into());
        }
        assert_eq!(team.log.len(), LOG_LIMIT);
        assert_eq!(team.log[0].text, format!("m{}", LOG_LIMIT + 4));
    }
}

//! Volunteer-friendly keyboard and safety helpers for Show mode.
//!
//! * Slide keys: the arrow keys and a presentation clicker's Page Down / Page Up move
//!   the live slide.
//! * Group keys: C, V and B jump to the current song's Chorus, Verse and Bridge groups.
//!   Repeated presses cycle later groups of the same kind. A missing group does nothing.
//!   The keys are ignored in Edit mode, in a text field, with any modifier, and while a
//!   modal prompt is open. Arrow and clicker keys use the same modal gate.
//! * Shift+Esc clears everything on the audience screens, but only when nothing else
//!   could want Esc (no text field, dialog, popup or full-page panel open this frame or
//!   last frame), and not within a short cooldown after Esc closed something. Plain Esc
//!   never clears: clickers send it from their start/stop button, and people tap it twice
//!   to get out of things.
//! * A click on the toolbar's Audience light asks for a second click before turning the
//!   screens off, so a stray click mid-service cannot blank the room. Menus, Cmd+3 and
//!   MIDI turn them off at once.

use eframe::egui;
use std::time::{Duration, Instant};

/// What a key does in Show mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ShowKey {
    Next,
    Previous,
}

/// The slide keys, in the order they are checked. Page Down / Page Up are what most
/// presentation clickers send.
pub(super) const SLIDE_KEYS: [(egui::Key, ShowKey); 4] = [
    (egui::Key::ArrowRight, ShowKey::Next),
    (egui::Key::PageDown, ShowKey::Next),
    (egui::Key::ArrowLeft, ShowKey::Previous),
    (egui::Key::PageUp, ShowKey::Previous),
];

/// Chorus, Verse or Bridge: the song groups C, V and B jump to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SongGroup {
    Chorus,
    Verse,
    Bridge,
}

/// Unmodified C, V and B, in the order they are checked.
pub(super) const GROUP_KEYS: [(egui::Key, SongGroup); 3] = [
    (egui::Key::C, SongGroup::Chorus),
    (egui::Key::V, SongGroup::Verse),
    (egui::Key::B, SongGroup::Bridge),
];

/// Consume `key` only when it was pressed with no modifiers.
///
/// egui's [`egui::InputState::consume_key`] ignores extra Shift and Alt, which would
/// otherwise let Shift+V jump songs while the operator is trying to type.
pub(super) fn consume_unmodified_key(input: &mut egui::InputState, key: egui::Key) -> bool {
    let mut found = false;
    input.events.retain(|event| {
        let is_match = matches!(
            event,
            egui::Event::Key {
                key: event_key,
                modifiers,
                pressed: true,
                ..
            } if *event_key == key && modifiers.is_none()
        );
        found |= is_match;
        !is_match
    });
    found
}

/// One arrangement slide's group identity and classified kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SlideGroup {
    /// Lowercased label used to tell Verse 1 from Verse 2 when they sit together.
    pub identity: String,
    pub kind: Option<SongGroup>,
}

/// Classify a slide from its visible group label and FreeShow `globalGroup`.
pub(super) fn slide_group(group: Option<&str>, global_group: Option<&str>) -> SlideGroup {
    let identity = group
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .or_else(|| {
            global_group
                .map(str::trim)
                .filter(|label| !label.is_empty())
        })
        .unwrap_or("")
        .to_ascii_lowercase();
    SlideGroup {
        kind: song_group_kind(group, global_group),
        identity,
    }
}

fn song_group_kind(group: Option<&str>, global_group: Option<&str>) -> Option<SongGroup> {
    global_group
        .and_then(kind_from_token)
        .or_else(|| group.and_then(kind_from_label))
}

fn kind_from_label(label: &str) -> Option<SongGroup> {
    let trimmed = label.trim();
    let base = trimmed
        .trim_end_matches(|ch: char| ch.is_ascii_digit())
        .trim_end_matches([' ', '-', '_', '.'])
        .trim();
    kind_from_token(base)
}

fn kind_from_token(token: &str) -> Option<SongGroup> {
    match token
        .trim()
        .to_ascii_lowercase()
        .replace(['-', ' '], "_")
        .as_str()
    {
        "verse" => Some(SongGroup::Verse),
        "chorus" | "refrain" => Some(SongGroup::Chorus),
        "bridge" => Some(SongGroup::Bridge),
        _ => None,
    }
}

/// Next layout index for `want`, cycling later groups of that kind. `None` when the
/// song has no matching group.
pub(super) fn next_group_jump(
    slides: &[SlideGroup],
    current: usize,
    want: SongGroup,
) -> Option<usize> {
    if slides.is_empty() {
        return None;
    }
    let current = current.min(slides.len() - 1);
    let mut starts = Vec::new();
    for (i, slide) in slides.iter().enumerate() {
        if slide.kind != Some(want) {
            continue;
        }
        let new_run =
            i == 0 || slides[i - 1].kind != Some(want) || slides[i - 1].identity != slide.identity;
        if new_run {
            starts.push(i);
        }
    }
    let first = *starts.first()?;
    if slides[current].kind == Some(want) {
        let run_start = starts
            .iter()
            .copied()
            .rev()
            .find(|&start| start <= current)
            .unwrap_or(first);
        Some(
            starts
                .iter()
                .copied()
                .find(|&start| start > run_start)
                .unwrap_or(first),
        )
    } else {
        Some(
            starts
                .iter()
                .copied()
                .find(|&start| start >= current)
                .unwrap_or(first),
        )
    }
}

/// With [`CLEAR_ALL_MODIFIERS`], clears everything on the audience screens in Show mode
/// (see [`EscGuard`] and [`EscState`]).
pub(super) const CLEAR_ALL_KEY: egui::Key = egui::Key::Escape;
/// Clear All is Shift+Esc; plain Esc only leaves fields and closes dialogs.
pub(super) const CLEAR_ALL_MODIFIERS: egui::Modifiers = egui::Modifiers::SHIFT;

/// After a frame where Esc closed something or was blocked by the guard, Clear All
/// waits this long, so a quick second Shift+Esc does not also clear the screens.
pub(super) const ESC_COOLDOWN: Duration = Duration::from_millis(500);

/// Everything that should keep Esc from clearing the screens. Built at the start of a
/// frame from this frame's state *and* the state stored at the end of the last frame:
/// egui drops a text field's focus on Esc before the frame runs, and popups close on
/// it, so this frame alone could already look clear.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct EscGuard {
    pub edit_mode: bool,
    /// Settings, Remote, Planning Center, the stage editor or another full-page panel.
    pub page_open: bool,
    pub text_focused: bool,
    /// A window, popup, menu or modal was on screen last frame.
    pub overlay_open: bool,
}

impl EscGuard {
    pub(super) fn allows_clear_all(self) -> bool {
        !(self.edit_mode || self.page_open || self.text_focused || self.overlay_open)
    }
}

/// Esc state carried between frames.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct EscState {
    /// A text field had focus at the end of the last frame.
    prev_text_focused: bool,
    /// A window, popup, menu or modal was open at the end of the last frame.
    prev_overlay_open: bool,
    cooldown_until: Option<Instant>,
}

impl EscState {
    /// The guard for this frame: blocked if a field or overlay is open now or was at
    /// the end of the last frame.
    pub(super) fn guard(
        &self,
        edit_mode: bool,
        page_open: bool,
        text_focused_now: bool,
        overlay_open_now: bool,
    ) -> EscGuard {
        EscGuard {
            edit_mode,
            page_open,
            text_focused: text_focused_now || self.prev_text_focused,
            overlay_open: overlay_open_now || self.prev_overlay_open,
        }
    }

    /// Call once per frame in which Esc was pressed (any modifiers). `shift_esc` is
    /// whether the press was Shift+Esc and still unused; `consumed` is whether
    /// something earlier in the frame used the Esc. Returns whether to Clear All.
    pub(super) fn on_esc(
        &mut self,
        guard: EscGuard,
        shift_esc: bool,
        consumed: bool,
        now: Instant,
    ) -> bool {
        if consumed || !guard.allows_clear_all() {
            self.cooldown_until = Some(now + ESC_COOLDOWN);
            return false;
        }
        shift_esc && !self.cooling_down(now)
    }

    pub(super) fn cooling_down(&self, now: Instant) -> bool {
        self.cooldown_until.is_some_and(|until| now < until)
    }

    /// Remember this frame's focus and overlays for the next frame's guard.
    pub(super) fn end_frame(&mut self, text_focused: bool, overlay_open: bool) {
        self.prev_text_focused = text_focused;
        self.prev_overlay_open = overlay_open;
    }
}

/// Whether any floating layer (window, popup, menu, modal) is visible.
pub(super) fn overlay_open(ctx: &egui::Context) -> bool {
    ctx.memory(|m| {
        m.areas()
            .visible_layer_ids()
            .iter()
            .any(|layer| matches!(layer.order, egui::Order::Middle | egui::Order::Foreground))
    })
}

/// How long the Audience light stays armed waiting for the confirming click.
pub(super) const AUDIENCE_ARM_WINDOW: Duration = Duration::from_secs(3);
/// A confirming click sooner than this after arming is ignored, so a double-click
/// cannot turn the screens off.
pub(super) const AUDIENCE_CONFIRM_DELAY: Duration = Duration::from_millis(400);

/// What one click on the toolbar's Audience light should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AudiencePress {
    TurnOn,
    /// First click while on: ask for confirmation.
    Arm,
    /// A second click too soon after arming (a double-click): stay armed.
    Ignore,
    TurnOff,
}

/// Arm-then-confirm state for turning the audience screens off from the toolbar light.
/// Only the light's clicks use it; other inputs turn the screens off at once.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct AudienceArm {
    armed_at: Option<Instant>,
}

impl AudienceArm {
    pub(super) fn press(&mut self, on: bool, now: Instant) -> AudiencePress {
        if !on {
            self.armed_at = None;
            return AudiencePress::TurnOn;
        }
        if let Some(at) = self.armed_at.filter(|_| self.is_armed(now)) {
            if now.saturating_duration_since(at) < AUDIENCE_CONFIRM_DELAY {
                return AudiencePress::Ignore;
            }
            self.armed_at = None;
            AudiencePress::TurnOff
        } else {
            self.armed_at = Some(now);
            AudiencePress::Arm
        }
    }

    pub(super) fn is_armed(&self, now: Instant) -> bool {
        self.armed_at
            .is_some_and(|at| now.saturating_duration_since(at) <= AUDIENCE_ARM_WINDOW)
    }

    /// Time left before the arm lapses, for scheduling a repaint.
    pub(super) fn remaining(&self, now: Instant) -> Option<Duration> {
        let at = self.armed_at?;
        AUDIENCE_ARM_WINDOW.checked_sub(now.saturating_duration_since(at))
    }

    pub(super) fn disarm(&mut self) {
        self.armed_at = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Key;

    fn slide_key(key: Key) -> Option<ShowKey> {
        SLIDE_KEYS
            .iter()
            .find(|(k, _)| *k == key)
            .map(|&(_, action)| action)
    }

    #[test]
    fn clicker_and_arrow_keys_move_slides() {
        assert_eq!(slide_key(Key::ArrowRight), Some(ShowKey::Next));
        assert_eq!(slide_key(Key::PageDown), Some(ShowKey::Next));
        assert_eq!(slide_key(Key::ArrowLeft), Some(ShowKey::Previous));
        assert_eq!(slide_key(Key::PageUp), Some(ShowKey::Previous));
    }

    fn grouped(labels: &[&str]) -> Vec<SlideGroup> {
        labels
            .iter()
            .map(|label| slide_group(Some(label), None))
            .collect()
    }

    #[test]
    fn group_keys_are_unmodified_c_v_and_b() {
        assert_eq!(
            GROUP_KEYS,
            [
                (Key::C, SongGroup::Chorus),
                (Key::V, SongGroup::Verse),
                (Key::B, SongGroup::Bridge),
            ]
        );
        assert_eq!(slide_key(Key::C), None);
        assert_eq!(slide_key(Key::V), None);
        assert_eq!(slide_key(Key::B), None);
    }

    #[test]
    fn unmodified_consume_ignores_shift_and_command() {
        let mut input = egui::InputState::default();
        input.events.push(egui::Event::Key {
            key: Key::V,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::SHIFT,
        });
        assert!(!consume_unmodified_key(&mut input, Key::V));
        input.events.push(egui::Event::Key {
            key: Key::V,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        assert!(consume_unmodified_key(&mut input, Key::V));
        assert!(!consume_unmodified_key(&mut input, Key::V));
    }

    #[test]
    fn verse_chorus_and_bridge_labels_are_classified() {
        assert_eq!(
            slide_group(Some("Verse 1"), Some("verse")).kind,
            Some(SongGroup::Verse)
        );
        assert_eq!(
            slide_group(Some("Chorus"), None).kind,
            Some(SongGroup::Chorus)
        );
        assert_eq!(
            slide_group(None, Some("bridge")).kind,
            Some(SongGroup::Bridge)
        );
        assert_eq!(
            slide_group(Some("Refrain"), None).kind,
            Some(SongGroup::Chorus)
        );
        assert_eq!(
            slide_group(Some("Pre-Chorus"), Some("pre_chorus")).kind,
            None
        );
        assert_eq!(slide_group(Some("Title Slide"), None).kind, None);
    }

    #[test]
    fn repeated_verse_jumps_cycle_later_verses() {
        let slides = grouped(&[
            "Title Slide",
            "Verse 1",
            "Verse 1",
            "Chorus",
            "Verse 2",
            "Chorus",
            "Bridge",
        ]);
        assert_eq!(next_group_jump(&slides, 0, SongGroup::Verse), Some(1));
        assert_eq!(next_group_jump(&slides, 1, SongGroup::Verse), Some(4));
        assert_eq!(next_group_jump(&slides, 2, SongGroup::Verse), Some(4));
        assert_eq!(next_group_jump(&slides, 4, SongGroup::Verse), Some(1));
        assert_eq!(next_group_jump(&slides, 3, SongGroup::Chorus), Some(5));
        assert_eq!(next_group_jump(&slides, 5, SongGroup::Chorus), Some(3));
        assert_eq!(next_group_jump(&slides, 0, SongGroup::Bridge), Some(6));
        assert_eq!(next_group_jump(&slides, 6, SongGroup::Bridge), Some(6));
    }

    #[test]
    fn a_missing_group_does_not_jump() {
        let slides = grouped(&["Verse 1", "Verse 2"]);
        assert_eq!(next_group_jump(&slides, 0, SongGroup::Chorus), None);
        assert_eq!(next_group_jump(&slides, 0, SongGroup::Bridge), None);
        assert_eq!(next_group_jump(&[], 0, SongGroup::Verse), None);
    }

    #[test]
    fn escape_and_space_are_not_slide_keys() {
        // Shift+Esc is Clear All; Space stays with focused buttons and slide cards.
        assert_eq!(CLEAR_ALL_KEY, Key::Escape);
        assert_eq!(CLEAR_ALL_MODIFIERS, egui::Modifiers::SHIFT);
        assert_eq!(slide_key(Key::Escape), None);
        assert_eq!(slide_key(Key::Space), None);
        assert_eq!(slide_key(Key::A), None);
    }

    #[test]
    fn escape_clears_only_when_nothing_else_wants_it() {
        assert!(EscGuard::default().allows_clear_all());
        for guard in [
            EscGuard {
                edit_mode: true,
                ..Default::default()
            },
            EscGuard {
                page_open: true,
                ..Default::default()
            },
            EscGuard {
                text_focused: true,
                ..Default::default()
            },
            EscGuard {
                overlay_open: true,
                ..Default::default()
            },
        ] {
            assert!(!guard.allows_clear_all(), "{guard:?}");
        }
    }

    #[test]
    fn audience_turns_on_at_once_but_needs_a_second_press_to_turn_off() {
        let t0 = Instant::now();
        let mut arm = AudienceArm::default();
        assert_eq!(arm.press(false, t0), AudiencePress::TurnOn);
        assert!(!arm.is_armed(t0));
        assert_eq!(arm.press(true, t0), AudiencePress::Arm);
        assert!(arm.is_armed(t0 + Duration::from_secs(1)));
        assert_eq!(
            arm.press(true, t0 + Duration::from_secs(1)),
            AudiencePress::TurnOff
        );
        assert!(!arm.is_armed(t0 + Duration::from_secs(1)));
    }

    #[test]
    fn a_double_click_does_not_confirm_audience_off() {
        let t0 = Instant::now();
        let mut arm = AudienceArm::default();
        assert_eq!(arm.press(true, t0), AudiencePress::Arm);
        // The second click of a double-click lands well inside the confirm delay.
        let quick = t0 + Duration::from_millis(150);
        assert_eq!(arm.press(true, quick), AudiencePress::Ignore);
        assert!(arm.is_armed(quick), "still armed after the ignored click");
        let just_under = t0 + AUDIENCE_CONFIRM_DELAY - Duration::from_millis(1);
        assert_eq!(arm.press(true, just_under), AudiencePress::Ignore);
        // A deliberate second click after the delay confirms.
        assert_eq!(
            arm.press(true, t0 + AUDIENCE_CONFIRM_DELAY),
            AudiencePress::TurnOff
        );
    }

    /// Simulates frames: egui has already dropped the field's focus on the Esc frame,
    /// so only the state stored at the end of the previous frame shows it was focused.
    #[test]
    fn esc_that_leaves_a_focused_field_never_clears() {
        let t0 = Instant::now();
        let mut esc = EscState::default();
        // Frame 1: typing in a field.
        esc.end_frame(true, false);
        // Frame 2: Shift+Esc pressed; egui already surrendered focus at frame start.
        let guard = esc.guard(false, false, false, false);
        assert!(
            guard.text_focused,
            "previous frame's focus blocks the guard"
        );
        assert!(!esc.on_esc(guard, true, false, t0));
        esc.end_frame(false, false);
        // Frame 3, quickly after: a second Shift+Esc is still in the cooldown.
        let t1 = t0 + Duration::from_millis(200);
        let guard = esc.guard(false, false, false, false);
        assert!(guard.allows_clear_all());
        assert!(!esc.on_esc(guard, true, false, t1));
        // After the cooldown, Shift+Esc clears.
        let t2 = t0 + ESC_COOLDOWN;
        assert!(esc.on_esc(esc.guard(false, false, false, false), true, false, t2));
    }

    #[test]
    fn esc_that_closes_a_popup_never_clears() {
        let t0 = Instant::now();
        let mut esc = EscState::default();
        esc.end_frame(false, true); // a popup was open last frame
        let guard = esc.guard(false, false, false, false); // and closed this frame
        assert!(guard.overlay_open);
        assert!(!esc.on_esc(guard, true, false, t0));
        assert!(esc.cooling_down(t0 + Duration::from_millis(499)));
        assert!(!esc.cooling_down(t0 + ESC_COOLDOWN));
    }

    #[test]
    fn esc_consumed_elsewhere_starts_the_cooldown() {
        let t0 = Instant::now();
        let mut esc = EscState::default();
        let guard = esc.guard(false, false, false, false);
        assert!(!esc.on_esc(guard, true, true, t0));
        assert!(!esc.on_esc(guard, true, false, t0 + Duration::from_millis(100)));
        assert!(esc.on_esc(guard, true, false, t0 + ESC_COOLDOWN));
    }

    #[test]
    fn only_shift_esc_clears_plain_esc_never_does() {
        let t0 = Instant::now();
        let mut esc = EscState::default();
        let guard = esc.guard(false, false, false, false);
        assert!(guard.allows_clear_all());
        // Plain Esc (a clicker's start/stop button, or a double-tap) does nothing.
        assert!(!esc.on_esc(guard, false, false, t0));
        assert!(!esc.on_esc(guard, false, false, t0 + Duration::from_millis(50)));
        // And on its own it starts no cooldown.
        assert!(!esc.cooling_down(t0 + Duration::from_millis(60)));
        assert!(esc.on_esc(guard, true, false, t0 + Duration::from_millis(60)));
    }

    #[test]
    fn audience_arm_lapses() {
        let t0 = Instant::now();
        let mut arm = AudienceArm::default();
        assert_eq!(arm.press(true, t0), AudiencePress::Arm);
        let late = t0 + AUDIENCE_ARM_WINDOW + Duration::from_millis(1);
        assert!(!arm.is_armed(late));
        assert_eq!(arm.remaining(late), None);
        // A late press arms again rather than turning off.
        assert_eq!(arm.press(true, late), AudiencePress::Arm);
        arm.disarm();
        assert!(!arm.is_armed(late));
    }
}

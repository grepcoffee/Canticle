//! Volunteer-friendly keyboard and safety helpers for Show mode.
//!
//! * Slide keys: the arrow keys and a presentation clicker's Page Down / Page Up move
//!   the live slide.
//! * Esc clears everything on the audience screens, but only when nothing else could
//!   want it (no text field, dialog, popup or full-page panel open).
//! * The Audience light asks for a second click before turning the screens off, so a
//!   stray click mid-service cannot blank the room.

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

/// Clears everything on the audience screens in Show mode (see [`EscGuard`]).
pub(super) const CLEAR_ALL_KEY: egui::Key = egui::Key::Escape;

/// Snapshot of everything that should keep Esc from clearing the screens, taken at the
/// start of a frame (before a dialog that closes on Esc has had a chance to close).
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

/// What one press of the Audience light (or Cmd+3) should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AudiencePress {
    TurnOn,
    /// First press while on: ask for confirmation.
    Arm,
    TurnOff,
}

/// Arm-then-confirm state for turning the audience screens off.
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
        if self.is_armed(now) {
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

    #[test]
    fn escape_and_space_are_not_slide_keys() {
        // Esc is Clear All; Space stays with focused buttons and slide cards.
        assert_eq!(CLEAR_ALL_KEY, Key::Escape);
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

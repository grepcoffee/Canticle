//! The host's half of the things control recomputes each frame. A scene carries the
//! wall-clock times behind them, so they keep moving while control is blocked. Each
//! function works from those times alone, so it gives what control would have sent.

use canticle_compositor::visuals_paint::{EffectStack, VisualLayerFrame};
use std::time::Duration;

use crate::{
    countdowns::{display_time, Countdown},
    stage_view::StageSnapshot,
    team_messages::{flash_phase, Flash},
    visuals::LayerFade,
};

/// Bring running countdowns up to `now`. True while any is still running.
pub(super) fn countdowns(countdowns: &mut Vec<Countdown>, now: u64) -> bool {
    let mut running = false;
    countdowns.retain_mut(|countdown| {
        let Some(clock) = countdown.clock else {
            return true;
        };
        let left = clock.ends_ms.saturating_sub(now);
        countdown.value = display_time(left.div_ceil(1000));
        running |= left > 0;
        left > 0 || !clock.clear
    });
    running
}

/// The same for the stage screens: countdowns, the count-up timer, and the message
/// flashing and hiding itself.
pub(super) fn stage(snapshot: &mut StageSnapshot, now: u64) -> bool {
    let mut running = countdowns(&mut snapshot.countdowns, now);
    if let (Some((_, value)), Some(since)) = (&mut snapshot.timer, snapshot.timer_since_ms) {
        *value = display_time(now.saturating_sub(since) / 1000);
        running = true;
    }
    if let Some(clock) = snapshot.message_clock {
        if clock.hide_ms.is_some_and(|hide| now >= hide) {
            snapshot.message = None;
            snapshot.message_flash = false;
            snapshot.message_clock = None;
        } else {
            let elapsed = Duration::from_millis(now.saturating_sub(clock.shown_ms));
            snapshot.message_flash = flash_phase(clock.flash, elapsed);
            // A brief flash is over after a few seconds; a few more frames do no harm.
            running |= clock.hide_ms.is_some()
                || match clock.flash {
                    Flash::Off => false,
                    Flash::Briefly => elapsed < Duration::from_secs(5),
                    Flash::Keep => true,
                };
        }
    }
    running
}

/// Move the crossfades on, dropping what has faded out. True while any is running.
pub(super) fn fades(
    layers: &mut Vec<VisualLayerFrame>,
    fades: &mut Vec<LayerFade>,
    now: u64,
) -> bool {
    fades.retain(|fade| {
        let Some(layer) = layers.iter_mut().find(|l| l.layer_id == fade.layer_id) else {
            return false;
        };
        let elapsed = now.saturating_sub(fade.started_ms);
        layer.fade = (elapsed as f32 / fade.duration_ms.max(1) as f32).min(1.0);
        if elapsed < fade.duration_ms {
            return true;
        }
        layer.previous = None;
        layer.previous_effects = EffectStack::default();
        false
    });
    layers.retain(|layer| layer.path.is_some() || layer.previous.is_some());
    !fades.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{countdowns::CountdownClock, countdowns::Template, team_messages::MessageClock};

    fn countdown(ends_ms: u64, clear: bool) -> Countdown {
        Countdown {
            name: "Start".into(),
            value: "1:00".into(),
            template: Template::Corner,
            clock: Some(CountdownClock { ends_ms, clear }),
        }
    }

    #[test]
    fn a_running_countdown_counts_down_and_stops_at_zero_as_configured() {
        let mut list = vec![countdown(10_000, false), countdown(10_000, true)];
        assert!(countdowns(&mut list, 4_500));
        assert_eq!(list[0].value, "0:06");
        assert!(!countdowns(&mut list, 12_000));
        assert_eq!(list.len(), 1, "the one set to clear is gone");
        assert_eq!(list[0].value, "0:00");
    }

    #[test]
    fn stage_clock_counts_up_and_the_message_flashes_then_hides() {
        let mut snapshot = StageSnapshot {
            timer: Some(("Sermon".into(), "0:00".into())),
            timer_since_ms: Some(1_000),
            message: Some("Wrap up".into()),
            message_clock: Some(MessageClock {
                shown_ms: 1_000,
                flash: Flash::Keep,
                hide_ms: Some(5_000),
            }),
            ..Default::default()
        };
        assert!(stage(&mut snapshot, 1_100));
        assert!(snapshot.message_flash);
        stage(&mut snapshot, 1_500);
        assert!(!snapshot.message_flash, "the dark phase");
        assert_eq!(snapshot.timer.as_ref().unwrap().1, "0:00");
        stage(&mut snapshot, 66_000);
        assert_eq!(snapshot.timer.as_ref().unwrap().1, "1:05");
        assert_eq!(snapshot.message, None);
    }

    #[test]
    fn a_crossfade_finishes_and_drops_what_faded_out() {
        let layer = |id: &str, path: Option<&str>| VisualLayerFrame {
            layer_id: id.into(),
            path: path.map(Into::into),
            previous: Some("old.mp4".into()),
            fade: 0.0,
            opacity: 1.0,
            blend: Default::default(),
            effects: Default::default(),
            previous_effects: Default::default(),
        };
        let fade = |id: &str| LayerFade {
            layer_id: id.into(),
            started_ms: 1_000,
            duration_ms: 2_000,
        };
        let mut layers = vec![layer("a", Some("new.mp4")), layer("b", None)];
        let mut running = vec![fade("a"), fade("b")];
        assert!(fades(&mut layers, &mut running, 2_000));
        assert_eq!(layers[0].fade, 0.5);
        assert!(!fades(&mut layers, &mut running, 3_500));
        assert_eq!(layers.len(), 1, "a layer fading out to nothing is gone");
        assert_eq!((layers[0].fade, &layers[0].previous), (1.0, &None));
    }
}

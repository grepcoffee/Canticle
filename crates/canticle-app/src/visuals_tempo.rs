//! The Visuals deck clock: BPM, beat phase, tap tempo, nudge and resync.
//!
//! Only the BPM is saved (in the deck). The phase is live: it starts when the app opens
//! and the operator lines it up with the band by tapping or resyncing.

use canticle_model::Tempo;
use std::time::{Duration, Instant};

/// Taps further apart than this start a new count.
const TAP_RESET: Duration = Duration::from_secs(2);
/// The BPM is the average over at most this many taps.
const MAX_TAPS: usize = 8;
/// How far one nudge moves the beat phase.
pub(super) const NUDGE: Duration = Duration::from_millis(20);

#[derive(Debug, Clone, Copy)]
pub(super) struct TempoClock {
    bpm: f32,
    /// When beat 0 fell (may be slightly in the future after a backwards nudge).
    origin: Instant,
    taps: [Instant; MAX_TAPS],
    tap_count: usize,
}

impl Default for TempoClock {
    fn default() -> Self {
        Self::new(Tempo::default().bpm, Instant::now())
    }
}

/// Signed seconds from `from` to `to`.
fn seconds_between(from: Instant, to: Instant) -> f64 {
    match to.checked_duration_since(from) {
        Some(ahead) => ahead.as_secs_f64(),
        None => -from.duration_since(to).as_secs_f64(),
    }
}

fn offset(instant: Instant, seconds: f64) -> Instant {
    let duration = Duration::from_secs_f64(seconds.abs());
    if seconds >= 0.0 {
        instant + duration
    } else {
        instant.checked_sub(duration).unwrap_or(instant)
    }
}

impl TempoClock {
    pub(super) fn new(bpm: f32, now: Instant) -> Self {
        TempoClock {
            bpm: Tempo::clamp_bpm(bpm),
            origin: now,
            taps: [now; MAX_TAPS],
            tap_count: 0,
        }
    }

    #[cfg(test)]
    pub(super) fn bpm(&self) -> f32 {
        self.bpm
    }

    fn seconds_per_beat(&self) -> f64 {
        60.0 / f64::from(self.bpm)
    }

    /// Beats since the clock's origin (fractional).
    pub(super) fn beat_at(&self, now: Instant) -> f64 {
        seconds_between(self.origin, now) / self.seconds_per_beat()
    }

    /// Change the tempo without a jump in the current beat position.
    pub(super) fn set_bpm(&mut self, bpm: f32, now: Instant) {
        let bpm = Tempo::clamp_bpm(bpm);
        if (bpm - self.bpm).abs() < 1e-4 {
            return;
        }
        let beat = self.beat_at(now);
        self.bpm = bpm;
        self.origin = offset(now, -beat * self.seconds_per_beat());
    }

    /// Halve or double the tempo (`factor` 0.5 or 2.0) keeping beat 0 where it was, so
    /// every old downbeat is still a beat at the new tempo. Returns the new BPM, or `None`
    /// (and leaves the clock alone) when the result would be out of range.
    pub(super) fn scale_bpm(&mut self, factor: f32) -> Option<f32> {
        let bpm = scaled_bpm(self.bpm, factor)?;
        self.bpm = bpm;
        Some(bpm)
    }

    /// Register a tap. Each tap lands on a beat; from the second tap on, returns the
    /// tempo averaged over the recent taps.
    pub(super) fn tap(&mut self, now: Instant) -> Option<f32> {
        let last = self.taps[..self.tap_count].last().copied();
        if last.is_none_or(|last| now < last || now - last > TAP_RESET) {
            self.tap_count = 0;
        }
        if self.tap_count == MAX_TAPS {
            self.taps.copy_within(1.., 0);
            self.tap_count -= 1;
        }
        self.taps[self.tap_count] = now;
        self.tap_count += 1;

        // Count beats at the old tempo, so a tempo change keeps the beat number (as
        // `set_bpm` does) instead of rescaling everything since the origin.
        let beat = self.beat_at(now).round();
        let bpm = tap_bpm(&self.taps[..self.tap_count]);
        if let Some(bpm) = bpm {
            self.bpm = Tempo::clamp_bpm(bpm);
        }
        // Put the tap on the nearest whole beat.
        self.origin = offset(now, -beat * self.seconds_per_beat());
        bpm.map(|_| self.bpm)
    }

    /// Move the phase by [`NUDGE`]: ahead makes beats land sooner.
    pub(super) fn nudge(&mut self, ahead: bool) {
        let seconds = NUDGE.as_secs_f64();
        self.origin = offset(self.origin, if ahead { -seconds } else { seconds });
    }

    /// Start a new bar now.
    pub(super) fn resync(&mut self, now: Instant) {
        self.origin = now;
        self.tap_count = 0;
    }

    /// Time until the next whole beat.
    #[cfg(test)]
    pub(super) fn until_next_beat(&self, now: Instant) -> Duration {
        let beat = self.beat_at(now);
        let remaining = (beat.floor() + 1.0 - beat) * self.seconds_per_beat();
        Duration::from_secs_f64(remaining.max(0.0))
    }
}

/// `bpm` times `factor`, if that stays within the tempo range.
pub(super) fn scaled_bpm(bpm: f32, factor: f32) -> Option<f32> {
    let scaled = bpm * factor;
    (scaled.is_finite() && (Tempo::MIN_BPM..=Tempo::MAX_BPM).contains(&scaled)).then_some(scaled)
}

/// `bpm` moved by `delta`, rounded to a tenth and clamped to the tempo range.
pub(super) fn stepped_bpm(bpm: f32, delta: f32) -> f32 {
    Tempo::clamp_bpm(((bpm + delta) * 10.0).round() / 10.0)
}

/// Steps in the beat-phase indicator: it fills in this many jumps per beat, so the
/// drawer repaints a few times a beat instead of every frame. Four also matches the beat
/// lights, which are lit for the first quarter of each beat.
pub(super) const PHASE_STEPS: u32 = 4;

/// How much of the beat-phase indicator is filled for a phase (0.0–1.0 through the
/// beat), and what fraction of a beat remains until the next step.
pub(super) fn phase_step(phase: f32) -> (f32, f32) {
    let steps = PHASE_STEPS as f32;
    let phase = if phase.is_finite() {
        phase.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let step = (phase * steps).floor().min(steps - 1.0);
    ((step + 1.0) / steps, (step + 1.0) / steps - phase)
}

/// Average tempo of a run of taps, or `None` for fewer than two.
pub(super) fn tap_bpm(taps: &[Instant]) -> Option<f32> {
    let (first, last) = (taps.first()?, taps.last()?);
    let intervals = taps.len().checked_sub(1).filter(|&n| n > 0)?;
    let average = last.checked_duration_since(*first)?.as_secs_f64() / intervals as f64;
    (average > 0.0).then_some((60.0 / average) as f32)
}

/// Position in the bar: the zero-based beat and the fraction of it already played.
pub(super) fn bar_position(beat: f64, beats_per_bar: u32) -> (u32, f32) {
    let beats_per_bar = f64::from(beats_per_bar.max(1));
    let in_bar = beat.rem_euclid(beats_per_bar);
    (in_bar.floor() as u32, in_bar.fract() as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    #[test]
    fn taps_average_their_intervals_and_reset_after_a_pause() {
        let start = Instant::now();
        let mut clock = TempoClock::new(120.0, start);
        assert_eq!(clock.tap(start), None, "one tap has no tempo");
        assert_eq!(clock.tap(start + ms(500)), Some(120.0));
        // Uneven taps average out: 0, 500, 1100, 1500 → 500 ms per beat.
        clock.tap(start + ms(1100));
        assert_eq!(clock.tap(start + ms(1500)), Some(120.0));
        // A long pause starts a new count at the new pace.
        let later = start + ms(5000);
        assert_eq!(clock.tap(later), None);
        assert_eq!(clock.bpm(), 120.0, "a lone tap keeps the tempo");
        let bpm = clock.tap(later + ms(600)).unwrap();
        assert!((bpm - 100.0).abs() < 1e-3);
        assert_eq!(tap_bpm(&[start]), None);
        assert_eq!(tap_bpm(&[start, start]), None);
    }

    #[test]
    fn taps_keep_only_the_most_recent_run() {
        let start = Instant::now();
        let mut clock = TempoClock::new(120.0, start);
        let mut at = start;
        for _ in 0..MAX_TAPS {
            clock.tap(at);
            at += ms(1000);
        }
        // Speeding up: older, slower taps drop out of the average.
        for _ in 0..MAX_TAPS {
            clock.tap(at);
            at += ms(500);
        }
        assert!((clock.bpm() - 120.0).abs() < 1e-3);
        // Taps faster than the tempo range are clamped.
        let mut clock = TempoClock::new(120.0, start);
        clock.tap(start);
        assert_eq!(clock.tap(start + ms(50)), Some(Tempo::MAX_BPM));
    }

    #[test]
    fn taps_land_on_beats_and_tempo_changes_keep_the_phase() {
        let start = Instant::now();
        let mut clock = TempoClock::new(120.0, start);
        clock.tap(start + ms(1_130));
        assert!(clock.beat_at(start + ms(1_130)).fract().abs() < 1e-9);
        assert!((clock.beat_at(start + ms(1_130)) - 2.0).abs() < 1e-9);

        let now = start + ms(2_380);
        let before = clock.beat_at(now);
        clock.set_bpm(60.0, now);
        assert!((clock.beat_at(now) - before).abs() < 1e-9);
        assert!((clock.beat_at(now + ms(1000)) - before - 1.0).abs() < 1e-9);
        clock.set_bpm(f32::NAN, now);
        assert_eq!(clock.bpm(), 120.0);
    }

    #[test]
    fn nudge_and_resync_move_the_beat_phase() {
        let start = Instant::now();
        let mut clock = TempoClock::new(120.0, start);
        let now = start + ms(1000);
        assert!((clock.beat_at(now) - 2.0).abs() < 1e-9);
        clock.nudge(true);
        assert!((clock.beat_at(now) - 2.04).abs() < 1e-9);
        clock.nudge(false);
        clock.nudge(false);
        assert!((clock.beat_at(now) - 1.96).abs() < 1e-9);
        assert!(clock.until_next_beat(now).abs_diff(ms(20)) < Duration::from_micros(1));

        clock.resync(now);
        assert_eq!(clock.beat_at(now), 0.0);
        assert!((clock.beat_at(now + ms(250)) - 0.5).abs() < 1e-9);
        // Shortly after a resync, a backwards nudge puts the origin in the future.
        clock.nudge(false);
        assert!(clock.beat_at(now) < 0.0);
        let (beat, phase) = bar_position(-0.04, 4);
        assert_eq!(beat, 3);
        assert!((phase - 0.96).abs() < 1e-6);
    }

    #[test]
    fn a_tempo_changing_tap_keeps_the_beat_count_an_hour_in() {
        let start = Instant::now();
        let mut clock = TempoClock::new(120.0, start);
        // An hour at 120 BPM is beat 7200; tap at 100 BPM (600 ms apart).
        let first = start + Duration::from_secs(3600) + ms(100);
        clock.tap(first);
        assert!((clock.beat_at(first) - 7200.0).abs() < 1e-6);
        let second = first + ms(600);
        assert_eq!(clock.tap(second), Some(100.0));
        // 600 ms at the old tempo is 1.2 beats, rounded to the next whole beat.
        assert!((clock.beat_at(second) - 7201.0).abs() < 1e-6);
    }

    #[test]
    fn half_and_double_keep_old_beats_on_new_beats() {
        let start = Instant::now();
        let mut clock = TempoClock::new(120.0, start);
        let now = start + ms(2_250); // beat 4.5 at 120
        assert_eq!(clock.scale_bpm(2.0), Some(240.0));
        assert!((clock.beat_at(now) - 9.0).abs() < 1e-9);
        // Old beat 5 is new beat 10.
        assert!((clock.beat_at(start + ms(2_500)) - 10.0).abs() < 1e-9);
        assert_eq!(clock.scale_bpm(0.5), Some(120.0));
        assert!((clock.beat_at(now) - 4.5).abs() < 1e-9);
        assert_eq!(clock.scale_bpm(4.0), None, "480 BPM is out of range");
        assert_eq!(clock.bpm(), 120.0);
        assert_eq!(scaled_bpm(30.0, 0.5), None);
        assert_eq!(scaled_bpm(f32::NAN, 2.0), None);
        assert_eq!(scaled_bpm(150.0, 2.0), Some(300.0));
    }

    #[test]
    fn bpm_steps_round_to_a_tenth_and_clamp() {
        assert_eq!(stepped_bpm(120.0, 1.0), 121.0);
        assert_eq!(stepped_bpm(120.04, -0.1), 119.9);
        assert_eq!(stepped_bpm(Tempo::MAX_BPM, 1.0), Tempo::MAX_BPM);
        assert_eq!(stepped_bpm(Tempo::MIN_BPM, -1.0), Tempo::MIN_BPM);
    }

    #[test]
    fn phase_indicator_fills_in_steps() {
        assert_eq!(phase_step(0.0), (0.25, 0.25));
        let (filled, left) = phase_step(0.3);
        assert_eq!(filled, 0.5);
        assert!((left - 0.2).abs() < 1e-6);
        assert_eq!(phase_step(0.999).0, 1.0);
        assert_eq!(phase_step(1.0).0, 1.0);
        assert_eq!(phase_step(f32::NAN).0, 0.25);
    }

    #[test]
    fn bar_position_wraps_by_beats_per_bar() {
        assert_eq!(bar_position(0.0, 4), (0, 0.0));
        assert_eq!(bar_position(5.25, 4), (1, 0.25));
        assert_eq!(bar_position(5.5, 3), (2, 0.5));
        assert_eq!(bar_position(5.5, 0), (0, 0.5));
    }
}

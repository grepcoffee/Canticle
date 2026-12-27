//! Phase 1 task #14: basic audio playback + a simple per-track mixer.
//!
//! Not the full channel/sidechain/metronome engine (that's task #18) - this is
//! deliberately just "play an audio file, control its volume independently of other
//! tracks," using `rodio` (itself built on `cpal`) rather than hand-rolling device I/O
//! and decoding, since rodio already covers exactly this scope well.
//!
//! No dedicated audio crate exists yet in the workspace (the original 12-crate layout
//! didn't carve one out) - this lives in canticle-app for now. If task #18's full engine
//! ends up needing lower-level cpal access for the routing graph, a `freeshow-audio`
//! crate would be the natural place to extract this into at that point.

use rodio::cpal::traits::HostTrait;
use rodio::stream::{DeviceSinkBuilder, MixerDeviceSink};
use rodio::{DeviceTrait, Player};
use std::path::Path;

/// Default output device, listed without opening a stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputDeviceStatus {
    pub available: bool,
    pub name: Option<String>,
    pub error: Option<String>,
}

/// Look up the default output device. Call this off the UI thread: talking to
/// the host audio API can stall.
pub fn probe_default_output() -> OutputDeviceStatus {
    let host = rodio::cpal::default_host();
    match host.default_output_device() {
        Some(device) => {
            let name = device
                .description()
                .ok()
                .map(|description| description.name().to_string())
                .filter(|name| !name.is_empty());
            OutputDeviceStatus {
                available: true,
                name,
                error: None,
            }
        }
        None => OutputDeviceStatus {
            available: false,
            name: None,
            error: Some("No audio output device is available.".into()),
        },
    }
}

/// One playing (or paused) audio track with its own independent volume - the "simple
/// mixer" part of this task. `_device_sink` must stay alive for as long as `player` plays
/// (it owns the actual output device stream `player` is writing into).
pub struct Track {
    player: Player,
    _device_sink: MixerDeviceSink,
    total: Option<std::time::Duration>,
}

impl Track {
    pub fn play_file(path: &Path) -> anyhow::Result<Self> {
        let track = Self::prepare_file(path)?;
        track.resume();
        Ok(track)
    }

    /// Decode the file and queue it without starting the audio clock.
    pub fn prepare_file(path: &Path) -> anyhow::Result<Self> {
        let device_sink = DeviceSinkBuilder::open_default_sink()
            .map_err(|e| anyhow::anyhow!("open audio device: {e}"))?;
        let player = Player::connect_new(device_sink.mixer());
        player.pause();

        let file = std::fs::File::open(path)?;
        let source = rodio::Decoder::try_from(file)?;
        let total = rodio::Source::total_duration(&source);
        player.append(source);

        Ok(Self {
            player,
            _device_sink: device_sink,
            total,
        })
    }

    pub fn set_volume(&self, volume: f32) {
        self.player.set_volume(volume.clamp(0.0, 1.0));
    }

    pub fn volume(&self) -> f32 {
        self.player.volume()
    }

    pub fn pause(&self) {
        self.player.pause();
    }

    pub fn resume(&self) {
        self.player.play();
    }

    pub fn is_paused(&self) -> bool {
        self.player.is_paused()
    }

    /// How far into the track playback is.
    pub fn position(&self) -> std::time::Duration {
        self.player.get_pos()
    }

    /// Track length, when the file format reports it.
    pub fn duration(&self) -> Option<std::time::Duration> {
        self.total
    }

    /// Jump to `to` (clamped at zero); formats that cannot seek are left where they are.
    pub fn seek(&self, to: std::time::Duration) {
        let _ = self.player.try_seek(to);
    }

    /// True once the track has finished playing (or was never valid).
    pub fn finished(&self) -> bool {
        self.player.empty()
    }
}

/// A named collection of simultaneously-playing tracks, each independently volume
/// controlled - "mixer" in the sense this task needs (not routing/sidechain/metronome).
#[derive(Default)]
pub struct Mixer {
    tracks: Vec<(String, Track)>,
}

impl Mixer {
    pub fn play(&mut self, name: impl Into<String>, path: &Path) -> anyhow::Result<()> {
        let track = Track::play_file(path)?;
        self.tracks.push((name.into(), track));
        Ok(())
    }

    pub fn set_volume(&self, name: &str, volume: f32) {
        if let Some((_, t)) = self.tracks.iter().find(|(n, _)| n == name) {
            t.set_volume(volume);
        }
    }

    pub fn tracks(&self) -> impl Iterator<Item = (&str, &Track)> {
        self.tracks.iter().map(|(n, t)| (n.as_str(), t))
    }

    /// Drops finished tracks so the mixer doesn't grow unbounded over a long service.
    pub fn sweep_finished(&mut self) {
        self.tracks.retain(|(_, t)| !t.finished());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn probing_the_default_output_does_not_panic() {
        let status = probe_default_output();
        if status.available {
            assert!(status.error.is_none());
        } else {
            assert!(status
                .error
                .as_deref()
                .is_some_and(|error| error.contains("audio")));
        }
    }

    /// Real-world verification: decodes and plays a real MP3 on this machine through the
    /// actual audio device, with independent volume control - proving the decode+device+
    /// mixer plumbing works end-to-end. This can't confirm what it *sounds* like (no ears
    /// here), only that playback starts, volume changes apply without error, and the
    /// track is still correctly mid-playback (not immediately finished/errored) a moment
    /// later - which is what "basic playback + simple mixer" means at the code level.
    #[test]
    #[ignore = "requires a real audio output device and a local test file (PROWORSHIP_TEST_AUDIO) - run manually with `cargo test -p canticle-app -- --ignored`"]
    fn plays_a_real_file_with_independent_volume() {
        let path = std::env::var("PROWORSHIP_TEST_AUDIO")
            .expect("set PROWORSHIP_TEST_AUDIO to a local audio file");
        let path = Path::new(&path);
        let mut mixer = Mixer::default();
        mixer
            .play("track-a", path)
            .expect("decode and start playback");

        assert_eq!(mixer.tracks().count(), 1);
        let (_, track) = mixer.tracks().next().unwrap();
        assert!(
            !track.finished(),
            "a freshly started track should not report finished immediately"
        );

        mixer.set_volume("track-a", 0.2);
        assert!((mixer.tracks().next().unwrap().1.volume() - 0.2).abs() < 0.01);

        std::thread::sleep(Duration::from_millis(800));
        let (_, track) = mixer.tracks().next().unwrap();
        assert!(
            !track.finished(),
            "an 800ms sleep shouldn't finish a multi-minute track"
        );
    }
}

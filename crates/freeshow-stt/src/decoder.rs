use crate::{
    native::{Hypothesis, Resampler, Sherpa, SAMPLE_RATE},
    text::{find_repeated_tail, has_music_label_in_range, segment_confidence},
};
use anyhow::Result;
use std::path::Path;

pub(crate) const AUDIO_BLOCK: usize = SAMPLE_RATE / 10;
const CHUNK_SHIFT_MS: usize = 1_120;
const FLUSH_SAMPLES: usize = (CHUNK_SHIFT_MS + 100) * SAMPLE_RATE / 1_000;
const FRAMES_PER_SECOND: f32 = 12.5;
const VAD_MIN_SILENCE: f32 = 0.8;
const VAD_MAX_SPEECH_SECONDS: usize = 30;
const MAX_UTTERANCE_SAMPLES: u64 = (VAD_MAX_SPEECH_SECONDS * SAMPLE_RATE) as u64;
const COMMIT_TRAILING_BLANKS: i32 = (VAD_MIN_SILENCE * FRAMES_PER_SECOND).round() as i32;
const CLOSE_TRAILING_BLANKS: i32 = (2.5 * FRAMES_PER_SECOND).round() as i32;

pub(crate) enum Emission {
    Interim(String),
    Segment {
        text: String,
        confidence: Option<u8>,
        glue: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Commit {
    Growing,
    Settled,
    Closed,
}

struct Utterance {
    start: u64,
    initial_blanks: i32,
    initial_emitted: usize,
}

impl Utterance {
    fn settled_blanks(&self, blanks: i32, produced: bool) -> i32 {
        if produced {
            blanks
        } else {
            // Ignore silence preceding the onset while waiting for the first token.
            blanks - self.initial_blanks
        }
    }
}

struct Decoder {
    sherpa: Sherpa,
    hypothesis: Hypothesis,
    total_samples: u64,
    utterance: Option<Utterance>,
    emitted: usize,
}

impl Decoder {
    fn new(model_dir: &Path, language: Option<&str>) -> Result<Self> {
        let sherpa = Sherpa::new(
            model_dir,
            language,
            VAD_MIN_SILENCE,
            VAD_MAX_SPEECH_SECONDS as f32,
        )?;
        let hypothesis = sherpa.hypothesis()?;
        Ok(Self {
            sherpa,
            hypothesis,
            total_samples: 0,
            utterance: None,
            emitted: 0,
        })
    }

    fn push(&mut self, samples: &[f32], emit: &mut impl FnMut(Emission)) -> Result<()> {
        let detected = self.sherpa.vad_detected(samples);
        // Recognition always sees the full stream, including silence.
        if self.sherpa.decode(samples) {
            self.hypothesis = self.sherpa.hypothesis()?;
        }
        self.total_samples += samples.len() as u64;

        let text = self.hypothesis.text.trim();
        let pending = text.len() > self.emitted;
        if self.utterance.is_none() && (detected || pending) {
            self.utterance = Some(Utterance {
                start: self.total_samples,
                initial_blanks: self.hypothesis.blanks,
                initial_emitted: self.emitted,
            });
        }

        let Some(utterance) = &self.utterance else {
            // Keep the encoder context until the decoder confirms sustained silence.
            if !text.is_empty() && self.hypothesis.blanks >= CLOSE_TRAILING_BLANKS {
                self.reset()?;
            }
            return Ok(());
        };

        let produced = pending || self.emitted > utterance.initial_emitted;
        let settled_blanks = utterance.settled_blanks(self.hypothesis.blanks, produced);

        if settled_blanks >= CLOSE_TRAILING_BLANKS {
            if produced {
                self.emit_hypothesis(Commit::Closed, emit)?;
            }
            self.utterance = None;
        } else if self.total_samples - utterance.start >= MAX_UTTERANCE_SAMPLES
            && self.hypothesis.blanks >= 1
        {
            self.emit_hypothesis(Commit::Growing, emit)?;
            if self.emitted > 0 {
                Self::emit_end(emit);
            }
            self.utterance = None;
        } else {
            let mode = if settled_blanks >= COMMIT_TRAILING_BLANKS {
                Commit::Settled
            } else {
                Commit::Growing
            };
            self.emit_hypothesis(mode, emit)?;
        }
        Ok(())
    }

    fn finish(&mut self, emit: &mut impl FnMut(Emission)) -> Result<()> {
        if self.sherpa.decode(&[0.0; FLUSH_SAMPLES]) {
            self.hypothesis = self.sherpa.hypothesis()?;
        }
        // A very short final utterance may produce its first tokens during the flush.
        if self.utterance.is_some() || self.hypothesis.text.trim().len() > self.emitted {
            self.emit_hypothesis(Commit::Closed, emit)?;
        }
        Ok(())
    }

    fn reset(&mut self) -> Result<()> {
        self.sherpa.reset();
        self.hypothesis = self.sherpa.hypothesis()?;
        self.emitted = 0;
        if let Some(utterance) = &mut self.utterance {
            utterance.initial_blanks = 0;
        }
        Ok(())
    }

    fn emit_hypothesis(&mut self, mode: Commit, emit: &mut impl FnMut(Emission)) -> Result<()> {
        let text = self.hypothesis.text.trim();
        if text.is_empty() {
            if mode == Commit::Growing {
                emit(Emission::Interim(String::new()));
            }
            return Ok(());
        }

        if let Some(loop_at) = find_repeated_tail(text) {
            self.emit_words(text[..loop_at].trim_end().len(), false, emit);
            self.reset()?;
            emit(Emission::Interim(String::new()));
            return Ok(());
        }

        let commit_to = if mode == Commit::Growing {
            text.rfind(' ').unwrap_or_default()
        } else {
            text.len()
        };
        let emitted_segment = self.emit_words(commit_to, true, emit);
        if mode == Commit::Closed && self.emitted > 0 && !emitted_segment {
            Self::emit_end(emit);
        }

        let text = self.hypothesis.text.trim();
        let interim = text.get(self.emitted..).unwrap_or_default().trim();
        let interim = if mode == Commit::Growing
            && !has_music_label_in_range(text, self.emitted, text.len())
        {
            interim.to_owned()
        } else {
            String::new()
        };
        emit(Emission::Interim(interim));
        Ok(())
    }

    fn emit_words(&mut self, to: usize, allow_glue: bool, emit: &mut impl FnMut(Emission)) -> bool {
        if to <= self.emitted {
            return false;
        }
        let text = self.hypothesis.text.trim();
        let from = self.emitted;
        self.emitted = to;
        // A reset or text revision may move the old byte cursor into a UTF-8 code point.
        let Some(candidate) = text.get(from..to).map(str::trim) else {
            return false;
        };
        if candidate.is_empty() || has_music_label_in_range(text, from, to) {
            return false;
        }

        let confidence = segment_confidence(
            &self.hypothesis.tokens,
            &self.hypothesis.log_probs,
            text,
            from,
            to,
        );
        let glue = allow_glue && from > 0 && text.as_bytes()[from] != b' ';
        emit(Emission::Segment {
            text: candidate.to_owned(),
            confidence,
            glue,
        });
        true
    }

    fn emit_end(emit: &mut impl FnMut(Emission)) {
        emit(Emission::Segment {
            text: String::new(),
            confidence: None,
            glue: false,
        });
    }
}

/// Downmixed input reaches the same resampler, block size and decoder in both entry points.
pub(crate) struct Pipeline {
    decoder: Decoder,
    resampler: Resampler,
    block: Vec<f32>,
}

impl Pipeline {
    pub fn new(model_dir: &Path, language: Option<&str>, source_rate: u32) -> Result<Self> {
        Ok(Self {
            decoder: Decoder::new(model_dir, language)?,
            resampler: Resampler::new(source_rate)?,
            block: Vec::with_capacity(AUDIO_BLOCK),
        })
    }

    pub fn push(
        &mut self,
        mono: &[f32],
        emit: &mut impl FnMut(Emission),
        meter: &impl Fn(f32),
    ) -> Result<()> {
        if mono.is_empty() {
            Ok(())
        } else {
            self.feed(mono, false, emit, meter)
        }
    }

    pub fn finish(&mut self, emit: &mut impl FnMut(Emission), meter: &impl Fn(f32)) -> Result<()> {
        self.feed(&[], true, emit, meter)?;
        if !self.block.is_empty() {
            self.decoder.push(&self.block, emit)?;
        }
        self.decoder.finish(emit)
    }

    fn feed(
        &mut self,
        mono: &[f32],
        flush: bool,
        emit: &mut impl FnMut(Emission),
        meter: &impl Fn(f32),
    ) -> Result<()> {
        self.resampler.with_samples(mono, flush, |mut samples| {
            while !samples.is_empty() {
                let (chunk, rest) =
                    samples.split_at(samples.len().min(AUDIO_BLOCK - self.block.len()));
                self.block.extend(chunk.iter().copied().map(quantize));
                samples = rest;
                if self.block.len() == AUDIO_BLOCK {
                    let mean_square = self.block.iter().map(|sample| sample * sample).sum::<f32>()
                        / AUDIO_BLOCK as f32;
                    let rms = (mean_square.sqrt() * 450.0).round().min(100.0) / 100.0;
                    meter(if rms < 0.04 { 0.0 } else { rms });
                    self.decoder.push(&self.block, emit)?;
                    self.block.clear();
                }
            }
            Ok(())
        })
    }
}

// FreeShow's audio worklet quantizes to signed 16-bit PCM before sending audio.
fn quantize(sample: f32) -> f32 {
    let scale = if sample < 0.0 { 32768.0 } else { 32767.0 };
    f32::from((sample.clamp(-1.0, 1.0) * scale) as i16) / 32768.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn onset_after_silence_gets_time_to_produce_text() {
        let silence_samples = 30 * AUDIO_BLOCK;
        let blank_frames = (silence_samples as f32 / SAMPLE_RATE as f32 * FRAMES_PER_SECOND) as i32;
        assert!(blank_frames >= CLOSE_TRAILING_BLANKS);
        let utterance = Utterance {
            start: silence_samples as u64,
            initial_blanks: blank_frames,
            initial_emitted: 0,
        };

        assert_eq!(utterance.settled_blanks(blank_frames, false), 0);
        assert_eq!(utterance.settled_blanks(blank_frames + 1, false), 1);
        assert_eq!(utterance.settled_blanks(1, true), 1);
        assert_eq!(
            utterance.settled_blanks(blank_frames + CLOSE_TRAILING_BLANKS, false),
            CLOSE_TRAILING_BLANKS
        );
    }
}

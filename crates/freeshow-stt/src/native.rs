//! The safe Sherpa Rust wrapper omits token log probabilities and trailing blanks.
//! Read both from the C API's JSON result, using the version-matched bindings.
use crate::model::{DECODER, ENCODER, JOINER, TOKENS, VAD};
use crate::{model_status, ModelIntegrity};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use sherpa_onnx_sys as sys;
use std::{
    ffi::{CStr, CString},
    path::Path,
    ptr, slice,
};

pub(crate) const SAMPLE_RATE: usize = 16_000;
const START_CONTEXT_SAMPLES: usize = SAMPLE_RATE * 160 / 1_000;

#[derive(Debug, Deserialize)]
pub(crate) struct Hypothesis {
    pub text: String,
    pub tokens: Vec<String>,
    #[serde(rename = "ys_probs")]
    pub log_probs: Vec<f64>,
    #[serde(rename = "num_trailing_blanks")]
    pub blanks: i32,
}

pub(crate) struct Sherpa {
    recognizer: *const sys::OnlineRecognizer,
    stream: *const sys::OnlineStream,
    vad: *const sys::VoiceActivityDetector,
}

impl Sherpa {
    pub fn new(
        model_dir: &Path,
        language: Option<&str>,
        min_silence: f32,
        max_speech: f32,
    ) -> Result<Self> {
        match model_status(model_dir) {
            ModelIntegrity::Ok => {}
            status => anyhow::bail!("Nemotron model is {status:?} at {}", model_dir.display()),
        }

        let path = |file| {
            let path = model_dir.join(file);
            let encoded = path.to_str().context("Model path must be valid UTF-8")?;
            CString::new(encoded).context("Invalid model path")
        };
        let encoder = path(ENCODER)?;
        let decoder = path(DECODER)?;
        let joiner = path(JOINER)?;
        let tokens = path(TOKENS)?;
        let vad_path = path(VAD)?;
        let language = language
            .filter(|language| !language.is_empty())
            .map(CString::new)
            .transpose()
            .context("Invalid Nemotron decode language")?;

        // SAFETY: The C config structs contain only numbers and raw pointers.
        // Zero denotes default options. The API copies the strings during construction.
        unsafe {
            let mut config: sys::OnlineRecognizerConfig = std::mem::zeroed();
            config.feat_config.sample_rate = SAMPLE_RATE as i32;
            config.feat_config.feature_dim = 128;
            config.model_config.transducer = sys::OnlineTransducerModelConfig {
                encoder: encoder.as_ptr(),
                decoder: decoder.as_ptr(),
                joiner: joiner.as_ptr(),
            };
            config.model_config.tokens = tokens.as_ptr();
            config.model_config.num_threads = 2;
            config.model_config.provider = c"cpu".as_ptr();
            config.decoding_method = c"greedy_search".as_ptr();

            let mut sherpa = Self {
                recognizer: sys::SherpaOnnxCreateOnlineRecognizer(&config),
                stream: ptr::null(),
                vad: ptr::null(),
            };
            ensure!(
                !sherpa.recognizer.is_null(),
                "Sherpa could not initialize the Nemotron recognizer"
            );
            sherpa.stream = sys::SherpaOnnxCreateOnlineStream(sherpa.recognizer);
            ensure!(
                !sherpa.stream.is_null(),
                "Sherpa could not create a Nemotron stream"
            );
            if let Some(language) = language {
                sys::SherpaOnnxOnlineStreamSetOption(
                    sherpa.stream,
                    c"language".as_ptr(),
                    language.as_ptr(),
                );
            }

            // Nemotron can miss the onset when speech starts at the stream boundary.
            // Give a fresh stream two encoder output frames of left context.
            sherpa.accept_waveform(&[0.0; START_CONTEXT_SAMPLES]);

            let mut config: sys::VadModelConfig = std::mem::zeroed();
            config.silero_vad = sys::SileroVadModelConfig {
                model: vad_path.as_ptr(),
                threshold: 0.3,
                min_silence_duration: min_silence,
                min_speech_duration: 0.15,
                window_size: 512,
                max_speech_duration: max_speech,
            };
            config.sample_rate = SAMPLE_RATE as i32;
            config.num_threads = 1;
            config.provider = c"cpu".as_ptr();
            sherpa.vad = sys::SherpaOnnxCreateVoiceActivityDetector(&config, 60.0);
            ensure!(
                !sherpa.vad.is_null(),
                "Sherpa could not initialize Silero VAD"
            );

            Ok(sherpa)
        }
    }

    pub fn vad_detected(&mut self, samples: &[f32]) -> bool {
        // SAFETY: The VAD is live and accepts a borrowed array of this length.
        unsafe {
            sys::SherpaOnnxVoiceActivityDetectorAcceptWaveform(
                self.vad,
                samples.as_ptr(),
                samples.len() as i32,
            );
            while sys::SherpaOnnxVoiceActivityDetectorEmpty(self.vad) == 0 {
                sys::SherpaOnnxVoiceActivityDetectorPop(self.vad);
            }
            sys::SherpaOnnxVoiceActivityDetectorDetected(self.vad) != 0
        }
    }

    fn accept_waveform(&mut self, samples: &[f32]) {
        // SAFETY: The stream is live, and Sherpa reads the sample slice during the call.
        unsafe {
            sys::SherpaOnnxOnlineStreamAcceptWaveform(
                self.stream,
                SAMPLE_RATE as i32,
                samples.as_ptr(),
                samples.len() as i32,
            );
        }
    }

    pub fn decode(&mut self, samples: &[f32]) -> bool {
        self.accept_waveform(samples);
        // SAFETY: Both handles are live and owned by this thread.
        // Sherpa's model metadata controls when the next 1,120 ms encoder step is ready.
        unsafe {
            let mut decoded = false;
            while sys::SherpaOnnxIsOnlineStreamReady(self.recognizer, self.stream) != 0 {
                sys::SherpaOnnxDecodeOnlineStream(self.recognizer, self.stream);
                decoded = true;
            }
            decoded
        }
    }

    pub fn hypothesis(&self) -> Result<Hypothesis> {
        // SAFETY: The handles are live. The API returns an owned, NUL-terminated
        // JSON string, which is freed after deserializing it to owned Rust data.
        unsafe {
            let json = sys::SherpaOnnxGetOnlineStreamResultAsJson(self.recognizer, self.stream);
            ensure!(
                !json.is_null(),
                "Sherpa did not return a Nemotron hypothesis"
            );
            let parsed = serde_json::from_slice::<Hypothesis>(CStr::from_ptr(json).to_bytes());
            sys::SherpaOnnxDestroyOnlineStreamResultJson(json);
            parsed.context("Reading Nemotron hypothesis")
        }
    }

    pub fn reset(&mut self) {
        // Sherpa keeps the existing feature extractor and unread frames across a reset.
        // SAFETY: The recognizer and its stream are live and owned by this thread.
        unsafe { sys::SherpaOnnxOnlineStreamReset(self.recognizer, self.stream) };
    }
}

impl Drop for Sherpa {
    fn drop(&mut self) {
        // SAFETY: These are unique handles and the API accepts null during partial construction.
        unsafe {
            sys::SherpaOnnxDestroyVoiceActivityDetector(self.vad);
            sys::SherpaOnnxDestroyOnlineStream(self.stream);
            sys::SherpaOnnxDestroyOnlineRecognizer(self.recognizer);
        }
    }
}

pub(crate) enum Resampler {
    Bypass,
    Sherpa(NativeResampler),
    HighRate { rate: u32, remaining: u32, sum: f64 },
}

impl Resampler {
    pub fn new(source_rate: u32) -> Result<Self> {
        let target = SAMPLE_RATE as u32;
        ensure!(source_rate > 0, "Audio sample rate is zero");
        if source_rate == target {
            return Ok(Self::Bypass);
        }
        let (mut a, mut b) = (source_rate, target);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        // Sherpa calculates the least common multiple of the rates in a signed
        // 32-bit integer. Use weighted averaging if its clock would overflow.
        if (source_rate / a)
            .checked_mul(target)
            .is_none_or(|clock| clock > i32::MAX as u32)
        {
            return Ok(Self::HighRate {
                rate: source_rate,
                remaining: source_rate,
                sum: 0.0,
            });
        }
        // SAFETY: Both rates are positive and their common clock fits in i32.
        // Zero selects the default band-limited filter.
        let resampler = unsafe {
            sys::SherpaOnnxCreateLinearResampler(source_rate as i32, target as i32, 0.0, 0)
        };
        ensure!(
            !resampler.is_null(),
            "Sherpa could not create an audio resampler"
        );
        Ok(Self::Sherpa(NativeResampler(resampler)))
    }

    pub fn with_samples(
        &mut self,
        input: &[f32],
        flush: bool,
        output: impl FnOnce(&[f32]) -> Result<()>,
    ) -> Result<()> {
        match self {
            Self::Bypass => output(input),
            Self::Sherpa(resampler) => resampler.with_samples(input, flush, output),
            Self::HighRate {
                rate,
                remaining,
                sum,
            } => {
                let output_rate = SAMPLE_RATE as u32;
                let mut samples = Vec::new();
                for &sample in input {
                    let sample = f64::from(sample);
                    if *remaining <= output_rate {
                        samples.push(
                            ((*sum + sample * f64::from(*remaining)) / f64::from(*rate)) as f32,
                        );
                        let carried = output_rate - *remaining;
                        *sum = sample * f64::from(carried);
                        *remaining = *rate - carried;
                    } else {
                        *sum += sample * f64::from(output_rate);
                        *remaining -= output_rate;
                    }
                }
                if flush && *remaining < *rate {
                    samples.push((*sum / f64::from(*rate - *remaining)) as f32);
                    *remaining = *rate;
                    *sum = 0.0;
                }
                output(&samples)
            }
        }
    }
}

pub(crate) struct NativeResampler(*const sys::SherpaOnnxLinearResampler);

impl NativeResampler {
    fn with_samples(
        &mut self,
        input: &[f32],
        flush: bool,
        output: impl FnOnce(&[f32]) -> Result<()>,
    ) -> Result<()> {
        // SAFETY: This thread owns the resampler and input is live during
        // resampling. ResampledAudio frees the C API's result allocation.
        unsafe {
            let result = sys::SherpaOnnxLinearResamplerResample(
                self.0,
                input.as_ptr(),
                input.len() as i32,
                i32::from(flush),
            );
            ensure!(!result.is_null(), "Sherpa did not return resampled audio");
            let result = ResampledAudio(result);
            let samples = if (*result.0).n > 0 {
                slice::from_raw_parts((*result.0).samples, (*result.0).n as usize)
            } else {
                &[]
            };
            output(samples)
        }
    }
}

impl Drop for NativeResampler {
    fn drop(&mut self) {
        // SAFETY: The handle is unique and live.
        unsafe { sys::SherpaOnnxDestroyLinearResampler(self.0) };
    }
}

struct ResampledAudio(*const sys::SherpaOnnxResampleOut);

impl Drop for ResampledAudio {
    fn drop(&mut self) {
        // SAFETY: This handle is the unique owner of a result returned by Sherpa.
        unsafe { sys::SherpaOnnxLinearResamplerResampleFree(self.0) };
    }
}

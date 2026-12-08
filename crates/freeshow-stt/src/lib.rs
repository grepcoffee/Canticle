//! Local speech-to-text for ProWorship. Runs FreeShow's Nemotron 3.5 streaming
//! transducer and Silero VAD at 16 kHz on the CPU.
//!
//! The official `sherpa-onnx-sys` 2.0.1 build script fetches the platform's
//! prebuilt static libraries during the first Cargo build. Sherpa and ONNX
//! Runtime are linked into the executable, so the app needs no separate native
//! libraries on macOS arm64. Native initialization failures return errors.
//! See the crate README for model setup and the WAV smoke test.

mod audio;
mod decoder;
mod model;
mod native;
mod text;

pub use audio::{input_devices, transcribe_file, Listener};
pub use model::{download_model, model_status};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelIntegrity {
    Ok,
    Missing,
    Outdated,
}

/// Total download size, for progress display before starting.
pub const MODEL_BYTES: u64 = model::TOTAL_BYTES;

#[derive(Debug, Clone, PartialEq)]
pub enum SttEvent {
    /// Words still being decoded. Replaces the previous interim text.
    Interim(String),
    /// A finished speech segment to append to the transcript. Empty text marks
    /// a close when all the words were already committed.
    Segment {
        text: String,
        confidence: Option<u8>,
    },
    Error(String),
}

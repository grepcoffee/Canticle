//! ProWorship's smart features, ported from FreeShow's `src/frontend/ai` and
//! `src/electron/ai`:
//! - `lyrics`: TF-IDF lyrics search over the show library.
//! - `scripture`: Bible reference, verse-content and translation detection from a
//!   speech transcript (FreeShow `BibleSearchDetector`, `BibleVersionDetector`, ...).
//! - `song_follow`: follow the band through the live song, line by line.
//! - `sermon`: sermon notes → slide manifest with exact-wording verification.
//! - `sermon_follow`: follow a preacher through a sermon, forward only.
//! - `llm`: Anthropic / OpenAI / Google / Ollama clients over plain HTTP.
//! - `artwork`: text-free slide backgrounds from a local model (Draw Things) or the cloud.

pub mod artwork;
pub mod llm;
pub mod lyrics;
pub mod lyrics_translate;
pub mod scripture;
pub mod sermon;
pub mod sermon_follow;
pub mod song_follow;

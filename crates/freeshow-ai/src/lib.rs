//! ProWorship's smart features, ported from FreeShow's `src/frontend/ai` and
//! `src/electron/ai`:
//! - `lyrics`: TF-IDF lyrics search over the show library.
//! - `scripture`: Bible reference, verse-content and translation detection from a
//!   speech transcript (FreeShow `BibleSearchDetector`, `BibleVersionDetector`, ...).
//! - `song_follow`: follow the band through the live song, line by line.
//! - `sermon`: sermon notes → slide manifest with exact-wording verification.
//! - `llm`: Anthropic / OpenAI / Google / Ollama clients over plain HTTP.

pub mod llm;
pub mod lyrics;
pub mod scripture;
pub mod sermon;
pub mod song_follow;

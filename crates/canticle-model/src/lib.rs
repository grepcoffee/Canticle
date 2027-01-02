//! Core data model, serde-compatible with FreeShow's JSON show/project format.
//!
//! Ported from the upstream TypeScript types (`src/types/Show.ts`, `src/types/Projects.ts`),
//! preserving field names and optionality so existing `.show`/project JSON files
//! deserialize without loss. Every top-level struct carries an `extra` catch-all map so
//! fields this crate does not model explicitly survive a deserialize -> serialize round
//! trip unchanged instead of being silently dropped.

mod actions;
mod audio_routing;
mod autosize;
mod bible;
pub mod chord_sheet;
pub mod chords;
mod common;
mod drawer;
pub mod english_letters;
mod item;
pub mod languages;
pub mod malayalam;
mod nav;
mod project;
pub mod resplit;
mod show;
mod text_edit;
mod text_metrics;
mod timers;
pub mod verse_split;
mod visuals;

pub use actions::*;
pub use audio_routing::*;
pub use autosize::*;
pub use bible::*;
pub use common::*;
pub use drawer::*;
pub use item::*;
pub mod lyric_style;
pub use nav::*;
pub use project::*;
pub use show::*;
pub use text_edit::*;
pub use text_metrics::*;
pub use timers::*;
pub use visuals::*;

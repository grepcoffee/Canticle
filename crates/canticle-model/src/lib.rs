//! Core data model, serde-compatible with FreeShow's existing JSON show/project format.
//!
//! Ported directly from the TypeScript source (`src/types/Show.ts`, `src/types/Projects.ts`)
//! in the upstream Electron app, preserving field names/optionality exactly so existing
//! `.show`/project JSON files deserialize without loss. Every top-level struct carries an
//! `extra` catch-all map so fields this port doesn't yet model explicitly survive a
//! deserialize -> serialize round trip unchanged, rather than being silently dropped -
//! that round-trip fidelity is the Phase 0 verification gate for this crate.

mod actions;
mod audio_routing;
mod autosize;
mod bible;
mod common;
mod drawer;
mod item;
pub mod languages;
mod nav;
mod project;
pub mod resplit;
mod show;
mod text_edit;
mod timers;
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
pub use timers::*;
pub use visuals::*;

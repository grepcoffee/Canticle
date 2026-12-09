//! Cloud sync (S3 SigV4, ChurchApps, Google Drive) and OAuth2 content-provider integrations
//!
//! Scaffolded in Phase 0 - see the original rewrite plan for
//! this crate's role in the overall rewrite plan. Planning Center Services (`pco`) is
//! the first real integration built here, per explicit user request; cloud sync (S3/
//! ChurchApps/Drive) and the other OAuth content providers remain unstarted.

pub mod oauth_callback;
pub mod pco;
pub mod pco_songs;
pub mod lyric_search;
pub mod youversion;

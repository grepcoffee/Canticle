//! Online integrations.
//!
//! - `pco`, `pco_songs`: Planning Center Services: OAuth2 sign-in (PKCE) and importing a
//!   plan as a `canticle_model::Project`, building missing songs from its arrangements.
//! - `oauth_callback`: the one-shot local HTTP listener that receives the OAuth redirect.
//! - `youversion`: YouVersion online Bible text.
//! - `lyric_search`: online lyrics lookup by title and author.

pub mod lyric_search;
pub mod oauth_callback;
pub mod pco;
pub mod pco_songs;
pub mod youversion;

//! JSON persistence compatible with FreeShow's existing file layout.
//!
//! "Versioned show-schema migrations" turned out, on inspecting the real app, not to be
//! a single centralized pass - FreeShow handles backward compatibility ad-hoc at each
//! point of use (e.g. a pre-1.5.0 `timerId` field falls back via `item.timer?.id ||
//! item.timerId`). `canticle-model::Item::timer_id()` ports that specific example; the
//! general pattern (lean on `Option`/the `extra` catch-all rather than a migration step)
//! is what the rest of this crate follows too.

mod atomic;
pub mod backup;
pub use atomic::save_json as save_json_atomically;
pub mod bible;
pub mod drawer;
pub mod forward;
pub mod media;
pub mod paths;
pub mod projects;
pub mod settings;
pub mod shows;
pub mod visuals;

pub use atomic::{load_with_backup, save_json, save_with_backup};
pub use bible::{list_bibles, load_bible};
pub use drawer::{load_overlays, load_templates, save_templates};
pub use forward::{save_json_keeping_unknown, save_prefs, with_unknown_keys};
pub use media::{scan_media_folder, MediaEntry, MediaKind};
pub use paths::{resolve, DataPaths};
pub use projects::{load_projects, save_projects};
pub use settings::{
    load_remote_control, load_settings, save_remote_control, save_settings, Bounds, OutputSetting,
    RemoteControlSettings, Settings, REMOTE_CONTROL_FILE,
};
pub use shows::{
    add_new_shows, list_shows, load_show, register_new_show, save_show, AddedShows, TrimmedShow,
    TrimmedShows,
};
pub use visuals::{load_visuals, save_visuals};

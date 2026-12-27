//! JSON persistence compatible with FreeShow's file layout.
//!
//! There is no central schema-migration pass: like FreeShow, older shapes are handled at
//! the point of use (for example `canticle_model::Item::timer_id()` falls back to the
//! pre-1.5.0 `timerId` field), leaning on `Option` and the model's `extra` catch-all.
//! Writes go through `atomic` (staged same-directory writes) and, for files the app
//! rewrites, `forward` (keys written by a newer version are carried over on save).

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
mod write_gate;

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
    add_new_shows, delete_show, delete_shows, list_shows, load_show, register_new_show, save_show,
    AddedShows, TrimmedShow, TrimmedShows,
};
pub use visuals::{load_visuals, save_visuals};
pub use write_gate::{
    library_writes_blocked, refuse_if_library_writes_blocked, set_library_writes_blocked,
};

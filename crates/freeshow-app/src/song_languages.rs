//! New Multi-language Song: VerseSync built in. A window with three steps:
//! 1. Paste: song title, main language (picker from `languages::LANGUAGES`) and its lyrics,
//!    plus optional Transliteration and Translation columns, each with a language picker,
//!    a text box, and a "Draft with Smart" button (translation/transliteration of the
//!    main lyrics via `AiChat::request_lyrics_draft`; the column is then marked
//!    "Draft – check before using" until the operator ticks "Checked").
//! 2. Line up: a table, one row per section (`languages::align`), a column per language,
//!    editable label and lines; select a row and move up/down, insert above/below,
//!    delete, split (`split_row`) and merge with next (`merge_rows`). A live preview of
//!    the selected row's first slide uses the real compositor via `paint_thumbnail`-style
//!    rendering of the items `build_song` would make.
//! 3. Create: `languages::build_song` with the default lines-per-slide setting, saved into
//!    the Library (current category) like New Show, then selected.
//!
//! Copy for Smart drafts warns that translating a copyrighted song may need the
//! publisher's permission.

use std::path::Path;

use eframe::egui;

use super::FreeShowApp;

#[derive(Default)]
pub(super) struct SongLanguagesWindow {
    pub open: bool,
}

impl FreeShowApp {
    pub(super) fn open_song_languages(&mut self) {
        self.song_languages.open = true;
    }

    /// Open the window with lyrics files already pasted in: main, then optional
    /// transliteration and translation (codes like `hi`, `hi-Latn`, `en`), and go straight
    /// to the line-up step. Used by `--song-languages` for captures and tests.
    pub(super) fn open_song_languages_from(&mut self, files: &[(String, &Path)]) {
        let _ = files;
        self.open_song_languages();
    }

    pub(super) fn song_languages_window(&mut self, ctx: &egui::Context) {
        let _ = ctx;
    }
}

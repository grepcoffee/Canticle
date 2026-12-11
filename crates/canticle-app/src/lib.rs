//! Library half of the `canticle-app` package. The `canticle` binary (`main.rs`) and the
//! examples under `examples/` share these modules (text editing, slide editor, audio)
//! instead of duplicating them; the rest of the app's modules are private to `main.rs`.

pub mod audio;
pub mod editbox;
pub mod editor_inspector;
pub mod slide_editor;
pub mod slide_fonts;
pub mod text_editor;

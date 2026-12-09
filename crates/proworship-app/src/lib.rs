//! Shared library half of the `proworship-app` package - modules live here so both the
//! `freeshow` binary (`main.rs`) and the Phase 0/1 bake-off examples under `examples/`
//! can use the same Editbox/text-editing/audio code instead of duplicating it.

pub mod audio;
pub mod editbox;
pub mod editor_inspector;
pub mod slide_editor;
pub mod slide_fonts;
pub mod text_editor;

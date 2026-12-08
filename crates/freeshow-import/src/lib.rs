//! Legacy format converters (ProPresenter, EasyWorship, OpenLP, etc), PPTX/DOCX/MDB import, zip-based bundle formats
//!
//! Scaffolded in Phase 0 - see the original rewrite plan for
//! this crate's role in the overall rewrite plan. ProPresenter (`.pro6`) is the first
//! real converter built here, per the task's own framing of picking the most-requested
//! formats rather than blanket-porting all ~20; the rest remain unstarted.

pub mod library_scan;
mod rtf;
pub mod opensong;
pub mod propresenter;
pub mod songselect;

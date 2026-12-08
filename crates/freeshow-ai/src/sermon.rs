//! Sermon notes → slides (ported from Sermon Studio's manifest and content rules).
//!
//! An LLM splits the notes into a [`SermonManifest`]: ordered slides, each with a
//! [`SermonLayout`] and the exact visible text blocks. [`verify_manifest`] then proves
//! every visible word came from the notes unchanged and in order, before anything is
//! saved. Speaker-only material (e.g. "Illustration: …") goes in `notes`, never on screen.

use serde::{Deserialize, Serialize};

/// Layouts from Sermon Studio's layout system. Themes provide one template per layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SermonLayout {
    /// Sermon or series title; optional subtitle block.
    Title,
    /// Block 0 = reference (e.g. "Psalm 100:4 KJV"), block 1 = verse text if supplied.
    Scripture,
    /// One large statement.
    MainPoint,
    /// Block 0 = heading, blocks 1.. = list items.
    HeadingBullets,
    /// Block 0 = heading, block 1 = body paragraph.
    HeadingBody,
    /// Block 0 = quotation, block 1 = attribution if supplied.
    Quote,
    /// Section heading between parts of the message.
    Section,
    /// Closing statement or response.
    Closing,
    /// Intentionally empty slide (background only).
    Blank,
}

impl SermonLayout {
    pub const ALL: [SermonLayout; 9] = [
        SermonLayout::Title,
        SermonLayout::Scripture,
        SermonLayout::MainPoint,
        SermonLayout::HeadingBullets,
        SermonLayout::HeadingBody,
        SermonLayout::Quote,
        SermonLayout::Section,
        SermonLayout::Closing,
        SermonLayout::Blank,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SermonLayout::Title => "Title",
            SermonLayout::Scripture => "Scripture",
            SermonLayout::MainPoint => "Main point",
            SermonLayout::HeadingBullets => "Heading + bullets",
            SermonLayout::HeadingBody => "Heading + body",
            SermonLayout::Quote => "Quote",
            SermonLayout::Section => "Section",
            SermonLayout::Closing => "Closing",
            SermonLayout::Blank => "Blank",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SermonSlide {
    pub layout: SermonLayout,
    /// Visible text in reading order, each copied exactly from the notes.
    #[serde(default)]
    pub blocks: Vec<String>,
    /// Speaker notes (illustrations, cues, ambiguous headings). Never shown on screen.
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SermonManifest {
    /// Title as written in the notes, if any (used for the show name).
    #[serde(default)]
    pub title: String,
    pub slides: Vec<SermonSlide>,
}

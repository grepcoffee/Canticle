//! Smart drafts for multi-language songs: a translation or a transliteration of lyrics that
//! are already lined up in sections. The reply keeps the section structure and the line
//! count of each section, so the draft lines up with the main language row for row.
//! Drafts are always marked for review in the app; they are never shown as final.

use serde::{Deserialize, Serialize};

/// What to draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DraftKind {
    /// Meaning in the target language, singable and natural, same line count.
    Translation,
    /// The same words written in Latin letters (or the target script), same line count.
    Transliteration,
}

/// One section to draft: its label and its source lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftSection {
    pub label: String,
    pub lines: Vec<String>,
}

/// System prompt. Must say: keep every section in order, exactly one output line per
/// source line, no labels/notes/quotes/numbering added, no commentary; for transliteration
/// keep pronunciation, not meaning; for translation keep meaning and reverent register.
pub const SYSTEM_PROMPT: &str = "";

/// JSON schema (string, like `sermon::RESPONSE_SCHEMA`) for
/// `{ "sections": [ { "lines": [string] } ] }`.
pub const RESPONSE_SCHEMA: &str = "{}";

/// The user prompt: kind, source language name, target language name, then the sections
/// as JSON.
pub fn prompt(kind: DraftKind, from: &str, to: &str, sections: &[DraftSection]) -> String {
    todo!("prompt({kind:?}, {from}, {to}, {})", sections.len())
}

/// Parse the reply (tolerating a ```json fence). Errors when the section count differs.
/// A section whose line count differs is padded with empty lines or has its extra lines
/// joined onto its last line, so rows always line up.
pub fn parse_reply(reply: &str, sections: &[DraftSection]) -> anyhow::Result<Vec<Vec<String>>> {
    todo!("parse_reply({} bytes, {})", reply.len(), sections.len())
}

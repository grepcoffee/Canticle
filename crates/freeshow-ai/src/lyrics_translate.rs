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
pub const SYSTEM_PROMPT: &str = r#"Draft a translation or transliteration of worship lyrics as requested.

Keep every section and its lines in the original order. Write exactly one output line for each source line and leave blank lines blank. Do not add labels, notes, quotation marks, or numbering.

For translation, preserve the meaning and reverent register. Use natural, singable phrasing in the target language.
For transliteration, write the same words in the target script and preserve their pronunciation without translating their meaning.

Return only the JSON object, without commentary."#;

/// JSON schema (string, like `sermon::RESPONSE_SCHEMA`) for
/// `{ "sections": [ { "lines": [string] } ] }`.
pub const RESPONSE_SCHEMA: &str = r#"{
  "type": "object",
  "properties": {
    "sections": {
      "type": "array",
      "items": {
        "type": "object",
        "properties": {
          "lines": { "type": "array", "items": { "type": "string" } }
        },
        "required": ["lines"]
      }
    }
  },
  "required": ["sections"]
}"#;

/// The user prompt: kind, source language name, target language name, then the sections
/// as JSON.
pub fn prompt(kind: DraftKind, from: &str, to: &str, sections: &[DraftSection]) -> String {
    let kind = match kind {
        DraftKind::Translation => "translation",
        DraftKind::Transliteration => "transliteration",
    };
    let sections = serde_json::to_string_pretty(sections).expect("lyric sections serialize");
    format!("Draft a {kind} from {from} to {to} for these lyric sections.\n\n{sections}")
}

/// Parse the reply (tolerating a ```json fence). Errors when the section count differs.
/// A section whose line count differs is padded with empty lines or has its extra lines
/// joined onto its last line, so rows always line up.
pub fn parse_reply(reply: &str, sections: &[DraftSection]) -> anyhow::Result<Vec<Vec<String>>> {
    #[derive(Deserialize)]
    struct Reply {
        sections: Vec<ReplySection>,
    }

    #[derive(Deserialize)]
    struct ReplySection {
        lines: Vec<String>,
    }

    let text = reply.trim();
    let text = text
        .strip_prefix("```json")
        .or_else(|| text.strip_prefix("```"))
        .map(|t| t.trim_end().trim_end_matches("```"))
        .unwrap_or(text);
    let reply: Reply = serde_json::from_str(text.trim())
        .map_err(|e| anyhow::anyhow!("The AI reply was not a valid lyric draft ({e})."))?;
    anyhow::ensure!(
        reply.sections.len() == sections.len(),
        "Expected {} lyric sections, but the AI returned {}.",
        sections.len(),
        reply.sections.len(),
    );

    Ok(reply
        .sections
        .into_iter()
        .zip(sections)
        .map(|(section, source)| {
            let mut lines = section.lines;
            let expected = source.lines.len();
            if expected > 0 && lines.len() > expected {
                let last = lines.split_off(expected - 1);
                lines.push(last.join(" "));
            }
            lines.resize(expected, String::new());
            lines
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verse() -> DraftSection {
        DraftSection {
            label: "Verse 1".into(),
            lines: vec![
                "Amazing grace! How sweet the sound".into(),
                "That saved a wretch like me!".into(),
            ],
        }
    }

    #[test]
    fn response_schema_is_json() {
        serde_json::from_str::<serde_json::Value>(RESPONSE_SCHEMA).unwrap();
    }

    #[test]
    fn prompt_names_the_task_and_languages_and_includes_all_sections() {
        let sections = [
            verse(),
            DraftSection {
                label: "Verse 2".into(),
                lines: vec![
                    "’Twas grace that taught my heart to fear".into(),
                    "And grace my fears relieved".into(),
                ],
            },
        ];
        let prompt = prompt(DraftKind::Translation, "English", "Spanish", &sections);
        let (instruction, json) = prompt.split_once("\n\n").unwrap();
        assert!(instruction.contains("translation from English to Spanish"));
        assert_eq!(
            serde_json::from_str::<Vec<DraftSection>>(json).unwrap(),
            sections
        );
    }

    #[test]
    fn parse_reply_accepts_fenced_json() {
        let reply = r#"
```json
{"sections":[{"lines":["Amazing grace! How sweet the sound","That saved a wretch like me!"]}]}
```
"#;
        let verse = verse();
        assert_eq!(
            parse_reply(reply, std::slice::from_ref(&verse)).unwrap(),
            [verse.lines],
        );
    }

    #[test]
    fn parse_reply_pads_short_sections() {
        let reply = r#"{"sections":[{"lines":["Amazing grace! How sweet the sound"]}]}"#;
        assert_eq!(
            parse_reply(reply, &[verse()]).unwrap(),
            [["Amazing grace! How sweet the sound", ""]],
        );
    }

    #[test]
    fn parse_reply_joins_extra_lines_onto_the_last_line() {
        let reply = r#"{"sections":[{"lines":["Amazing grace! How sweet the sound","That saved","a wretch","like me!"]}]}"#;
        let verse = verse();
        assert_eq!(
            parse_reply(reply, std::slice::from_ref(&verse)).unwrap(),
            [verse.lines],
        );
    }

    #[test]
    fn parse_reply_drops_extra_lines_from_a_section_with_no_source_lines() {
        let reply = r#"{"sections":[{"lines":["Amazing grace! How sweet the sound"]}]}"#;
        let mut source = verse();
        source.lines.clear();
        assert!(parse_reply(reply, &[source]).unwrap()[0].is_empty());
    }

    #[test]
    fn parse_reply_rejects_a_section_count_mismatch() {
        let error = parse_reply(r#"{"sections":[]}"#, &[verse()]).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Expected 1 lyric sections, but the AI returned 0."
        );
    }
}

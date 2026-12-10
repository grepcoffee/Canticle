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
    /// Opening welcome: block 0 = greeting, block 1 = optional line beneath. Typed by the
    /// operator in New Sermon from Notes, never proposed by the AI.
    Welcome,
}

impl SermonLayout {
    pub const ALL: [SermonLayout; 10] = [
        SermonLayout::Title,
        SermonLayout::Scripture,
        SermonLayout::MainPoint,
        SermonLayout::HeadingBullets,
        SermonLayout::HeadingBody,
        SermonLayout::Quote,
        SermonLayout::Section,
        SermonLayout::Closing,
        SermonLayout::Blank,
        SermonLayout::Welcome,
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
            SermonLayout::Welcome => "Welcome",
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

/// System prompt: Sermon Studio's content-preservation rules, for splitting notes into slides.
pub const SYSTEM_PROMPT: &str = r#"You turn a pastor's sermon notes into an ordered list of projector slides.

The notes are the source of truth. On-screen text must be copied from the notes EXACTLY:
1. Exact text only. Use the notes' wording word for word. Never add taglines, eyebrow labels ("Main Point · Two"), numbering (01/02/03), descriptions, separators or transition wording that are not in the notes. Never add a sermon title, attribution, scripture text or quote that was not supplied.
2. Keep punctuation, capitalization and spelling exactly as written, including quotation marks inside scripture, dashes in references ("Luke 2:9-11 NIV"), and periods on headings. Do not correct typos.
3. Never paraphrase scripture or quotes. Keep the translation exactly as given (e.g. "Isaiah 9:6 NIV"). If only a reference is given, the slide shows only the reference.
4. Lines like "Slide 2 – What Does Peace Look Like?": the text after the dash is the heading; "Slide 2 –" is a marker, not screen text.
5. Lines that are directions or speaker material ("Illustration: …", "Story about …", "Pause", "Ask the congregation …", "[video]") go in that slide's "notes", never in "blocks".
6. A slide left blank in the notes becomes a "blank" slide with no blocks.
7. Bullet glyphs ("-", "•", "*", "1.") are formatting, not text: drop the glyph, keep the words exactly.
8. Keep the notes' order. Do not merge separate slides, and do not split a slide unless the notes clearly mark two slides.

Layouts:
- "title": sermon or series title (block 0), optional subtitle (block 1).
- "scripture": block 0 = the reference exactly as written; block 1 = the verse text only if the notes contain it.
- "main_point": one key statement.
- "heading_bullets": block 0 = heading, then one block per list item.
- "heading_body": block 0 = heading, block 1 = paragraph.
- "quote": block 0 = quotation exactly, block 1 = attribution only if written in the notes.
- "section": a section heading between parts.
- "closing": closing statement or response.
- "blank": no visible text.

"title" at the top level is the sermon title exactly as written in the notes, or "" if none.
Return only the JSON object."#;

/// JSON schema for the model's reply (adapted per provider by the app).
pub const RESPONSE_SCHEMA: &str = r#"{
  "type": "object",
  "properties": {
    "title": { "type": "string", "description": "Sermon title exactly as written, or empty." },
    "slides": {
      "type": "array",
      "items": {
        "type": "object",
        "properties": {
          "layout": { "type": "string", "enum": ["title", "scripture", "main_point", "heading_bullets", "heading_body", "quote", "section", "closing", "blank"] },
          "blocks": { "type": "array", "items": { "type": "string" }, "description": "Visible text blocks copied exactly from the notes, in reading order." },
          "notes": { "type": "string", "description": "Speaker-only material for this slide, or empty." }
        },
        "required": ["layout", "blocks", "notes"]
      }
    }
  },
  "required": ["title", "slides"]
}"#;

/// Parse the model's JSON reply (tolerates a fenced code block around it).
pub fn parse_manifest(reply: &str) -> anyhow::Result<SermonManifest> {
    let text = reply.trim();
    let text = text
        .strip_prefix("```json")
        .or_else(|| text.strip_prefix("```"))
        .map(|t| t.trim_end().trim_end_matches("```"))
        .unwrap_or(text);
    let manifest: SermonManifest = serde_json::from_str(text.trim())
        .map_err(|e| anyhow::anyhow!("The AI reply was not a valid slide list ({e})."))?;
    anyhow::ensure!(!manifest.slides.is_empty(), "The AI returned no slides.");
    Ok(manifest)
}

/// One problem with the proposed slides.
#[derive(Debug, Clone, PartialEq)]
pub struct Issue {
    /// 0-based slide index.
    pub slide: usize,
    /// 0-based block index, when the problem is one block.
    pub block: Option<usize>,
    pub message: String,
    /// Best-matching line of the notes, to show what the text should have been.
    pub closest: Option<String>,
}

/// Result of checking a manifest against the notes.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Verification {
    /// Blocking problems: text not copied exactly, wrong block counts.
    pub issues: Vec<Issue>,
    /// Advisory: notes lines that appear on no slide and in no speaker notes.
    pub unused_lines: Vec<String>,
}

impl Verification {
    pub fn ok(&self) -> bool {
        self.issues.is_empty()
    }

    pub fn slide_ok(&self, slide: usize) -> bool {
        !self.issues.iter().any(|i| i.slide == slide)
    }
}

/// Collapse whitespace runs (including non-breaking and zero-width spaces) to one space.
/// Nothing else changes: case, punctuation and quote marks must match exactly.
pub fn normalize_space(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() || matches!(c, '\u{200b}' | '\u{feff}') {
            space = !out.is_empty();
        } else {
            if space {
                out.push(' ');
                space = false;
            }
            out.push(c);
        }
    }
    out
}

/// A notes line without its bullet or "Slide N –" marker.
fn line_text(line: &str) -> &str {
    let mut t = line.trim();
    for glyph in ["- ", "• ", "* ", "– ", "— "] {
        if let Some(rest) = t.strip_prefix(glyph) {
            t = rest.trim_start();
        }
    }
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 && digits < 4 {
        if let Some(rest) = t[digits..]
            .strip_prefix(". ")
            .or_else(|| t[digits..].strip_prefix(") "))
        {
            t = rest.trim_start();
        }
    }
    let lower = t.to_ascii_lowercase();
    if lower.starts_with("slide ") {
        if let Some((_, rest)) = t.split_once(['–', '—', '-', ':']) {
            t = rest.trim();
        }
    }
    t
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn closest_line<'a>(lines: &[&'a str], block: &str) -> Option<&'a str> {
    let wanted = words(block);
    if wanted.is_empty() {
        return None;
    }
    lines
        .iter()
        .map(|line| {
            let have = words(line);
            let shared = wanted.iter().filter(|w| have.contains(w)).count();
            (shared as f32 / wanted.len().max(have.len()) as f32, *line)
        })
        .filter(|(score, _)| *score >= 0.4)
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, line)| line)
}

/// Check that every visible block was copied exactly from `notes`, in order, and that
/// each layout has a sensible number of blocks. Speaker notes are not checked.
pub fn verify_manifest(notes: &str, manifest: &SermonManifest) -> Verification {
    let source = normalize_space(notes);
    let lines: Vec<&str> = notes
        .lines()
        .map(line_text)
        .filter(|l| !l.is_empty())
        .collect();
    let mut verification = Verification::default();
    let mut cursor = 0;
    for (index, slide) in manifest.slides.iter().enumerate() {
        let count = slide.blocks.len();
        let shape = match slide.layout {
            SermonLayout::Blank if count > 0 => Some("A blank slide must not have text."),
            SermonLayout::Blank => None,
            _ if count == 0 => Some("This slide has no text. Use a blank slide instead."),
            SermonLayout::Scripture
            | SermonLayout::Quote
            | SermonLayout::HeadingBody
            | SermonLayout::Title
            | SermonLayout::Welcome
                if count > 2 =>
            {
                Some("This layout holds at most two text blocks.")
            }
            SermonLayout::MainPoint | SermonLayout::Section | SermonLayout::Closing
                if count > 2 =>
            {
                Some("This layout holds one statement (two at most).")
            }
            _ => None,
        };
        if let Some(message) = shape {
            verification.issues.push(Issue {
                slide: index,
                block: None,
                message: message.into(),
                closest: None,
            });
        }
        for (b, block) in slide.blocks.iter().enumerate() {
            let text = normalize_space(block);
            if text.is_empty() {
                verification.issues.push(Issue {
                    slide: index,
                    block: Some(b),
                    message: "Empty text block.".into(),
                    closest: None,
                });
                continue;
            }
            if let Some(found) = source[cursor..].find(&text) {
                cursor += found + text.len();
            } else if let Some(found) = source.find(&text) {
                // Exact, but earlier in the notes: allowed (a repeated point), cursor unchanged.
                let _ = found;
            } else {
                verification.issues.push(Issue {
                    slide: index,
                    block: Some(b),
                    message: "Not in the notes word for word.".into(),
                    closest: closest_line(&lines, &text).map(str::to_owned),
                });
            }
        }
    }
    let used: Vec<String> = manifest
        .slides
        .iter()
        .flat_map(|s| s.blocks.iter().chain(std::iter::once(&s.notes)))
        .map(|t| normalize_space(t))
        .filter(|t| !t.is_empty())
        .collect();
    let all_used = used.join("\n");
    for line in &lines {
        let line = normalize_space(line);
        let covered = all_used.contains(&line)
            || used
                .iter()
                .any(|u| line.contains(u.as_str()) && u.len() * 2 >= line.len());
        if !covered {
            verification.unused_lines.push(line);
        }
    }
    verification
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTES: &str = "Abundant Grace\n\nSlide 2 – Psalm 100:4 KJV\nEnter into his gates with thanksgiving, and into his courts with praise: be thankful unto him, and bless his name.\n\nGratitude changes our perspective.\nIllustration: the farmer and the drought\n\nLiving with Gratitude\n- Remember His goodness\n- Recognize His provision\n- Respond with thanksgiving\n";

    fn slide(layout: SermonLayout, blocks: &[&str], notes: &str) -> SermonSlide {
        SermonSlide {
            layout,
            blocks: blocks.iter().map(|b| b.to_string()).collect(),
            notes: notes.into(),
        }
    }

    fn good() -> SermonManifest {
        SermonManifest {
            title: "Abundant Grace".into(),
            slides: vec![
                slide(SermonLayout::Title, &["Abundant Grace"], ""),
                slide(SermonLayout::Scripture, &["Psalm 100:4 KJV", "Enter into his gates with thanksgiving, and into his courts with praise: be thankful unto him, and bless his name."], ""),
                slide(SermonLayout::MainPoint, &["Gratitude changes our perspective."], "Illustration: the farmer and the drought"),
                slide(SermonLayout::HeadingBullets, &["Living with Gratitude", "Remember His goodness", "Recognize His provision", "Respond with thanksgiving"], ""),
                slide(SermonLayout::Blank, &[], ""),
            ],
        }
    }

    #[test]
    fn exact_copy_passes_and_everything_is_used() {
        let v = verify_manifest(NOTES, &good());
        assert!(v.ok(), "{:?}", v.issues);
        assert!(v.unused_lines.is_empty(), "{:?}", v.unused_lines);
    }

    #[test]
    fn paraphrase_punctuation_and_added_labels_are_caught() {
        let mut m = good();
        m.slides[2].blocks[0] = "Gratitude changes your perspective.".into();
        m.slides[1].blocks[0] = "Psalm 100:4 (KJV)".into();
        m.slides[3].blocks[0] = "Point 2 · Living with Gratitude".into();
        m.slides[3].blocks[1] = "Remember His goodness.".into();
        let v = verify_manifest(NOTES, &m);
        let flagged: Vec<_> = v.issues.iter().map(|i| (i.slide, i.block)).collect();
        // A paraphrase, changed punctuation, an added label and an added full stop.
        assert_eq!(
            flagged,
            [(1, Some(0)), (2, Some(0)), (3, Some(0)), (3, Some(1))],
            "{:?}",
            v.issues
        );
        assert_eq!(
            v.issues[1].closest.as_deref(),
            Some("Gratitude changes our perspective.")
        );
        assert_eq!(
            v.issues[3].closest.as_deref(),
            Some("Remember His goodness")
        );
    }

    #[test]
    fn whitespace_differences_are_allowed_but_case_is_not() {
        let mut m = good();
        m.slides[1].blocks[1] = "Enter into his gates with thanksgiving,\nand into his courts  with praise: be thankful unto him, and bless his name.".into();
        assert!(verify_manifest(NOTES, &m).ok());
        m.slides[0].blocks[0] = "ABUNDANT GRACE".into();
        assert!(!verify_manifest(NOTES, &m).ok());
    }

    #[test]
    fn layout_shapes_and_unused_lines() {
        let mut m = good();
        m.slides[4].blocks.push("Amen".into());
        m.slides[2].notes.clear();
        let v = verify_manifest(NOTES, &m);
        assert!(v.issues.iter().any(|i| i.slide == 4 && i.block.is_none()));
        assert_eq!(v.unused_lines, ["Illustration: the farmer and the drought"]);
    }

    #[test]
    fn parses_a_fenced_reply() {
        let reply = "```json\n{\"title\":\"Abundant Grace\",\"slides\":[{\"layout\":\"main_point\",\"blocks\":[\"Gratitude changes our perspective.\"],\"notes\":\"\"}]}\n```";
        let m = parse_manifest(reply).unwrap();
        assert_eq!(m.slides[0].layout, SermonLayout::MainPoint);
        assert!(parse_manifest("{\"title\":\"\",\"slides\":[]}").is_err());
        serde_json::from_str::<serde_json::Value>(RESPONSE_SCHEMA).unwrap();
    }
}

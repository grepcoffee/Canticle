//! Follow a preacher through a sermon.
//!
//! Sermons are spoken, not sung, so the words on a slide are rarely said in order or in
//! full. The follower listens for each upcoming slide's distinctive words (weighted by
//! how rare they are across the sermon) and moves forward only: never back, at most a
//! few slides ahead, and only after the current slide has been up long enough to read.
//! Speaker notes count as weaker evidence than the words on screen.

use crate::song_follow::FollowMove;
use std::collections::{HashMap, HashSet};

/// One slide of the live sermon, in play order. Slides without words are left out.
#[derive(Debug, Clone, PartialEq)]
pub struct SermonCue {
    /// Position in the show's play order (what `goto_slide` takes).
    pub index: usize,
    /// The words on screen, one entry per line.
    pub lines: Vec<String>,
    /// The slide's speaker notes.
    pub notes: String,
}

/// Recent words considered; older ones have moved on.
const WINDOW_WORDS: usize = 40;
/// How far past the live slide the preacher may be heard.
const LOOKAHEAD: usize = 3;
/// Weight of a word found only in the notes.
const NOTES_WEIGHT: f32 = 0.4;
/// A word heard must cover this share of a slide's distinctive weight.
const MIN_DISTINCT: usize = 2;

struct Cue {
    cue: SermonCue,
    /// Content word → weight (screen words 1.0, notes-only words `NOTES_WEIGHT`), times IDF.
    weights: HashMap<String, f32>,
    total: f32,
}

pub struct SermonFollower {
    cues: Vec<Cue>,
    /// Position in `cues` of the live slide (or the last cue before it).
    position: usize,
    /// The live slide's index in the show.
    current: usize,
    since_ms: Option<u64>,
    committed: Vec<String>,
    interim: Vec<String>,
    /// Interim words already used for a move; not counted again.
    consumed: usize,
    last: Option<(String, f32)>,
}

impl SermonFollower {
    /// Move only at or above this confidence.
    pub const ADVANCE_THRESHOLD: f32 = 0.5;
    /// Leave a slide up at least this long before moving on.
    pub const MIN_DWELL_MS: u64 = 8000;

    pub fn new(cues: Vec<SermonCue>, current: usize) -> Self {
        let tokens: Vec<(HashSet<String>, HashSet<String>)> = cues
            .iter()
            .map(|cue| {
                let screen: HashSet<String> =
                    cue.lines.iter().flat_map(|l| content_words(l)).collect();
                let notes = content_words(&cue.notes)
                    .into_iter()
                    .filter(|w| !screen.contains(w))
                    .collect();
                (screen, notes)
            })
            .collect();
        let mut df: HashMap<&str, usize> = HashMap::new();
        for (screen, notes) in &tokens {
            for word in screen.iter().chain(notes) {
                *df.entry(word.as_str()).or_default() += 1;
            }
        }
        let n = cues.len().max(1) as f32;
        let idf = |word: &str| (1.0 + n / df.get(word).copied().unwrap_or(1) as f32).ln();
        let cues = cues
            .into_iter()
            .zip(&tokens)
            .map(|(cue, (screen, notes))| {
                let mut weights = HashMap::new();
                for word in screen {
                    weights.insert(word.clone(), idf(word));
                }
                for word in notes {
                    weights.insert(word.clone(), NOTES_WEIGHT * idf(word));
                }
                let total = screen.iter().map(|w| weights[w]).sum();
                Cue {
                    cue,
                    weights,
                    total,
                }
            })
            .collect();
        let mut follower = Self {
            cues,
            position: 0,
            current,
            since_ms: None,
            committed: Vec::new(),
            interim: Vec::new(),
            consumed: 0,
            last: None,
        };
        follower.set_current(current);
        follower
    }

    /// The operator moved the slide by hand: follow from there.
    pub fn set_current(&mut self, index: usize) {
        self.current = index;
        self.position = self
            .cues
            .iter()
            .rposition(|cue| cue.cue.index <= index)
            .unwrap_or(0);
        self.since_ms = None;
        self.committed.clear();
        self.consumed = self.interim.len();
        self.last = None;
    }

    pub fn current(&self) -> usize {
        self.current
    }

    /// Replace the uncommitted tail of the transcript.
    pub fn hear_interim(&mut self, words: &str, now_ms: u64) -> Option<FollowMove> {
        let words = content_words(words);
        if words.len() < self.consumed {
            // A shorter revision: the used words were revised away.
            self.consumed = 0;
        }
        self.interim = words;
        let since = *self.since_ms.get_or_insert(now_ms);
        let heard = self.heard();
        let (position, confidence) = self.best(&heard)?;
        let cue = &self.cues[position].cue;
        let line = cue.lines.first().cloned().unwrap_or_default();
        self.last = Some((line.clone(), confidence));
        if confidence < Self::ADVANCE_THRESHOLD || now_ms.saturating_sub(since) < Self::MIN_DWELL_MS
        {
            return None;
        }
        let index = cue.index;
        self.position = position;
        self.current = index;
        self.since_ms = Some(now_ms);
        self.committed.clear();
        self.consumed = self.interim.len();
        Some(FollowMove {
            index,
            confidence,
            line,
        })
    }

    /// Mark the current hypothesis as settled; it stays as context for the next chunk.
    pub fn commit(&mut self) {
        let fresh = self
            .interim
            .split_off(self.consumed.min(self.interim.len()));
        self.interim.clear();
        self.consumed = 0;
        self.committed.extend(fresh);
        let trim = self.committed.len().saturating_sub(WINDOW_WORDS);
        self.committed.drain(..trim);
    }

    /// The upcoming slide Smart heard most of, for the live status display.
    pub fn current_line_match(&self) -> Option<(&str, f32)> {
        self.last
            .as_ref()
            .map(|(line, confidence)| (line.as_str(), *confidence))
    }

    fn heard(&self) -> HashSet<String> {
        let fresh = &self.interim[self.consumed.min(self.interim.len())..];
        let all: Vec<&String> = self.committed.iter().chain(fresh).collect();
        all[all.len().saturating_sub(WINDOW_WORDS)..]
            .iter()
            .map(|w| (*w).clone())
            .collect()
    }

    /// The best upcoming slide and how sure the follower is, nearer slides preferred.
    fn best(&self, heard: &HashSet<String>) -> Option<(usize, f32)> {
        if heard.is_empty() {
            return None;
        }
        let first = if self
            .cues
            .get(self.position)
            .is_some_and(|cue| cue.cue.index > self.current)
        {
            self.position
        } else {
            self.position + 1
        };
        (first..self.cues.len().min(first + LOOKAHEAD))
            .filter_map(|position| {
                let cue = &self.cues[position];
                let matched: Vec<&String> = heard
                    .iter()
                    .filter(|w| cue.weights.contains_key(*w))
                    .collect();
                let distinct = MIN_DISTINCT.min(cue.weights.len());
                if cue.total <= 0.0 || matched.len() < distinct.max(1) {
                    return None;
                }
                let score: f32 = matched.iter().map(|w| cue.weights[*w]).sum::<f32>() / cue.total;
                let distance = (position - first) as f32;
                Some((position, (score * (1.0 - 0.15 * distance)).min(1.0)))
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))
    }
}

const STOP_WORDS: &[&str] = &[
    "the", "and", "for", "are", "but", "not", "you", "all", "any", "can", "her", "was", "one",
    "our", "out", "his", "him", "has", "had", "how", "who", "its", "let", "may", "she", "too",
    "use", "that", "with", "have", "this", "will", "your", "from", "they", "them", "then", "than",
    "been", "were", "what", "when", "where", "which", "there", "their", "these", "those", "into",
    "unto", "upon", "also", "just", "very", "some", "more", "much", "about", "would", "could",
    "should", "shall", "thee", "thou", "thy", "hath", "doth", "does", "did", "being", "because",
    "here", "over", "even",
];

/// Lowercase content words with simple plural folding; numbers are kept.
fn content_words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric() && c != '\'')
        .map(|word| word.trim_matches('\'').to_lowercase())
        .map(|word| word.strip_suffix("'s").map(str::to_owned).unwrap_or(word))
        .filter(|word| {
            word.chars().all(|c| c.is_ascii_digit()) && !word.is_empty()
                || word.chars().count() >= 3 && !STOP_WORDS.contains(&word.as_str())
        })
        .map(|word| {
            if word.len() > 4 && word.ends_with('s') && !word.ends_with("ss") {
                word[..word.len() - 1].to_owned()
            } else {
                word
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(index: usize, lines: &[&str], notes: &str) -> SermonCue {
        SermonCue {
            index,
            lines: lines.iter().map(|l| l.to_string()).collect(),
            notes: notes.into(),
        }
    }

    fn sermon() -> Vec<SermonCue> {
        vec![
            cue(0, &["Abundant Grace", "Psalm 100"], ""),
            cue(
                1,
                &[
                    "Psalm 100:4 KJV",
                    "Enter into his gates with thanksgiving, and into his courts with praise",
                ],
                "",
            ),
            cue(
                2,
                &["Gratitude changes our perspective."],
                "Story about the harvest table",
            ),
            cue(
                4,
                &[
                    "Living with Gratitude",
                    "Remember His goodness",
                    "Recognize His provision",
                ],
                "",
            ),
            cue(5, &["Go in peace."], ""),
        ]
    }

    #[test]
    fn moves_forward_once_the_next_slide_is_heard_and_has_been_up_long_enough() {
        let mut f = SermonFollower::new(sermon(), 0);
        let heard =
            "turn with me as we enter into his gates with thanksgiving and his courts with praise";
        assert_eq!(
            f.hear_interim(heard, 1000),
            None,
            "the title has only just gone up"
        );
        let moved = f
            .hear_interim(&format!("{heard} today"), 9500)
            .expect("moves to the verse");
        assert_eq!(moved.index, 1);
        assert_eq!(f.current(), 1);
    }

    #[test]
    fn never_moves_backwards_and_only_a_few_slides_ahead() {
        let mut f = SermonFollower::new(sermon(), 4);
        f.hear_interim("", 0);
        assert_eq!(
            f.hear_interim(
                "abundant grace psalm one hundred enter his gates thanksgiving",
                20_000
            ),
            None
        );
        let mut f = SermonFollower::new(sermon(), 0);
        f.hear_interim("", 0);
        assert_eq!(
            f.hear_interim("go in peace", 20_000),
            None,
            "the closing is too far ahead"
        );
    }

    #[test]
    fn skips_slides_without_words_and_uses_notes_as_weaker_evidence() {
        let mut f = SermonFollower::new(sermon(), 2);
        f.hear_interim("", 0);
        let moved = f
            .hear_interim(
                "so how do we go on living with gratitude? remember his goodness",
                10_000,
            )
            .unwrap();
        assert_eq!(moved.index, 4, "slide 3 is blank and not followed");

        let mut f = SermonFollower::new(sermon(), 1);
        f.hear_interim("", 0);
        let notes_only = f.hear_interim("let me tell you about the harvest table story", 10_000);
        assert_eq!(notes_only, None, "notes alone are not enough");
        let moved = f
            .hear_interim(
                "the harvest table story shows gratitude changes perspective",
                10_000,
            )
            .unwrap();
        assert_eq!(moved.index, 2);
    }

    #[test]
    fn words_used_for_a_move_do_not_count_again_and_the_operator_can_take_over() {
        let mut f = SermonFollower::new(sermon(), 1);
        f.hear_interim("", 0);
        let line = "gratitude changes our perspective living with gratitude";
        assert_eq!(f.hear_interim(line, 9000).map(|m| m.index), Some(2));
        f.commit();
        assert_eq!(
            f.hear_interim("and so", 30_000),
            None,
            "nothing new about the next slide"
        );
        f.set_current(0);
        assert_eq!(f.current(), 0);
        assert_eq!(f.current_line_match(), None);
    }

    #[test]
    fn content_words_drop_filler_and_fold_plurals() {
        assert_eq!(
            content_words("Enter into His gates, with thanksgiving! Psalm 100"),
            ["enter", "gate", "thanksgiving", "psalm", "100"]
        );
    }
}

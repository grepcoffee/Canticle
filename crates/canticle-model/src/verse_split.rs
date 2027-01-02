//! Cuts a long Bible verse into parts that can be read from the back of the room.
//!
//! The cut scoring and the balancing search are ported and modified from `src/js/verse-split.js`
//! in <https://github.com/WorshipBeam/worshipbeam-desktop>.
//! Copyright (C) 2026 WorshipBeam. Licensed under GPL-3.0; see `LICENSE` and
//! `THIRD_PARTY_NOTICES.md`. Changes here: Rust, a fixed character budget instead of measuring
//! the rendered slide, and no cuts outside whitespace and CJK punctuation.

/// Most characters a verse slide holds before it is split.
pub const VERSE_PART_BUDGET: usize = 180;

const SENTENCE_END: &str = ".?!।॥。！？";
const CLAUSE_END: &str = ";:；：";
const PHRASE_END: &str = ",，、—–";
const CLOSERS: &str = "\"'”’»)]}」』）】";
const OPENERS: &str = "\"'“‘«([{「『（【";
/// Punctuation after which a line may break even with no space.
const UNSPACED_BREAKS: &str = "。！？；：，、—";

/// A place the text may be cut, as a byte offset, and how bad a cut there is.
#[derive(Clone, Copy)]
struct Cut {
    at: usize,
    penalty: f64,
}

/// Width in characters: joiners and `<markup>` take none, full-width characters take two.
fn weight(text: &str) -> usize {
    let mut in_tag = false;
    text.chars()
        .map(|c| match c {
            '<' => {
                in_tag = true;
                0
            }
            '>' if in_tag => {
                in_tag = false;
                0
            }
            _ if in_tag => 0,
            '\u{200C}' | '\u{200D}' => 0,
            '\u{3000}'..='\u{9FFF}'
            | '\u{AC00}'..='\u{D7AF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{FF00}'..='\u{FF60}'
            | '\u{20000}'.. => 2,
            _ => 1,
        })
        .sum()
}

fn penalty(before: &str, gap: &str) -> f64 {
    let last = before
        .trim_end_matches(|c| CLOSERS.contains(c))
        .chars()
        .last();
    let punctuation = match last {
        Some(c) if SENTENCE_END.contains(c) => 0.0,
        Some(c) if CLAUSE_END.contains(c) => 0.5,
        Some(c) if PHRASE_END.contains(c) => 1.0,
        _ => 2.5,
    };
    if gap.contains('\n') {
        f64::min(punctuation, 0.3)
    } else {
        punctuation
    }
}

fn cut_points(text: &str) -> Vec<Cut> {
    let mut cuts = Vec::new();
    let mut previous: Option<char> = None;
    let mut in_tag = false;
    for (at, c) in text.char_indices() {
        let inside_tag = in_tag;
        in_tag = c == '<' || (in_tag && c != '>');
        let Some(before) = previous.replace(c) else {
            continue;
        };
        let spaced = before.is_whitespace() && !c.is_whitespace();
        let unspaced =
            UNSPACED_BREAKS.contains(before) && (c.is_alphanumeric() || OPENERS.contains(c));
        if inside_tag || (!spaced && !unspaced) {
            continue;
        }
        let left = text[..at].trim_end();
        if left.is_empty() {
            continue;
        }
        // A spaced dash or quote mark belongs with the words it punctuates. Both words are
        // read only as far as needed: unspaced text is one very long "word".
        let next_stands_alone = text[at..]
            .chars()
            .take_while(|c| !c.is_whitespace())
            .any(char::is_alphanumeric)
            || text[at..].starts_with(|c| OPENERS.contains(c) && c != '"' && c != '\'');
        let opener_left_behind = left
            .chars()
            .rev()
            .take_while(|c| !c.is_whitespace())
            .all(|c| OPENERS.contains(c));
        if next_stands_alone && !opener_left_behind {
            cuts.push(Cut {
                at,
                penalty: penalty(left, &text[left.len()..at]),
            });
        }
    }
    cuts
}

/// The sizes of the text between any two cuts, measured once.
struct Sizes {
    /// Width of everything before each cut, and the same without the trailing spaces.
    start: Vec<usize>,
    end: Vec<usize>,
    budget: usize,
}

impl Sizes {
    fn new(text: &str, nodes: &[Cut], budget: usize) -> Self {
        let (mut start, mut end) = (vec![0], vec![0]);
        for pair in nodes.windows(2) {
            let piece = &text[pair[0].at..pair[1].at];
            let words = piece.trim_end();
            let before = start[start.len() - 1];
            let to_words = before + weight(words);
            end.push(to_words);
            start.push(to_words + weight(&piece[words.len()..]));
        }
        Self { start, end, budget }
    }

    fn between(&self, from: usize, to: usize) -> usize {
        self.end[to] - self.start[from]
    }

    /// A part may only exceed the budget when there is nowhere inside it to cut.
    fn fits(&self, from: usize, to: usize) -> bool {
        to == from + 1 || self.between(from, to) <= self.budget
    }
}

/// The cuts that make the fewest parts which all fit, spread as evenly and placed as kindly
/// as that number of parts allows.
fn cheapest(nodes: &[Cut], sizes: &Sizes) -> Vec<usize> {
    let last = nodes.len() - 1;
    // With the fewest parts, cut `k` can only fall between `earliest[k]` and `latest[k]`.
    // Those bands never overlap, which keeps the search close to linear.
    let mut latest = vec![0];
    let mut at = 0;
    while at < last {
        let from = at;
        while at < last && sizes.fits(from, at + 1) {
            at += 1;
        }
        latest.push(at);
    }
    let parts = latest.len() - 1;
    let mut earliest = vec![last; parts + 1];
    for k in (0..parts).rev() {
        let mut i = earliest[k + 1] - 1;
        while i > 0 && sizes.fits(i - 1, earliest[k + 1]) {
            i -= 1;
        }
        earliest[k] = i;
    }

    // Unsplittable long pieces take a part each and say nothing about how big the rest
    // should be.
    let (mut room, mut sharing) = (sizes.between(0, last), parts);
    for i in 0..last {
        let size = sizes.between(i, i + 1);
        if size > sizes.budget {
            room = room.saturating_sub(size);
            sharing = sharing.saturating_sub(1);
        }
    }
    let target = (room as f64 / sharing.max(1) as f64).max(1.0);

    let mut cost = vec![f64::INFINITY; nodes.len()];
    let mut back = vec![0; nodes.len()];
    cost[0] = 0.0;
    for k in 1..=parts {
        for j in earliest[k]..=latest[k] {
            for i in (earliest[k - 1]..=latest[k - 1]).rev() {
                if !sizes.fits(i, j) {
                    break;
                }
                let uneven = (sizes.between(i, j) as f64 - target) / target;
                let cut = if j == last { 0.0 } else { nodes[j].penalty };
                let total = cost[i] + 8.0 * uneven * uneven + cut;
                if total < cost[j] {
                    cost[j] = total;
                    back[j] = i;
                }
            }
        }
    }
    let mut path = vec![last];
    for _ in 0..parts {
        path.push(back[path[path.len() - 1]]);
    }
    path.reverse();
    path
}

/// The text cut into parts of at most `budget` characters. A verse that already fits comes
/// back as it was, and a single word longer than the budget is never cut.
pub fn split_verse(text: &str, budget: usize) -> Vec<String> {
    let whole = text.trim();
    let budget = budget.max(1);
    if weight(whole) <= budget {
        return vec![text.to_string()];
    }
    let mut nodes = vec![Cut {
        at: 0,
        penalty: 0.0,
    }];
    nodes.extend(cut_points(whole));
    nodes.push(Cut {
        at: whole.len(),
        penalty: 0.0,
    });
    if nodes.len() == 2 {
        return vec![text.to_string()];
    }
    cheapest(&nodes, &Sizes::new(whole, &nodes, budget))
        .windows(2)
        .map(|w| whole[nodes[w[0]].at..nodes[w[1]].at].trim().to_string())
        .collect()
}

/// `John 3:16 (1/2)` for a part of a split verse; the plain reference otherwise.
pub fn part_reference(reference: &str, index: usize, total: usize) -> String {
    if total > 1 {
        format!("{reference} ({}/{total})", index + 1)
    } else {
        reference.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(parts: &[String]) -> Vec<&str> {
        parts.iter().flat_map(|p| p.split_whitespace()).collect()
    }

    #[test]
    fn short_verse_is_unchanged() {
        let verse = "  For God so loved the world, \n that he gave his only Son.";
        assert_eq!(split_verse(verse, 180), vec![verse.to_string()]);
    }

    #[test]
    fn long_verse_is_cut_at_the_sentence_end() {
        let verse = "Alpha beta gamma delta, epsilon zeta. Eta theta iota kappa, lambda mu.";
        assert_eq!(
            split_verse(verse, 40),
            [
                "Alpha beta gamma delta, epsilon zeta.",
                "Eta theta iota kappa, lambda mu."
            ]
        );
    }

    #[test]
    fn a_comma_is_preferred_to_a_plain_space() {
        let verse = "one two three four five six, seven eight nine ten eleven twelve";
        assert_eq!(
            split_verse(verse, 40),
            [
                "one two three four five six,",
                "seven eight nine ten eleven twelve"
            ]
        );
    }

    #[test]
    fn every_part_fits_and_no_word_is_lost_or_cut() {
        let verse = "word ".repeat(120);
        let parts = split_verse(&verse, 50);
        assert!(parts.iter().all(|p| p.chars().count() <= 50), "{parts:?}");
        assert_eq!(words(&parts), vec!["word"; 120]);
    }

    #[test]
    fn indic_text_is_cut_between_words_only() {
        for verse in [
            "തന്റെ ഏകജാതനായ പുത്രനിൽ വിശ്വസിക്കുന്ന ഏവനും നശിച്ചുപോകാതെ നിത്യജീവൻ പ്രാപിക്കേണ്ടതിന്നു ദൈവം അവനെ നല്കുവാൻ തക്കവണ്ണം ലോകത്തെ സ്നേഹിച്ചു",
            "தேவன் தம்முடைய ஒரேபேறான குமாரனை விசுவாசிக்கிறவன் எவனோ அவன் கெட்டுப்போகாமல் நித்தியஜீவனை அடையும்படிக்கு அவரைத் தந்தருளி இவ்வளவாய் உலகத்தில் அன்புகூர்ந்தார்",
        ] {
            let parts = split_verse(verse, 60);
            assert!(parts.len() > 1, "{parts:?}");
            assert!(parts.iter().all(|p| p.chars().count() <= 60), "{parts:?}");
            assert_eq!(words(&parts), verse.split_whitespace().collect::<Vec<_>>());
        }
    }

    #[test]
    fn unspaced_cjk_is_cut_after_punctuation() {
        let verse = "神爱世人，甚至将他的独生子赐给他们。叫一切信他的，不至灭亡，反得永生。";
        let parts = split_verse(verse, 40);
        assert_eq!(parts.concat(), verse);
        assert_eq!(parts.len(), 2);
        assert!(parts[0].ends_with('。'), "{parts:?}");
    }

    #[test]
    fn a_word_longer_than_the_budget_stays_whole() {
        let word = "a".repeat(90);
        assert_eq!(split_verse(&word, 40), vec![word.clone()]);
        let verse = format!("before {word} after");
        assert_eq!(split_verse(&verse, 40), ["before", word.as_str(), "after"]);
    }

    #[test]
    fn a_very_long_token_does_not_stop_the_rest_being_split() {
        let token = "a".repeat(2_000);
        let words = "word ".repeat(60);
        let parts = split_verse(&format!("{words}{token} {words}"), 100);
        assert!(parts.contains(&token), "{} parts", parts.len());
        assert!(parts.iter().all(|p| p == &token || p.len() <= 100));
        assert_eq!(parts.len(), 7);
        assert_eq!(
            split_verse(&format!("before {token} after"), 40),
            ["before", token.as_str(), "after"]
        );
    }

    #[test]
    fn a_huge_passage_is_split_quickly() {
        for verse in [
            "word ".repeat(4_000),
            "神爱世人，".repeat(4_000),
            format!("{}{}", "word ".repeat(2_000), "a".repeat(100_000)),
        ] {
            let started = std::time::Instant::now();
            assert!(split_verse(&verse, VERSE_PART_BUDGET).len() > 50);
            let took = started.elapsed();
            assert!(took.as_secs_f64() < 2.0, "{took:?}");
        }
    }

    #[test]
    fn spaced_punctuation_stays_with_its_words() {
        let verse = "one two three four five — six seven eight nine ten “ eleven twelve";
        for budget in [16, 24, 30] {
            for part in split_verse(verse, budget) {
                assert!(!part.starts_with('—'), "{part:?}");
                assert!(!part.ends_with('“'), "{part:?}");
            }
        }
    }

    #[test]
    fn markup_tags_take_no_room_and_are_never_cut() {
        let tag = "<span class=\"words of jesus\">";
        let short = format!("{tag}I am the way</span>");
        assert_eq!(split_verse(&short, 20), vec![short.clone()]);
        let long = format!("{tag}I am the way, the truth, and the life</span>");
        let parts = split_verse(&long, 20);
        assert!(parts.len() > 1);
        assert!(parts[0].starts_with(tag), "{parts:?}");
    }

    #[test]
    fn only_split_verses_are_marked() {
        assert_eq!(part_reference("John 3:16", 0, 1), "John 3:16");
        assert_eq!(part_reference("John 3:16", 1, 2), "John 3:16 (2/2)");
    }
}

use regex::Regex;
use std::sync::LazyLock;

static NONSPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\S+").unwrap());
static NONWORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\p{L}\p{N}']").unwrap());
static ANNOTATION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[[^\]]*\]|\([^)]*\)|\*[^*]*\*|[\[(*][^\])*]*$").unwrap());
static MUSIC_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i-u:\b(music|musical|singing|sung|song|songs|instrumental|humming|chanting|applause|cheering)\b)").unwrap()
});

/// Match FreeShow's repetition thresholds and keep the first instance of the phrase.
pub(crate) fn find_repeated_tail(text: &str) -> Option<usize> {
    let tokens: Vec<_> = NONSPACE
        .find_iter(text)
        .filter_map(|word| {
            let normalized = NONWORD.replace_all(word.as_str(), "").to_lowercase();
            (!normalized.is_empty()).then_some((normalized, word.start()))
        })
        .collect();
    for size in 1..=8 {
        let needed = match size {
            1 => 8,
            2 => 6,
            _ => 4,
        };
        if tokens.len() < size * needed {
            continue;
        }
        let (prefix, suffix) = tokens.split_at(tokens.len() - size);
        let repeats = prefix
            .rchunks_exact(size)
            .take_while(|chunk| chunk.iter().zip(suffix).all(|(a, b)| a.0 == b.0))
            .count();
        if repeats + 1 >= needed {
            return Some(tokens[tokens.len() - repeats * size].1);
        }
    }
    None
}

/// The token join includes leading whitespace that the hypothesis text omits.
pub(crate) fn segment_confidence(
    tokens: &[String],
    log_probs: &[f64],
    text: &str,
    from: usize,
    to: usize,
) -> Option<u8> {
    if tokens.is_empty() || tokens.len() != log_probs.len() || to <= from {
        return None;
    }
    let joined = tokens.concat();
    if joined.trim() != text {
        return None;
    }

    let lead = joined.len() - joined.trim_start().len();
    let start = from + lead;
    let end = to + lead;
    let mut sum = 0.0;
    let mut count = 0;
    let mut cursor = 0;
    for (token, &probability) in tokens.iter().zip(log_probs) {
        let next = cursor + token.len();
        if next > start && cursor < end {
            sum += probability;
            count += 1;
        }
        cursor = next;
        if cursor >= end {
            break;
        }
    }
    (count > 0 && !sum.is_nan())
        .then(|| ((sum / f64::from(count)).exp() * 100.0).round().min(100.0) as u8)
}

pub(crate) fn has_music_label_in_range(text: &str, from: usize, to: usize) -> bool {
    let Some(candidate) = text.get(from..to).filter(|candidate| !candidate.is_empty()) else {
        return false;
    };
    candidate.contains(['♪', '♫'])
        || ANNOTATION.find_iter(text).any(|label| {
            label.start() < to && label.end() > from && MUSIC_WORDS.is_match(label.as_str())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_music_annotation(text: &str) -> bool {
        has_music_label_in_range(text, 0, text.len())
    }

    fn times(phrase: &str, count: usize) -> String {
        std::iter::repeat_n(phrase, count)
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn repeated_tail_detects_a_cycling_phrase() {
        assert!(find_repeated_tail(&format!(
            "he spoke to them and {}",
            times("and he saith the LORD", 6)
        ))
        .is_some());
        assert!(find_repeated_tail(&times("Saith the LORD,", 5)).is_some());
    }

    #[test]
    fn repeated_tail_keeps_the_first_occurrence() {
        let text = format!("he said {}", times("the king of", 6));
        assert_eq!(
            text[..find_repeated_tail(&text).unwrap()].trim(),
            "he said the king of"
        );
    }

    #[test]
    fn repeated_tail_leaves_rhetorical_repetition_alone() {
        assert_eq!(
            find_repeated_tail("change your atmosphere atmosphere atmosphere"),
            None
        );
        assert_eq!(
            find_repeated_tail("holy holy holy is the Lord God almighty"),
            None
        );
        assert_eq!(find_repeated_tail(&times("praise the Lord", 3)), None);
    }

    #[test]
    fn repeated_tail_ignores_a_repeat_followed_by_speech() {
        let text = format!(
            "{} and now let us turn to the scripture together",
            times("amen", 10)
        );
        assert_eq!(find_repeated_tail(&text), None);
    }

    fn token_probs() -> (Vec<String>, Vec<f64>) {
        let tokens = [" A", "ft", "er", " ", "e", "ar", "ly"]
            .map(str::to_owned)
            .to_vec();
        let probs = [0.9, 0.9, 0.9, 1.0, 0.5, 0.5, 0.5].map(f64::ln).to_vec();
        (tokens, probs)
    }

    #[test]
    fn confidence_averages_tokens_behind_committed_words() {
        let (tokens, probs) = token_probs();
        assert_eq!(
            segment_confidence(&tokens, &probs, "After early", 0, 5),
            Some(90)
        );
        assert_eq!(
            segment_confidence(&tokens, &probs, "After early", 6, 11),
            Some(50)
        );
    }

    #[test]
    fn confidence_requires_tokens_matching_the_hypothesis() {
        let (tokens, probs) = token_probs();
        assert_eq!(
            segment_confidence(&tokens, &probs, "something else", 0, 5),
            None
        );
        assert_eq!(segment_confidence(&[], &[], "After", 0, 5), None);
    }

    #[test]
    fn detects_music_labels() {
        assert!(is_music_annotation("[MUSIC PLAYING]"));
        assert!(is_music_annotation("(upbeat music)"));
        assert!(is_music_annotation("♪ la la la ♪"));
    }

    #[test]
    fn detects_partial_music_labels() {
        assert!(is_music_annotation("[MUSIC"));
    }

    #[test]
    fn music_filter_preserves_speech() {
        assert!(!is_music_annotation("the music ministry will lead us now"));
        assert!(!is_music_annotation(
            "the music ministry (led by Grace) will come now"
        ));
        assert!(!is_music_annotation("[BLANK_AUDIO]"));
    }
}

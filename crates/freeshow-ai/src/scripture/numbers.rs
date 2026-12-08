use super::{number_dictionary::*, speech_regex};
use regex::{Captures, Regex};
use std::{collections::HashMap, sync::LazyLock};

struct NumberPatterns {
    values: HashMap<&'static str, i64>,
    hundred: Regex,
    special: Regex,
    reverse_compound: Regex,
    compound: Regex,
    single: Regex,
    range: Regex,
}

static PATTERNS: LazyLock<NumberPatterns> = LazyLock::new(|| {
    let values = [
        UNIT_WORDS,
        TEEN_WORDS,
        TENS_WORDS,
        ORDINAL_UNIT_WORDS,
        HUNDREDS_WORDS,
        SPECIAL_COMPLEX_NUMBERS,
    ]
    .into_iter()
    .flatten()
    .copied()
    .collect();
    let all_keys = sorted_pattern(
        [
            UNIT_WORDS,
            TEEN_WORDS,
            TENS_WORDS,
            ORDINAL_UNIT_WORDS,
            HUNDREDS_WORDS,
            SPECIAL_COMPLEX_NUMBERS,
        ]
        .into_iter()
        .flatten()
        .map(|&(word, _)| word),
    );
    let units = sorted_pattern(
        UNIT_WORDS
            .iter()
            .chain(ORDINAL_UNIT_WORDS)
            .map(|&(word, _)| word),
    );
    let tens = sorted_pattern(TENS_WORDS.iter().map(|&(word, _)| word));
    let hundreds = sorted_pattern(HUNDREDS_WORDS.iter().map(|&(word, _)| word));
    let special = sorted_pattern(SPECIAL_COMPLEX_NUMBERS.iter().map(|&(word, _)| word));
    let range_words = sorted_pattern(MULTILINGUAL_RANGE_WORDS.split('|'));

    NumberPatterns {
        values,
        hundred: speech_regex(&format!(
            r"\b(?:(\d+|{units})\s*)?({hundreds})\s*(?:(?:{COMPOUND_CONNECTORS})\s*)?(\d+|{all_keys})?\b"
        )),
        special: speech_regex(&format!(r"\b({special})\b")),
        reverse_compound: speech_regex(&format!(
            r"\b({REVERSE_COMPOUND_UNITS})(?:{REVERSE_COMPOUND_CONNECTORS})({REVERSE_COMPOUND_TENS})\b"
        )),
        compound: speech_regex(&format!(
            r"\b({tens})(?:[\s-]+(?:{COMPOUND_CONNECTORS})[\s-]+|[\s-]*)({units})\b"
        )),
        single: speech_regex(&format!(r"\b({all_keys})\b")),
        range: speech_regex(&format!(r"\b(\d+)\s*[,:]?\s*(?:{range_words})\s*(\d+)\b")),
    }
});

fn sorted_pattern<'a>(words: impl Iterator<Item = &'a str>) -> String {
    let mut words: Vec<_> = words.collect();
    words.sort_by_key(|word| std::cmp::Reverse(word.encode_utf16().count()));
    words.dedup();
    words.join("|")
}

pub(super) fn normalize_numbers(text: &str) -> String {
    let patterns = &*PATTERNS;
    let lower = text.to_lowercase();
    let number = |word: &str| patterns.values.get(word).copied();
    let replace_word = |caps: &Captures<'_>| {
        number(&caps[0]).map_or_else(|| caps[0].to_owned(), |value| value.to_string())
    };
    let normalized = patterns.hundred.replace_all(&lower, |caps: &Captures<'_>| {
        let base = number(&caps[2]).unwrap_or(100);
        let multiplier = caps
            .get(1)
            .and_then(|value| number(value.as_str()).or_else(|| value.as_str().parse().ok()))
            .unwrap_or(1);
        let remainder = caps
            .get(3)
            .and_then(|value| number(value.as_str()).or_else(|| value.as_str().parse().ok()))
            .unwrap_or(0);
        let hundreds = if base >= 200 {
            base
        } else {
            base.saturating_mul(multiplier)
        };
        hundreds.saturating_add(remainder).to_string()
    });
    let normalized = patterns.special.replace_all(&normalized, replace_word);
    let add_parts = |caps: &Captures<'_>| {
        (number(&caps[1]).unwrap_or(0) + number(&caps[2]).unwrap_or(0)).to_string()
    };
    let normalized = patterns
        .reverse_compound
        .replace_all(&normalized, add_parts);
    let normalized = patterns.compound.replace_all(&normalized, add_parts);
    let normalized = patterns.single.replace_all(&normalized, replace_word);
    patterns
        .range
        .replace_all(&normalized, "$1-$2")
        .into_owned()
}

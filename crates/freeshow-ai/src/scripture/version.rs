use regex::Regex;
use std::{collections::HashSet, sync::LazyLock};

static COMPOUND_BOUNDARIES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"([a-z])([A-Z])|([A-Z]+)([A-Z][a-z])|([a-zA-Z])(\d)|(\d)([a-zA-Z])").unwrap()
});
static NAME_SEPARATORS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[_\-.]+").unwrap());
static PARENTHETICAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\(([^)]+)\)").unwrap());

pub(super) fn detect_version(
    transcript: &str,
    bibles: &[(String, String, String)],
) -> Option<String> {
    if transcript.is_empty() {
        return None;
    }

    let mut candidates = Vec::new();
    for (id, name, abbreviation) in bibles {
        let mut seen = HashSet::new();
        let mut add = |alias: &str| {
            let alias = alias.trim();
            let length = alias.encode_utf16().count();
            if length >= 2 && seen.insert(alias.to_lowercase()) {
                candidates.push((length, alias.to_owned(), id));
            }
        };

        for raw in [name, id] {
            add(raw);
            let compound = COMPOUND_BOUNDARIES.replace_all(raw, "$1$3$5$7 $2$4$6$8");
            let segmented = NAME_SEPARATORS.replace_all(&compound, " ");
            let segmented = segmented.split_whitespace().collect::<Vec<_>>().join(" ");
            add(&segmented);
            add(&short_name(raw));
            add(&short_name(&segmented));
            let base = raw
                .split_once('(')
                .map_or(raw.as_str(), |(base, _)| base)
                .trim();
            add(base);
            if base.to_ascii_lowercase().ends_with(" version") {
                add(&base[..base.len() - " version".len()]);
            }
            if let Some(caps) = PARENTHETICAL.captures(raw) {
                add(&caps[1]);
                add(&short_name(&caps[1]));
            }
        }
        add(abbreviation);
    }

    candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.0));
    let exact = candidates.iter().find(|(_, alias, _)| {
        let words = alias
            .split_whitespace()
            .map(regex::escape)
            .collect::<Vec<_>>();
        Regex::new(&format!(r"(?i)(?-u:\b){}(?-u:\b)", words.join(r"\s*")))
            .is_ok_and(|regex| regex.is_match(transcript))
    });
    if let Some((_, _, id)) = exact {
        return Some((*id).clone());
    }
    let normalized = normalize(transcript);
    candidates
        .into_iter()
        .find_map(|(_, alias, id)| fuzzy_match(&normalized, &normalize(&alias)).then(|| id.clone()))
}

fn normalize(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect()
}

fn short_name(name: &str) -> String {
    let letters: String = name
        .chars()
        .filter(|ch| ch.is_ascii_alphabetic() || *ch == ' ')
        .collect();
    let mut words = letters.split_ascii_whitespace();
    let Some(first) = words.next() else {
        return String::new();
    };
    if words.clone().next().is_none() {
        return first.chars().take(3).collect();
    }
    std::iter::once(first)
        .chain(words)
        .filter_map(|word| word.chars().next())
        .collect()
}

fn fuzzy_match(text: &str, candidate: &str) -> bool {
    if candidate.len() < 4 || candidate.len() > text.len() {
        return false;
    }
    if text.contains(candidate) {
        return true;
    }

    let candidate = candidate.as_bytes();
    let mut costs = vec![0; candidate.len() + 1];
    text.as_bytes().windows(candidate.len()).any(|window| {
        for (index, cost) in costs.iter_mut().enumerate() {
            *cost = index;
        }
        for (index, left) in window.iter().enumerate() {
            let mut last = index + 1;
            for (column, right) in candidate.iter().enumerate() {
                let diagonal = costs[column];
                let next = if left == right {
                    diagonal
                } else {
                    diagonal.min(last).min(costs[column + 1]) + 1
                };
                costs[column] = last;
                last = next;
            }
            costs[candidate.len()] = last;
        }
        (candidate.len() - costs[candidate.len()]) as f64 / candidate.len() as f64 >= 0.82
    })
}

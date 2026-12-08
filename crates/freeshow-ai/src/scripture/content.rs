use super::{references::parse_reference, IndexedVerse, MatchKind, ScriptureIndex, ScriptureMatch};
use regex::Regex;
use std::{borrow::Cow, collections::HashSet, sync::LazyLock};

const IDF_THRESHOLD: f64 = 0.3;

static MARKUP_SPACE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)<\s*br\s*/?>|</h4\s*>|&nbsp;").unwrap());
static HTML_TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?s)<!--.*?-->|<(?:[^>'"]|"[^"]*"|'[^']*')+>"#).unwrap());
static NON_WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[^\p{L}\p{N}[\s\u{FEFF}--\u{0085}]]+").unwrap());

pub(super) fn strip_verse_markup(text: &str) -> Cow<'_, str> {
    if !text.contains(['<', '&']) {
        return Cow::Borrowed(text);
    }
    // Line breaks act as spaces. Inline markup wraps words or parts of words.
    let breaks = MARKUP_SPACE.replace_all(text, " ");
    let tags = HTML_TAG.replace_all(&breaks, "");
    if let Cow::Owned(tags) = tags {
        return Cow::Owned(tags.replace("&amp;", "&"));
    }
    if breaks.contains("&amp;") {
        return Cow::Owned(breaks.replace("&amp;", "&"));
    }
    breaks
}

pub(super) fn tokenize<'a>(text: &str, buffer: &'a mut String) -> impl Iterator<Item = &'a str> {
    buffer.clear();
    if text.is_ascii() {
        buffer.reserve(text.len());
        for byte in text.bytes() {
            if byte.is_ascii_alphanumeric() {
                buffer.push(byte.to_ascii_lowercase().into());
            } else if byte.is_ascii_whitespace()
                || matches!(byte, b'\x0b' | b'\'' | b'`' | b'-' | b'_')
            {
                buffer.push(' ');
            }
        }
    } else {
        let prepared = text.to_lowercase().replace(['\'', '’', '`', '-', '_'], " ");
        buffer.push_str(&NON_WORD.replace_all(&prepared, ""));
    }
    buffer
        .split(|ch: char| (ch.is_whitespace() && ch != '\u{0085}') || ch == '\u{FEFF}')
        .filter(|word| word.len() > 1 && word.encode_utf16().count() > 1)
}

#[derive(Clone, Copy, Default)]
struct CandidateScore {
    weight: f64,
    matches: usize,
}

struct ScoredVerse {
    id: usize,
    score: f64,
    current: bool,
    upcoming: Option<usize>,
}

fn phrase_match(verse: &[usize], query: &[usize]) -> (f64, usize) {
    let max_run = verse
        .iter()
        .enumerate()
        .flat_map(|(v, word)| {
            query
                .iter()
                .enumerate()
                .filter(move |&(_, other)| word == other)
                .map(move |(q, _)| {
                    verse[v..]
                        .iter()
                        .zip(&query[q..])
                        .take_while(|(left, right)| left == right)
                        .count()
                })
        })
        .max()
        .unwrap_or(0);

    if max_run == query.len() {
        return (1.6, max_run);
    }
    if max_run >= 3 {
        return (1.2 + max_run as f64 / query.len() as f64 * 0.3, max_run);
    }
    let matching_bigrams = query
        .windows(2)
        .filter(|pair| verse.windows(2).any(|candidate| &candidate == pair))
        .count();
    if matching_bigrams > 0 {
        return (
            1.0 + matching_bigrams as f64 / (query.len() - 1) as f64 * 0.4,
            max_run,
        );
    }
    let bonus = if (3..=5).contains(&query.len()) {
        0.65
    } else {
        1.0
    };
    (bonus, max_run)
}

struct ReadingContext {
    book: usize,
    chapter: i64,
    current_number: i64,
    current: Option<usize>,
    upcoming: [Option<usize>; 3],
}

impl ScriptureIndex {
    fn reading_context(&self, reference: &str) -> Option<ReadingContext> {
        let parsed = parse_reference(reference)?;
        let &book = self.book_lookup.get(&super::book_key(parsed.book))?;
        let chapters = &self.books[book].chapters;
        let mut chapter_num = parsed.chapter;
        let mut current_number = parsed.end;
        let current = if parsed.start == parsed.end {
            chapters
                .get(&chapter_num)
                .and_then(|entry| self.verse_id(entry, current_number))
        } else {
            None
        };
        let mut upcoming = [None; 3];
        for slot in &mut upcoming {
            let next = current_number.checked_add(1)?;
            if let Some(id) = chapters
                .get(&chapter_num)
                .and_then(|entry| self.verse_id(entry, next))
            {
                *slot = Some(id);
                current_number = next;
            } else {
                let Some(next_chapter) = chapter_num.checked_add(1) else {
                    break;
                };
                let Some(id) = chapters
                    .get(&next_chapter)
                    .and_then(|entry| self.verse_id(entry, 1))
                else {
                    break;
                };
                *slot = Some(id);
                chapter_num = next_chapter;
                current_number = 1;
            }
        }
        Some(ReadingContext {
            book,
            chapter: parsed.chapter,
            current_number: parsed.end,
            current,
            upcoming,
        })
    }

    pub(super) fn find_content(
        &self,
        raw: &str,
        corrected: &str,
        live: Option<&str>,
    ) -> Option<ScriptureMatch> {
        let context = live.and_then(|reference| self.reading_context(reference));
        let mut buffer = String::new();
        let raw_tokens: Vec<_> = tokenize(raw, &mut buffer)
            .map(|word| self.vocabulary.get(word).copied())
            .collect();
        let corrected_tokens: Vec<_> = tokenize(corrected, &mut buffer)
            .map(|word| self.vocabulary.get(word).copied())
            .collect();
        let best_in_context = |context| {
            let raw_match = self.content_match(&raw_tokens, context);
            if raw_tokens == corrected_tokens {
                return raw_match;
            }
            let corrected_match = self.content_match(&corrected_tokens, context);
            if let (Some(raw), Some(corrected)) = (&raw_match, &corrected_match) {
                if corrected.confidence > raw.confidence {
                    return corrected_match;
                }
            }
            raw_match.or(corrected_match)
        };
        let active = best_in_context(context.as_ref());
        if context.is_none() {
            return active;
        }
        let fresh = best_in_context(None);
        if let Some(fresh) = fresh {
            if active
                .as_ref()
                .is_none_or(|active| fresh.confidence > active.confidence + 5)
            {
                return Some(fresh);
            }
        }
        active
    }

    fn content_match(
        &self,
        tokens: &[Option<usize>],
        context: Option<&ReadingContext>,
    ) -> Option<ScriptureMatch> {
        if tokens.len() < 4 {
            return None;
        }
        let mut best: Option<ScriptureMatch> = None;
        for size in [20, 60, 80, 120] {
            let window = &tokens[tokens.len().saturating_sub(size)..];
            let Some((found, ambiguous)) = self.evaluate_window(window, tokens.len(), context)
            else {
                break;
            };
            if let Some(found) = found {
                if found.confidence >= 80 && !ambiguous {
                    return Some(found);
                }
                if best
                    .as_ref()
                    .is_none_or(|best| found.confidence > best.confidence)
                {
                    best = Some(found);
                }
            }
            if window.len() == tokens.len() {
                break;
            }
        }
        best
    }

    fn evaluate_window(
        &self,
        input: &[Option<usize>],
        token_count: usize,
        context: Option<&ReadingContext>,
    ) -> Option<(Option<ScriptureMatch>, bool)> {
        let mut high_value = Vec::with_capacity(input.len());
        let mut query_weight = 0.0;
        for (index, &id) in input.iter().enumerate() {
            let idf = id.map_or(self.oov_idf, |id| f64::from(self.words[id].idf));
            if idf <= IDF_THRESHOLD {
                continue;
            }
            let weight = idf * 0.98_f64.powi((input.len() - 1 - index) as i32);
            query_weight += weight;
            if let Some(id) = id {
                high_value.push((id, weight));
            }
        }
        if high_value.len() < 2 {
            return None;
        }

        let mut scores = vec![CandidateScore::default(); self.verses.len()];
        let mut candidates = Vec::new();
        for &(word, weight) in &high_value {
            for &id in &self.words[word].postings {
                let score = &mut scores[id];
                if score.matches == 0 {
                    candidates.push(id);
                }
                score.weight += weight;
                score.matches += 1;
            }
        }
        if candidates.is_empty() {
            return None;
        }
        let query_words: HashSet<_> = high_value.iter().map(|&(word, _)| word).collect();
        let query_ids: Vec<_> = input.iter().map(|id| id.unwrap_or(usize::MAX)).collect();
        let coverage_target = (query_words.len() as f64 * 0.04).clamp(0.18, 0.35);
        let mut best: Option<ScoredVerse> = None;
        let mut second: Option<ScoredVerse> = None;

        for id in candidates {
            let current = context.is_some_and(|context| context.current == Some(id));
            let upcoming = context.and_then(|context| {
                context
                    .upcoming
                    .iter()
                    .position(|&verse| verse == Some(id))
                    .map(|position| position + 1)
            });
            let CandidateScore { weight, matches } = scores[id];
            if matches < if upcoming.is_some() && !current { 3 } else { 2 } {
                continue;
            }
            let verse = &self.verses[id];
            let tokens = &self.verse_tokens[verse.tokens.clone()];
            let (bonus, max_run) = phrase_match(tokens, &query_ids);
            if token_count <= 4 && max_run < 3 && !current {
                continue;
            }

            let favored = current || upcoming == Some(1);
            let min_idf = if favored {
                8.0
            } else if max_run == query_ids.len() {
                10.0
            } else {
                16.0
            };
            let mut score = (weight / query_weight).min(1.0) * bonus * (weight / min_idf).min(1.0);

            let (covered, total) = self.verse_coverage(tokens, &query_words);
            let coverage = if total > 0.0 { covered / total } else { 0.0 };
            score *= (coverage / coverage_target).min(1.0);
            score *= match (current, upcoming, context) {
                (true, _, _) => 1.25,
                (_, Some(1), _) => 1.15,
                (_, Some(2), _) => 0.75,
                (_, Some(3), _) => 0.5,
                (_, _, Some(context)) => Self::reading_weight(verse, context),
                _ => 1.0,
            };

            let threshold = if favored { 0.18 } else { 0.28 };
            if score >= threshold {
                let candidate = ScoredVerse {
                    id,
                    score,
                    current,
                    upcoming,
                };
                if best.as_ref().is_none_or(|best| score > best.score) {
                    second = best.replace(candidate);
                } else if second.as_ref().is_none_or(|second| score > second.score) {
                    second = Some(candidate);
                }
            }
        }

        let Some(best) = best else {
            return Some((None, false));
        };
        let verse = &self.verses[best.id];
        let mut ambiguous = false;
        let mut penalty = 1.0;
        let mut uniqueness = 1.0;
        if let Some(second) = second {
            let ratio = second.score / best.score;
            if ratio > 0.75 && !best.current && best.upcoming != Some(1) {
                let other = &self.verses[second.id];
                if verse.book != other.book || verse.chapter != other.chapter {
                    ambiguous = true;
                    penalty = 1.0 - (ratio - 0.75);
                }
            } else if ratio < 0.45 {
                uniqueness = 1.25;
            } else if ratio < 0.6 {
                uniqueness = 1.15;
            }
        } else {
            uniqueness = 1.4;
        }
        let mut confidence = best.score * 100.0 * penalty * uniqueness;
        if !ambiguous && uniqueness > 1.0 && best.score >= 0.65 {
            confidence = confidence.max(80.0);
        }
        let confidence = confidence.round().clamp(51.0, 98.0) as u8;
        let found = (confidence >= 70).then(|| {
            self.make_match(
                verse.book,
                verse.chapter,
                verse.number,
                verse.number,
                confidence,
                MatchKind::Content,
            )
        });
        Some((found, ambiguous))
    }

    fn verse_coverage(&self, tokens: &[usize], query_words: &HashSet<usize>) -> (f64, f64) {
        let mut covered = 0.0;
        let mut total = 0.0;
        for &word in tokens {
            let idf = f64::from(self.words[word].idf);
            if idf > IDF_THRESHOLD {
                total += idf;
                if query_words.contains(&word) {
                    covered += idf;
                }
            }
        }
        (covered, total)
    }

    fn reading_weight(verse: &IndexedVerse, context: &ReadingContext) -> f64 {
        if verse.book != context.book || verse.chapter != context.chapter {
            0.5
        } else if verse.number < context.current_number {
            0.2
        } else {
            0.4_f64.powf((verse.number - context.current_number) as f64 - 1.0)
        }
    }
}

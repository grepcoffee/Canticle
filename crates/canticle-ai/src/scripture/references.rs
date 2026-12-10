use super::{
    reference_dictionary::*, speech_regex, ChapterEntry, MatchKind, ScriptureIndex, ScriptureMatch,
};
use regex::{Captures, Regex};
use std::{borrow::Cow, collections::HashMap, sync::LazyLock};

const RANGE_SEPARATOR: &str = "[-–—]";

struct ReferencePatterns {
    prefix_values: HashMap<&'static str, i64>,
    book_prefix: Regex,
    numbered_book_punctuation: Regex,
    ordinal_book: Regex,
    psalm_names: Regex,
    inverted: Regex,
    trailing_verse: Regex,
    ordinal_chapter: Regex,
    ordinal_psalm: Regex,
    single_chapter: Regex,
    standard: Regex,
    joiner: Regex,
    dot_or_space: Regex,
    dot_or_space_followed_by_book: Regex,
    concatenated: Regex,
    standalone_verse: Regex,
    last_number: Regex,
}

static PATTERNS: LazyLock<ReferencePatterns> = LazyLock::new(|| {
    let prefixes = BOOK_ORDINAL_PREFIXES
        .iter()
        .map(|&(word, _)| word)
        .collect::<Vec<_>>();
    let ordinals = prefixes.join("|");
    let mut sorted_prefixes = prefixes;
    sorted_prefixes.sort_by_key(|word| std::cmp::Reverse(word.encode_utf16().count()));
    let prefix = sorted_prefixes.join("|");
    let psalms = PSALM_NAMES
        .iter()
        .map(|&(word, _)| word)
        .collect::<Vec<_>>()
        .join("|");
    let book = r"[1-3]?\s*\p{L}+";
    let book_lazy = r"[1-3]?\s*\p{L}+?";
    let chapter = format!(r"(?:\s+(?:{CHAPTER_PATTERN}))?");
    let article = format!(r"(?:(?:{THE_PATTERN})\s+)?");
    let range = format!(r"(?:\s*(?:{RANGE_SEPARATOR}|{RANGE_PATTERN})\s*(\d+))?");
    ReferencePatterns {
        prefix_values: BOOK_ORDINAL_PREFIXES.iter().copied().collect(),
        book_prefix: speech_regex(&format!(r"^(?:{prefix})\b[\s,.-]*")),
        numbered_book_punctuation: speech_regex(&format!(
            r"\b([1-3]|{ordinals})\s*[,._-]\s*(\p{{L}}+)"
        )),
        ordinal_book: speech_regex(&format!(r"\b(?:{ordinals})\s+\p{{L}}+")),
        psalm_names: speech_regex(&format!(r"\b(?:{psalms})\b")),
        inverted: speech_regex(&format!(
            r"\b{article}(?:{VERSE_PATTERN})?\s*(\d+)\s+(?:(?:{VERSE_PATTERN})\s+)?(?:{OF_PATTERN})\s+({book_lazy}){chapter}\s+(\d+)\b"
        )),
        trailing_verse: speech_regex(&format!(
            r"\b({book_lazy}){chapter}\s+(\d+)[,\s]+{article}(\d+)\s+(?:{VERSE_PATTERN})\b"
        )),
        ordinal_chapter: speech_regex(&format!(
            r"\b{article}(\d+)\s+(?:{CHAPTER_PATTERN}|{PSALM_PATTERN})\s+(?:{OF_PATTERN})\s+({book})\b"
        )),
        ordinal_psalm: speech_regex(&format!(r"\b{article}(\d+)\s+({PSALM_PATTERN})\b")),
        single_chapter: speech_regex(&format!(r"\b({book})\s+(?:{VERSE_PATTERN})?\s*(\d+)\b")),
        standard: speech_regex(&format!(
            r"\b({book_lazy}){chapter}\s+(\d+)\s+({JOINER_PATTERN}|{VERSE_PATTERN})\s+(\d+){range}\b"
        )),
        joiner: speech_regex(&format!(r"^(?:{JOINER_PATTERN})$")),
        dot_or_space: speech_regex(&format!(r"\b({book})\s+(\d+)[.,\s]+(\d+)\b")),
        dot_or_space_followed_by_book: speech_regex(r"^\s*[1-3]?\s*\p{L}"),
        concatenated: speech_regex(&format!(r"\b({book})\s+(\d{{3,4}})\b")),
        standalone_verse: speech_regex(&format!(r"\b(?:{VERSE_PATTERN})\s*(\d+){range}\b")),
        last_number: speech_regex(r"\b(\d+)\b"),
    }
});

static MISHEARING_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    let mut keys: Vec<_> = MISHEARINGS.iter().map(|&(key, _)| key).collect();
    keys.sort_by_key(|key| std::cmp::Reverse(key.len()));
    speech_regex(&keys.join("|"))
});

static LETTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{L}").unwrap());

pub(super) fn normalize_mishearings(text: &str) -> String {
    let lower = text.to_lowercase();
    replace_where(
        &MISHEARING_PATTERN,
        &lower,
        |before, after| {
            let left = before.chars().next_back();
            let right = after.chars().next();
            ![left, right]
                .into_iter()
                .flatten()
                .any(|ch| LETTER.is_match(ch.encode_utf8(&mut [0; 4])))
        },
        |caps| {
            MISHEARINGS
                .iter()
                .find(|&&(key, _)| key == &caps[0])
                .map_or_else(
                    || caps[0].to_owned(),
                    |&(_, replacement)| replacement.to_owned(),
                )
        },
    )
    .into_owned()
}

// Some of the original regexes test surrounding text with lookaround. Retry a
// rejected match one character later so that a valid overlapping match can win.
fn replace_where<'a>(
    regex: &Regex,
    text: &'a str,
    allowed: impl Fn(&str, &str) -> bool,
    replacement: impl Fn(&Captures<'_>) -> String,
) -> Cow<'a, str> {
    let mut output = String::new();
    let mut copied = 0;
    let mut search_from = 0;
    while let Some(caps) = regex.captures_at(text, search_from) {
        let matched = caps.get(0).unwrap();
        if allowed(&text[..matched.start()], &text[matched.end()..]) {
            output.push_str(&text[copied..matched.start()]);
            output.push_str(&replacement(&caps));
            copied = matched.end();
            search_from = copied;
        } else {
            search_from = matched.start() + matched.as_str().chars().next().unwrap().len_utf8();
        }
    }
    if copied == 0 {
        return Cow::Borrowed(text);
    }
    output.push_str(&text[copied..]);
    Cow::Owned(output)
}

pub(super) fn normalize_book_name(book: &str) -> Cow<'_, str> {
    let p = &*PATTERNS;
    p.book_prefix.replace(book.trim(), |caps: &Captures<'_>| {
        let key = caps[0]
            .trim()
            .trim_end_matches([',', '.', '-'])
            .to_lowercase();
        p.prefix_values
            .get(key.as_str())
            .map_or_else(|| caps[0].to_owned(), |digit| format!("{digit} "))
    })
}

pub(super) fn book_key(book: &str) -> String {
    book.split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn normalize_psalm(book: &str) -> Option<&'static str> {
    PSALM_NAMES
        .iter()
        .find(|&&(plural, _)| plural.eq_ignore_ascii_case(book))
        .map(|&(_, singular)| singular)
}

pub(super) fn build_reference_pattern(names: &[String]) -> Option<Regex> {
    if names.is_empty() {
        return None;
    }
    let books = names
        .iter()
        .map(|name| {
            name.split_whitespace()
                .map(regex::escape)
                .collect::<Vec<_>>()
                .join(r"\s+")
        })
        .collect::<Vec<_>>()
        .join("|");
    let ordinals = BOOK_ORDINAL_PREFIXES
        .iter()
        .map(|&(word, _)| word)
        .collect::<Vec<_>>()
        .join("|");
    Some(speech_regex(&format!(
        r"\b((?:(?:[1-3]|{ordinals})\s+)?(?:{books}))\b\s*(?:{CHAPTER_PATTERN})?\s*(\d+)(?:[\s,:.]+(?:{VERSE_PATTERN})?\s*(\d+)(?:\s*{RANGE_SEPARATOR}\s*(\d+))?)?"
    )))
}

pub(super) fn build_reference_book_pattern(names: &[String]) -> Option<Regex> {
    if names.is_empty() {
        return None;
    }
    let mut names: Vec<_> = names.iter().collect();
    names.sort_by_key(|name| std::cmp::Reverse(name.len()));
    let books = names
        .iter()
        .map(|name| {
            let mut words = name.split_whitespace();
            let first = words.next().unwrap_or_default();
            let Ok(number @ 1..=3) = first.parse::<i64>() else {
                return name
                    .split_whitespace()
                    .map(regex::escape)
                    .collect::<Vec<_>>()
                    .join(r"\s+");
            };
            let prefixes = BOOK_ORDINAL_PREFIXES
                .iter()
                .filter(|(_, value)| *value == number)
                .map(|(prefix, _)| *prefix)
                .collect::<Vec<_>>()
                .join("|");
            let rest = words.map(regex::escape).collect::<Vec<_>>().join(r"\s+");
            format!(r"(?:{number}|{prefixes})[\s,._-]+{rest}")
        })
        .collect::<Vec<_>>()
        .join("|");
    Some(Regex::new(&format!(r"(?i)\b(?:{books})\b")).expect("valid book regex"))
}

/// The book group may start at the space after the previous word (`\b\s*book`);
/// keep that space so "open John 3 verse 16" doesn't become "openjohn 3:16".
/// (Upstream FreeShow drops it and then misses the reference.)
fn leading_space(book: &str) -> &'static str {
    if book.starts_with(char::is_whitespace) {
        " "
    } else {
        ""
    }
}

pub(super) fn normalize_references(text: &str, index: &ScriptureIndex) -> String {
    let p = &*PATTERNS;
    let normalized = p.numbered_book_punctuation.replace_all(text, "$1 $2");
    let normalized = p
        .ordinal_book
        .replace_all(&normalized, |caps: &Captures<'_>| {
            normalize_book_name(&caps[0]).into_owned()
        });
    let normalized = p
        .psalm_names
        .replace_all(&normalized, |caps: &Captures<'_>| {
            normalize_psalm(&caps[0]).unwrap_or(&caps[0]).to_owned()
        });
    let normalized = p.inverted.replace_all(&normalized, |caps: &Captures<'_>| {
        format!("{} {}:{}", caps[2].trim(), &caps[3], &caps[1])
    });
    let normalized = p
        .trailing_verse
        .replace_all(&normalized, |caps: &Captures<'_>| {
            format!(
                "{}{} {}:{}",
                leading_space(&caps[1]),
                caps[1].trim(),
                &caps[2],
                &caps[3]
            )
        });
    let normalized = p.ordinal_chapter.replace_all(&normalized, "$2 $1");
    let normalized = p.ordinal_psalm.replace_all(&normalized, "$2 $1");
    let normalized = replace_where(
        &p.single_chapter,
        &normalized,
        |_, after| !after.starts_with(|ch: char| ch == ':' || ch.is_ascii_digit()),
        |caps| {
            if index.chapter(&caps[1], 1).is_some() && index.chapter(&caps[1], 2).is_none() {
                format!("{} 1:{}", &caps[1], &caps[2])
            } else {
                caps[0].to_owned()
            }
        },
    );
    let normalized = p.standard.replace_all(&normalized, |caps: &Captures<'_>| {
        let chapter = caps[2].parse::<i64>().ok();
        let verse = caps[4].parse::<i64>().ok();
        if p.joiner.is_match(&caps[3])
            && verse.is_some()
            && chapter.and_then(|ch| ch.checked_add(1)) == verse
        {
            return caps[0].to_owned();
        }
        let mut reference = format!(
            "{}{} {}:{}",
            leading_space(&caps[1]),
            caps[1].trim(),
            &caps[2],
            &caps[4]
        );
        if let Some(end) = caps.get(5) {
            reference.push('-');
            reference.push_str(end.as_str());
        }
        reference
    });
    let normalized = replace_where(
        &p.dot_or_space,
        &normalized,
        |before, after| {
            !before.ends_with(|ch: char| ch == ':' || ch.is_ascii_digit())
                && !after.starts_with(':')
                && !p.dot_or_space_followed_by_book.is_match(after)
        },
        |caps| {
            if caps[2]
                .parse()
                .ok()
                .and_then(|chapter| index.chapter(&caps[1], chapter))
                .is_some()
            {
                format!("{} {}:{}", &caps[1], &caps[2], &caps[3])
            } else {
                caps[0].to_owned()
            }
        },
    );
    p.concatenated
        .replace_all(&normalized, |caps: &Captures<'_>| {
            let digits = &caps[2];
            let (chapter, verse) = digits.split_at(digits.len() - 2);
            let chapter = chapter.parse().unwrap_or_default();
            let verse = verse.parse().unwrap_or_default();
            if index
                .chapter(&caps[1], chapter)
                .and_then(|data| index.verse_id(data, verse))
                .is_some()
            {
                format!("{} {chapter}:{verse}", &caps[1])
            } else {
                caps[0].to_owned()
            }
        })
        .into_owned()
}

pub(super) struct ParsedReference<'a> {
    pub book: &'a str,
    pub chapter: i64,
    pub start: i64,
    pub end: i64,
}

pub(super) fn parse_reference(text: &str) -> Option<ParsedReference<'_>> {
    static REFERENCE: LazyLock<Regex> =
        LazyLock::new(|| speech_regex(r"\A((?:\d\s+)?[\p{L}\s]+)\s+(\d+):(\d+)(?:-(\d+))?\z"));
    let caps = REFERENCE.captures(text.trim())?;
    let start = caps[3].parse().ok()?;
    Some(ParsedReference {
        book: caps.get(1)?.as_str().trim(),
        chapter: caps[2].parse().ok()?,
        start,
        end: caps
            .get(4)
            .map_or(Some(start), |end| end.as_str().parse().ok())?,
    })
}

pub(super) fn reference_within(a: &str, b: &str) -> bool {
    let (Some(inner), Some(outer)) = (parse_reference(a), parse_reference(b)) else {
        return false;
    };
    inner.chapter > 0
        && inner.chapter == outer.chapter
        && inner.start > 0
        && outer.start > 0
        && inner.end >= inner.start
        && outer.end >= outer.start
        && inner.start >= outer.start
        && inner.end <= outer.end
        && inner.book.to_lowercase() == outer.book.to_lowercase()
}

impl ScriptureIndex {
    fn reference_match(
        &self,
        chapter: &ChapterEntry,
        start: i64,
        end: Option<i64>,
        confidence: u8,
    ) -> Option<ScriptureMatch> {
        self.verse_id(chapter, start)?;
        let end = end.filter(|&end| end > start).unwrap_or(start);
        Some(self.make_match(
            chapter.book,
            chapter.number,
            start,
            end,
            confidence,
            MatchKind::Reference,
        ))
    }

    pub(super) fn find_reference(&self, text: &str) -> Option<ScriptureMatch> {
        let regex = self.reference_pattern.as_ref()?;
        let matches: Vec<_> = regex.captures_iter(text).collect();
        for caps in matches.into_iter().rev() {
            if text[caps.get(0)?.end()..].encode_utf16().count() > 120 {
                break;
            }
            let Some(chapter) = caps[2]
                .parse()
                .ok()
                .and_then(|num| self.chapter(&normalize_book_name(&caps[1]), num))
            else {
                continue;
            };
            let Ok(start) = caps.get(3).map(|v| v.as_str().parse::<i64>()).transpose() else {
                continue;
            };
            let end = caps.get(4).and_then(|v| v.as_str().parse().ok());
            let found = match start {
                Some(start) if start > 0 => self.reference_match(chapter, start, end, 98),
                _ => self.verses[chapter.verses.clone()].first().map(|first| {
                    self.make_match(
                        chapter.book,
                        chapter.number,
                        first.number,
                        first.number,
                        75,
                        MatchKind::Reference,
                    )
                }),
            };
            if found.is_some() {
                return found;
            }
        }
        None
    }

    pub(super) fn find_standalone_verse(
        &self,
        text: &str,
        live: Option<&str>,
    ) -> Option<ScriptureMatch> {
        let p = &*PATTERNS;
        let matches: Vec<_> = p.standalone_verse.captures_iter(text).collect();
        if matches.is_empty() {
            let current = parse_reference(live?)?;
            let mut tail_start = text.len();
            let mut units = 0;
            for (index, ch) in text.char_indices().rev() {
                units += ch.len_utf16();
                if units > 40 {
                    break;
                }
                tail_start = index;
            }
            let cue: i64 = text[tail_start..]
                .split(['\n', '\r', '\u{2028}', '\u{2029}'])
                .find_map(|line| p.last_number.captures_iter(line).last())?[1]
                .parse()
                .ok()?;
            if !matches!(cue.checked_sub(current.end), Some(1 | 2)) {
                return None;
            }
            return self.reference_match(
                self.chapter(current.book, current.chapter)?,
                cue,
                None,
                85,
            );
        }

        for caps in matches.into_iter().rev() {
            let matched = caps.get(0)?;
            if text[matched.end()..].encode_utf16().count() > 80 {
                break;
            }
            let inline = self.find_reference(&text[..matched.start()]);
            let Some(current) = inline
                .as_ref()
                .map(|m| m.reference.as_str())
                .or(live)
                .and_then(parse_reference)
            else {
                continue;
            };
            let Some(chapter) = self.chapter(current.book, current.chapter) else {
                continue;
            };
            let Ok(start) = caps[1].parse::<i64>() else {
                continue;
            };
            let end = caps.get(2).and_then(|m| m.as_str().parse().ok());
            let confidence = if start.checked_sub(current.end) == Some(1) {
                85
            } else {
                80
            };
            if let Some(found) = self.reference_match(chapter, start, end, confidence) {
                return Some(found);
            }
        }
        None
    }
}

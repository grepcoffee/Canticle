//! Scripture detection from a transcript. Port of FreeShow `src/frontend/ai/scripture`.
//!
//! PUBLIC API CONTRACT - the app is written against exactly these items. Implementations
//! may add private modules and extra public helpers, but must not change these
//! signatures.

mod content;
mod number_dictionary;
mod numbers;
mod reference_dictionary;
mod references;
mod version;

#[cfg(test)]
mod tests;

use proworship_model::Bible;
use regex::Regex;
use std::{collections::HashMap, ops::Range};

use numbers::normalize_numbers;
use references::{book_key, normalize_mishearings, normalize_references};

/// How a match was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchKind {
    /// A spoken reference ("John three sixteen").
    Reference,
    /// The speaker read the verse text itself.
    Content,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScriptureMatch {
    /// Display reference, e.g. "John 3:16" or "John 3:16-18" (book name as in the Bible file).
    pub reference: String,
    /// `Book.id` in the Bible file, e.g. "JHN".
    pub book_id: String,
    pub chapter: i64,
    pub verse_start: i64,
    pub verse_end: i64,
    /// 0-100, same scale as FreeShow's `MatchResult.confidence`.
    pub confidence: u8,
    pub kind: MatchKind,
}

/// Searchable index of one Bible (FreeShow `BibleCacheManager` cache data). Building it
/// can take a moment for a full Bible; callers build it once per Bible, off the UI thread.
pub struct ScriptureIndex {
    books: Vec<IndexedBook>,
    book_lookup: HashMap<String, usize>,
    verses: Vec<IndexedVerse>,
    verse_tokens: Vec<usize>,
    vocabulary: HashMap<String, usize>,
    words: Vec<IndexedWord>,
    oov_idf: f64,
    reference_pattern: Option<Regex>,
    reference_books: Option<Regex>,
}

struct IndexedBook {
    name: String,
    id: String,
    chapters: HashMap<i64, ChapterEntry>,
}

struct ChapterEntry {
    book: usize,
    number: i64,
    verses: Range<usize>,
}

struct IndexedVerse {
    book: usize,
    chapter: i64,
    number: i64,
    tokens: Range<usize>,
}

struct IndexedWord {
    postings: Vec<usize>,
    idf: f32,
}

impl ScriptureIndex {
    pub fn build(bible: &Bible) -> Self {
        let total_verses = bible
            .books
            .iter()
            .flat_map(|book| &book.chapters)
            .map(|chapter| chapter.verses.len())
            .sum();
        let mut index = Self {
            books: Vec::with_capacity(bible.books.len()),
            book_lookup: HashMap::with_capacity(bible.books.len()),
            verses: Vec::with_capacity(total_verses),
            verse_tokens: Vec::with_capacity(total_verses.saturating_mul(20)),
            vocabulary: HashMap::new(),
            words: Vec::new(),
            oov_idf: ((total_verses as f64 + 1.0).ln() * 0.5).min(5.0),
            reference_pattern: None,
            reference_books: None,
        };
        let mut names = Vec::with_capacity(bible.books.len());
        let mut token_buffer = String::new();
        for (book_id, book) in bible.books.iter().enumerate() {
            let mut chapters = HashMap::with_capacity(book.chapters.len());
            for chapter in &book.chapters {
                let start = index.verses.len();
                for verse in &chapter.verses {
                    index.add_verse(
                        book_id,
                        chapter.number,
                        verse.number,
                        &verse.text,
                        &mut token_buffer,
                    );
                }
                chapters.insert(
                    chapter.number,
                    ChapterEntry {
                        book: book_id,
                        number: chapter.number,
                        verses: start..index.verses.len(),
                    },
                );
            }
            if !book.name.trim().is_empty() {
                names.push(book.name.clone());
                index.book_lookup.insert(book_key(&book.name), book_id);
            }
            index.books.push(IndexedBook {
                name: book.name.clone(),
                id: book.id.clone(),
                chapters,
            });
        }

        for (book_id, book) in index.books.iter().enumerate() {
            if let Some(singular) = references::normalize_psalm(&book.name) {
                index
                    .book_lookup
                    .entry(book_key(singular))
                    .or_insert(book_id);
                names.push(singular.to_owned());
            }
            if let std::borrow::Cow::Owned(numbered) = references::normalize_book_name(&book.name) {
                index
                    .book_lookup
                    .entry(book_key(&numbered))
                    .or_insert(book_id);
                names.push(numbered);
            }
        }
        index.reference_pattern = references::build_reference_pattern(&names);
        index.reference_books = references::build_reference_book_pattern(&names);
        for word in &mut index.words {
            word.idf =
                ((total_verses as f64 + 1.0) / (word.postings.len() as f64 + 1.0)).ln() as f32;
        }
        index
    }

    fn add_verse(
        &mut self,
        book: usize,
        chapter: i64,
        number: i64,
        text: &str,
        buffer: &mut String,
    ) {
        let verse_id = self.verses.len();
        let start = self.verse_tokens.len();
        let text = content::strip_verse_markup(text);
        for token in content::tokenize(&text, buffer) {
            let word_id = if let Some(&id) = self.vocabulary.get(token) {
                id
            } else {
                let id = self.words.len();
                self.vocabulary.insert(token.to_owned(), id);
                self.words.push(IndexedWord {
                    postings: Vec::new(),
                    idf: 0.0,
                });
                id
            };
            self.verse_tokens.push(word_id);
            let postings = &mut self.words[word_id].postings;
            if postings.last() != Some(&verse_id) {
                postings.push(verse_id);
            }
        }
        self.verses.push(IndexedVerse {
            book,
            chapter,
            number,
            tokens: start..self.verse_tokens.len(),
        });
    }

    /// FreeShow `BibleCacheData.search(text, liveContent)`: `live` is the reference
    /// currently on screen, so the same verse isn't suggested again.
    pub fn search(&self, transcript: &str, live: Option<&str>) -> Option<ScriptureMatch> {
        // English "to" is also Norwegian for 2, so "turn to John 3:16" would read as
        // "2 John 3:16" (upstream FreeShow misses these). Try with "to" kept as a word
        // first when it is followed by a word, then fall back to the original reading.
        static TO_WORD: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r"(?i)\bto(\s+\p{L})").expect("valid regex")
        });
        if TO_WORD.is_match(transcript) {
            let kept = TO_WORD.replace_all(transcript, "unto$1");
            if let Some(found) = self.search_once(&kept, live) {
                return Some(found);
            }
        }
        self.search_once(transcript, live)
    }

    /// Byte ranges of inline references in the original transcript, in reading order.
    pub fn reference_spans(&self, transcript: &str) -> Vec<Range<usize>> {
        let (Some(books), Some(reference)) = (&self.reference_books, &self.reference_pattern)
        else {
            return Vec::new();
        };
        static WORD: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
            Regex::new(r"[\p{L}\p{N}]+(?:['’]\p{L}+)?").expect("valid word regex")
        });
        let mut spans = Vec::new();
        for book in books.find_iter(transcript) {
            if spans
                .last()
                .is_some_and(|span: &Range<usize>| span.end > book.start())
            {
                continue;
            }
            // Check only short candidates beginning at a book and ending at a whole
            // word. Normalization can change byte offsets, so normalize each candidate
            // in isolation and keep the longest one the reference parser accepts.
            let tail = &transcript[book.end()..];
            let ends: Vec<_> = WORD
                .find_iter(tail)
                .take(10)
                .map(|word| word.end())
                .collect();
            for end in ends.into_iter().rev() {
                if tail[end..].starts_with([':', '-', '–', '—']) {
                    continue;
                }
                let end = book.end() + end;
                let original = &transcript[book.start()..end];
                let normalized = normalize_references(&normalize_numbers(original), self);
                if reference
                    .find(&normalized)
                    .is_some_and(|m| m.range() == (0..normalized.len()))
                    && self.find_reference(&normalized).is_some()
                {
                    spans.push(book.start()..end);
                    break;
                }
            }
        }
        spans
    }

    fn search_once(&self, transcript: &str, live: Option<&str>) -> Option<ScriptureMatch> {
        let mishearings = normalize_mishearings(transcript);
        let raw = normalize_references(&normalize_numbers(transcript), self);
        let corrected = normalize_references(&normalize_numbers(&mishearings), self);
        let found = self
            .find_reference(&corrected)
            .or_else(|| self.find_reference(&raw))
            .or_else(|| self.find_standalone_verse(&corrected, live))
            .or_else(|| self.find_standalone_verse(&raw, live))
            .or_else(|| self.find_content(transcript, &mishearings, live))?;
        if live.is_some_and(|current| {
            current.trim().to_lowercase() == found.reference.to_lowercase()
                || is_reference_within(&found.reference, current)
        }) {
            return None;
        }
        Some(found)
    }

    fn chapter(&self, book: &str, chapter: i64) -> Option<&ChapterEntry> {
        let &book = self.book_lookup.get(&book_key(book))?;
        self.books[book].chapters.get(&chapter)
    }

    fn verse_id(&self, chapter: &ChapterEntry, number: i64) -> Option<usize> {
        self.verses[chapter.verses.clone()]
            .iter()
            .rposition(|verse| verse.number == number)
            .map(|offset| chapter.verses.start + offset)
    }

    fn make_match(
        &self,
        book: usize,
        chapter: i64,
        start: i64,
        end: i64,
        confidence: u8,
        kind: MatchKind,
    ) -> ScriptureMatch {
        let book = &self.books[book];
        let mut reference = format!("{} {chapter}:{start}", book.name);
        if start != end {
            reference.push_str(&format!("-{end}"));
        }
        ScriptureMatch {
            reference,
            book_id: book.id.clone(),
            chapter,
            verse_start: start,
            verse_end: end,
            confidence,
            kind,
        }
    }
}

/// FreeShow `detectBibleVersion`: when the speaker names a translation ("in the ESV",
/// "New King James"), return the id of the matching Bible from `bibles` as
/// `(id, name, abbreviation)`.
pub fn detect_version(transcript: &str, bibles: &[(String, String, String)]) -> Option<String> {
    version::detect_version(transcript, bibles)
}

/// FreeShow `isReferenceWithin(a, b)`: true when reference `a` lies inside reference `b`
/// (e.g. "John 3:16" within "John 3:16-18").
pub fn is_reference_within(a: &str, b: &str) -> bool {
    references::reference_within(a, b)
}

fn speech_regex(pattern: &str) -> Regex {
    // JavaScript uses ASCII word boundaries and digits even in Unicode regexes.
    Regex::new(&format!(
        "(?i){}",
        pattern.replace(r"", r"(?-u:)").replace(r"\d", "[0-9]")
    ))
    .expect("valid scripture regex")
}

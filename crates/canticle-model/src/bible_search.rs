//! Finding verses by their words. Pure (no UI, no disk) so any screen can use it.

use crate::Bible;
use std::collections::HashMap;

/// One spelling for matching: lower case, no apostrophes, and the two ways Malayalam
/// chillu letters and vowel signs are encoded made one.
pub(crate) fn fold(text: &str) -> String {
    let mut text = text.to_lowercase();
    for (from, to) in [
        ("\u{0D23}\u{0D4D}\u{200D}", "\u{0D7A}"),
        ("\u{0D28}\u{0D4D}\u{200D}", "\u{0D7B}"),
        ("\u{0D30}\u{0D4D}\u{200D}", "\u{0D7C}"),
        ("\u{0D32}\u{0D4D}\u{200D}", "\u{0D7D}"),
        ("\u{0D33}\u{0D4D}\u{200D}", "\u{0D7E}"),
        ("\u{0D4E}", "\u{0D7C}"),
        ("\u{0D46}\u{0D3E}", "\u{0D4A}"),
        ("\u{0D47}\u{0D3E}", "\u{0D4B}"),
        ("\u{0D46}\u{0D57}", "\u{0D4C}"),
    ] {
        text = text.replace(from, to);
    }
    text.replace(['\u{200C}', '\u{200D}', '\'', '’', '‘'], "")
}

/// Words of folded text. Splitting on "not a letter" would cut Malayalam at its virama.
pub(crate) fn words(folded: &str) -> impl Iterator<Item = &str> {
    folded
        .split(|c: char| {
            c.is_whitespace()
                || (c.is_ascii_punctuation() && c != '&')
                || matches!(c, '“' | '”' | '—' | '–' | '…' | '«' | '»' | '।' | '॥')
        })
        .filter(|w| !w.is_empty())
}

/// Verse text as a person reads it: Bible files may carry `<br>` and tags.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        let Some(close) = rest[open..].find('>') else {
            break;
        };
        out.push_str(&rest[..open]);
        if rest[open..open + close].starts_with("<br") {
            out.push(' ');
        }
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    let out = out.replace("&amp;", "&");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Debug, Clone, PartialEq)]
pub struct VerseHit {
    /// USFM book id.
    pub book: String,
    pub book_name: String,
    pub chapter: i64,
    pub verse: i64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Found {
    /// The best hits, no more than asked for.
    pub hits: Vec<VerseHit>,
    /// How many verses matched.
    pub total: usize,
}

struct Row {
    book: usize,
    chapter: i64,
    verse: i64,
    text: String,
    /// ` word word word `
    folded: String,
}

/// One Bible made ready to search. Building it reads every verse: do it off the UI thread.
pub struct BibleIndex {
    books: Vec<(String, String)>,
    rows: Vec<Row>,
    last_verses: HashMap<(String, i64), i64>,
}

impl BibleIndex {
    pub fn new(bible: &Bible) -> Self {
        let mut books = Vec::new();
        let mut rows = Vec::new();
        let mut last_verses = HashMap::new();
        for book in &bible.books {
            for chapter in &book.chapters {
                if let Some(last) = chapter.verses.iter().map(|v| v.number).max() {
                    last_verses.insert((book.id.clone(), chapter.number), last);
                }
                for verse in &chapter.verses {
                    let text = plain(&verse.text);
                    let mut folded = String::from(" ");
                    for word in words(&fold(&text)) {
                        folded.push_str(word);
                        folded.push(' ');
                    }
                    rows.push(Row {
                        book: books.len(),
                        chapter: chapter.number,
                        verse: verse.number,
                        text,
                        folded,
                    });
                }
            }
            books.push((book.id.clone(), book.name.clone()));
        }
        Self {
            books,
            rows,
            last_verses,
        }
    }

    pub fn last_verse(&self, book: &str, chapter: i64) -> Option<i64> {
        self.last_verses.get(&(book.to_owned(), chapter)).copied()
    }

    /// Verses containing every word of `query`. A word of three letters or more may be
    /// unfinished. Whole words and the exact phrase come first, then Bible order.
    pub fn search(&self, query: &str, limit: usize) -> Found {
        let folded = fold(query);
        let typed: Vec<&str> = words(&folded).collect();
        if typed.iter().map(|w| w.chars().count()).sum::<usize>() < 2 {
            return Found::default();
        }
        // " word" matches the start of a word, " word " all of it.
        let needles: Vec<(String, String)> = typed
            .iter()
            .map(|w| {
                let whole = format!(" {w} ");
                if w.chars().count() < 3 {
                    (whole.clone(), whole)
                } else {
                    (format!(" {w}"), whole)
                }
            })
            .collect();
        let phrase = format!(" {}", typed.join(" "));
        let mut matched: Vec<(usize, bool, usize)> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                needles
                    .iter()
                    .all(|(start, _)| row.folded.contains(start.as_str()))
            })
            .map(|(i, row)| {
                let partial = needles
                    .iter()
                    .filter(|(_, whole)| !row.folded.contains(whole.as_str()))
                    .count();
                (partial, !row.folded.contains(&phrase), i)
            })
            .collect();
        matched.sort_unstable();
        Found {
            total: matched.len(),
            hits: matched
                .iter()
                .take(limit)
                .map(|&(_, _, i)| {
                    let row = &self.rows[i];
                    let (book, book_name) = self.books[row.book].clone();
                    VerseHit {
                        book,
                        book_name,
                        chapter: row.chapter,
                        verse: row.verse,
                        text: row.text.clone(),
                    }
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Bible, Book, Chapter, Verse};

    fn bible(verses: &[(&str, i64, i64, &str)]) -> Bible {
        let mut books: Vec<Book> = Vec::new();
        for &(id, chapter, number, text) in verses {
            if books.last().is_none_or(|b| b.id != id) {
                books.push(Book {
                    number: books.len() as i64 + 1,
                    name: format!("Book {id}"),
                    id: id.into(),
                    chapters: Vec::new(),
                });
            }
            let chapters = &mut books.last_mut().unwrap().chapters;
            if chapters.last().is_none_or(|c| c.number != chapter) {
                chapters.push(Chapter {
                    number: chapter,
                    verses: Vec::new(),
                });
            }
            chapters.last_mut().unwrap().verses.push(Verse {
                number,
                text: text.into(),
            });
        }
        Bible {
            name: "Test".into(),
            metadata: Default::default(),
            books,
        }
    }

    fn refs(index: &BibleIndex, query: &str) -> Vec<String> {
        index
            .search(query, 10)
            .hits
            .iter()
            .map(|h| format!("{} {}:{}", h.book, h.chapter, h.verse))
            .collect()
    }

    #[test]
    fn every_word_must_be_in_the_verse() {
        let index = BibleIndex::new(&bible(&[
            ("PSA", 23, 1, "The LORD is my shepherd; I shall not want."),
            ("JHN", 10, 11, "I am the good shepherd."),
            ("JHN", 10, 12, "The hireling fleeth."),
        ]));
        assert_eq!(refs(&index, "shepherd"), ["PSA 23:1", "JHN 10:11"]);
        assert_eq!(refs(&index, "good shepherd"), ["JHN 10:11"]);
        assert!(refs(&index, "shepherd hireling").is_empty());
    }

    #[test]
    fn unfinished_words_match_but_short_words_must_be_whole() {
        let index = BibleIndex::new(&bible(&[
            ("LUK", 2, 8, "shepherds abiding in the field"),
            ("LUK", 2, 9, "the angel came upon them"),
        ]));
        assert_eq!(refs(&index, "sheph"), ["LUK 2:8"]);
        assert_eq!(refs(&index, "shepherd"), ["LUK 2:8"]);
        assert!(refs(&index, "an field").is_empty());
        assert!(refs(&index, "s").is_empty(), "one letter is not a search");
        assert!(refs(&index, "  ").is_empty());
    }

    #[test]
    fn the_exact_phrase_then_whole_words_come_first() {
        let index = BibleIndex::new(&bible(&[
            ("GEN", 1, 1, "shepherds kept good flocks"),
            ("GEN", 1, 2, "good is the shepherd"),
            ("GEN", 1, 3, "the good shepherd"),
        ]));
        assert_eq!(
            refs(&index, "good shepherd"),
            ["GEN 1:3", "GEN 1:2", "GEN 1:1"]
        );
    }

    #[test]
    fn hits_are_capped_but_counted() {
        let index = BibleIndex::new(&bible(&[
            ("GEN", 1, 1, "light"),
            ("GEN", 1, 2, "light"),
            ("GEN", 1, 3, "light"),
        ]));
        let found = index.search("light", 2);
        assert_eq!((found.hits.len(), found.total), (2, 3));
    }

    #[test]
    fn markup_and_punctuation_do_not_hide_words() {
        let index = BibleIndex::new(&bible(&[(
            "JHN",
            11,
            35,
            "<J>Jesus</J><br/>“wept” &amp; the shepherd’s—voice",
        )]));
        assert_eq!(refs(&index, "jesus wept"), ["JHN 11:35"]);
        assert_eq!(refs(&index, "shepherd's voice"), ["JHN 11:35"]);
        assert!(refs(&index, "br").is_empty());
        assert_eq!(
            index.search("wept", 1).hits[0].text,
            "Jesus “wept” & the shepherd’s—voice"
        );
        assert_eq!(index.search("wept", 1).hits[0].book_name, "Book JHN");
    }

    #[test]
    fn malayalam_chillu_spellings_match_each_other() {
        // Old spelling (consonant + virama + ZWJ) in the text, atomic chillu typed, and back.
        let index = BibleIndex::new(&bible(&[
            ("PSA", 23, 1, "യഹോവ എന്\u{200d}റെ ഇടയന്\u{200d} ആകുന്നു"),
            ("PSA", 23, 2, "അവൻ കിടത്തുന്നു"),
        ]));
        assert_eq!(refs(&index, "ഇടയൻ"), ["PSA 23:1"]);
        assert_eq!(refs(&index, "അവന്\u{200d}"), ["PSA 23:2"]);
    }

    #[test]
    fn the_last_verse_of_a_chapter_is_known() {
        let index = BibleIndex::new(&bible(&[("GEN", 6, 9, "Noah"), ("GEN", 6, 22, "did")]));
        assert_eq!(index.last_verse("GEN", 6), Some(22));
        assert_eq!(index.last_verse("GEN", 7), None);
    }
}

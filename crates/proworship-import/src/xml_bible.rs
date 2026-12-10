//! XML Bible import: Zefania (`<XMLBIBLE>`), OSIS (`<osis>`), OpenSong (`<bible><b><c><v>`)
//! and Beblia (`<bible><testament><book><chapter><verse>`) into FreeShow's `Bible` model, so
//! they can be saved as `.fsb` and used by the Bible drawer and scripture detection.
//!
//! One streaming pass handles all four: book, chapter and verse elements are recognised by
//! name, and numbers come from the usual attributes or from OSIS ids like `Gen.1.1`. Both
//! container verses (`<verse osisID>text</verse>`) and OSIS milestones
//! (`<verse sID/>text<verse eID/>`) are supported. Notes and headings are skipped.

use anyhow::{bail, Context, Result};
use proworship_model::{Bible, BibleMetadata, Book, Chapter, Verse};
use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;

/// The 66-book Protestant canon: USFM id (what `.fsb` files and scripture detection use),
/// OSIS id, and English name.
pub const BOOKS: [(&str, &str, &str); 66] = [
    ("GEN", "Gen", "Genesis"),
    ("EXO", "Exod", "Exodus"),
    ("LEV", "Lev", "Leviticus"),
    ("NUM", "Num", "Numbers"),
    ("DEU", "Deut", "Deuteronomy"),
    ("JOS", "Josh", "Joshua"),
    ("JDG", "Judg", "Judges"),
    ("RUT", "Ruth", "Ruth"),
    ("1SA", "1Sam", "1 Samuel"),
    ("2SA", "2Sam", "2 Samuel"),
    ("1KI", "1Kgs", "1 Kings"),
    ("2KI", "2Kgs", "2 Kings"),
    ("1CH", "1Chr", "1 Chronicles"),
    ("2CH", "2Chr", "2 Chronicles"),
    ("EZR", "Ezra", "Ezra"),
    ("NEH", "Neh", "Nehemiah"),
    ("EST", "Esth", "Esther"),
    ("JOB", "Job", "Job"),
    ("PSA", "Ps", "Psalms"),
    ("PRO", "Prov", "Proverbs"),
    ("ECC", "Eccl", "Ecclesiastes"),
    ("SNG", "Song", "Song of Solomon"),
    ("ISA", "Isa", "Isaiah"),
    ("JER", "Jer", "Jeremiah"),
    ("LAM", "Lam", "Lamentations"),
    ("EZK", "Ezek", "Ezekiel"),
    ("DAN", "Dan", "Daniel"),
    ("HOS", "Hos", "Hosea"),
    ("JOL", "Joel", "Joel"),
    ("AMO", "Amos", "Amos"),
    ("OBA", "Obad", "Obadiah"),
    ("JON", "Jonah", "Jonah"),
    ("MIC", "Mic", "Micah"),
    ("NAM", "Nah", "Nahum"),
    ("HAB", "Hab", "Habakkuk"),
    ("ZEP", "Zeph", "Zephaniah"),
    ("HAG", "Hag", "Haggai"),
    ("ZEC", "Zech", "Zechariah"),
    ("MAL", "Mal", "Malachi"),
    ("MAT", "Matt", "Matthew"),
    ("MRK", "Mark", "Mark"),
    ("LUK", "Luke", "Luke"),
    ("JHN", "John", "John"),
    ("ACT", "Acts", "Acts"),
    ("ROM", "Rom", "Romans"),
    ("1CO", "1Cor", "1 Corinthians"),
    ("2CO", "2Cor", "2 Corinthians"),
    ("GAL", "Gal", "Galatians"),
    ("EPH", "Eph", "Ephesians"),
    ("PHP", "Phil", "Philippians"),
    ("COL", "Col", "Colossians"),
    ("1TH", "1Thess", "1 Thessalonians"),
    ("2TH", "2Thess", "2 Thessalonians"),
    ("1TI", "1Tim", "1 Timothy"),
    ("2TI", "2Tim", "2 Timothy"),
    ("TIT", "Titus", "Titus"),
    ("PHM", "Phlm", "Philemon"),
    ("HEB", "Heb", "Hebrews"),
    ("JAS", "Jas", "James"),
    ("1PE", "1Pet", "1 Peter"),
    ("2PE", "2Pet", "2 Peter"),
    ("1JN", "1John", "1 John"),
    ("2JN", "2John", "2 John"),
    ("3JN", "3John", "3 John"),
    ("JUD", "Jude", "Jude"),
    ("REV", "Rev", "Revelation"),
];

/// True when the file looks like one of the supported XML Bible formats.
pub fn is_xml_bible(xml: &str) -> bool {
    let head: String = xml
        .chars()
        .take(4096)
        .collect::<String>()
        .to_ascii_lowercase();
    head.contains("<xmlbible") || head.contains("<osis") || head.contains("<bible")
}

fn local_name(e: &BytesStart) -> String {
    e.local_name().as_ref().to_owned()
}

// `unescape_value` is deprecated for `normalized_value`, which also applies XML attribute
// whitespace normalization and so could change imported text; keep the current behaviour.
#[allow(deprecated)]
fn attr(e: &BytesStart, names: &[&str]) -> Option<String> {
    e.attributes()
        .flatten()
        .find_map(|a| {
            let key = a.key.local_name().as_ref().to_ascii_lowercase();
            names
                .contains(&key.as_str())
                .then(|| a.unescape_value().ok().map(|v| v.trim().to_owned()))
                .flatten()
        })
        .filter(|v| !v.is_empty())
}

fn number(value: Option<String>) -> Option<i64> {
    // "1", "Gen.1", "Gen.1.4", "1-2" → the last numeric segment's leading digits.
    let value = value?;
    let last = value.rsplit(['.', ' ']).next()?;
    last.chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .ok()
}

/// Book for a number (1-based canon position), OSIS id, USFM id, or English name.
fn identify_book(number: Option<i64>, key: Option<&str>, name: Option<&str>) -> Option<usize> {
    if let Some(key) = key {
        let book = key.split('.').next().unwrap_or(key);
        if let Some(i) = BOOKS.iter().position(|(usfm, osis, _)| {
            usfm.eq_ignore_ascii_case(book) || osis.eq_ignore_ascii_case(book)
        }) {
            return Some(i);
        }
    }
    if let Some(name) = name {
        let wanted: String = name
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect::<String>()
            .to_lowercase();
        let found = BOOKS.iter().position(|(usfm, osis, english)| {
            let english: String = english
                .chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
                .to_lowercase();
            english == wanted
                || usfm.eq_ignore_ascii_case(&wanted)
                || osis.eq_ignore_ascii_case(&wanted)
                || (wanted == "psalm" && *usfm == "PSA")
                || (wanted == "songofsongs" && *usfm == "SNG")
        });
        if found.is_some() {
            return found;
        }
    }
    number
        .and_then(|n| usize::try_from(n - 1).ok())
        .filter(|&i| i < BOOKS.len())
}

#[derive(Default)]
struct Parser {
    name: Option<String>,
    copyright: Option<String>,
    books: Vec<Book>,
    chapter: Option<i64>,
    verse: Option<(i64, String)>,
    /// Depth inside the element that opened the current verse (container verses only).
    verse_depth: Option<usize>,
    skip_depth: Option<usize>,
    depth: usize,
    in_copyright: bool,
}

impl Parser {
    fn start_book(&mut self, index: Option<usize>, name: Option<String>) {
        self.finish_verse();
        let index = index.unwrap_or(self.books.len().min(BOOKS.len() - 1));
        let (id, _, english) = BOOKS[index];
        if self.books.last().is_some_and(|b| b.id == id) {
            return; // OSIS milestones can repeat the book.
        }
        self.books.push(Book {
            number: index as i64 + 1,
            name: name.unwrap_or_else(|| english.to_owned()),
            id: id.to_owned(),
            chapters: Vec::new(),
        });
        self.chapter = None;
    }

    fn start_chapter(&mut self, number: i64) {
        self.finish_verse();
        self.chapter = Some(number);
        if let Some(book) = self.books.last_mut() {
            if !book.chapters.iter().any(|c| c.number == number) {
                book.chapters.push(Chapter {
                    number,
                    verses: Vec::new(),
                });
            }
        }
    }

    fn start_verse(&mut self, number: i64, container: bool) {
        self.finish_verse();
        self.verse = Some((number, String::new()));
        self.verse_depth = container.then_some(self.depth);
    }

    fn finish_verse(&mut self) {
        let Some((number, text)) = self.verse.take() else {
            return;
        };
        self.verse_depth = None;
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() {
            return;
        }
        let Some(chapter_number) = self.chapter else {
            return;
        };
        let Some(book) = self.books.last_mut() else {
            return;
        };
        let Some(chapter) = book
            .chapters
            .iter_mut()
            .find(|c| c.number == chapter_number)
        else {
            return;
        };
        chapter.verses.push(Verse { number, text });
    }

    fn open(&mut self, e: &BytesStart, empty: bool) {
        let tag = local_name(e);
        let lower = tag.to_ascii_lowercase();
        if self.skip_depth.is_some() {
            return;
        }
        match lower.as_str() {
            "xmlbible" | "bible" | "osistext" => {
                if let Some(name) = attr(e, &["biblename", "translation", "name", "osisidwork"]) {
                    self.name.get_or_insert(name);
                }
            }
            "rights" | "copyright" => self.in_copyright = !empty,
            "biblebook" | "b" | "book" => {
                let key = attr(e, &["osisid"]);
                let name = attr(e, &["bname", "n", "name"]).filter(|n| n.parse::<i64>().is_err());
                let num = number(attr(e, &["bnumber", "number", "n"]));
                self.start_book(identify_book(num, key.as_deref(), name.as_deref()), name);
            }
            "div" if attr(e, &["type"]).as_deref() == Some("book") => {
                let key = attr(e, &["osisid", "sid"]);
                self.start_book(identify_book(None, key.as_deref(), None), None);
            }
            "chapter" | "c" => {
                if attr(e, &["eid"]).is_some() {
                    self.finish_verse();
                    return;
                }
                let id = attr(e, &["osisid", "sid"]);
                if self.books.is_empty() {
                    if let Some(id) = &id {
                        self.start_book(identify_book(None, Some(id), None), None);
                    }
                }
                if let Some(n) = number(attr(e, &["cnumber", "number", "n"]).or(id)) {
                    self.start_chapter(n);
                }
            }
            "vers" | "v" | "verse" => {
                if attr(e, &["eid"]).is_some() {
                    self.finish_verse();
                    return;
                }
                let id = attr(e, &["osisid", "sid"]);
                if let Some(id) = &id {
                    // "Gen.1.4": a verse can carry its own book and chapter.
                    let parts: Vec<&str> = id.split('.').collect();
                    if parts.len() == 3 {
                        if self.books.last().map(|b| b.id.as_str())
                            != identify_book(None, Some(parts[0]), None).map(|i| BOOKS[i].0)
                        {
                            self.start_book(identify_book(None, Some(parts[0]), None), None);
                        }
                        if let Ok(c) = parts[1].parse() {
                            if self.chapter != Some(c) {
                                self.start_chapter(c);
                            }
                        }
                    }
                }
                if let Some(n) = number(attr(e, &["vnumber", "number", "n"]).or(id)) {
                    self.start_verse(n, !empty);
                }
            }
            "note" | "title" | "caption" | "rf" | "fn" | "xref" | "reference"
                if !empty && (self.verse.is_some() || lower != "title") =>
            {
                self.skip_depth = Some(self.depth);
            }
            _ => {}
        }
    }

    fn close(&mut self, tag: &str) {
        if let Some(skip) = self.skip_depth {
            if skip == self.depth {
                self.skip_depth = None;
            }
            return;
        }
        let lower = tag.to_ascii_lowercase();
        if matches!(lower.as_str(), "rights" | "copyright") {
            self.in_copyright = false;
        }
        if self.verse_depth == Some(self.depth) {
            self.finish_verse();
        }
    }

    fn text(&mut self, text: &str) {
        if self.skip_depth.is_some() {
            return;
        }
        if self.in_copyright {
            self.copyright
                .get_or_insert_with(String::new)
                .push_str(text);
        }
        if let Some((_, verse)) = &mut self.verse {
            verse.push_str(text);
        }
    }
}

/// Parse an XML Bible. `fallback_name` names it when the file carries no title.
pub fn parse_xml_bible(xml: &str, fallback_name: &str) -> Result<Bible> {
    let mut reader = Reader::from_str(xml);
    let mut parser = Parser::default();
    loop {
        match reader
            .read_event()
            .context("Could not read the XML Bible")?
        {
            Event::Start(e) => {
                parser.depth += 1;
                parser.open(&e, false);
            }
            Event::Empty(e) => {
                parser.depth += 1;
                parser.open(&e, true);
                parser.depth -= 1;
            }
            Event::End(e) => {
                let tag = e.local_name().as_ref().to_owned();
                parser.close(&tag);
                parser.depth = parser.depth.saturating_sub(1);
            }
            Event::Text(t) => parser.text(&t),
            Event::CData(t) => parser.text(&t),
            Event::GeneralRef(r) => {
                if let Some(c) = r.resolve_char_ref()? {
                    parser.text(c.encode_utf8(&mut [0; 4]));
                } else if let Some(value) = quick_xml::escape::resolve_xml_entity(r.as_ref()) {
                    parser.text(value);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    parser.finish_verse();
    parser
        .books
        .retain(|b| b.chapters.iter().any(|c| !c.verses.is_empty()));
    for book in &mut parser.books {
        book.chapters.retain(|c| !c.verses.is_empty());
    }
    if parser.books.is_empty() {
        bail!("No books, chapters or verses were found. Supported XML Bibles: Zefania, OSIS, OpenSong and Beblia.");
    }
    let name = parser.name.unwrap_or_else(|| fallback_name.to_owned());
    let copyright = parser
        .copyright
        .map(|c| c.split_whitespace().collect::<Vec<_>>().join(" "))
        .unwrap_or_default();
    Ok(Bible {
        name: name.clone(),
        metadata: BibleMetadata {
            title: name,
            copyright,
            ..Default::default()
        },
        books: parser.books,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verse(bible: &Bible, book: &str, chapter: i64, verse: i64) -> String {
        let book = bible.book_by_id(book).unwrap();
        book.chapter(chapter)
            .unwrap()
            .verses
            .iter()
            .find(|v| v.number == verse)
            .unwrap()
            .text
            .clone()
    }

    #[test]
    fn reads_zefania() {
        let xml = r#"<?xml version="1.0"?>
<XMLBIBLE biblename="Test KJV"><INFORMATION><rights>Public Domain</rights></INFORMATION>
<BIBLEBOOK bnumber="1" bname="Genesis"><CHAPTER cnumber="1">
<VERS vnumber="1">In the beginning God created the heaven and the earth.</VERS>
<VERS vnumber="2">And the earth was <STYLE fs="italic">without</STYLE> form<NOTE>a note</NOTE>.</VERS>
</CHAPTER></BIBLEBOOK>
<BIBLEBOOK bnumber="43" bname="John"><CHAPTER cnumber="3"><VERS vnumber="16">For God so loved the world &amp; more</VERS></CHAPTER></BIBLEBOOK>
</XMLBIBLE>"#;
        let bible = parse_xml_bible(xml, "x").unwrap();
        assert_eq!(bible.name, "Test KJV");
        assert_eq!(bible.metadata.copyright, "Public Domain");
        assert_eq!(
            verse(&bible, "GEN", 1, 2),
            "And the earth was without form."
        );
        assert_eq!(
            verse(&bible, "JHN", 3, 16),
            "For God so loved the world & more"
        );
        assert_eq!(bible.book_by_id("JHN").unwrap().number, 43);
    }

    #[test]
    fn reads_opensong_and_beblia() {
        let opensong = r#"<bible><b n="Psalm"><c n="23"><v n="1">The LORD is my shepherd; I shall not want.</v></c></b></bible>"#;
        let bible = parse_xml_bible(opensong, "OpenSong Test").unwrap();
        assert_eq!(bible.name, "OpenSong Test");
        assert_eq!(
            verse(&bible, "PSA", 23, 1),
            "The LORD is my shepherd; I shall not want."
        );

        let beblia = r#"<bible translation="Beblia Test"><testament name="Old"><book number="19"><chapter number="23"><verse number="1">The LORD is my shepherd.</verse></chapter></book></testament></bible>"#;
        let bible = parse_xml_bible(beblia, "x").unwrap();
        assert_eq!(bible.name, "Beblia Test");
        assert_eq!(bible.books[0].name, "Psalms");
        assert_eq!(verse(&bible, "PSA", 23, 1), "The LORD is my shepherd.");
    }

    #[test]
    fn reads_osis_containers_and_milestones() {
        let containers = r#"<osis><osisText osisIDWork="KJV"><div type="book" osisID="Gen"><chapter osisID="Gen.1"><title>The Creation</title>
<verse osisID="Gen.1.1">In the beginning God created the heaven and the earth.</verse></chapter></div></osisText></osis>"#;
        let bible = parse_xml_bible(containers, "x").unwrap();
        assert_eq!(bible.name, "KJV");
        assert_eq!(
            verse(&bible, "GEN", 1, 1),
            "In the beginning God created the heaven and the earth."
        );

        let milestones = r#"<osis><osisText><div type="book" osisID="John"><chapter sID="John.3"/>
<verse sID="John.3.16"/>For God so loved the world,<note>fn</note> that he gave<verse eID="John.3.16"/>
<verse sID="John.3.17"/>For God sent not his Son<verse eID="John.3.17"/><chapter eID="John.3"/></div></osisText></osis>"#;
        let bible = parse_xml_bible(milestones, "Fallback").unwrap();
        assert_eq!(bible.name, "Fallback");
        assert_eq!(
            verse(&bible, "JHN", 3, 16),
            "For God so loved the world, that he gave"
        );
        assert_eq!(verse(&bible, "JHN", 3, 17), "For God sent not his Son");
    }

    #[test]
    fn rejects_files_without_verses() {
        assert!(parse_xml_bible("<bible></bible>", "x").is_err());
        assert!(is_xml_bible("<?xml version=\"1.0\"?><XMLBIBLE>"));
        assert!(!is_xml_bible("<song><title>x</title></song>"));
    }
}

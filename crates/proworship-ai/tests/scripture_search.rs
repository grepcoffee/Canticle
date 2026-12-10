use proworship_ai::scripture::{detect_version, is_reference_within, MatchKind, ScriptureIndex};
use proworship_model::{Bible, BibleMetadata, Book, Chapter, Verse};
use std::time::{Duration, Instant};

fn chapter(number: i64, verse_count: i64) -> Chapter {
    Chapter {
        number,
        verses: (1..=verse_count)
            .map(|number| Verse {
                number,
                text: String::new(),
            })
            .collect(),
    }
}

fn fixture() -> ScriptureIndex {
    let mut john_3 = chapter(3, 36);
    john_3.verses[15].text =
        "For <span class='wj'>God so loved</span> the world<br />that he gave his only Son.".into();
    john_3.verses[16].text =
        "For God did not send his Son into the world to condemn the world.".into();
    let books = [
        ("Genesis", "GEN", vec![chapter(1, 31), chapter(2, 25)]),
        ("John", "JHN", vec![chapter(2, 25), john_3, chapter(4, 54)]),
        ("1 John", "1JN", vec![chapter(1, 10), chapter(2, 29)]),
        (
            "Psalms",
            "PSA",
            vec![chapter(22, 31), chapter(23, 6), chapter(46, 11)],
        ),
        ("Philemon", "PHM", vec![chapter(1, 25)]),
        ("Song of Songs", "SNG", vec![chapter(1, 17), chapter(2, 17)]),
        ("Romans", "ROM", vec![chapter(7, 25), chapter(8, 39)]),
    ];
    ScriptureIndex::build(&Bible {
        name: "Test Bible".into(),
        metadata: BibleMetadata::default(),
        books: books
            .into_iter()
            .enumerate()
            .map(|(index, (name, id, chapters))| Book {
                number: index as i64 + 1,
                name: name.into(),
                id: id.into(),
                chapters,
            })
            .collect(),
    })
}

#[test]
fn detects_references_and_preserves_bible_names_numbers_and_ids() {
    let index = fixture();
    for (transcript, reference, id, chapter, start, end, confidence) in [
        ("John three sixteen", "John 3:16", "JHN", 3, 16, 16, 98),
        (
            "John chapter three verses sixteen through eighteen",
            "John 3:16-18",
            "JHN",
            3,
            16,
            18,
            98,
        ),
        ("John 3:16—18", "John 3:16-18", "JHN", 3, 16, 18, 98),
        ("John 3:16-12", "John 3:16", "JHN", 3, 16, 16, 98),
        ("John 3.16", "John 3:16", "JHN", 3, 16, 16, 98),
        ("Johny 316", "John 3:16", "JHN", 3, 16, 16, 98),
        ("Thirst, John one four", "1 John 1:4", "1JN", 1, 4, 4, 98),
        (
            "verse sixteen of John chapter three",
            "John 3:16",
            "JHN",
            3,
            16,
            16,
            98,
        ),
        (
            "the eighth chapter of Romans",
            "Romans 8:1",
            "ROM",
            8,
            1,
            1,
            75,
        ),
        ("Genesis 1 and 2", "Genesis 1:1", "GEN", 1, 1, 1, 75),
        ("Philemon verse six", "Philemon 1:6", "PHM", 1, 6, 6, 98),
        ("Palms 4610", "Psalms 46:10", "PSA", 46, 10, 10, 98),
        ("the twenty-third psalm", "Psalms 23:1", "PSA", 23, 1, 1, 75),
        (
            "Song of Songs two seven",
            "Song of Songs 2:7",
            "SNG",
            2,
            7,
            7,
            98,
        ),
        (
            "Genesis 1:3 and then John 3:16",
            "John 3:16",
            "JHN",
            3,
            16,
            16,
            98,
        ),
        ("John 3:16 or John 99:16", "John 3:16", "JHN", 3, 16, 16, 98),
    ] {
        let found = index
            .search(transcript, None)
            .unwrap_or_else(|| panic!("{transcript}"));
        assert_eq!(found.reference, reference, "{transcript}");
        assert_eq!(found.book_id, id, "{transcript}");
        assert_eq!(
            (found.chapter, found.verse_start, found.verse_end),
            (chapter, start, end),
            "{transcript}"
        );
        assert_eq!(found.confidence, confidence, "{transcript}");
        assert_eq!(found.kind, MatchKind::Reference, "{transcript}");
    }
    assert_eq!(index.search("John 3:37", None), None);
    assert_eq!(
        index.search(&format!("John 3:16 {}", "x".repeat(121)), None),
        None
    );
}

#[test]
fn uses_live_context_for_verse_cues_and_suppresses_live_matches() {
    let index = fixture();
    for (transcript, live, expected, confidence) in [
        ("verse seventeen", "John 3:16", "John 3:17", 85),
        (
            "verses nineteen through twenty-one",
            "John 3:16-18",
            "John 3:19-21",
            85,
        ),
        ("verse twenty-two", "John 3:16", "John 3:22", 80),
        ("continuing with seventeen", "John 3:16", "John 3:17", 85),
    ] {
        let found = index
            .search(transcript, Some(live))
            .unwrap_or_else(|| panic!("{transcript}"));
        assert_eq!(found.reference, expected, "{transcript}");
        assert_eq!(found.confidence, confidence, "{transcript}");
        assert_eq!(found.kind, MatchKind::Reference, "{transcript}");
    }
    assert_eq!(index.search("verse seventeen", None), None);
    assert_eq!(index.search("John 3:16", Some("John 3:16")), None);
    assert_eq!(index.search("John 3:16", Some("John 3:15-17")), None);
    let quote = "For God so loved the world that he gave his only Son";
    let found = index.search(quote, None).unwrap();
    assert_eq!(found.reference, "John 3:16");
    assert_eq!(found.kind, MatchKind::Content);
    assert_eq!(index.search(quote, Some("John 3:16")), None);
    let next = index
        .search(
            "For God did not send his Son into the world to condemn the world",
            Some("John 3:16"),
        )
        .unwrap();
    assert_eq!(
        (next.reference.as_str(), next.kind, next.confidence),
        ("John 3:17", MatchKind::Content, 98)
    );
}

#[test]
fn sparse_bibles_use_the_actual_verse_number() {
    let index = ScriptureIndex::build(&Bible {
        name: "Excerpt".into(),
        metadata: BibleMetadata::default(),
        books: vec![Book {
            number: 43,
            name: "John".into(),
            id: "JHN".into(),
            chapters: vec![Chapter {
                number: 3,
                verses: vec![Verse {
                    number: 16,
                    text: "For God so loved the world.".into(),
                }],
            }],
        }],
    });
    assert_eq!(index.search("John 3:16", None).unwrap().verse_start, 16);
    assert_eq!(
        index.search("John chapter three", None).unwrap().reference,
        "John 3:16"
    );
    assert_eq!(index.search("John 3:1", None), None);
}

#[test]
fn detects_translation_names_abbreviations_and_fuzzy_names() {
    let bibles = [
        ("kjv".into(), "King James Version".into(), "KJV".into()),
        (
            "nkjv".into(),
            "New King James Version".into(),
            "NKJV".into(),
        ),
        (
            "esv-2016".into(),
            "English Standard Version (2016)".into(),
            "ESV".into(),
        ),
        (
            "nasb1995".into(),
            "New American Standard Bible".into(),
            "NASB 95".into(),
        ),
        (
            "test-id".into(),
            "Test Bible (Special Edition)".into(),
            "TST".into(),
        ),
    ];
    for (transcript, id) in [
        ("let's read in the ESV", Some("esv-2016")),
        ("read from the New King James", Some("nkjv")),
        ("open kingjamesversion", Some("kjv")),
        ("English Standerd Version", Some("esv-2016")),
        ("NASB 95 please", Some("nasb1995")),
        ("in the Special Edition", Some("test-id")),
        ("this is the TST", Some("test-id")),
        ("this is the TSTing line", None),
        ("what does the chapter say?", None),
    ] {
        assert_eq!(
            detect_version(transcript, &bibles).as_deref(),
            id,
            "{transcript}"
        );
    }
}

#[test]
fn checks_containment_in_contract_argument_order() {
    for (inner, outer, expected) in [
        ("Matthew 7:1-2", "Matthew 7:1-6", true),
        ("Matthew 7:1-8", "Matthew 7:1-6", false),
        (" John 3:16 ", "john 3:14-18", true),
        ("John 3:16-18", "John 3:16", false),
        ("1 John 3:16", "John 3:14-18", false),
        ("John 4:16", "John 3:14-18", false),
        ("John 3:0", "John 3:14-18", false),
        ("John 3:16-15", "John 3:14-18", false),
        ("John 3", "John 3:14-18", false),
    ] {
        assert_eq!(
            is_reference_within(inner, outer),
            expected,
            "{inner} / {outer}"
        );
    }
}

#[test]
fn builds_and_searches_a_full_bible_in_under_a_second() {
    const VERSE_COUNT: i64 = 31_102;
    let filler = [
        "The people gathered in the city to hear the words that had been spoken to them before the evening.",
        "They walked together to the mountains and waited for the sun to set over the waters and the fields.",
        "The king sent his servants to the houses in the valley so they might find bread for the travelers.",
    ];
    let mut books: Vec<Book> = Vec::new();
    for start in (0..VERSE_COUNT).step_by(25) {
        let book_number = start / 475 + 1;
        if books.last().map(|book| book.number) != Some(book_number) {
            books.push(Book {
                number: book_number,
                name: format!("Synthetic Book {book_number}"),
                id: format!("S{book_number}"),
                chapters: Vec::new(),
            });
        }
        books.last_mut().unwrap().chapters.push(Chapter {
            number: start % 475 / 25 + 1,
            verses: (start..(start + 25).min(VERSE_COUNT))
                .map(|index| Verse {
                    number: index % 25 + 1,
                    text: if index == VERSE_COUNT - 1 {
                        "The wilderness shall rejoice and blossom like the crocus".into()
                    } else {
                        format!(
                            "{} TOKEN{}",
                            filler[index as usize % filler.len()],
                            index % 8_000
                        )
                    },
                })
                .collect(),
        });
    }
    let final_book = books.last().unwrap();
    let final_chapter = final_book.chapters.last().unwrap();
    let expected = format!(
        "{} {}:{}",
        final_book.name,
        final_chapter.number,
        final_chapter.verses.last().unwrap().number
    );
    let bible = Bible {
        name: "Full test Bible".into(),
        metadata: BibleMetadata::default(),
        books,
    };

    let start = Instant::now();
    let index = ScriptureIndex::build(&bible);
    let build = start.elapsed();
    let found = index
        .search(
            "The wilderness shall rejoice and blossom like the crocus",
            None,
        )
        .unwrap();
    let elapsed = start.elapsed();
    assert_eq!(
        (found.reference, found.kind),
        (expected, MatchKind::Content)
    );
    eprintln!("31,102 verses: build {build:?}, build and search {elapsed:?}");
    assert!(
        elapsed < Duration::from_millis(800),
        "build and search took {elapsed:?}"
    );
}

/// Real sermon phrasings that upstream FreeShow misses: words before the book name
/// were glued onto it ("openjohn 3:16"), and English "to" was read as Norwegian 2
/// ("turn to John" -> "2 John"). Norwegian "to" must still mean 2.
#[test]
fn finds_references_inside_sentences_and_keeps_to_as_a_word() {
    let index = fixture();
    for (transcript, reference) in [
        (
            "please open your bibles to John chapter three verse sixteen",
            "John 3:16",
        ),
        ("open John chapter three verse sixteen", "John 3:16"),
        (
            "turn with me to the book of John chapter three verse sixteen",
            "John 3:16",
        ),
        ("turn to Romans eight twenty eight", "Romans 8:28"),
        ("turn to John 2:1", "John 2:1"),
        ("turn to John chapter two verse five", "John 2:5"),
        ("John kapittel to vers fem", "John 2:5"),
    ] {
        let found = index
            .search(transcript, None)
            .unwrap_or_else(|| panic!("no match for {transcript:?}"));
        assert_eq!(found.reference, reference, "{transcript:?}");
    }
}

use super::*;
use proworship_model::{BibleMetadata, Book, Chapter, Verse};

#[test]
fn normalizes_english_numbers() {
    for (input, expected) in [
        ("John three sixteen", "john 3 16"),
        ("twenty five", "25"),
        ("one hundred and nineteen", "119"),
        ("verse 1 through 6", "verse 1-6"),
    ] {
        assert_eq!(normalize_numbers(input), expected, "{input}");
    }
}

#[test]
fn normalizes_french_numbers() {
    for (input, expected) in [
        ("Jean trois seize", "jean 3 16"),
        (
            "Jean chapitre trois verset seize",
            "jean chapitre 3 verset 16",
        ),
        ("vingt-trois", "23"),
        ("vingt et un", "21"),
        ("soixante-seize", "76"),
        ("quatre-vingt-dix-neuf", "99"),
        ("deux cent seize", "216"),
        ("verset 1 à 6", "verset 1-6"),
        ("premier", "1"),
    ] {
        assert_eq!(normalize_numbers(input), expected, "{input}");
    }
}

#[test]
fn normalizes_spanish_numbers() {
    for (input, expected) in [
        ("Juan tres dieciséis", "juan 3 16"),
        (
            "Juan capítulo tres versículo dieciséis",
            "juan capítulo 3 versículo 16",
        ),
        ("treinta y cinco", "35"),
        ("veinticinco", "25"),
        ("ciento dieciséis", "116"),
        ("versículo 1 hasta 6", "versículo 1-6"),
    ] {
        assert_eq!(normalize_numbers(input), expected, "{input}");
    }
}

#[test]
fn normalizes_german_numbers() {
    for (input, expected) in [
        ("Johannes drei sechzehn", "johannes 3 16"),
        (
            "Johannes Kapitel drei Vers sechzehn",
            "johannes kapitel 3 vers 16",
        ),
        ("einundzwanzig", "21"),
        ("dreiunddreißig", "33"),
        ("zweihundert sechzehn", "216"),
        ("Vers 1 bis 6", "vers 1-6"),
    ] {
        assert_eq!(normalize_numbers(input), expected, "{input}");
    }
}

#[test]
fn normalizes_portuguese_numbers() {
    for (input, expected) in [
        ("João três dezesseis", "joão 3 16"),
        ("trinta e cinco", "35"),
        ("cem", "100"),
    ] {
        assert_eq!(normalize_numbers(input), expected, "{input}");
    }
}

#[test]
fn normalizes_italian_numbers() {
    for (input, expected) in [
        ("Giovanni tre sedici", "giovanni 3 16"),
        ("trenta e sei", "36"),
        ("ventuno", "21"),
    ] {
        assert_eq!(normalize_numbers(input), expected, "{input}");
    }
}

#[test]
fn normalizes_dutch_numbers() {
    for (input, expected) in [
        ("Johannes drie zestien", "johannes 3 16"),
        ("eenentwintig", "21"),
        ("vijfentwintig", "25"),
    ] {
        assert_eq!(normalize_numbers(input), expected, "{input}");
    }
}

#[test]
fn normalizes_norwegian_numbers() {
    for (input, expected) in [
        ("Johannes tre seksten", "johannes 3 16"),
        (
            "Johannes kapittel tre vers seksten",
            "johannes kapittel 3 vers 16",
        ),
        ("tjuefem", "25"),
        ("femogtjue", "25"),
        ("to hundre og seksten", "216"),
        ("vers 1 til 6", "vers 1-6"),
        ("første", "1"),
    ] {
        assert_eq!(normalize_numbers(input), expected, "{input}");
    }
}

fn reference_fixture() -> ScriptureIndex {
    let books: &[(&str, &[(i64, i64)])] = &[
        ("Jean", &[(3, 36), (4, 54)]),
        ("Romains", &[(8, 39)]),
        ("Juan", &[(3, 36)]),
        ("Johannes", &[(3, 36)]),
        ("John", &[(3, 36)]),
        ("1 Jean", &[(1, 10)]),
        ("1 Johannes", &[(1, 10)]),
    ];
    let bible = Bible {
        name: "Multilingual fixture".into(),
        metadata: BibleMetadata::default(),
        books: books
            .iter()
            .enumerate()
            .map(|(index, (name, chapters))| Book {
                number: index as i64 + 1,
                name: (*name).into(),
                id: format!("BOOK{index}"),
                chapters: chapters
                    .iter()
                    .map(|&(number, count)| Chapter {
                        number,
                        verses: (1..=count)
                            .map(|number| Verse {
                                number,
                                text: String::new(),
                            })
                            .collect(),
                    })
                    .collect(),
            })
            .collect(),
    };
    ScriptureIndex::build(&bible)
}

#[test]
fn highlights_original_spoken_and_written_references() {
    let index = reference_fixture();
    let text = "Écoutez John three sixteen, Jean 4:54, and premier, Jean 1:4–6.";
    let spans = index.reference_spans(text);
    assert_eq!(
        spans
            .iter()
            .map(|span| &text[span.clone()])
            .collect::<Vec<_>>(),
        ["John three sixteen", "Jean 4:54", "premier, Jean 1:4–6",]
    );
}

#[test]
fn spans_skip_prose_and_invalid_written_references() {
    let index = reference_fixture();
    assert!(index
        .reference_spans("John spoke. John 3:999. John 99:1.")
        .is_empty());
    let text = "Turn to John 3:16 and read John 3:17";
    let spans = index.reference_spans(text);
    assert_eq!(
        spans
            .iter()
            .map(|span| &text[span.clone()])
            .collect::<Vec<_>>(),
        ["John 3:16", "John 3:17",]
    );
}

#[test]
fn normalizes_spoken_french_references() {
    let index = reference_fixture();

    let normalized_numbers = normalize_numbers("Jean chapitre trois verset seize");

    assert_eq!(normalized_numbers, "jean chapitre 3 verset 16");

    assert_eq!(
        normalize_references(&normalized_numbers, &index),
        "jean 3:16"
    );

    assert_eq!(
        normalize_references("Jean 3 verset 16", &index),
        "Jean 3:16"
    );

    assert_eq!(normalize_references("Jean 3 et 16", &index), "Jean 3:16");

    assert_eq!(
        normalize_references("verset 16 de Jean chapitre 3", &index),
        "Jean 3:16"
    );

    assert_eq!(normalize_references("Jean 3 16", &index), "Jean 3:16");

    let normalized_ordinal = normalize_numbers("le huitième chapitre de Romains");

    assert_eq!(
        normalize_references(&normalized_ordinal, &index),
        "romains 8"
    );

    assert_eq!(
        normalize_references("premier, Jean 1:4", &index),
        "1 Jean 1:4"
    );
}

#[test]
fn normalizes_spoken_spanish_references() {
    let index = reference_fixture();

    let normalized_numbers = normalize_numbers("Juan capítulo tres versículo dieciséis");

    assert_eq!(normalized_numbers, "juan capítulo 3 versículo 16");

    assert_eq!(
        normalize_references(&normalized_numbers, &index),
        "juan 3:16"
    );

    assert_eq!(
        normalize_references("versículo 16 de Juan capítulo 3", &index),
        "Juan 3:16"
    );
}

#[test]
fn normalizes_spoken_german_references() {
    let index = reference_fixture();

    let normalized_numbers = normalize_numbers("Johannes Kapitel drei Vers sechzehn");

    assert_eq!(normalized_numbers, "johannes kapitel 3 vers 16");

    assert_eq!(
        normalize_references(&normalized_numbers, &index),
        "johannes 3:16"
    );
}

#[test]
fn normalizes_spoken_english_references() {
    let index = reference_fixture();

    let normalized_numbers = normalize_numbers("John chapter three verse sixteen");

    assert_eq!(normalized_numbers, "john chapter 3 verse 16");

    assert_eq!(
        normalize_references(&normalized_numbers, &index),
        "john 3:16"
    );
}

#[test]
fn normalizes_spoken_norwegian_references() {
    let index = reference_fixture();

    let normalized_numbers = normalize_numbers("Johannes kapittel tre vers seksten");

    assert_eq!(normalized_numbers, "johannes kapittel 3 vers 16");

    assert_eq!(
        normalize_references(&normalized_numbers, &index),
        "johannes 3:16"
    );

    assert_eq!(
        normalize_references("vers 16 av Johannes kapittel 3", &index),
        "Johannes 3:16"
    );

    assert_eq!(
        normalize_references("Johannes 3 og 16", &index),
        "Johannes 3:16"
    );

    assert_eq!(
        normalize_references("Første Johannes 1:4", &index),
        "1 Johannes 1:4"
    );
}

fn content_fixture() -> ScriptureIndex {
    let mut books: Vec<Book> = Vec::new();
    for (name, id, chapter, verse, text) in [
        ("Matthew", "MAT", 23, 33, "You serpents, you brood of vipers, how are you to escape being sentenced to hell?"),
        ("Genesis", "GEN", 1, 1, "In the beginning, God created the heavens and the earth."),
        ("John", "JHN", 1, 1, "In the beginning was the Word, and the Word was with God, and the Word was God."),
        ("John", "JHN", 3, 16, "For God so loved the world, that he gave his only Son, that whoever believes in him should not perish but have eternal life."),
        ("Psalms", "PSA", 23, 1, "The Lord is my shepherd; I shall not want."),
    ] {
        let entry = Chapter { number: chapter, verses: vec![Verse { number: verse, text: text.into() }] };
        if let Some(book) = books.iter_mut().find(|book| book.id == id) {
            book.chapters.push(entry);
        } else {
            books.push(Book { number: books.len() as i64 + 1, name: name.into(), id: id.into(), chapters: vec![entry] });
        }
    }
    let mut index = ScriptureIndex::build(&Bible {
        name: "Content fixture".into(),
        metadata: BibleMetadata::default(),
        books,
    });

    // The original test uses just five verses but supplies document frequencies
    // from a corpus of 31,102 verses so common words receive realistic weights.
    let doc_freqs = HashMap::from([
        ("the", 25000),
        ("and", 24000),
        ("of", 20000),
        ("to", 15000),
        ("in", 14000),
        ("you", 6000),
        ("for", 9000),
        ("god", 4000),
        ("lord", 6500),
        ("is", 6500),
        ("my", 4000),
        ("are", 2500),
        ("so", 2500),
        ("how", 500),
        ("beginning", 100),
        ("created", 40),
        ("heavens", 150),
        ("earth", 900),
        ("loved", 120),
        ("world", 200),
        ("shepherd", 45),
        ("serpents", 15),
        ("brood", 10),
        ("vipers", 10),
        ("escape", 50),
        ("being", 200),
        ("sentenced", 5),
        ("hell", 30),
    ]);
    let total_verses = 31_102.0_f64;
    index.oov_idf = ((total_verses + 1.0).ln() * 0.5).min(5.0);
    for (word, &id) in &index.vocabulary {
        let doc_freq = doc_freqs.get(word.as_str()).copied().unwrap_or(50);
        index.words[id].idf = ((total_verses + 1.0) / (f64::from(doc_freq) + 1.0)).ln() as f32;
    }
    index
}

#[test]
fn ignores_non_scripture_announcements() {
    let index = content_fixture();
    for transcript in [
        "Please take your seats before we begin",
        "We are going to start in a minute",
    ] {
        assert_eq!(
            index.find_content(transcript, transcript, None),
            None,
            "{transcript}"
        );
    }
}

#[test]
fn matches_short_and_distinctive_quotes_with_upstream_confidence() {
    let index = content_fixture();
    for (transcript, reference) in [
        ("In the beginning God", "Genesis 1:1"),
        (
            "In the beginning God created the heavens and the earth",
            "Genesis 1:1",
        ),
        ("For God so loved the world", "John 3:16"),
        ("The Lord is my shepherd", "Psalms 23:1"),
    ] {
        let found = index
            .find_content(transcript, transcript, None)
            .unwrap_or_else(|| panic!("{transcript}"));
        assert_eq!(found.reference, reference, "{transcript}");
        assert_eq!(found.confidence, 98, "{transcript}");
        assert_eq!(found.kind, MatchKind::Content, "{transcript}");
    }
}

#[test]
fn mixed_speech_uses_upstream_scores_and_thresholds() {
    let index = content_fixture();
    for (text, reference, confidence) in [
        (
            "At the very start in the beginning God created",
            "Genesis 1:1",
            94,
        ),
        ("the word was with god we are in his house", "John 1:1", 97),
    ] {
        let found = index.find_content(text, text, None).unwrap();
        assert_eq!(
            (found.reference.as_str(), found.confidence),
            (reference, confidence)
        );
    }
    let text = "Now let us read together for god so loved the world";
    assert_eq!(index.find_content(text, text, None), None);
}

#[test]
fn tokenizes_unicode_text_like_freeshow() {
    let mut buffer = String::new();
    let words: Vec<_> = content::tokenize(
        "À l’Éternel — LOUANGE! 𐐀 Jo\u{0085}ão\u{FEFF}789",
        &mut buffer,
    )
    .collect();
    assert_eq!(words, ["éternel", "louange", "𐐨", "joão", "789"]);
}

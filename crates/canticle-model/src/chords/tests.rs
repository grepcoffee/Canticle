use super::*;
use crate::TextRun;

fn run(value: &str) -> TextRun {
    TextRun {
        value: value.into(),
        style: String::new(),
        custom_type: None,
        source_dynamic_key: None,
    }
}

fn line(text: &str, chords: &[(i64, &str)]) -> Line {
    Line {
        align: String::new(),
        text: vec![run(text)],
        chords: (!chords.is_empty()).then(|| {
            chords
                .iter()
                .enumerate()
                .map(|(i, (pos, key))| Chords {
                    id: format!("c{i}"),
                    pos: *pos,
                    key: (*key).into(),
                })
                .collect()
        }),
    }
}

#[test]
fn parses_common_chord_symbols() {
    for symbol in [
        "G", "Am", "D/F#", "Bb", "F#m7b5", "Csus4", "Dsus", "Gadd9", "Cmaj7", "Ebmaj7/G", "C#dim7",
        "Aaug", "E7(b9)", "Bm7/A", "G5", "Am/G", "C(add9)", "Dm-7", "C°", "Bø7", "A♭", "F♯m",
    ] {
        assert!(parse_chord(symbol).is_some(), "{symbol}");
    }
    for word in [
        "Chorus", "Bridge", "Verse", "Amen", "x2", "Ending", "Coda", "", "G D", "H", "G/X",
    ] {
        assert!(parse_chord(word).is_none(), "{word}");
    }
    let chord = parse_chord("F#m7/C#").unwrap();
    assert_eq!(chord.root.pitch, 6);
    assert_eq!(chord.quality, "m7");
    assert_eq!(chord.bass.as_ref().unwrap().pitch, 1);
    assert!(chord.is_minor());
    assert!(!parse_chord("Cmaj7").unwrap().is_minor());
    assert!(is_chord_symbol("N.C."));
}

#[test]
fn transposes_roots_qualities_and_bass_notes() {
    assert_eq!(transpose_chord("G", 2, false), "A");
    assert_eq!(transpose_chord("D/F#", 2, false), "E/G#");
    assert_eq!(transpose_chord("D/F#", 1, true), "Eb/G");
    assert_eq!(transpose_chord("Em7", -2, false), "Dm7");
    assert_eq!(transpose_chord("Csus4", 5, true), "Fsus4");
    assert_eq!(transpose_chord("Gadd9", 3, true), "Bbadd9");
    assert_eq!(transpose_chord("Gadd9", 3, false), "A#add9");
    assert_eq!(transpose_chord("Bm7b5", 1, false), "Cm7b5");
    assert_eq!(transpose_chord("B", 1, false), "C");
    assert_eq!(transpose_chord("C", -1, true), "B");
    assert_eq!(transpose_chord("Ab/C", 12, false), "Ab/C");
    assert_eq!(transpose_chord("A♭", 2, true), "Bb");
    // Not chords, or no chord: unchanged.
    assert_eq!(transpose_chord("N.C.", 3, false), "N.C.");
    assert_eq!(transpose_chord("Chorus", 3, false), "Chorus");
}

#[test]
fn keys_pick_their_usual_spelling() {
    assert_eq!(transpose_key("G", 3, Spelling::Auto), "Bb");
    assert_eq!(transpose_key("G", -1, Spelling::Auto), "F#");
    assert_eq!(transpose_key("D", -1, Spelling::Auto), "Db");
    assert_eq!(transpose_key("Em", 4, Spelling::Auto), "G#m");
    assert_eq!(transpose_key("Em", -1, Spelling::Auto), "Ebm");
    assert_eq!(transpose_key("G", 3, Spelling::Sharps), "A#");
    assert_eq!(transpose_key("A#", 0, Spelling::Flats), "Bb");
    assert_eq!(transpose_key("G", 0, Spelling::Auto), "G");
    assert_eq!(transpose_key("Key of G", 2, Spelling::Auto), "Key of G");
    for (key, flats) in [
        ("F", true),
        ("Bb", true),
        ("Dm", true),
        ("Gm", true),
        ("G", false),
        ("C", false),
        ("Am", false),
        ("F#", false),
        ("Em", false),
    ] {
        assert_eq!(key_uses_flats(key), flats, "{key}");
    }
}

#[test]
fn chord_view_combines_transpose_capo_and_spelling() {
    let view = ChordView {
        transpose: 2,
        capo: 2,
        spelling: Spelling::Auto,
    };
    // Written in G, sung in A, played with G shapes at capo 2.
    assert_eq!(view.sounding_key(Some("G")).as_deref(), Some("A"));
    assert_eq!(view.shape_key(Some("G")).as_deref(), Some("G"));
    assert_eq!(
        view.key_label(Some("G")).as_deref(),
        Some("Key: A (Capo 2, play G)")
    );
    let shown = view.apply(&line("Amazing grace", &[(0, "G"), (8, "C")]), Some("G"));
    assert_eq!(shown.chords.unwrap()[1].key, "C");

    let up = ChordView {
        transpose: 3,
        ..Default::default()
    };
    assert!(up.uses_flats(Some("G")));
    let shown = up.apply(&line("Grace", &[(0, "D/F#")]), Some("G"));
    assert_eq!(shown.chords.unwrap()[0].key, "F/A");
    assert_eq!(up.key_label(Some("G")).as_deref(), Some("Key: Bb"));
    assert_eq!(up.key_label(None), None);
    let sharps = ChordView {
        spelling: Spelling::Sharps,
        ..up
    };
    assert!(!sharps.uses_flats(Some("G")));
}

#[test]
fn inline_chordpro_round_trips_and_keeps_section_labels() {
    let (lyric, chords) = parse_inline("A[G]mazing [C]grace, how [D/F#]sweet [Chorus]");
    assert_eq!(lyric, "Amazing grace, how sweet [Chorus]");
    assert_eq!(
        chords,
        [
            (1, "G".to_owned()),
            (8, "C".to_owned()),
            (19, "D/F#".to_owned())
        ]
    );
    let built = line_from_chordpro("[G]Amazing [C]grace[D]", "font-size:80px;");
    assert_eq!(built.text[0].value, "Amazing grace");
    assert_eq!(built.text[0].style, "font-size:80px;");
    assert_eq!(line_to_chordpro(&built), "[G]Amazing [C]grace[D]");
    assert_eq!(line_from_chordpro("No chords", "").chords, None);
    assert_eq!(strip_inline_chords("[G]Holy, [C]holy"), "Holy, holy");
    assert_eq!(strip_inline_chords("[Repeat] Holy"), "[Repeat] Holy");
    assert!(matches!(strip_inline_chords("Holy"), Cow::Borrowed(_)));
    assert_eq!(parse_inline("unclosed [G").0, "unclosed [G");
}

#[test]
fn extracting_inline_chords_spans_runs_and_keeps_existing_chords_in_place() {
    let mut edited = Line {
        align: String::new(),
        text: vec![run("Holy, [D]holy, "), run("[G]holy")],
        chords: Some(vec![Chords {
            id: "old".into(),
            pos: 0,
            key: "G".into(),
        }]),
    };
    assert!(extract_inline_chords(&mut edited));
    assert_eq!(line_text(&edited), "Holy, holy, holy");
    let chords = edited.chords.unwrap();
    let placed: Vec<_> = chords.iter().map(|c| (c.pos, c.key.as_str())).collect();
    assert_eq!(placed, [(0, "G"), (6, "D"), (12, "G")]);

    // A chord written after an inline one keeps its syllable.
    let mut mixed = line("[C]Holy holy", &[(8, "F")]);
    extract_inline_chords(&mut mixed);
    let chords = mixed.chords.unwrap();
    assert_eq!(chords.iter().find(|c| c.key == "F").unwrap().pos, 5);

    let mut plain = line("Holy [Chorus]", &[]);
    assert!(!extract_inline_chords(&mut plain));
    assert_eq!(plain.chords, None);
}

#[test]
fn chords_sit_over_their_syllables() {
    let laid = chords_over_lyric(&line(
        "Amazing grace, how sweet the sound",
        &[(0, "G"), (8, "G7"), (15, "C"), (25, "G")],
    ));
    assert_eq!(laid.chords.as_deref(), Some("G       G7     C         G"));
    assert_eq!(laid.lyric, "Amazing grace, how sweet the sound");

    // Crowded chords stretch the lyric: a dash inside a word, spaces between words.
    let crowded = chords_over_lyric(&line(
        "Holy holy",
        &[(0, "Gmaj7/B"), (2, "C"), (4, "Dsus4"), (5, "D")],
    ));
    assert_eq!(crowded.chords.as_deref(), Some("Gmaj7/B C Dsus4 D"));
    assert_eq!(crowded.lyric, "Ho------ly      holy");

    // Chords past the end of the lyric land after it.
    let tail = chords_over_lyric(&line("Amen", &[(4, "G"), (40, "C")]));
    assert_eq!(tail.chords.as_deref(), Some("    G C"));
    assert_eq!(tail.lyric, "Amen");

    let none = chords_over_lyric(&line("Just words  ", &[]));
    assert_eq!(none.chords, None);
    assert_eq!(none.lyric, "Just words");
    assert_eq!(
        chord_chart_text([&line("Grace", &[(0, "G")]), &line("Amen", &[])]),
        "G\nGrace\nAmen"
    );
}

#[test]
fn six_nine_and_lowercase_roots() {
    let six_nine = parse_chord("C6/9").unwrap();
    assert_eq!(six_nine.quality, "6/9");
    assert!(six_nine.bass.is_none());
    assert_eq!(parse_chord("C6/9/E").unwrap().bass.unwrap().pitch, 4);
    assert_eq!(transpose_chord("C6/9", 2, false), "D6/9");
    // Lowercase roots only where the text is known to be a chord.
    assert!(parse_chord("am").is_none());
    assert!(!is_chord_symbol("a"));
    let am = parse_chord_relaxed("am").unwrap();
    assert_eq!((am.root.name.as_str(), am.root.pitch), ("A", 9));
    assert!(am.is_minor());
    assert_eq!(transpose_chord("am", 2, false), "Bm");
    assert_eq!(transpose_chord("g/b", 2, false), "A/C#");
}

#[test]
fn chordpro_brackets_are_always_chords() {
    let (lyric, chords) = parse_chordpro_inline("[G]Amazing [C6/9]grace [*Riff] how [am]sweet");
    assert_eq!(lyric, "Amazing grace how sweet");
    assert_eq!(
        chords,
        [
            (0, "G".to_owned()),
            (8, "C6/9".to_owned()),
            (18, "am".to_owned())
        ]
    );
    let (lyric, chords) = parse_chordpro_inline("[Chorus]Lord [H7]have [] mercy [");
    assert_eq!(lyric, "Lord have mercy [");
    assert_eq!(chords[0].1, "Chorus");
    // Names we can't read stay as written when transposed.
    assert_eq!(transpose_chord("H7", 3, false), "H7");
}

#[test]
fn forced_spelling_respells_without_transposing() {
    let line = line("Holy", &[(0, "A#"), (2, "Gb/Bb")]);
    let view = ChordView {
        spelling: Spelling::Flats,
        ..Default::default()
    };
    let shown = view.apply(&line, Some("C"));
    let keys: Vec<_> = shown.chords.unwrap().into_iter().map(|c| c.key).collect();
    assert_eq!(keys, ["Bb", "Gb/Bb"]);
    let sharps = ChordView {
        spelling: Spelling::Sharps,
        ..Default::default()
    };
    let keys: Vec<_> = sharps
        .apply(&line, Some("C"))
        .chords
        .unwrap()
        .into_iter()
        .map(|c| c.key)
        .collect();
    assert_eq!(keys, ["A#", "F#/A#"]);
    // Auto at 0 leaves chords exactly as written.
    let auto = ChordView::default().apply(&line, Some("C"));
    assert_eq!(auto.chords.unwrap()[1].key, "Gb/Bb");
}

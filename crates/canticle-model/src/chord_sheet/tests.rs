use super::*;
use crate::chords::{line_from_chordpro, Spelling};
use serde_json::json;

fn slide(group: &str, lines: &[&str]) -> serde_json::Value {
    let lines: Vec<_> = lines
        .iter()
        .map(|text| serde_json::to_value(line_from_chordpro(text, "")).unwrap())
        .collect();
    json!({"group": group, "color": null, "notes": "", "items": [{"type": "text", "style": "", "lines": lines}]})
}

/// Amazing Grace (public domain) arranged V1, V1b, C, V2, C.
fn amazing_grace() -> Show {
    serde_json::from_value(json!({
        "name": "Amazing Grace",
        "settings": {"activeLayout": "main", "template": null}, "timestamps": {"created": 0, "modified": null, "used": null},
        "meta": {"title": "Amazing Grace", "artist": "John Newton", "key": "G", "CCLI": "22025", "copyright": "Public Domain"},
        "slides": {
            "v1a": slide("Verse 1", &["A[G]mazing [G7]grace, how [C]sweet the [G]sound", "That [G]saved a wretch like [D]me"]),
            "v1b": slide("Verse 1", &["I [G]once was lost, but [C]now am [G]found", "Was [Em]blind, but [D]now I [G]see"]),
            "c": slide("Chorus", &["My [C]chains are [G]gone"]),
            "v2": slide("Verse 2", &["'Twas [G]grace that taught my [C]heart to [G]fear"]),
            "notes": {"group": "Notes", "color": null, "notes": "", "items": []}
        },
        "layouts": {"main": {"name": "Default", "notes": "", "slides": [
            {"id": "v1a"}, {"id": "v1b"}, {"id": "c"}, {"id": "notes"}, {"id": "v2"}, {"id": "c"}, {"id": "v2", "disabled": true}
        ]}}
    }))
    .unwrap()
}

#[test]
fn chord_settings_round_trip_through_the_show() {
    let mut show = amazing_grace();
    assert_eq!(chord_view(&show), ChordView::default());
    let view = ChordView {
        transpose: -2,
        capo: 3,
        spelling: Spelling::Flats,
    };
    set_chord_view(&mut show, view);
    let json = serde_json::to_value(&show).unwrap();
    assert_eq!(json[TRANSPOSE_KEY], -2);
    assert_eq!(json[CAPO_KEY], 3);
    assert_eq!(json[SPELLING_KEY], "flats");
    let reloaded: Show = serde_json::from_value(json).unwrap();
    assert_eq!(chord_view(&reloaded), view);
    set_chord_view(&mut show, ChordView::default());
    assert!(!show.extra.contains_key(TRANSPOSE_KEY));
    assert!(!show.extra.contains_key(SPELLING_KEY));
}

#[test]
fn sheet_follows_the_arrangement_and_marks_repeats() {
    let sheet = song_sheet(&amazing_grace(), None, ChordView::default());
    let labels: Vec<_> = sheet
        .sections
        .iter()
        .map(|s| (s.label.as_str(), s.lines.len(), s.repeat))
        .collect();
    assert_eq!(
        labels,
        [
            ("Verse 1", 4, false),
            ("Chorus", 1, false),
            ("Verse 2", 1, false),
            ("Chorus", 1, true)
        ]
    );
    assert_eq!(sheet.key.as_deref(), Some("G"));
    assert_eq!(sheet.artist.as_deref(), Some("John Newton"));
}

#[test]
fn text_chart_has_labels_key_and_chords_over_lyrics() {
    let mut show = amazing_grace();
    set_chord_view(
        &mut show,
        ChordView {
            transpose: 2,
            ..Default::default()
        },
    );
    let sheet = song_sheet(&show, None, chord_view(&show));
    let text = sheet.to_text();
    let expected_start = "Amazing Grace
John Newton
Key: A

[Verse 1]
 A      A7         D         A
Amazing grace, how sweet the sound
     A                   E
That saved a wretch like me
";
    assert!(text.starts_with(expected_start), "{text}");
    assert!(text.contains("[Chorus (repeat)]\n"));
    assert!(
        text.ends_with("© Public Domain\nCCLI Song # 22025\n"),
        "{text}"
    );
}

#[test]
fn chordpro_export_applies_transposition_and_re_imports() {
    let mut show = amazing_grace();
    set_chord_view(
        &mut show,
        ChordView {
            transpose: 3,
            capo: 1,
            spelling: Spelling::Auto,
        },
    );
    let pro = song_sheet(&show, None, chord_view(&show)).to_chordpro();
    assert!(
        pro.starts_with("{title: Amazing Grace}\n{artist: John Newton}\n{key: Bb}\n{capo: 1}\n")
    );
    // Shapes are 3 up, 1 down: A shapes, spelled with sharps.
    assert!(
        pro.contains(
            "{start_of_verse: Verse 1}\nA[A]mazing [A7]grace, how [D]sweet the [A]sound\n"
        ),
        "{pro}"
    );
    assert!(pro.contains("{start_of_chorus: Chorus}\nMy [D]chains are [A]gone\n{end_of_chorus}"));
    assert!(pro.contains("{chorus: Chorus}"));
}

#[test]
fn key_falls_back_to_the_first_chord() {
    let mut show = amazing_grace();
    show.meta.key = None;
    assert_eq!(effective_key(&show).as_deref(), Some("G"));
    show.meta.key = Some("  ".into());
    assert_eq!(effective_key(&show).as_deref(), Some("G"));
    // The first chord in the arrangement, never whichever slide the map yields first.
    for _ in 0..20 {
        let mut show: Show = serde_json::from_value(json!({
            "name": "Order",
            "settings": {"activeLayout": "main", "template": null}, "timestamps": {"created": 0, "modified": null, "used": null},
            "meta": {},
            "slides": {
                "a": slide("Chorus", &["[Dm]Later"]),
                "b": slide("Bridge", &["[Eb]Later still"]),
                "z": slide("Verse 1", &["[am]First"])
            },
            "layouts": {"main": {"name": "Default", "notes": "", "slides": [{"id": "z"}, {"id": "a"}, {"id": "b"}]}}
        }))
        .unwrap();
        assert_eq!(effective_key(&show).as_deref(), Some("Am"));
        show.layouts.clear();
        assert_eq!(effective_key(&show).as_deref(), Some("Dm"));
    }
}

#[test]
fn directive_values_are_escaped() {
    assert_eq!(
        escape_directive("Grace {Live} \\ Mix"),
        "Grace \\{Live\\} \\\\ Mix"
    );
    assert_eq!(
        unescape_directive(&escape_directive("a}b{c\\d")),
        "a}b{c\\d"
    );
    let mut show = amazing_grace();
    show.meta.title = Some("Grace }{title: x}".into());
    let pro = song_sheet(&show, None, ChordView::default()).to_chordpro();
    assert!(
        pro.starts_with("{title: Grace \\}\\{title: x\\}}\n"),
        "{pro}"
    );
}

#[test]
fn print_sheet_uses_the_transliteration_with_the_main_chords() {
    let mut show = amazing_grace();
    let v1a = show.slides.get_mut("v1a").unwrap();
    let mut latin = v1a.items[0].clone();
    for line in latin.lines.iter_mut().flatten() {
        line.text[0].value = line.text[0].value.to_uppercase();
        line.chords = None;
    }
    crate::languages::set_item_language(
        &mut latin,
        "ml-Latn",
        crate::languages::LanguageRole::Transliteration,
    );
    v1a.items.push(latin);
    assert!(transliteration_song_sheet(&amazing_grace(), None, ChordView::default()).is_none());
    let sheet = transliteration_song_sheet(&show, None, ChordView::default()).unwrap();
    let first = &sheet.sections[0].lines[0];
    assert_eq!(
        chords::line_text(first),
        "AMAZING GRACE, HOW SWEET THE SOUND"
    );
    assert_eq!(first.chords.as_ref().unwrap()[0].key, "G");
    // Slides without a transliteration keep their own lines.
    assert_eq!(
        chords::line_text(&sheet.sections[0].lines[2]),
        "I once was lost, but now am found"
    );
}

#[test]
fn stage_sections_give_the_current_and_next_section() {
    let mut show = amazing_grace();
    set_chord_view(
        &mut show,
        ChordView {
            transpose: -2,
            ..Default::default()
        },
    );
    let (current, next) = stage_sections(&show, None, 1).unwrap();
    assert_eq!(current.label, "Verse 1");
    assert_eq!(current.lines.len(), 4);
    assert_eq!(current.lines[0].chords.as_ref().unwrap()[0].key, "F");
    assert_eq!(next.unwrap().label, "Chorus");
    let (last, after) = stage_sections(&show, None, 5).unwrap();
    assert_eq!(last.label, "Chorus");
    assert!(after.is_none());
    assert!(stage_sections(&show, None, 99).is_none());
}

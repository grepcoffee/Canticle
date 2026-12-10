use proworship_cloud::pco_songs::{song_to_show, song_to_show_split, SongSource};
use proworship_model::{ItemType, Line, Show, Slide};
use serde_json::json;

fn chart(source: &str, sequence: &[&str]) -> SongSource {
    SongSource {
        song_id: "42".into(),
        arrangement_id: Some("51".into()),
        title: "Example song".into(),
        chord_chart: Some(source.into()),
        sequence: sequence.iter().map(|&label| label.into()).collect(),
        ..SongSource::default()
    }
}

fn ordered_slides(show: &Show) -> Vec<&Slide> {
    show.layouts[&show.settings.active_layout]
        .slides
        .iter()
        .map(|entry| &show.slides[&entry.id])
        .collect()
}

fn lines(slide: &Slide) -> &[Line] {
    slide.items[0].lines.as_deref().unwrap()
}

fn chord_positions(line: &Line) -> Vec<(&str, i64)> {
    line.chords
        .iter()
        .flatten()
        .map(|chord| (chord.key.as_str(), chord.pos))
        .collect()
}

fn texts(slide: &Slide) -> Vec<&str> {
    lines(slide)
        .iter()
        .map(|line| line.text[0].value.as_str())
        .collect()
}

#[test]
fn aligns_chord_over_lyric_columns_and_filters_keywords() {
    let source = chart(
        "VERSE 1:\r\nCOLUMN_BREAK\r\n    G     D/F#\r\n\r\n  Amazing grace how sweet\r\nPAGE_BRAKE\r\n       (Em7)    Cadd9\r\nThat saved a wretch like me\r\nTRANSPOSE KEY +2\r\n(G D/F#) | Em7 C",
        &["Verse 1"],
    );
    let show = song_to_show(&source, "planning_center").unwrap();
    let slide = ordered_slides(&show)[0];
    assert_eq!(
        texts(slide),
        ["Amazing grace how sweet", "That saved a wretch like me"]
    );
    assert_eq!(chord_positions(&lines(slide)[0]), [("G", 0), ("D/F#", 4)]);
    assert_eq!(
        chord_positions(&lines(slide)[1]),
        [("Em7", 3), ("Cadd9", 12)]
    );
    assert_eq!(slide.items[0].item_type, Some(ItemType::Text));
    assert_eq!(
        slide.items[0].style,
        "left:50px;top:120px;width:1820px;height:840px;"
    );
}

#[test]
fn keeps_inline_chords_and_utf16_positions() {
    let source = chart(
        "[Verse 1]\n[G]You lift 🌅 [C]me up[D]\n[G] [C/E]\nI can sing",
        &[],
    );
    let show = song_to_show(&source, "songs").unwrap();
    let slide = ordered_slides(&show)[0];
    assert_eq!(texts(slide), ["You lift 🌅 me up", "", "I can sing"]);
    assert_eq!(
        chord_positions(&lines(slide)[0]),
        [("G", 0), ("C", 12), ("D", 17)]
    );
    assert_eq!(chord_positions(&lines(slide)[1]), [("G", 0), ("C/E", 1)]);
}

#[test]
fn whole_section_repeats_and_sequence_entries_share_slide_ids() {
    let source = chart(
        "[Verse 1]\nYou are good\nCHORUS 1: (x2)\nWe sing for joy\n[Instrumental]\n[G] [D]\n[Bridge]\n//\nThis is how we know\n///\n[Outro]\nWe give thanks\n(x2)",
        &["Chorus", "V1", "Instrumental", "CHORUS 1", "Bridge", "Outro"],
    );
    let show = song_to_show(&source, "songs").unwrap();
    let layout = &show.layouts[&show.settings.active_layout].slides;
    let names = ordered_slides(&show)
        .iter()
        .map(|slide| slide.group.as_deref().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        [
            "CHORUS 1", "CHORUS 1", "Verse 1", "CHORUS 1", "CHORUS 1", "Bridge", "Bridge",
            "Bridge", "Outro", "Outro"
        ]
    );
    assert_eq!(show.slides.len(), 4);
    assert_eq!(layout[0].id, layout[4].id);
    assert_eq!(layout[5].id, layout[7].id);
    assert_eq!(layout[8].id, layout[9].id);
}

#[test]
fn expands_partial_repeats_and_preserves_chords_after_a_delimiter() {
    let source = chart(
        "[Verse]\nFirst line\n//\n[G]Sing again //[D]\nLast line (x2)",
        &[],
    );
    let show = song_to_show(&source, "songs").unwrap();
    let slide = ordered_slides(&show)[0];
    assert_eq!(
        texts(slide),
        [
            "First line",
            "Sing again",
            "Sing again",
            "Last line",
            "Last line"
        ]
    );
    let lines = lines(slide);
    assert_eq!(chord_positions(&lines[1]), [("G", 0), ("D", 10)]);
    assert_eq!(chord_positions(&lines[1]), chord_positions(&lines[2]));
    assert_ne!(
        lines[1].chords.as_ref().unwrap()[0].id,
        lines[2].chords.as_ref().unwrap()[0].id
    );
}

#[test]
fn ignores_an_ambiguous_partial_label_and_preserves_exact_matches() {
    let source = chart(
        "[Chorus 1]\nFirst refrain\n[Chorus 2]\nSecond refrain\n[Pre-Chorus 1]\nWe are waiting",
        &["Chorus", "C2", "PRE CHORUS_1", "Chorus 1"],
    );
    let show = song_to_show(&source, "songs").unwrap();
    let slides = ordered_slides(&show);
    assert_eq!(
        slides
            .iter()
            .map(|slide| texts(slide)[0])
            .collect::<Vec<_>>(),
        ["Second refrain", "We are waiting", "First refrain",]
    );
}

#[test]
fn falls_back_to_html_lyrics_and_applies_metadata() {
    let source = SongSource {
        song_id: "42".into(),
        arrangement_id: Some("51".into()),
        title: "Example song".into(),
        arrangement_name: Some("Acoustic".into()),
        author: Some("Jane Example".into()),
        copyright: Some("2026 Example Music".into()),
        ccli: Some("1234".into()),
        key: Some("D".into()),
        chord_chart: Some("[Intro]\n[G] [D]".into()),
        lyrics: Some("<div><strong>We sing &amp; rejoice</strong><BR />Hear us now<br>[===]<br>Sing with me</div>".into()),
        sequence: vec!["Verse 1".into()],
    };
    let show = song_to_show(&source, "planning_center").unwrap();
    let slides = ordered_slides(&show);
    assert_eq!(texts(slides[0]), ["We sing & rejoice", "Hear us now"]);
    assert_eq!(texts(slides[1]), ["Sing with me"]);
    assert_eq!(show.name, source.title);
    assert_eq!(show.category.as_deref(), Some("planning_center"));
    assert_eq!(
        show.reference,
        Some(json!({"type":"pco", "data":{"songId":"42", "arrangementId":"51"}}))
    );
    assert_eq!(show.meta.title.as_deref(), Some("Example song"));
    assert_eq!(show.meta.author, source.author);
    assert_eq!(show.meta.publisher, source.arrangement_name);
    assert_eq!(show.meta.copyright, source.copyright);
    assert_eq!(show.meta.ccli, source.ccli);
    assert_eq!(show.meta.key, source.key);
}

#[test]
fn keeps_named_html_sections_in_sequence_and_skips_empty_headings() {
    let source = SongSource {
        lyrics: Some(
            "<p>[Verse 1]</p><p>We welcome You</p><p>[CHORUS 1]</p><p>Sing Hallelujah</p><p>[CHORUS 2]</p>".into(),
        ),
        sequence: vec!["Chorus".into(), "V1".into()],
        ..SongSource::default()
    };
    let show = song_to_show(&source, "songs").unwrap();
    let slides = ordered_slides(&show);
    assert_eq!(slides.len(), 2);
    assert_eq!(texts(slides[0]), ["Sing Hallelujah"]);
    assert_eq!(texts(slides[1]), ["We welcome You"]);
}

#[test]
fn returns_none_for_blank_or_instrumental_sources() {
    assert!(song_to_show(&SongSource::default(), "songs").is_none());
    let source = SongSource {
        lyrics: Some("<p> &nbsp;<br/>SECTION HEADING</p>".into()),
        ..chart("[Intro]\nIntro: (G D/F#) | Em7 C\n [G] [C]", &[])
    };
    assert!(song_to_show(&source, "songs").is_none());
}

#[test]
fn splits_sections_into_two_line_slides_in_play_order() {
    let source = chart(
        "VERSE 1:\nOne\nTwo\nThree\nFour\nFive\n\nCHORUS:\nSing\nPraise\n",
        &["Verse 1", "Chorus", "Chorus"],
    );
    let show = song_to_show_split(&source, "Planning Center", 2).unwrap();
    let slides = ordered_slides(&show);
    let shown: Vec<(String, Vec<&str>)> = slides
        .iter()
        .map(|slide| (slide.group.clone().unwrap(), texts(slide)))
        .collect();
    assert_eq!(
        shown,
        [
            ("VERSE 1".to_string(), vec!["One", "Two"]),
            ("VERSE 1".to_string(), vec!["Three", "Four"]),
            ("VERSE 1".to_string(), vec!["Five"]),
            ("CHORUS".to_string(), vec!["Sing", "Praise"]),
            ("CHORUS".to_string(), vec!["Sing", "Praise"]),
        ]
    );
    // The repeated chorus reuses its slide.
    assert_eq!(show.slides.len(), 4);
}

#[test]
fn plain_downloaded_lyrics_get_verse_groups() {
    let source = SongSource {
        title: "Hymn".into(),
        lyrics: Some("Line a\nLine b\nLine c\n\nLine d\nLine e".into()),
        ..SongSource::default()
    };
    let show = song_to_show_split(&source, "Planning Center", 2).unwrap();
    let groups: Vec<String> = ordered_slides(&show)
        .iter()
        .map(|s| s.group.clone().unwrap())
        .collect();
    assert_eq!(groups, ["Verse 1", "Verse 1", "Verse 2"]);
}

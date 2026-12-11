use super::*;
use crate::LayoutCursor;
use serde_json::{json, Value};

fn slide(group: &str, lines: &[&str]) -> Value {
    json!({
        "group": group, "globalGroup": group.to_lowercase(), "color": "#46789c",
        "notes": "", "settings": {},
        "items": [{
            "type": "text", "style": "left:100px;top:820px;",
            "lines": lines.iter().map(|text| json!({
                "align": "text-align:center;", "text": [{"value": text, "style": "font-size:68px;"}]
            })).collect::<Vec<_>>()
        }]
    })
}

fn song(slides: Value, order: &[&str]) -> Show {
    serde_json::from_value(json!({
        "name": "Fixture", "origin": "pco", "settings": {"activeLayout": "main"},
        "timestamps": {"created": 0}, "slides": slides,
        "layouts": {"main": {
            "name": "Main", "notes": "Arrangement notes",
            "slides": order.iter().map(|id| json!({"id": id})).collect::<Vec<_>>()
        }}
    }))
    .unwrap()
}

fn words(show: &Show, layout: &str) -> Vec<Vec<String>> {
    LayoutCursor::for_layout(show, Some(layout))
        .unwrap()
        .resolve_all(show)
        .into_iter()
        .map(|resolved| {
            lyric_item(resolved.slide)
                .unwrap()
                .1
                .iter()
                .map(|line| line.text.iter().map(|run| run.value.as_str()).collect())
                .collect()
        })
        .collect()
}

#[test]
fn repeated_sections_and_other_arrangements_keep_their_play_order() {
    let mut show = song(
        json!({
            "slide-1": slide("Verse", &["One", "Two"]),
            "slide-1-2": slide("Verse", &["Three"]),
            "slide-2": slide("Chorus", &["Four", "Five"]),
            "slide-3": slide("Bridge", &["Six"]),
        }),
        &[
            "slide-2",
            "slide-1",
            "slide-1-2",
            "slide-2",
            "slide-2",
            "slide-3",
        ],
    );
    show.layouts.get_mut("main").unwrap().slides[3].color = Some("#001177".into());
    let mut reprise = show.layouts["main"].clone();
    reprise.slides = reprise.slides[1..4].to_vec();
    show.layouts.insert("reprise".into(), reprise);
    let result = resplit_song(&show, LyricSplit::WholeSection);
    assert!(!result.custom_order);
    assert_eq!(
        words(&result.show, "main"),
        [
            vec!["Four", "Five"],
            vec!["One", "Two", "Three"],
            vec!["Four", "Five"],
            vec!["Four", "Five"],
            vec!["Six"],
        ]
    );
    assert_eq!(
        words(&result.show, "reprise"),
        [vec!["One", "Two", "Three"], vec!["Four", "Five"]]
    );
    assert_eq!(result.positions["main"], [0, 1, 1, 2, 3, 4]);
    assert_eq!(result.show.layouts["main"].notes, "Arrangement notes");
    assert_eq!(
        result.show.layouts["main"].slides[2].color.as_deref(),
        Some("#001177")
    );

    let split_again = resplit_song(&result.show, LyricSplit::Fixed(1));
    assert!(!split_again.custom_order);
    assert_eq!(split_again.show.layouts["main"].slides.len(), 10);
}

#[test]
fn autoflow_keeps_short_sections_whole_and_balances_long_sections() {
    let show = song(
        json!({
            "slide-1": slide("Verse", &["A", "B", "C", "D", "E"]),
            "slide-2": slide("Chorus", &["F", "G"]),
        }),
        &["slide-1", "slide-2"],
    );
    let fixed = resplit_song(&show, LyricSplit::Fixed(4));
    assert_eq!(
        words(&fixed.show, "main"),
        [vec!["A", "B", "C", "D"], vec!["E"], vec!["F", "G"]]
    );
    let balanced = resplit_song(&show, LyricSplit::Autoflow(4));
    assert_eq!(
        words(&balanced.show, "main"),
        [vec!["A", "B", "C"], vec!["D", "E"], vec!["F", "G"]]
    );
    for limit in 1..=8 {
        let output = resplit_song(&show, LyricSplit::from_limit(limit, true));
        assert!(words(&output.show, "main")
            .iter()
            .all(|slide| slide.len() <= limit));
    }
}

#[test]
fn keeps_empty_lyric_lines_chords_and_all_notes_and_uses_first_slide_styles() {
    let mut first = slide("Verse", &["One", ""]);
    first["notes"] = json!("First cue");
    first["items"][0]["align"] = json!("align-items:flex-end;");
    first["items"][0]["lines"][0]["text"] = json!([
        {"value": "O", "style": "color:#fff;"},
        {"value": "ne", "style": "font-weight:bold;"}
    ]);
    let mut second = slide("Verse", &["Two\r\n\nThree"]);
    second["notes"] = json!("Second cue");
    second["items"][0]["style"] = json!("left:180px;");
    second["items"][0]["lines"][0]["chords"] = json!([{"id": "g", "pos": 0, "key": "G"}]);
    let show = song(
        json!({"slide-1": first, "slide-1-2": second}),
        &["slide-1", "slide-1-2"],
    );

    let output = resplit_song(&show, LyricSplit::Fixed(2));
    assert_eq!(
        words(&output.show, "main"),
        [vec!["One", ""], vec!["Two", ""], vec!["Three"]]
    );
    let cursor = LayoutCursor::new(&output.show).unwrap();
    let slides = cursor.resolve_all(&output.show);
    assert_eq!(
        slides
            .iter()
            .map(|r| r.slide.notes.as_str())
            .collect::<Vec<_>>(),
        ["First cue", "Second cue", ""]
    );
    let original = &show.slides["slide-1"].items[0];
    for r in slides {
        let item = &r.slide.items[0];
        assert_eq!(r.slide.color.as_deref(), Some("#46789c"));
        assert_eq!(r.slide.group.as_deref(), Some("Verse"));
        assert_eq!(r.slide.global_group.as_deref(), Some("verse"));
        assert_eq!(item.style, original.style);
        assert_eq!(item.align, original.align);
        assert_eq!(item.lines.as_ref().unwrap()[0].text[0].style, "color:#fff;");
    }
    let first = &output.show.slides["slide-1"].items[0]
        .lines
        .as_ref()
        .unwrap()[0];
    assert_eq!(first.text[1].style, "font-weight:bold;");
    let second = &output.show.slides["slide-1-2"].items[0]
        .lines
        .as_ref()
        .unwrap()[0];
    assert_eq!(second.chords.as_ref().unwrap()[0].key, "G");

    let whole = resplit_song(&show, LyricSplit::WholeSection);
    assert_eq!(whole.show.slides["slide-1"].notes, "First cue\nSecond cue");
}

#[test]
fn warns_when_parts_are_reordered_omitted_or_interleaved() {
    for order in [
        vec!["slide-1-2", "slide-1", "slide-1-3", "slide-2"],
        vec!["slide-1", "slide-1-3", "slide-2"],
        vec!["slide-1-2", "slide-2", "slide-1", "slide-1-3"],
    ] {
        let show = song(
            json!({
                "slide-1": slide("Verse", &["First"]),
                "slide-1-2": slide("Verse", &["Second"]),
                "slide-1-3": slide("Verse", &["Third"]),
                "slide-2": slide("Chorus", &["Other"]),
            }),
            &order,
        );
        let result = resplit_song(&show, LyricSplit::WholeSection);
        assert!(result.custom_order, "{order:?}");
        assert_eq!(
            words(&result.show, "main"),
            [vec!["First", "Second", "Third"], vec!["Other"]]
        );
    }
}

#[test]
fn explicit_children_keep_canonical_order_and_legacy_opensong_children_are_implicit() {
    let mut parent = slide("Verse", &["Parent"]);
    parent["children"] = json!(["os-2", "os-1"]);
    let child = |text| {
        let mut value = slide("Unused", &[text]);
        value["group"] = Value::Null;
        value["globalGroup"] = Value::Null;
        value
    };
    let mut show = song(
        json!({
            "os-0": parent, "os-1": child("Last"), "os-2": child("Middle"),
        }),
        &["os-0", "os-0"],
    );
    show.origin = Some("opensong".into());
    let result = resplit_song(&show, LyricSplit::WholeSection);
    assert!(!result.custom_order);
    assert_eq!(
        words(&result.show, "main"),
        [
            vec!["Parent", "Middle", "Last"],
            vec!["Parent", "Middle", "Last"]
        ]
    );
}

#[test]
fn distinct_secondary_items_survive_a_reflow() {
    let mut first = slide("Verse", &["One", "Two"]);
    first["items"]
        .as_array_mut()
        .unwrap()
        .push(json!({"style": "", "type": "text", "lines": [
            {"align": "", "text": [{"value": "First reference", "style": ""}]}
        ]}));
    let mut second = first.clone();
    second["items"][1]["lines"][0]["text"][0]["value"] = json!("Second reference");
    let show = song(
        json!({"slide-1": first, "slide-1-2": second}),
        &["slide-1", "slide-1-2"],
    );
    let whole = resplit_song(&show, LyricSplit::WholeSection);
    assert!(!whole.custom_order);
    assert_eq!(
        whole.show.slides["slide-1"].items[1],
        show.slides["slide-1"].items[1]
    );
    assert_eq!(
        whole.show.slides["slide-1-2"].items[1],
        show.slides["slide-1-2"].items[1]
    );
}

#[test]
fn repeated_chorus_separates_legacy_sections_with_the_same_label() {
    let mut show = song(
        json!({
            "hidden-old-id": slide("Verse", &["First verse"]),
            "another-old-id": slide("Verse", &["Second verse"]),
            "chorus-id": slide("Chorus", &["Chorus"]),
            "start-old-id": slide("Bridge", &["First bridge line"]),
            "end-old-id": slide("Bridge", &["Second bridge line"]),
        }),
        &[
            "chorus-id",
            "hidden-old-id",
            "chorus-id",
            "another-old-id",
            "start-old-id",
            "end-old-id",
        ],
    );
    show.origin = None;
    let result = resplit_song(&show, LyricSplit::WholeSection);
    assert!(!result.custom_order);
    assert_eq!(
        words(&result.show, "main"),
        [
            vec!["Chorus"],
            vec!["First verse"],
            vec!["Chorus"],
            vec!["Second verse"],
            vec!["First bridge line", "Second bridge line"]
        ]
    );
}

#[test]
fn three_languages_resplit_proportionally_and_survive_a_second_reflow() {
    use crate::languages::{align, build_song, item_language, parse_sections, SongLanguage};

    let languages = [
        ("en", "English", LanguageRole::Primary),
        ("es", "Spanish", LanguageRole::Translation),
        ("fr", "French", LanguageRole::Translation),
    ]
    .map(|(code, name, role)| SongLanguage {
        code: code.into(),
        name: name.into(),
        role,
        draft: false,
        reviewed: Vec::new(),
    });
    let primary = [
        "Amazing grace! How sweet the sound",
        "That saved a wretch like me!",
        "I once was lost, but now am found,",
        "Was blind, but now I see.",
    ];
    let spanish = [
        "¡Gracia asombrosa!",
        "Qué dulce su sonido,",
        "Que me salvó.",
        "Me había perdido, pero me encontraron.",
        "Antes no veía, ahora veo.",
    ];
    let french = ["Grâce étonnante, maintenant je vois."];
    let rows = align(&[
        parse_sections(&primary.join("\n")),
        parse_sections(&spanish.join("\n")),
        parse_sections(&french.join("\n")),
    ]);
    let mut show = build_song("Amazing Grace", &languages, &rows, LyricSplit::Fixed(3));
    let reference = Item::text("Amazing Grace");
    let first = &mut show.slides.get_mut("slide-1").unwrap().items;
    first.swap(0, 1);
    let spanish_style = "font-size:55px;color:#aaff00;";
    let start_lines = first[0].lines.as_mut().unwrap();
    start_lines[0].text[0].style = spanish_style.into();
    start_lines[0].align = "text-align:left;".into();
    for slide in show.slides.values_mut() {
        slide.items.push(reference.clone());
    }

    let split = resplit_song(&show, LyricSplit::Fixed(1));
    assert!(!split.custom_order);
    assert_eq!(
        words(&split.show, "default"),
        primary.map(|line| vec![line])
    );
    let cursor = LayoutCursor::new(&split.show).unwrap();
    let slides = cursor.resolve_all(&split.show);
    let expected_spanish = [&spanish[..1], &spanish[1..3], &spanish[3..4], &spanish[4..]];
    for (index, slide) in slides.iter().enumerate() {
        let items = &slide.slide.items;
        assert_eq!(items.last(), Some(&reference));
        let spanish = items
            .iter()
            .find(|item| item_language(item) == Some("es"))
            .unwrap();
        let lines = spanish.lines.as_ref().unwrap();
        assert_eq!(
            lines
                .iter()
                .map(|line| line.text[0].value.as_str())
                .collect::<Vec<_>>(),
            expected_spanish[index]
        );
        for line in lines {
            assert_eq!(line.text[0].style, spanish_style);
            assert_eq!(line.align, "text-align:left;");
        }
        let translation = items.iter().find(|item| item_language(item) == Some("fr"));
        if index == 1 {
            assert_eq!(
                translation.unwrap().lines.as_ref().unwrap()[0].text[0].value,
                french[0]
            );
        } else {
            assert!(translation.is_none());
        }
    }

    let merged = resplit_song(&split.show, LyricSplit::WholeSection);
    assert!(!merged.custom_order);
    let slides = LayoutCursor::new(&merged.show)
        .unwrap()
        .resolve_all(&merged.show);
    assert_eq!(slides.len(), 1);
    let items = &slides[0].slide.items;
    assert_eq!(items.len(), 4);
    for (language, expected) in [
        ("en", &primary[..]),
        ("es", &spanish[..]),
        ("fr", &french[..]),
    ] {
        let item = items
            .iter()
            .find(|item| item_language(item) == Some(language))
            .unwrap();
        let actual: Vec<_> = item
            .lines
            .iter()
            .flatten()
            .map(|line| line.text[0].value.as_str())
            .collect();
        assert_eq!(actual, expected);
    }
    assert_eq!(items.last(), Some(&reference));
}

use super::*;
use crate::languages::{item_rect, set_item_language, LanguageRole};
use EnglishLetters::{Instead, Off, Under};

const ML: &str = "കർത്താവേ സ്തോത്രം";
const ML_LETTERS: &str = "Karthaave sthothram";
const BOX: &str = "left:100px;top:140px;width:1720px;height:800px;";

fn boxed(lines: &[&str]) -> Item {
    let mut item = Item::text(lines[0]);
    item.style = BOX.into();
    let first = item.lines.as_ref().unwrap()[0].clone();
    item.lines = Some(
        lines
            .iter()
            .map(|value| {
                let mut line = first.clone();
                line.text[0].value = (*value).into();
                line.text[0].style = "font-size:100px;color:#FFFFFF;".into();
                line
            })
            .collect(),
    );
    item
}

fn tagged(code: &str, role: LanguageRole, text: &str) -> Item {
    let mut item = boxed(&[text]);
    set_item_language(&mut item, code, role);
    item
}

fn texts(items: &[Item]) -> Vec<String> {
    items
        .iter()
        .map(|item| {
            item.lines
                .iter()
                .flatten()
                .map(|line| line.text.iter().map(|run| run.value.as_str()).collect())
                .collect::<Vec<String>>()
                .join("\n")
        })
        .collect()
}

/// A screen with no line limit that keeps chords.
fn look(items: &[Item], shown: &[String], mode: EnglishLetters) -> Vec<Item> {
    compose_for_look(items, shown, mode, LineRules::default())
}

fn shown(codes: &[&str]) -> Vec<String> {
    codes.iter().map(|code| (*code).into()).collect()
}

fn font_size(item: &Item) -> f64 {
    let style = &item.lines.as_ref().unwrap()[0].text[0].style;
    style
        .split(';')
        .filter_map(|decl| decl.split_once(':'))
        .find_map(|(name, value)| (name.trim() == "font-size").then_some(value.trim()))
        .and_then(|value| value.strip_suffix("px"))
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
fn spells_malayalam_as_it_is_sung() {
    for (script, letters) in [
        ("കർത്താവ്", "Karthaavu"),
        ("എന്റെ", "Ente"),
        ("യേശു", "Yeshu"),
        ("അവൻ", "Avan"),
        ("സ്തോത്രം", "Sthothram"),
        ("ഞങ്ങൾ", "Njangal"),
        ("ഉണ്ട്", "Undu"),
        ("കുരിശ്", "Kurishu"),
        ("നാട്ടിൽ", "Naattil"),
        ("ഹല്ലേലൂയാ", "Hallelooyaa"),
        // Decomposed vowel sign (െ + ാ) typed by some keyboards.
        ("സ്ത\u{0D46}\u{0D3E}ത്രം", "Sthothram"),
    ] {
        assert_eq!(romanize(script), letters, "{script}");
    }
}

#[test]
fn spells_tamil_as_it_is_sung() {
    for (script, letters) in [
        ("யேசு", "Yesu"),
        ("நன்றி", "Nandri"),
        ("அன்பு", "Anbu"),
        ("தேவன்", "Thevan"),
        ("சத்தம்", "Satham"),
        ("அச்சம்", "Acham"),
        ("ஸ்தோத்திரம்", "Sthothiram"),
        ("ஸ்ரீ", "Sri"),
    ] {
        assert_eq!(romanize(script), letters, "{script}");
    }
}

#[test]
fn keeps_everything_that_is_not_the_script() {
    assert_eq!(romanize("[G]കർത്താവേ, Amen (2)"), "[G]Karthaave, Amen (2)");
    assert_eq!(romanize("Holy, holy"), "Holy, holy");
    assert_eq!(romanize(""), "");
}

#[test]
fn off_is_the_output_as_it_was() {
    let items = [boxed(&[ML])];
    assert_eq!(look(&items, &[], Off), items);
}

#[test]
fn under_splits_the_box_and_puts_the_letters_below() {
    let items = [boxed(&[ML]), Item::text("1")];
    let output = look(&items, &[], Under);
    assert_eq!(texts(&output), [ML, ML_LETTERS, "1"]);
    assert_eq!(item_language(&output[0]), Some("ml"));
    assert_eq!(item_language(&output[1]), Some("ml-Latn"));
    let top = item_rect(&output[0].style).unwrap();
    let bottom = item_rect(&output[1].style).unwrap();
    assert_eq!((top.0, top.1, top.2), (100.0, 140.0, 1720.0));
    assert!(top.1 + top.3 < bottom.1);
    assert!((bottom.1 + bottom.3 - 940.0).abs() < 0.01);
    assert!(font_size(&output[1]) < font_size(&output[0]));
}

#[test]
fn instead_replaces_the_script_in_the_same_box_and_style() {
    let items = [boxed(&[ML])];
    let output = look(&items, &[], Instead);
    assert_eq!(texts(&output), [ML_LETTERS]);
    assert_eq!(item_rect(&output[0].style), item_rect(BOX));
    assert_eq!(font_size(&output[0]), 100.0);
    assert!(output[0].lines.as_ref().unwrap()[0].text[0]
        .style
        .contains("#FFFFFF"));
}

#[test]
fn tamil_works_the_same_way() {
    let output = look(&[boxed(&["யேசு"])], &[], Under);
    assert_eq!(texts(&output), ["யேசு", "Yesu"]);
    assert_eq!(item_language(&output[1]), Some("ta-Latn"));
}

const TYPED: &str = "Karthave sthothram";

#[test]
fn a_stored_transliteration_takes_the_generated_ones_place() {
    let items = [
        tagged("ml", LanguageRole::Primary, ML),
        tagged("ml-Latn", LanguageRole::Transliteration, TYPED),
    ];
    for codes in [
        shown(&[]),
        shown(&["ml"]),
        shown(&["ml-Latn"]),
        shown(&["ml", "ml-Latn"]),
    ] {
        let instead = look(&items, &codes, Instead);
        assert_eq!(texts(&instead), [TYPED], "{codes:?}");
        assert_eq!(font_size(&instead[0]), 100.0, "{codes:?}");
    }
    for codes in [shown(&[]), shown(&["ml"])] {
        let under = look(&items, &codes, Under);
        assert_eq!(texts(&under), [ML, TYPED], "{codes:?}");
    }
    let only = look(&items, &shown(&["ml-Latn"]), Under);
    assert_eq!(texts(&only), [TYPED]);
}

#[test]
fn an_untagged_latin_box_that_may_be_the_letters_gets_no_second_copy() {
    // The typed box as authored, one with chords, and one with a citation among its lines.
    for latin in [
        vec![ML_LETTERS],
        vec![TYPED],
        vec!["[G]Karthave [D]sthothram (2)"],
        vec![TYPED, "John 3:16"],
    ] {
        for items in [
            vec![boxed(&[ML]), boxed(&latin)],
            vec![boxed(&latin), boxed(&[ML])],
            vec![ml(&[ML]), boxed(&latin)],
        ] {
            for codes in [shown(&[]), shown(&["ml"]), shown(&["ml-Latn"])] {
                for mode in [Under, Instead] {
                    assert_eq!(
                        look(&items, &codes, mode),
                        look(&items, &codes, Off),
                        "{latin:?} {codes:?} {mode:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_box_that_cannot_be_the_letters_does_not_stop_them() {
    for other in [
        "John 3:16",
        "1 Corinthians 13 : 4-7",
        "Praise the name of the Lord",
        "2",
    ] {
        let items = [boxed(&[ML]), boxed(&[other])];
        assert_eq!(
            texts(&look(&items, &[], Instead)),
            [ML_LETTERS, other],
            "{other}"
        );
    }
}

#[test]
fn untagged_latin_lines_in_the_box_never_remove_the_script() {
    for other in [
        TYPED,
        "Hallelujah Amen",
        "John 3:16",
        "John 3 : 16",
        "John 3:16 (Malayalam)",
    ] {
        let items = [boxed(&[ML, other])];
        for codes in [shown(&[]), shown(&["ml"]), shown(&["ml-Latn"])] {
            assert_eq!(
                texts(&look(&items, &codes, Instead)),
                [format!("{ML_LETTERS}\n{other}")],
                "{codes:?}"
            );
        }
        assert_eq!(
            texts(&look(&items, &[], Under)),
            [format!("{ML}\n{other}"), ML_LETTERS.into()]
        );
        // With the script hidden by the Look, the letters box carries every line.
        assert_eq!(
            texts(&look(&items, &shown(&["ml-Latn"]), Under)),
            [format!("{ML}\n{other}"), ML_LETTERS.into()]
        );
    }
}

#[test]
fn a_reference_in_its_own_box_stays_on_screen() {
    let items = [boxed(&[ML]), boxed(&["John 3:16"])];
    for codes in [shown(&[]), shown(&["ml"])] {
        assert_eq!(
            texts(&look(&items, &codes, Instead)),
            [ML_LETTERS, "John 3:16"]
        );
        assert_eq!(
            texts(&look(&items, &codes, Under)),
            [ML, ML_LETTERS, "John 3:16"]
        );
    }
}

#[test]
fn a_stored_transliteration_keeps_the_other_lines_of_the_script_box() {
    const MIXED: &str = "Hallelujah Hallelujah യേശു";
    let mut script = boxed(&[ML, "John 3:16", MIXED]);
    set_item_language(&mut script, "ml", LanguageRole::Primary);
    let items = [
        script,
        tagged("ml-Latn", LanguageRole::Transliteration, TYPED),
    ];
    for codes in [shown(&[]), shown(&["ml"])] {
        assert_eq!(
            texts(&look(&items, &codes, Instead)),
            [format!("John 3:16\n{MIXED}"), TYPED.into()],
            "{codes:?}"
        );
    }
}

#[test]
fn a_stored_transliteration_above_the_script_moves_under_it() {
    let mut typed = tagged("ml-Latn", LanguageRole::Transliteration, TYPED);
    typed.style = "left:100px;top:0px;width:1720px;height:100px;".into();
    let items = [typed, tagged("ml", LanguageRole::Primary, ML)];
    let under = look(&items, &[], Under);
    let top = |text: &str| {
        let at = texts(&under).iter().position(|t| t == text).unwrap();
        item_rect(&under[at].style).unwrap().1
    };
    assert!(top(ML) < top(TYPED));
}

#[test]
fn a_tagged_translation_in_the_script_gets_letters_where_it_is_shown() {
    let items = [
        tagged("en", LanguageRole::Primary, "Praise you, Lord"),
        tagged("ta", LanguageRole::Translation, "யேசு"),
    ];
    for codes in [shown(&["ta"]), shown(&["ta-Latn"])] {
        assert_eq!(texts(&look(&items, &codes, Instead)), ["Yesu"]);
    }
    assert_eq!(
        texts(&look(&items, &shown(&["ta"]), Under)),
        ["யேசு", "Yesu"]
    );
    assert_eq!(
        texts(&look(&items, &[], Instead)),
        ["Praise you, Lord", "Yesu"]
    );
    for codes in [shown(&["en"]), shown(&["fr"])] {
        assert_eq!(texts(&look(&items, &codes, Instead)), ["Praise you, Lord"]);
    }
}

#[test]
fn an_untagged_box_beside_tagged_ones_gets_letters() {
    let items = [
        tagged("en", LanguageRole::Primary, "Praise you, Lord"),
        boxed(&["யேசு"]),
    ];
    for codes in [shown(&[]), shown(&["en"])] {
        assert_eq!(
            texts(&look(&items, &codes, Instead)),
            ["Praise you, Lord", "Yesu"]
        );
        assert_eq!(
            texts(&look(&items, &codes, Under)),
            ["Praise you, Lord", "யேசு", "Yesu"]
        );
    }
}

#[test]
fn no_text_the_screen_shows_is_ever_lost() {
    let slides = [
        vec![boxed(&[ML, "Hallelujah Amen"])],
        vec![boxed(&[ML, TYPED, "John 3 : 16"])],
        vec![boxed(&["John 3:16 (Malayalam)", ML, "2x"])],
        vec![boxed(&[ML]), boxed(&[TYPED]), boxed(&["John 3:16"])],
        vec![boxed(&[ML]), boxed(&["யேசு"])],
        vec![boxed(&[ML]), boxed(&["Praise the name of the Lord"])],
        vec![
            tagged("en", LanguageRole::Primary, "Praise you, Lord"),
            tagged("ta", LanguageRole::Translation, "யேசு"),
            boxed(&[ML, "Amen"]),
        ],
        vec![
            tagged("ml", LanguageRole::Primary, ML),
            tagged("en", LanguageRole::Translation, "Praise you, Lord"),
        ],
    ];
    let lines = |items: &[Item]| -> Vec<String> {
        texts(items)
            .iter()
            .flat_map(|text| text.split('\n').map(str::to_owned))
            .collect()
    };
    for items in &slides {
        for codes in [
            shown(&[]),
            shown(&["ml"]),
            shown(&["ta"]),
            shown(&["en"]),
            shown(&["fr"]),
            shown(&["ml-Latn"]),
            shown(&["en", "ml"]),
        ] {
            // On an English-first slide this screen asks for letters instead of English.
            if codes == shown(&["ml-Latn"]) && item_language(&items[0]) == Some("en") {
                continue;
            }
            let before = lines(&look(items, &codes, Off));
            for mode in [Under, Instead] {
                let after = lines(&look(items, &codes, mode));
                for line in &before {
                    assert!(
                        after.contains(line) || after.contains(&romanize(line)),
                        "{line:?} lost: {mode:?} {codes:?} {before:?} {after:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn letters_fit_at_the_size_they_are_drawn() {
    for repeats in 5..20 {
        let long = vec![ML; repeats].join(" ");
        let typed = vec![TYPED; repeats].join(" ");
        let generated = vec![boxed(&[long.as_str()])];
        let stored = vec![
            tagged("ml", LanguageRole::Primary, &long),
            tagged("ml-Latn", LanguageRole::Transliteration, &typed),
        ];
        for items in [generated, stored] {
            for codes in [shown(&[]), shown(&["ml"])] {
                for item in look(&items, &codes, Instead) {
                    assert!(fits(&item, 1.0), "{repeats} repeats, {codes:?}");
                }
            }
        }
    }
}

#[test]
fn a_slide_is_composed_once_until_it_or_the_setting_changes() {
    let count = || COMPOSED.with(std::cell::Cell::get);
    let mut items = [boxed(&["ഒരു പുതിയ പാട്ട്"])];
    let start = count();
    let first = look(&items, &[], Under);
    assert_eq!(look(&items, &[], Under), first);
    assert_eq!(count() - start, 1);
    look(&items, &[], Instead);
    look(&items, &shown(&["ml"]), Under);
    assert_eq!(count() - start, 3);
    items[0].lines.as_mut().unwrap()[0].text[0].value = ML.into();
    assert_eq!(texts(&look(&items, &[], Under)), [ML, ML_LETTERS]);
    assert_eq!(count() - start, 4);
}

#[test]
fn other_scripts_are_left_alone() {
    let items = [boxed(&["Amazing grace"]), boxed(&["अद्भुत अनुग्रह"])];
    assert_eq!(look(&items[..1], &[], Under), items[..1]);
    assert_eq!(look(&items[1..], &[], Instead), items[1..]);
}

#[test]
fn a_screen_showing_only_another_language_gets_no_letters() {
    let items = [
        tagged("ml", LanguageRole::Primary, ML),
        tagged("en", LanguageRole::Translation, "Praise you, Lord"),
    ];
    let output = look(&items, &shown(&["en"]), Under);
    assert_eq!(texts(&output), ["Praise you, Lord"]);
}

#[test]
fn a_screen_with_chosen_languages_still_gets_the_letters() {
    let items = [
        tagged("ml", LanguageRole::Primary, ML),
        tagged("en", LanguageRole::Translation, "Praise you, Lord"),
    ];
    let both = look(&items, &shown(&["ml", "en"]), Under);
    assert_eq!(texts(&both), [ML, ML_LETTERS, "Praise you, Lord"]);
    let instead = look(&items, &shown(&["en", "ml"]), Instead);
    assert_eq!(texts(&instead), [ML_LETTERS, "Praise you, Lord"]);
    let top = |item: &Item| item_rect(&item.style).unwrap().1;
    assert!(
        top(&instead[1]) < top(&instead[0]),
        "English leads this screen"
    );
    let all = look(&items, &[], Instead);
    assert_eq!(texts(&all), [ML_LETTERS, "Praise you, Lord"]);
    // A screen set to the transliteration alone gets it even though nobody typed one.
    let letters_only = look(&items, &shown(&["ml-Latn"]), Under);
    assert_eq!(texts(&letters_only), [ML_LETTERS]);
    // A screen whose languages this song lacks falls back to the main one, with letters.
    let fallback = look(&[boxed(&[ML])], &shown(&["fr"]), Under);
    assert_eq!(texts(&fallback), [ML, ML_LETTERS]);
}

#[test]
fn text_sizes_inherited_from_the_box_are_fitted() {
    // The size and line spacing come from the box, or from neither: 100px by default.
    for (box_style, spacing) in [
        ("font-size:100px;", 1.2),
        ("", 1.2),
        ("font-size:80px;line-height:1.5;", 1.5),
    ] {
        let line = "കർത്താവേ സ്തോത്രം";
        let mut item = boxed(&[line; 4]);
        item.style = format!("left:100px;top:140px;width:1720px;height:600px;{box_style}");
        for run in item.lines.iter_mut().flatten().flat_map(|l| &mut l.text) {
            run.style = "color:#FFFFFF;".into();
        }
        let items = [item];
        let output = look(&items, &[], Under);
        assert_eq!(output.len(), 2, "{box_style:?}");
        for item in &output {
            let (_, _, _, height) = item_rect(&item.style).unwrap();
            let run = &item.lines.as_ref().unwrap()[0].text[0];
            let inherited = crate::text_metrics(&item.style, crate::DEFAULT_TEXT_METRICS);
            let size = crate::text_metrics(&run.style, inherited).size;
            assert!(
                size * spacing * 4.0 <= height,
                "{box_style:?}: {size}px in {height}px"
            );
        }
    }
}

#[test]
fn shrinks_the_text_so_both_halves_fit() {
    let line = "കർത്താവേ സ്തോത്രം യേശുവേ";
    let items = [boxed(&[line, line, line, line])];
    let output = look(&items, &[], Under);
    for item in &output {
        let (_, _, _, height) = item_rect(&item.style).unwrap();
        let lines = item.lines.as_ref().unwrap().len();
        assert!(font_size(item) * 1.2 * lines as f64 <= f64::from(height));
    }
}

const ML_2: &str = "യേശുവേ നന്ദി";
const TYPED_2: &str = "Yeshuve nanni";
const TA: &str = "நன்றி";

/// A tagged box holding several lines.
fn tagged_lines(code: &str, role: LanguageRole, lines: &[&str]) -> Item {
    let mut item = boxed(lines);
    set_item_language(&mut item, code, role);
    item
}

fn ml(lines: &[&str]) -> Item {
    tagged_lines("ml", LanguageRole::Primary, lines)
}

fn ml_latn(lines: &[&str]) -> Item {
    tagged_lines("ml-Latn", LanguageRole::Transliteration, lines)
}

/// What a screen shows under "Instead of the script", for each way of picking Malayalam.
fn assert_instead(items: &[Item], expected: &[&str]) {
    for codes in [shown(&[]), shown(&["ml"]), shown(&["ml", "ml-Latn"])] {
        assert_eq!(texts(&look(items, &codes, Instead)), expected, "{codes:?}");
    }
}

#[test]
fn a_replaced_verse_goes_while_a_reference_box_of_the_same_language_stays() {
    assert_instead(
        &[ml(&[ML]), ml(&["John 3:16"]), ml_latn(&[TYPED])],
        &["John 3:16", TYPED],
    );
}

#[test]
fn a_tamil_refrain_stays_when_the_letters_cover_only_the_malayalam() {
    assert_instead(&[ml(&[ML, TA]), ml_latn(&[TYPED])], &[TA, TYPED]);
    assert_instead(&[ml(&[ML]), ml(&[TA]), ml_latn(&[TYPED])], &[TA, TYPED]);
}

#[test]
fn several_script_boxes_go_only_when_every_line_has_its_letters() {
    // One line of letters for two boxes: no telling which it replaces.
    assert_instead(
        &[ml(&[ML]), ml(&[ML_2]), ml_latn(&[TYPED])],
        &[ML, ML_2, TYPED],
    );
    assert_instead(
        &[ml(&[ML, ML_2]), ml_latn(&[TYPED])],
        &[&format!("{ML}\n{ML_2}"), TYPED],
    );
    assert_instead(
        &[ml(&[ML]), ml(&[ML_2]), ml_latn(&[TYPED, TYPED_2])],
        &[&format!("{TYPED}\n{TYPED_2}")],
    );
    assert_instead(
        &[
            ml(&[ML]),
            ml(&[ML_2]),
            ml_latn(&[TYPED]),
            ml_latn(&[TYPED_2]),
        ],
        &[TYPED, TYPED_2],
    );
}

#[test]
fn an_untagged_script_box_counts_against_the_letters() {
    // The letters may belong to the untagged box, so the tagged one stays.
    let items = [ml(&[ML]), boxed(&[ML_2]), ml_latn(&[TYPED_2])];
    let output = texts(&look(&items, &[], Instead));
    assert!(output.contains(&ML.to_owned()), "{output:?}");
}

#[test]
fn mixed_script_lines_are_never_replaced() {
    for mixed in ["Hallelujah യേശു", "യേശു நன்றி", "കർത്താവേ സ്തോത്രം Amen"]
    {
        let alone = [ml(&[mixed]), ml_latn(&[TYPED])];
        assert_eq!(texts(&look(&alone, &[], Instead)), [mixed, TYPED]);
        assert_instead(&[ml(&[ML, mixed]), ml_latn(&[TYPED])], &[mixed, TYPED]);
    }
    // Chords are not words.
    assert_instead(&[ml(&["[G]കർത്താവേ [D]സ്തോത്രം"]), ml_latn(&[TYPED])], &[TYPED]);
}

#[test]
fn a_line_the_letters_repeat_is_not_counted_as_one_of_them() {
    assert_instead(
        &[ml(&[ML, "Amen"]), ml_latn(&[TYPED, "Amen"])],
        &[&format!("{TYPED}\nAmen")],
    );
    // "Amen" in the letters box does not stand for the second Malayalam line.
    assert_instead(
        &[ml(&[ML, ML_2, "Amen"]), ml_latn(&[TYPED, "Amen"])],
        &[&format!("{ML}\n{ML_2}"), &format!("{TYPED}\nAmen")],
    );
}

#[test]
fn a_tamil_translation_of_an_english_song() {
    const EN: &str = "Thank you Lord";
    const TA_2: &str = "அன்பு";
    let english = tagged("en", LanguageRole::Primary, EN);
    let letters = |lines: &[&str]| tagged_lines("ta-Latn", LanguageRole::Transliteration, lines);
    let tamil = |lines: &[&str]| tagged_lines("ta", LanguageRole::Translation, lines);

    let full = [english.clone(), tamil(&[TA]), letters(&["Nandri"])];
    assert_eq!(texts(&look(&full, &[], Instead)), [EN, "Nandri"]);
    let partial = [english.clone(), tamil(&[TA, TA_2]), letters(&["Nandri"])];
    assert_eq!(
        texts(&look(&partial, &[], Instead)),
        [EN.to_owned(), format!("{TA}\n{TA_2}"), "Nandri".into()]
    );
    assert_eq!(texts(&look(&partial, &shown(&["en"]), Instead)), [EN]);
}

#[test]
fn off_leaves_every_new_case_as_it_was() {
    let slides = [
        vec![ml(&[ML]), ml(&["John 3:16"]), ml_latn(&[TYPED])],
        vec![ml(&[ML, TA]), ml_latn(&[TYPED])],
        vec![ml(&[ML]), ml(&[ML_2]), ml_latn(&[TYPED, TYPED_2])],
    ];
    for items in &slides {
        for codes in [shown(&[]), shown(&["ml"]), shown(&["ml-Latn"])] {
            assert_eq!(look(items, &codes, Off), compose_for_output(items, &codes));
        }
    }
}

/// A screen that keeps at most `max_lines` lines in each box.
fn limited(items: &[Item], shown: &[String], mode: EnglishLetters, max_lines: usize) -> Vec<Item> {
    let rules = LineRules {
        max_lines,
        ..Default::default()
    };
    compose_for_look(items, shown, mode, rules)
}

#[test]
fn only_real_chords_in_brackets_are_skipped() {
    // As much Latin as Malayalam: a screen listing Malayalam gets no letters for it.
    let items = [ml(&["യേശു [Amen]"]), ml_latn(&["Yeshu"])];
    assert_eq!(texts(&look(&items, &[], Instead)), ["യേശു [Amen]", "Yeshu"]);
    assert_instead(
        &[ml(&["യേശുവേ [Amen]"]), ml_latn(&["Yeshuve"])],
        &["യേശുവേ [Amen]", "Yeshuve"],
    );
    assert_instead(&[ml(&["[G]യേശു [N.C.]"]), ml_latn(&["Yeshu"])], &["Yeshu"]);
}

#[test]
fn stored_letters_cover_an_untagged_script_box_too() {
    let items = [boxed(&["യേശു"]), ml_latn(&["Yeshu"])];
    for codes in [shown(&[]), shown(&["ml"]), shown(&["ml", "ml-Latn"])] {
        assert_eq!(
            texts(&look(&items, &codes, Instead)),
            ["Yeshu"],
            "{codes:?}"
        );
        assert_eq!(
            texts(&look(&items, &codes, Under)),
            ["യേശു", "Yeshu"],
            "{codes:?}"
        );
    }
}

#[test]
fn letters_cut_by_the_line_limit_do_not_replace_the_script() {
    let items = [
        ml(&[ML, ML_2]),
        ml(&["യേശു", "നന്ദി"]),
        ml_latn(&[TYPED, TYPED_2, "Yeshu", "Nanni"]),
    ];
    let output = limited(&items, &[], Instead, 2);
    assert_eq!(
        texts(&output),
        [
            format!("{ML}\n{ML_2}"),
            "യേശു\nനന്ദി".into(),
            format!("{TYPED}\n{TYPED_2}")
        ]
    );
    // One box each, cut alike: the letters shown are those of the lines shown.
    let pair = [ml(&[ML, ML_2, ML]), ml_latn(&[TYPED, TYPED_2, TYPED])];
    assert_eq!(
        texts(&limited(&pair, &[], Instead, 2)),
        [format!("{TYPED}\n{TYPED_2}")]
    );
}

#[test]
fn every_box_that_composing_resizes_is_fitted() {
    let long = ["Thank you Lord for all that you have done for me"; 4];
    let items = [
        tagged_lines("en", LanguageRole::Primary, &long),
        tagged_lines("ta", LanguageRole::Translation, &["நன்றி ஆண்டவரே"; 4]),
    ];
    for item in look(&items, &[], Under) {
        assert!(fits(&item, 1.0), "{:?}", texts(&[item]));
    }
}

#[test]
fn text_too_long_to_fit_with_letters_is_left_as_it_was() {
    let long = vec![ML; 200].join(" ");
    let items = [boxed(&[long.as_str()])];
    for mode in [Under, Instead] {
        assert_eq!(look(&items, &[], mode), items);
    }
}

/// With the setting on, on every screen: each word shown with it off is still shown or
/// its letters are, nothing is shown twice, and every box the setting changes fits.
#[test]
fn the_setting_never_loses_duplicates_or_overflows_on_any_screen() {
    const EN: &str = "Thank you Lord";
    const AMEN: &str = "യേശു [Amen]";
    const YESHU: &str = "യേശു";
    // The typed letters for each script line.
    let typed: &[(&str, &str)] = &[
        (ML, TYPED),
        (ML_2, TYPED_2),
        (YESHU, "Yeshu"),
        (AMEN, "Yeshu"),
        (TA, "Nandri"),
    ];
    let english = || tagged("en", LanguageRole::Primary, EN);
    let tamil = || tagged("ta", LanguageRole::Translation, TA);
    let slides = [
        vec![boxed(&[ML, ML_2])],
        vec![boxed(&[ML, "John 3:16", ML_2])],
        vec![boxed(&[AMEN])],
        vec![boxed(&[YESHU]), ml_latn(&["Yeshu"])],
        vec![boxed(&[ML]), ml(&[ML_2]), ml_latn(&[TYPED, TYPED_2])],
        vec![ml(&[AMEN]), ml_latn(&["Yeshu"])],
        vec![ml(&[ML, ML_2]), ml_latn(&[TYPED, TYPED_2])],
        vec![ml(&[ML]), ml(&[ML_2]), ml_latn(&[TYPED, TYPED_2])],
        vec![ml(&[ML, ML_2]), ml_latn(&[TYPED])],
        vec![
            ml(&[ML, ML_2]),
            ml(&[YESHU, TA]),
            ml_latn(&[TYPED, TYPED_2, "Yeshu", "Nandri"]),
        ],
        vec![english(), tamil()],
        vec![english(), boxed(&[ML]), ml_latn(&[TYPED])],
        vec![english(), tamil(), boxed(&[ML])],
    ];
    let filters: &[&[&str]] = &[
        &[],
        &["ml"],
        &["ta"],
        &["en"],
        &["fr"],
        &["ml-Latn"],
        &["ta-Latn"],
        &["ml", "ml-Latn"],
        &["en", "ml"],
    ];
    let lines = |items: &[Item]| -> Vec<String> {
        texts(items)
            .iter()
            .flat_map(|text| text.split('\n').map(str::to_owned))
            .filter(|line| !line.trim().is_empty())
            .collect()
    };
    let mut failures = Vec::new();
    for (slide, items) in slides.iter().enumerate() {
        for filter in filters {
            let codes = shown(filter);
            // A screen asking for letters the song has none of shows the main language
            // in their place; once there are letters, they take it.
            let stand_in = filter.iter().any(|code| code.ends_with("-Latn"))
                && !items
                    .iter()
                    .any(|item| filter.iter().any(|code| item_language(item) == Some(code)));
            for max in [0, 1, 2] {
                let before = limited(items, &codes, Off, max);
                let mut plain = compose_for_output(items, &codes);
                LineRules {
                    max_lines: max,
                    ..Default::default()
                }
                .apply(&mut plain);
                assert_eq!(before, plain, "Off changed slide {slide}");
                for mode in [Under, Instead] {
                    let output = limited(items, &codes, mode, max);
                    let after = lines(&output);
                    let at = format!(
                        "slide {slide} {filter:?} max {max} {mode:?}: {:?} -> {after:?}",
                        lines(&before)
                    );
                    for line in lines(&before) {
                        let letters = typed.iter().find(|(script, _)| *script == line);
                        if !(after.contains(&line)
                            || (has_script(&line) && after.contains(&romanize(&line)))
                            || letters.is_some_and(|(_, l)| after.iter().any(|a| a == l))
                            || stand_in && !has_script(&line))
                        {
                            failures.push(format!("lost {line:?}: {at}"));
                        }
                    }
                    for (script, letters) in typed {
                        // "Yeshu" stands for both യേശു lines, which no slide has together.
                        let count = |wanted: &str| after.iter().filter(|a| *a == wanted).count();
                        let generated = romanize(script);
                        let copies = count(letters)
                            + if generated == *letters {
                                0
                            } else {
                                count(&generated)
                            };
                        // A mismatch keeps typed letters beside untagged ones' script,
                        // never two copies of one line's letters.
                        if copies > 1 {
                            failures.push(format!("{script:?} lettered twice: {at}"));
                        }
                    }
                    if output != before && !output.iter().all(|item| fits(item, 1.0)) {
                        failures.push(format!("overflow: {at}"));
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

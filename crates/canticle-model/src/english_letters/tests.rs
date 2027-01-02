use super::*;
use crate::languages::{item_language, item_rect, set_item_language, LanguageRole};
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
    assert_eq!(compose_for_look(&items, &[], Off), items);
}

#[test]
fn under_splits_the_box_and_puts_the_letters_below() {
    let items = [boxed(&[ML]), Item::text("1")];
    let output = compose_for_look(&items, &[], Under);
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
    let output = compose_for_look(&items, &[], Instead);
    assert_eq!(texts(&output), [ML_LETTERS]);
    assert_eq!(item_rect(&output[0].style), item_rect(BOX));
    assert_eq!(font_size(&output[0]), 100.0);
    assert!(output[0].lines.as_ref().unwrap()[0].text[0]
        .style
        .contains("#FFFFFF"));
}

#[test]
fn tamil_works_the_same_way() {
    let output = compose_for_look(&[boxed(&["யேசு"])], &[], Under);
    assert_eq!(texts(&output), ["யேசு", "Yesu"]);
    assert_eq!(item_language(&output[1]), Some("ta-Latn"));
}

#[test]
fn a_transliteration_someone_wrote_wins() {
    // Beside the script in its own box, tagged, or as lines inside the same box.
    let mut latin = boxed(&["Karthaave sthothram"]);
    latin.style = "left:100px;top:0px;width:1720px;height:100px;".into();
    let untagged = vec![latin, boxed(&[ML])];
    let stored = vec![
        tagged("ml", LanguageRole::Primary, ML),
        tagged("ml-Latn", LanguageRole::Transliteration, "Kartthave"),
    ];
    let same_box = vec![boxed(&[ML, "Karthave sthothram"])];
    for items in [untagged, stored, same_box] {
        for mode in [Under, Instead] {
            for codes in [shown(&[]), shown(&["ml"]), shown(&["ml-Latn"])] {
                assert_eq!(
                    compose_for_look(&items, &codes, mode),
                    compose_for_output(&items, &codes)
                );
            }
        }
    }
}

#[test]
fn other_scripts_are_left_alone() {
    let items = [boxed(&["Amazing grace"]), boxed(&["अद्भुत अनुग्रह"])];
    assert_eq!(compose_for_look(&items[..1], &[], Under), items[..1]);
    assert_eq!(compose_for_look(&items[1..], &[], Instead), items[1..]);
}

#[test]
fn a_screen_showing_only_another_language_gets_no_letters() {
    let items = [
        tagged("ml", LanguageRole::Primary, ML),
        tagged("en", LanguageRole::Translation, "Praise you, Lord"),
    ];
    let output = compose_for_look(&items, &shown(&["en"]), Under);
    assert_eq!(texts(&output), ["Praise you, Lord"]);
}

#[test]
fn a_screen_with_chosen_languages_still_gets_the_letters() {
    let items = [
        tagged("ml", LanguageRole::Primary, ML),
        tagged("en", LanguageRole::Translation, "Praise you, Lord"),
    ];
    let both = compose_for_look(&items, &shown(&["ml", "en"]), Under);
    assert_eq!(texts(&both), [ML, ML_LETTERS, "Praise you, Lord"]);
    let instead = compose_for_look(&items, &shown(&["en", "ml"]), Instead);
    assert_eq!(texts(&instead), [ML_LETTERS, "Praise you, Lord"]);
    let top = |item: &Item| item_rect(&item.style).unwrap().1;
    assert!(
        top(&instead[1]) < top(&instead[0]),
        "English leads this screen"
    );
    let all = compose_for_look(&items, &[], Instead);
    assert_eq!(texts(&all), [ML_LETTERS, "Praise you, Lord"]);
    // A screen set to the transliteration alone gets it even though nobody typed one.
    let letters_only = compose_for_look(&items, &shown(&["ml-Latn"]), Under);
    assert_eq!(texts(&letters_only), [ML_LETTERS]);
    // A screen whose languages this song lacks falls back to the main one, with letters.
    let fallback = compose_for_look(&[boxed(&[ML])], &shown(&["fr"]), Under);
    assert_eq!(texts(&fallback), [ML, ML_LETTERS]);
}

#[test]
fn shrinks_the_text_so_both_halves_fit() {
    let line = "കർത്താവേ സ്തോത്രം യേശുവേ";
    let items = [boxed(&[line, line, line, line])];
    let output = compose_for_look(&items, &[], Under);
    for item in &output {
        let (_, _, _, height) = item_rect(&item.style).unwrap();
        let lines = item.lines.as_ref().unwrap().len();
        assert!(font_size(item) * 1.2 * lines as f64 <= f64::from(height));
    }
}

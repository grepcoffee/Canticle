use proworship_model::{Item, Template, SCRIPTURE_REFERENCE_KEY};

use super::{template, text_item, SAMPLE};

pub(in crate::themes) const GENERATED_REFERENCE: &str = "proworshipThemeReference";
pub(crate) const LOWER_THIRD_LYRICS_ID: &str = "pw-lower-third-lyrics";

const LYRIC_TYPE: &str =
    "font-family:sans-serif;font-weight:600;font-size:68px;line-height:1.15;color:#FFFFFF;";
const VERSE_TYPE: &str = "font-family:sans-serif;font-size:50px;line-height:1.13;color:#FFFFFF;";
const REFERENCE_TYPE: &str =
    "font-family:sans-serif;font-weight:bold;font-size:34px;line-height:1.12;color:#DFE8F4;";
const VERSE: &str = "The LORD is my shepherd; I shall not want.";
const REFERENCE: &str = "Psalm 23:1";

fn lyrics(box_style: &str, left: u32, top: u32, width: u32, height: u32) -> Item {
    let mut item = text_item(left, top, width, height, "center", LYRIC_TYPE, SAMPLE);
    item.style.push_str(box_style);
    item
}

fn scripture(box_style: &str, left: u32, width: u32) -> Vec<Item> {
    let mut verse = text_item(left, 754, width, 258, "left", VERSE_TYPE, VERSE);
    // Both text items share the verse box's backplate. Its top padding leaves
    // room for the separate reference item, drawn above the passage.
    verse.style.push_str("padding:74px 42px 20px;");
    verse.style.push_str(box_style);
    verse.align = Some("align-items:flex-start;".into());
    let mut reference = text_item(
        left + 42,
        775,
        width - 84,
        50,
        "left",
        REFERENCE_TYPE,
        REFERENCE,
    );
    reference
        .extra
        .insert(SCRIPTURE_REFERENCE_KEY.into(), true.into());
    vec![verse, reference]
}

pub(super) fn livestream_presets() -> Vec<(String, Template)> {
    let mut bars = text_item(
        106,
        780,
        1708,
        232,
        "center",
        "font-family:sans-serif;font-weight:600;font-size:67px;line-height:1.40;color:#FFFFFF;",
        SAMPLE,
    );
    for line in bars.lines.iter_mut().flatten() {
        line.align.push_str("background-color:#000000;");
    }
    [
        (
            LOWER_THIRD_LYRICS_ID,
            template(
                "Lower Third: Lyrics",
                "#7190b1",
                vec![lyrics(
                    "background-color:#111827B3;padding:12px 36px;text-shadow:2px 3px #000000;",
                    116,
                    828,
                    1688,
                    184,
                )],
            ),
        ),
        (
            "pw-lower-third-scripture",
            template(
                "Lower Third: Scripture",
                "#7190b1",
                scripture(
                    "background-color:#111827C4;text-shadow:2px 3px #000000;",
                    116,
                    1688,
                ),
            ),
        ),
        (
            "pw-black-box-lyrics",
            template(
                "Black Box: Lyrics",
                "#727c87",
                vec![lyrics(
                    "background-color:#000000;border-radius:22px;padding:14px 42px;",
                    190,
                    812,
                    1540,
                    200,
                )],
            ),
        ),
        (
            "pw-black-box-scripture",
            template(
                "Black Box: Scripture",
                "#727c87",
                scripture("background-color:#000000;border-radius:22px;", 190, 1540),
            ),
        ),
        (
            "pw-black-lines",
            template("Black Lines", "#727c87", vec![bars]),
        ),
        (
            "pw-simple",
            template(
                "Simple",
                "#FFFFFF",
                vec![text_item(
                    100,
                    140,
                    1720,
                    800,
                    "center",
                    "font-family:sans-serif;font-size:96px;line-height:1.18;color:#FFFFFF;",
                    SAMPLE,
                )],
            ),
        ),
    ]
    .into_iter()
    .map(|(id, theme)| (id.to_owned(), theme))
    .collect()
}

//! Task #11 (layout navigation) exercised against the same "Holy, Holy, Holy"
//! fixture (a real FreeShow show file with public-domain lyrics) used by the round-trip tests - 5 real slides (Verse/Chorus/Bridge/Chorus/Bridge).

use proworship_model::{LayoutCursor, Show};
use serde_json::Value;

fn load_show(fixture_path: &str) -> Show {
    let raw = std::fs::read_to_string(fixture_path).expect("read fixture");
    let value: Value = serde_json::from_str(&raw).expect("parse fixture");
    let show_value = value.as_array().expect("show file is [id, show]")[1].clone();
    serde_json::from_value(show_value).expect("deserialize show")
}

#[test]
fn steps_through_every_real_slide_in_order() {
    let show = load_show("tests/fixtures/holy_holy_holy.show.json");
    let mut cursor = LayoutCursor::new(&show).expect("show has an active layout");
    assert_eq!(cursor.len(&show), 5);

    let expected_groups = ["Verse", "Chorus", "Bridge", "Chorus", "Bridge"];
    assert_eq!(
        cursor.current(&show).unwrap().slide.group.as_deref(),
        Some(expected_groups[0])
    );

    for group in &expected_groups[1..] {
        assert!(
            cursor.next(&show),
            "must be able to advance to the next real slide"
        );
        assert_eq!(
            cursor.current(&show).unwrap().slide.group.as_deref(),
            Some(*group)
        );
    }

    assert!(
        !cursor.next(&show),
        "must stop at the real show's last slide"
    );
}

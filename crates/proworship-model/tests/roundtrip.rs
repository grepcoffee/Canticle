//! Phase 0 verification gate: deserialize a real `.show` file produced by the actual
//! FreeShow Electron app, reserialize it, and confirm the result is identical as JSON -
//! i.e. nothing this model doesn't yet understand got silently dropped.
//!
//! Fixtures are real FreeShow show files, with their lyrics replaced by public-domain
//! hymns: "Holy, Holy, Holy" (4 slides, Verse/Chorus/Bridge groups, created through the
//! app's "New show > Quick lyrics" flow) and "It Is Well with My Soul" (created via the
//! online lyrics import, so it exercises the `origin` field and a different slide shape).

use proworship_model::Show;
use serde_json::Value;

fn assert_roundtrips(fixture_path: &str) {
    let raw = std::fs::read_to_string(fixture_path).expect("read fixture");

    // FreeShow stores each show file as a top-level [id, show] tuple.
    let original: Value = serde_json::from_str(&raw).expect("fixture is valid JSON");
    let (id, show_value) = match &original {
        Value::Array(items) if items.len() == 2 => (items[0].clone(), items[1].clone()),
        other => panic!("unexpected fixture shape: {other:?}"),
    };

    let show: Show = serde_json::from_value(show_value.clone())
        .unwrap_or_else(|e| panic!("failed to deserialize {fixture_path}: {e}"));

    let reserialized = serde_json::to_value(&show).expect("reserialize");

    assert_eq!(
        reserialized, show_value,
        "round-trip mismatch for {fixture_path} - a field was dropped, renamed, or reshaped"
    );

    // sanity: id survived as a plain string alongside the show object, as FreeShow expects
    assert!(id.is_string());
}

#[test]
fn holy_holy_holy_round_trips() {
    assert_roundtrips("tests/fixtures/holy_holy_holy.show.json");
}

#[test]
fn it_is_well_round_trips() {
    assert_roundtrips("tests/fixtures/it_is_well.show.json");
}

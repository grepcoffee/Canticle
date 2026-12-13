//! Song numbers (`meta.number` + `meta.songBook`) never break older or newer song files:
//! a file without them loads and saves without them, a file with them keeps them, and
//! unknown `meta` keys a newer build wrote survive a round trip.

use canticle_model::Show;
use serde_json::{json, Value};

fn fixture() -> Value {
    let raw = std::fs::read_to_string("tests/fixtures/holy_holy_holy.show.json").unwrap();
    let tuple: Value = serde_json::from_str(&raw).unwrap();
    tuple[1].clone()
}

#[test]
fn songs_without_a_number_save_without_one() {
    let original = fixture();
    let show: Show = serde_json::from_value(original.clone()).unwrap();
    assert_eq!(show.meta.song_book, None);
    let saved = serde_json::to_value(&show).unwrap();
    assert_eq!(saved, original);
    assert!(saved["meta"].get("songBook").is_none());
}

#[test]
fn song_number_and_book_round_trip_with_unknown_meta_keys() {
    let mut value = fixture();
    let meta = value["meta"].as_object_mut().unwrap();
    meta.insert("number".into(), json!("123"));
    meta.insert("songBook".into(), json!("Hymns"));
    meta.insert("proworshipFromTheFuture".into(), json!({"tune": "Nicaea"}));

    let mut show: Show = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(show.meta.number.as_deref(), Some("123"));
    assert_eq!(show.meta.song_book.as_deref(), Some("Hymns"));
    assert_eq!(serde_json::to_value(&show).unwrap(), value);

    show.meta.song_book = None;
    let saved = serde_json::to_value(&show).unwrap();
    assert!(saved["meta"].get("songBook").is_none());
    assert_eq!(saved["meta"]["number"], json!("123"));
    assert_eq!(
        saved["meta"]["proworshipFromTheFuture"],
        json!({"tune": "Nicaea"})
    );
}

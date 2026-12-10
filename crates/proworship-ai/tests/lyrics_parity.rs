//! The scenarios first run against the original TF-IDF algorithm in a standalone JS
//! harness (verse/chorus/bridge lookups, confidences, no false match on an announcement),
//! here on a real FreeShow show file whose lyrics are the public-domain "Holy, Holy, Holy".

use proworship_ai::lyrics::LyricsCache;
use proworship_model::Show;

fn load_fixture(name: &str) -> (String, Show) {
    let path = format!(
        "{}/../proworship-model/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    let raw = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let arr = value.as_array().unwrap();
    let id = arr[0].as_str().unwrap().to_string();
    let show: Show = serde_json::from_value(arr[1].clone()).unwrap();
    (id, show)
}

#[test]
fn matches_every_section_of_a_real_song_correctly() {
    let shows = vec![load_fixture("holy_holy_holy.show.json")];
    let cache = LyricsCache::build(&shows);

    let verse = cache.search("early in the morning our song shall rise to thee", None);
    assert_eq!(verse.as_ref().map(|m| m.group.as_str()), Some("Verse"));
    assert!(verse.unwrap().confidence >= 90);

    let chorus = cache.search(
        "casting down their golden crowns around the glassy sea",
        None,
    );
    assert_eq!(chorus.as_ref().map(|m| m.group.as_str()), Some("Chorus"));
    assert!(chorus.unwrap().confidence >= 90);

    let bridge1 = cache.search("though the eye of sinful man thy glory may not see", None);
    assert_eq!(bridge1.as_ref().map(|m| m.group.as_str()), Some("Bridge"));

    let bridge2 = cache.search(
        "all thy works shall praise thy name in earth and sky and sea",
        None,
    );
    assert_eq!(bridge2.as_ref().map(|m| m.group.as_str()), Some("Bridge"));
}

#[test]
fn rejects_unrelated_speech_even_with_a_tiny_library() {
    // This is the exact false-positive case the stopword fix was added for this session:
    // a tiny single-song library previously let "let's"/"the"/"of" coincidentally clear
    // the match threshold against an unrelated announcement.
    let shows = vec![load_fixture("holy_holy_holy.show.json")];
    let cache = LyricsCache::build(&shows);

    let result = cache.search(
        "okay let's move on to the next part of the service now",
        None,
    );
    assert_eq!(
        result, None,
        "unrelated announcement must not match, got {result:?}"
    );
}

#[test]
fn sticky_preference_favors_the_currently_playing_song() {
    let (id_a, show_a) = load_fixture("holy_holy_holy.show.json");
    let (id_b, show_b) = load_fixture("it_is_well.show.json");
    let cache = LyricsCache::build(&[(id_a.clone(), show_a), (id_b, show_b)]);

    let result = cache.search(
        "casting down their golden crowns around the glassy sea",
        Some(&id_a),
    );
    assert_eq!(result.map(|m| m.show_id), Some(id_a));
}

#[test]
fn multi_show_library_still_matches_the_right_song() {
    // "It Is Well with My Soul" and "Holy, Holy, Holy" are both category "song" - this confirms
    // the cache correctly builds and searches across multiple indexed shows at once (not
    // just the single-show case above), with the query taken from only one of them.
    let shows = vec![
        load_fixture("holy_holy_holy.show.json"),
        load_fixture("it_is_well.show.json"),
    ];
    let cache = LyricsCache::build(&shows);

    let result = cache.search(
        "holy holy holy all the saints adore thee casting down their golden crowns",
        None,
    );
    assert_eq!(
        result.map(|m| m.show_name),
        Some("Holy, Holy, Holy".to_string())
    );
}

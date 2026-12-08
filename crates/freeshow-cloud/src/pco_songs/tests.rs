use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;

use super::sections::{merge_chart, Section};
use super::{fetch_song_source_at, song_to_show, SongSource};
use crate::pco::parse_plan_items;

#[test]
fn retains_chords_from_an_unlabelled_chart_with_a_general_api_section() {
    let source = SongSource {
        chord_chart: merge_chart(
            "[G]There will be joy",
            vec![Section {
                label: "General".into(),
                lyrics: "There will be joy".into(),
                repeat: 1,
            }],
        ),
        ..SongSource::default()
    };
    let show = song_to_show(&source, "songs").unwrap();
    let slide = show.slides.values().next().unwrap();
    assert_eq!(slide.group.as_deref(), Some("General"));
    let line = &slide.items[0].lines.as_ref().unwrap()[0];
    assert_eq!(line.text[0].value, "There will be joy");
    assert_eq!(line.chords.as_ref().unwrap()[0].key, "G");
}

fn serve(
    requests: Vec<(&'static str, &'static str, serde_json::Value)>,
) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}/services/v2", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        for (path, status, response) in requests {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut connection = loop {
                match listener.accept() {
                    Ok((connection, _)) => break connection,
                    Err(err)
                        if err.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(err) => panic!("Accepting request for {path}: {err}"),
                }
            };
            // macOS: accepted sockets inherit the listener's non-blocking mode.
            connection.set_nonblocking(false).unwrap();
            connection
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut headers = BufReader::new(&mut connection);
            let mut line = String::new();
            headers.read_line(&mut line).unwrap();
            assert_eq!(line.trim_end(), format!("GET /services/v2{path} HTTP/1.1"));
            let mut has_auth = false;
            loop {
                line.clear();
                if headers.read_line(&mut line).unwrap() == 0 || line.trim().is_empty() {
                    break;
                }
                has_auth |= line
                    .trim_end()
                    .eq_ignore_ascii_case("authorization: Bearer test-token");
            }
            assert!(has_auth);
            let response = response.to_string();
            write!(connection, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()).unwrap();
        }
    });
    (base, server)
}

#[tokio::test]
async fn fetches_and_merges_a_song_arrangement_with_plan_overrides() {
    let (base, server) = serve(vec![
        (
            "/service_types/type/plans/plan/items/item/song",
            "200 OK",
            json!({"data": {"id":"song", "attributes": {
                "title":"Mock song", "author":"Jane Smith", "ccli_number":4321, "copyright":"Mock Music"
            }}}),
        ),
        (
            "/songs/song/arrangements/arrangement",
            "200 OK",
            json!({"data": {"id":"arrangement", "attributes": {
                "name":"Acoustic", "chord_chart_key":"A", "sequence":["Verse 1"],
                "chord_chart":"Verse 1:\n[G]The chart has chords\n[Bridge]\nA chart-only bridge",
                "lyrics":"<p>Fallback lyrics</p>"
            }}}),
        ),
        (
            "/songs/song/arrangements/arrangement/sections",
            "200 OK",
            json!({"data": [{"attributes":{"sections":[
                {"label":"General", "lyrics":"Ignore this placeholder"},
                {"label":"V1", "lyrics":"Use chart lyrics instead"},
                {"label":"Chorus 1", "lyrics":"The API has the chorus"}
            ]}}]}),
        ),
    ]);
    let item = parse_plan_items(&json!({"data": [{
        "id":"item", "attributes":{"item_type":"song", "key_name":"D"},
        "relationships":{"song":{"data":{"id":"song"}}, "arrangement":{"data":{"id":"arrangement"}}},
        "custom_arrangement_sequence":["Chorus", "V1", "Bridge", "Chorus"]
    }]})).unwrap().pop().unwrap();
    let result = fetch_song_source_at(&base, "test-token", "type", "plan", &item).await;
    server.join().unwrap();
    let source = result.unwrap().unwrap();
    assert_eq!(source.song_id, "song");
    assert_eq!(source.arrangement_id.as_deref(), Some("arrangement"));
    assert_eq!(source.title, "Mock song");
    assert_eq!(source.author.as_deref(), Some("Jane Smith"));
    assert_eq!(source.ccli.as_deref(), Some("4321"));
    assert_eq!(source.copyright.as_deref(), Some("Mock Music"));
    assert_eq!(source.key.as_deref(), Some("D"));
    assert_eq!(source.arrangement_name.as_deref(), Some("Acoustic"));
    assert_eq!(source.lyrics.as_deref(), Some("<p>Fallback lyrics</p>"));
    assert_eq!(source.sequence, ["Chorus", "V1", "Bridge", "Chorus"]);
    assert!(!source.chord_chart.as_deref().unwrap().contains("General"));

    let show = song_to_show(&source, "songs").unwrap();
    let layout = &show.layouts[&show.settings.active_layout].slides;
    assert_eq!(layout.len(), 4);
    assert_eq!(layout[0].id, layout[3].id);
    let first_line = |index: usize| {
        &show.slides[&layout[index].id].items[0]
            .lines
            .as_ref()
            .unwrap()[0]
    };
    assert_eq!(first_line(0).text[0].value, "The API has the chorus");
    assert_eq!(first_line(1).text[0].value, "The chart has chords");
    assert_eq!(first_line(1).chords.as_ref().unwrap()[0].key, "G");
    assert_eq!(first_line(2).text[0].value, "A chart-only bridge");
}

#[tokio::test]
async fn sections_are_optional_and_arrangement_sequence_is_the_default() {
    let (base, server) = serve(vec![
        (
            "/service_types/type/plans/plan/items/item/song",
            "200 OK",
            json!({"data":{"id":"song", "attributes":{"title":"Mock song"}}}),
        ),
        (
            "/songs/song/arrangements/arrangement",
            "200 OK",
            json!({"data":{"id":"arrangement", "attributes":{
                "sequence":["Outro", "Verse"], "chord_chart_key":"B",
                "chord_chart":"[Verse]\n[G]Verse lyric\n[Outro]\nGoodbye"
            }}}),
        ),
        (
            "/songs/song/arrangements/arrangement/sections",
            "404 Not Found",
            json!({}),
        ),
    ]);
    let item = parse_plan_items(&json!({"data": [{
        "id":"item", "attributes":{"item_type":"song", "song_id":"song", "arrangement_id":"arrangement"}
    }]})).unwrap().pop().unwrap();
    let result = fetch_song_source_at(&base, "test-token", "type", "plan", &item).await;
    server.join().unwrap();
    let source = result.unwrap().unwrap();
    assert_eq!(source.sequence, ["Outro", "Verse"]);
    assert_eq!(source.key.as_deref(), Some("B"));
    let show = song_to_show(&source, "songs").unwrap();
    let layout = &show.layouts[&show.settings.active_layout].slides;
    assert_eq!(show.slides[&layout[0].id].group.as_deref(), Some("Outro"));
}

#[tokio::test]
async fn a_non_song_item_skips_network_requests() {
    let item =
        parse_plan_items(&json!({"data":[{"id":"item", "attributes":{"item_type":"header"}}]}))
            .unwrap()
            .pop()
            .unwrap();
    assert!(
        fetch_song_source_at("invalid mock URL", "test-token", "type", "plan", &item)
            .await
            .unwrap()
            .is_none()
    );
}

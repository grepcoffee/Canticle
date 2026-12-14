use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rosc::{OscMessage, OscPacket, OscType};
use serde_json::{json, Value};

use crate::client::parse_composition;
use crate::connection::Timing;
use crate::{
    Client, ClipTextOutcome, Command, Connection, LinkState, ProbeResult, ResolumeConfig, Status,
};

const COMPOSITION: &str = include_str!("../tests/fixtures/composition.json");
const CLIP_ID: i64 = 1641549604745;
const LAYER_ID: i64 = 1641549604807;
const DECK_ID: i64 = 1641549604727;
const COLUMN_ID: i64 = 1641549605448;
const THUMBNAIL: &[u8] = b"\x89PNG\r\n\x1a\n";
const TEXT_CLIP_ID: i64 = 1641549609001;
const TEXT_PARAM_ID: i64 = 1641549609077;
const TEXT_CLIP: &str = r#"{
    "id": 1641549609001,
    "name": {"value": "Lyrics"},
    "video": {
        "opacity": {"id": 1641549609050, "valuetype": "ParamRange", "value": 1.0},
        "sourceparams": {
            "Font": {"id": 1641549609076, "valuetype": "ParamChoice", "value": "Arial"},
            "Text": {"id": 1641549609077, "valuetype": "ParamText", "value": ""},
            "Size": {"id": 1641549609078, "valuetype": "ParamRange", "value": 0.5}
        }
    }
}"#;

#[test]
fn parses_composition_and_preserves_grid_positions() {
    let data: Value = serde_json::from_str(COMPOSITION).unwrap();
    let composition = parse_composition(&data).unwrap();
    assert_eq!(composition.name, "Sunday");
    assert_eq!(composition.master, Some(0.75));
    assert_eq!(composition.bpm, Some(118.5));
    let bottom = &composition.layers[0];
    assert_eq!(
        (bottom.id, bottom.name.as_str(), bottom.opacity),
        (LAYER_ID, "Background", 0.4)
    );
    assert!(!bottom.clips[0].has_media);
    assert!(!bottom.clips[0].connected);
    assert_eq!(bottom.clips[1].id, CLIP_ID);
    assert_eq!(bottom.clips[1].name, "Clouds");
    assert!(bottom.clips[1].has_media && bottom.clips[1].connected);
    let disconnected = &composition.layers[1].clips[0];
    assert!(disconnected.has_media && !disconnected.connected);
    assert_eq!(composition.columns[1].id, COLUMN_ID);
    assert!(!composition.columns[0].connected);
    assert!(composition.columns[1].connected);
    assert_eq!(composition.decks[0].id, DECK_ID);
    assert!(composition.decks[0].selected);
}

#[test]
fn tolerates_partial_composition_data() {
    let composition = parse_composition(&json!({
        "master": "0.5",
        "layers": [
            null,
            { "id": "123", "clips": [null, { "id": "456", "name": "Still", "audio": {} }] }
        ],
        "decks": null
    }))
    .unwrap();
    assert_eq!(composition.master, Some(0.5));
    assert_eq!(composition.layers.len(), 2);
    assert_eq!(composition.layers[1].id, 123);
    assert_eq!(composition.layers[1].clips.len(), 2);
    assert_eq!(composition.layers[1].clips[1].id, 456);
    assert!(composition.layers[1].clips[1].has_media);
    assert!(composition.decks.is_empty());
    assert!(parse_composition(&Value::Null).is_err());
}

#[test]
fn sends_arena_rest_requests() {
    let server = FakeArena::start();
    let client = Client::new(server.config());
    assert_eq!(client.product().unwrap(), "Arena 7.29.0");
    assert_eq!(client.composition().unwrap().layers[0].id, LAYER_ID);
    assert_eq!(client.thumbnail(CLIP_ID).unwrap(), THUMBNAIL);
    assert_eq!(server.request().path, "/api/v1/product");
    assert_eq!(server.request().path, "/api/v1/composition");
    assert_eq!(
        server.request().path,
        format!("/api/v1/composition/clips/by-id/{CLIP_ID}/thumbnail")
    );

    for (command, route) in [
        (
            Command::ConnectClip(CLIP_ID),
            format!("/composition/clips/by-id/{CLIP_ID}/connect"),
        ),
        (Command::DisconnectAll, "/composition/disconnect-all".into()),
        (
            Command::ConnectColumn(COLUMN_ID),
            format!("/composition/columns/by-id/{COLUMN_ID}/connect"),
        ),
        (
            Command::ClearLayer(LAYER_ID),
            format!("/composition/layers/by-id/{LAYER_ID}/clear"),
        ),
        (
            Command::SelectDeck(DECK_ID),
            format!("/composition/decks/by-id/{DECK_ID}/select"),
        ),
        (
            Command::TapTempo,
            "/parameter/by-id/1865335878211/trigger".into(),
        ),
        (
            Command::NudgeTempo(true),
            "/parameter/by-id/1865335878212/trigger".into(),
        ),
        (
            Command::NudgeTempo(false),
            "/parameter/by-id/1865335878213/trigger".into(),
        ),
        (
            Command::ResyncTempo,
            "/parameter/by-id/1865335878214/trigger".into(),
        ),
    ] {
        client.run(&command, None).unwrap();
        if matches!(
            command,
            Command::TapTempo | Command::NudgeTempo(_) | Command::ResyncTempo
        ) {
            assert_eq!(server.request().path, "/api/v1/composition");
        }
        let request = server.request();
        assert_eq!(request.method, "POST");
        assert_eq!(request.path, format!("/api/v1{route}"));
        assert!(request.body.is_empty());
    }

    for (command, route, expected) in [
        (
            Command::SetLayerOpacity(LAYER_ID, 0.25),
            format!("/composition/layers/by-id/{LAYER_ID}"),
            json!({ "video": { "opacity": { "value": 0.25 } } }),
        ),
        (
            Command::SetMaster(1.2),
            "/composition".into(),
            json!({ "master": { "value": 1.0 } }),
        ),
        (
            Command::SetTempo(126.5),
            "/parameter/by-id/1865335878210".into(),
            json!({ "value": 126.5 }),
        ),
    ] {
        client.run(&command, None).unwrap();
        if matches!(command, Command::SetTempo(_)) {
            assert_eq!(server.request().path, "/api/v1/composition");
        }
        let request = server.request();
        assert_eq!(request.method, "PUT");
        assert_eq!(request.path, format!("/api/v1{route}"));
        assert_eq!(
            serde_json::from_slice::<Value>(&request.body).unwrap(),
            expected
        );
    }
}

#[test]
fn falls_back_to_one_based_osc_when_rest_is_closed() {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let receiver = udp_receiver();
    let client = Client::new(ResolumeConfig {
        rest_port: port,
        osc_port: receiver.local_addr().unwrap().port(),
        ..ResolumeConfig::default()
    });
    let composition = parse_composition(&serde_json::from_str(COMPOSITION).unwrap()).unwrap();

    for (command, path, argument) in [
        (
            Command::ConnectClip(CLIP_ID),
            "/composition/layers/1/clips/2/connect",
            OscType::Int(1),
        ),
        (
            Command::ConnectClip(1641549604746),
            "/composition/layers/2/clips/1/connect",
            OscType::Int(1),
        ),
        (
            Command::ConnectColumn(COLUMN_ID),
            "/composition/columns/2/connect",
            OscType::Int(1),
        ),
        (
            Command::ClearLayer(LAYER_ID),
            "/composition/layers/1/clear",
            OscType::Int(1),
        ),
        (
            Command::SetLayerOpacity(LAYER_ID, 0.5),
            "/composition/layers/1/video/opacity",
            OscType::Float(0.5),
        ),
        (
            Command::DisconnectAll,
            "/composition/disconnectall",
            OscType::Int(1),
        ),
        (
            Command::TapTempo,
            "/composition/tempocontroller/tempotap",
            OscType::Int(1),
        ),
        (
            Command::NudgeTempo(true),
            "/composition/tempocontroller/tempopush",
            OscType::Int(1),
        ),
        (
            Command::NudgeTempo(false),
            "/composition/tempocontroller/tempopull",
            OscType::Int(1),
        ),
        (
            Command::ResyncTempo,
            "/composition/tempocontroller/resync",
            OscType::Int(1),
        ),
    ] {
        client.run(&command, Some(&composition)).unwrap();
        let receive = || {
            let mut buffer = [0; 256];
            let count = receiver.recv(&mut buffer).unwrap();
            rosc::decoder::decode_udp(&buffer[..count]).unwrap().1
        };
        let message = |argument| {
            OscPacket::Message(OscMessage {
                addr: path.into(),
                args: vec![argument],
            })
        };
        assert_eq!(receive(), message(argument));
        // Push and pull are held buttons in Arena, so each press is followed by a release.
        if matches!(command, Command::NudgeTempo(_)) {
            assert_eq!(receive(), message(OscType::Int(0)));
        }
    }
}

#[test]
fn sets_a_text_block_clip_text_by_parameter_id() {
    let server = FakeArena::start();
    let client = Client::new(server.config());
    // Public-domain hymn text (Isaac Watts, 1719).
    let verse = "Joy to the world! The Lord is come;\nLet earth receive her King";
    for text in [verse, ""] {
        client
            .run(&Command::SetClipText(TEXT_CLIP_ID, text.into()), None)
            .unwrap();
        assert_eq!(
            server.request().path,
            format!("/api/v1/composition/clips/by-id/{TEXT_CLIP_ID}")
        );
        let request = server.request();
        assert_eq!(request.method, "PUT");
        assert_eq!(
            request.path,
            format!("/api/v1/parameter/by-id/{TEXT_PARAM_ID}")
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&request.body).unwrap(),
            json!({ "value": text })
        );
    }

    // A clip without a text source is reported, never written.
    let error = client
        .run(&Command::SetClipText(CLIP_ID, "Amen".into()), None)
        .unwrap_err();
    assert_eq!(
        server.request().path,
        format!("/api/v1/composition/clips/by-id/{CLIP_ID}")
    );
    assert!(
        format!("{error:#}").contains("HTTP 404")
            || format!("{error:#}").contains("no text parameter")
    );
}

#[test]
fn marks_clips_with_a_text_source() {
    let text_clip: Value = serde_json::from_str(TEXT_CLIP).unwrap();
    let composition = parse_composition(&json!({
        "layers": [{ "id": 1, "clips": [
            text_clip,
            { "id": 2, "name": "Clouds", "video": { "sourceparams": {
                "Speed": { "id": 3, "valuetype": "ParamRange" }
            } } },
            { "id": 4, "connected": { "value": "Empty" } }
        ] }]
    }))
    .unwrap();
    let clips = &composition.layers[0].clips;
    assert!(clips[0].has_media && clips[0].has_text, "Text Block clip");
    assert!(clips[1].has_media && !clips[1].has_text, "video clip");
    assert!(!clips[2].has_media && !clips[2].has_text, "empty slot");
    let fixture = parse_composition(&serde_json::from_str(COMPOSITION).unwrap()).unwrap();
    assert!(fixture
        .layers
        .iter()
        .flat_map(|layer| &layer.clips)
        .all(|clip| !clip.has_text));
}

#[test]
fn connection_reports_each_clip_text_outcome() {
    let server = FakeArena::start();
    let connection = Connection::start(server.config(), Box::new(|| {}));
    connection.send(Command::SetClipText(TEXT_CLIP_ID, "Amen".into()));
    // A video clip has no text parameter: Arena never gets the words.
    connection.send(Command::SetClipText(CLIP_ID, "Amen".into()));
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut outcomes = Vec::new();
    while outcomes.len() < 2 && Instant::now() < deadline {
        outcomes.extend(connection.take_clip_text_outcomes());
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        outcomes[0],
        ClipTextOutcome {
            clip: TEXT_CLIP_ID,
            text: "Amen".into(),
            error: None
        }
    );
    assert_eq!(
        (outcomes[1].clip, outcomes[1].text.as_str()),
        (CLIP_ID, "Amen")
    );
    assert!(outcomes[1].error.is_some(), "a refused write is reported");
    assert!(
        connection.take_clip_text_outcomes().is_empty(),
        "outcomes are drained once"
    );
}

#[test]
fn finds_text_parameters_by_name_then_type() {
    let clip: Value = serde_json::from_str(TEXT_CLIP).unwrap();
    assert_eq!(
        crate::client::clip_text_parameter(&clip),
        Some(TEXT_PARAM_ID)
    );
    let renamed = json!({ "video": { "sourceparams": {
        "Size": { "id": 1, "valuetype": "ParamRange" },
        "Lines": { "id": "2", "valuetype": "ParamText" }
    } } });
    assert_eq!(crate::client::clip_text_parameter(&renamed), Some(2));
    assert_eq!(
        crate::client::clip_text_parameter(&json!({ "video": {} })),
        None
    );
}

#[test]
fn reports_http_error_without_osc_fallback() {
    let server = FakeArena::start();
    let receiver = udp_receiver();
    receiver
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let client = Client::new(ResolumeConfig {
        osc_port: receiver.local_addr().unwrap().port(),
        ..server.config()
    });
    let composition =
        parse_composition(&json!({ "layers": [{ "clips": [{ "id": 404 }] }] })).unwrap();
    let error = client
        .run(&Command::ConnectClip(404), Some(&composition))
        .unwrap_err();
    assert!(error.to_string().contains("HTTP 404"));
    let error = receiver.recv(&mut [0; 256]).unwrap_err();
    assert!(matches!(
        error.kind(),
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
    ));
}

#[test]
fn connection_publishes_composition_and_thumbnails_and_runs_queued_commands() {
    let server = FakeArena::start();
    let (repaint, updates) = mpsc::channel();
    let connection =
        Connection::start(server.config(), Box::new(move || repaint.send(()).unwrap()));
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        updates
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap();
        let status = connection.status();
        if status.thumbnails.len() == 2 {
            assert_eq!(
                status.state,
                LinkState::Online {
                    product: "Arena 7.29.0".into()
                }
            );
            assert_eq!(status.composition.unwrap().name, "Sunday");
            assert_eq!(status.thumbnails[&CLIP_ID].as_slice(), THUMBNAIL);
            break;
        }
    }
    connection.send(Command::ConnectClip(CLIP_ID));
    connection.send(Command::DisconnectAll);
    connection.send(Command::Refresh);

    let mut posts = Vec::new();
    let mut thumbnails = Vec::new();
    let mut polls = 0;
    while posts.len() < 2 || polls < 2 {
        let request = server.request();
        if request.method == "POST" {
            posts.push(request.path);
        } else if request.path.ends_with("/thumbnail") {
            thumbnails.push(request.path);
        } else if request.path == "/api/v1/composition" {
            polls += 1;
        }
    }
    drop(connection);
    assert_eq!(
        posts,
        [
            format!("/api/v1/composition/clips/by-id/{CLIP_ID}/connect"),
            "/api/v1/composition/disconnect-all".into(),
        ]
    );
    assert_eq!(
        thumbnails,
        [
            format!("/api/v1/composition/clips/by-id/{CLIP_ID}/thumbnail"),
            "/api/v1/composition/clips/by-id/1641549604746/thumbnail".into(),
        ]
    );
    assert!(matches!(
        updates.try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    ));
}

fn udp_receiver() -> UdpSocket {
    let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
    receiver
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    receiver
}

struct Request {
    method: String,
    path: String,
    body: Vec<u8>,
}

struct FakeArena {
    address: SocketAddr,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    requests: mpsc::Receiver<Request>,
    worker: Option<JoinHandle<()>>,
}

impl FakeArena {
    fn start() -> Self {
        Self::start_on(0)
    }

    /// Listen on `port` (0 = any free port); used to bring "Arena" back on the same port.
    fn start_on(port: u16) -> Self {
        Self::serve(port, COMPOSITION)
    }

    /// A mock Arena answering `GET /composition` with `composition`.
    fn serve(port: u16, composition: &'static str) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
        let address = listener.local_addr().unwrap();
        let (send, requests) = mpsc::channel();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let worker_stop = std::sync::Arc::clone(&stop);
        let worker = thread::spawn(move || {
            for stream in listener.incoming() {
                if worker_stop.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                let mut stream = stream.unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                // A bare TCP connect (the connection test's first step) sends nothing.
                let Some(request) = read_request(&stream) else {
                    continue;
                };
                let (status, content_type, body): (&str, &str, &[u8]) =
                    match (request.method.as_str(), request.path.as_str()) {
                        ("GET", "/api/v1/product") => (
                            "200 OK",
                            "application/json",
                            br#"{"name":"Arena","major":7,"minor":29,"micro":0,"revision":1}"#,
                        ),
                        ("GET", "/api/v1/composition") => {
                            ("200 OK", "application/json", composition.as_bytes())
                        }
                        ("GET", path) if path.ends_with("/thumbnail") => {
                            ("200 OK", "image/png", THUMBNAIL)
                        }
                        ("GET", "/api/v1/composition/clips/by-id/1641549609001") => {
                            ("200 OK", "application/json", TEXT_CLIP.as_bytes())
                        }
                        ("POST", "/api/v1/composition/clips/by-id/404/connect") => {
                            ("404 Not Found", "text/plain", b"")
                        }
                        ("POST" | "PUT", _) => ("204 No Content", "text/plain", b""),
                        _ => ("404 Not Found", "text/plain", b""),
                    };
                send.send(request).unwrap();
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                ).unwrap();
                stream.write_all(body).unwrap();
            }
        });
        Self {
            address,
            stop,
            requests,
            worker: Some(worker),
        }
    }

    fn config(&self) -> ResolumeConfig {
        ResolumeConfig {
            rest_port: self.address.port(),
            ..ResolumeConfig::default()
        }
    }

    /// The same mock, configured as Arena on "another computer": remote timeouts and a
    /// non-default REST port (stands in for a LAN host; no traffic leaves loopback).
    fn remote_config(&self) -> ResolumeConfig {
        ResolumeConfig {
            // Pinned to IPv4, where the mock listens (see `localhost_is_tried_over_ipv4_first`).
            host: "127.0.0.1".into(),
            remote: true,
            ..self.config()
        }
    }

    fn request(&self) -> Request {
        self.requests.recv_timeout(Duration::from_secs(3)).unwrap()
    }
}

impl Drop for FakeArena {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        drop(TcpStream::connect(self.address));
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn read_request(stream: &TcpStream) -> Option<Request> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap() == 0 {
        return None;
    }
    let mut fields = line.split_whitespace();
    let method = fields.next().unwrap().to_owned();
    let path = fields.next().unwrap().to_owned();
    let mut length = 0;
    loop {
        line.clear();
        reader.read_line(&mut line).unwrap();
        if line.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("Content-Length") {
                length = value.trim().parse().unwrap();
            }
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    Some(Request { method, path, body })
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Poll `connection` until `done` accepts its status, or panic after `within`.
fn wait_for(connection: &Connection, within: Duration, done: impl Fn(&Status) -> bool) -> Status {
    let deadline = Instant::now() + within;
    loop {
        let status = connection.status();
        if done(&status) {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "timed out; last state {:?}",
            status.state
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn remote_client_drives_arena_on_a_non_default_port() {
    let server = FakeArena::start();
    let config = server.remote_config();
    assert_ne!(config.rest_port, ResolumeConfig::default().rest_port);
    let client = Client::new(config);
    assert_eq!(client.product().unwrap(), "Arena 7.29.0");
    assert_eq!(server.request().path, "/api/v1/product");
    client.run(&Command::SetTempo(72.0), None).unwrap();
    assert_eq!(server.request().path, "/api/v1/composition");
    assert_eq!(
        server.request().path,
        "/api/v1/parameter/by-id/1865335878210"
    );
    client
        .run(
            &Command::SetClipText(TEXT_CLIP_ID, "Amazing grace".into()),
            None,
        )
        .unwrap();
    assert_eq!(
        server.request().path,
        format!("/api/v1/composition/clips/by-id/{TEXT_CLIP_ID}")
    );
    let request = server.request();
    assert_eq!(
        request.path,
        format!("/api/v1/parameter/by-id/{TEXT_PARAM_ID}")
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&request.body).unwrap(),
        json!({ "value": "Amazing grace" })
    );
}

#[test]
fn remote_osc_fallback_uses_the_configured_host_and_port() {
    let receiver = udp_receiver();
    let client = Client::new(ResolumeConfig {
        host: " 127.0.0.1 ".into(),
        rest_port: free_port(),
        osc_port: receiver.local_addr().unwrap().port(),
        remote: true,
    });
    client.run(&Command::TapTempo, None).unwrap();
    let mut buffer = [0; 256];
    let size = receiver.recv(&mut buffer).unwrap();
    let (_, packet) = rosc::decoder::decode_udp(&buffer[..size]).unwrap();
    let OscPacket::Message(message) = packet else {
        panic!("expected a message")
    };
    assert_eq!(message.addr, "/composition/tempocontroller/tempotap");
}

#[test]
fn probe_names_what_answered() {
    let short = Duration::from_millis(400);
    let server = FakeArena::start();
    assert_eq!(
        Client::new(server.remote_config()).probe_within(short),
        ProbeResult::Reachable {
            product: "Arena 7.29.0".into()
        }
    );

    let closed = ResolumeConfig {
        rest_port: free_port(),
        ..server.remote_config()
    };
    assert_eq!(
        Client::new(closed).probe_within(short),
        ProbeResult::WebserverOff
    );

    let empty = ResolumeConfig {
        host: "  ".into(),
        ..server.remote_config()
    };
    assert!(matches!(
        Client::new(empty).probe_within(short),
        ProbeResult::HostNotFound(_)
    ));

    // Some other web server on the port (a router page, another app).
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let other_port = other.local_addr().unwrap().port();
    let other_worker = thread::spawn(move || {
        // The probe's bare TCP connect comes first and sends nothing: answer the request.
        let mut stream = loop {
            let (stream, _) = other.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            if read_request(&stream).is_some() {
                break stream;
            }
        };
        let body = b"<html>router</html>";
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .unwrap();
        stream.write_all(body).unwrap();
    });
    let wrong = ResolumeConfig {
        rest_port: other_port,
        ..server.remote_config()
    };
    assert!(matches!(
        Client::new(wrong).probe_within(short),
        ProbeResult::WrongPort(_)
    ));
    other_worker.join().unwrap();

    // Accepts the connection, never answers: a hung Arena or a filtering proxy.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let silent_config = ResolumeConfig {
        rest_port: silent.local_addr().unwrap().port(),
        ..server.remote_config()
    };
    assert_eq!(
        Client::new(silent_config).probe_within(short),
        ProbeResult::Timeout
    );
    drop(silent);
}

#[test]
fn remote_connection_reconnects_after_arena_restarts() {
    let server = FakeArena::start();
    let port = server.address.port();
    let timing = Timing {
        online: Duration::from_millis(50),
        offline: Duration::from_millis(50),
        reconnect: Duration::from_millis(50),
        reconnect_grace: Duration::from_secs(30),
        stale_cue: Duration::from_millis(1500),
    };
    let connection = Connection::start_with(server.remote_config(), timing, Box::new(|| {}));
    wait_for(&connection, Duration::from_secs(5), |status| {
        matches!(status.state, LinkState::Online { .. })
    });

    // Arena quits (or the Wi-Fi drops): keep the composition and keep retrying.
    drop(server);
    let status = wait_for(&connection, Duration::from_secs(10), |status| {
        matches!(status.state, LinkState::Reconnecting(_))
    });
    assert_eq!(
        status.composition.unwrap().name,
        "Sunday",
        "composition kept"
    );
    assert!(!connection.is_online());

    // Arena is back on the same port.
    let _server = FakeArena::start_on(port);
    wait_for(&connection, Duration::from_secs(10), |status| {
        matches!(status.state, LinkState::Online { .. })
    });
}

#[test]
fn reconnecting_becomes_offline_after_the_grace_period() {
    let server = FakeArena::start();
    let timing = Timing {
        online: Duration::from_millis(50),
        offline: Duration::from_millis(50),
        reconnect: Duration::from_millis(50),
        reconnect_grace: Duration::from_millis(300),
        stale_cue: Duration::from_millis(1500),
    };
    let connection = Connection::start_with(server.remote_config(), timing, Box::new(|| {}));
    wait_for(&connection, Duration::from_secs(5), |status| {
        matches!(status.state, LinkState::Online { .. })
    });
    drop(server);
    wait_for(&connection, Duration::from_secs(10), |status| {
        matches!(status.state, LinkState::Offline(_))
    });
}

fn fast_timing(stale_cue: Duration) -> Timing {
    Timing {
        online: Duration::from_millis(50),
        offline: Duration::from_millis(50),
        reconnect: Duration::from_millis(50),
        reconnect_grace: Duration::from_secs(30),
        stale_cue,
    }
}

/// Requests the mock received within `within`; none of them may be a POST.
fn assert_no_posts(server: &FakeArena, within: Duration) {
    let deadline = Instant::now() + within;
    while let Ok(request) = server
        .requests
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
    {
        assert_ne!(
            request.method, "POST",
            "late cue reached Arena: {}",
            request.path
        );
    }
}

#[test]
fn a_cue_sent_while_arena_is_down_is_not_fired_when_it_returns() {
    let osc = udp_receiver();
    let server = FakeArena::start();
    let port = server.address.port();
    let config = ResolumeConfig {
        osc_port: osc.local_addr().unwrap().port(),
        ..server.remote_config()
    };
    let connection = Connection::start_with(
        config,
        fast_timing(Duration::from_millis(1500)),
        Box::new(|| {}),
    );
    wait_for(&connection, Duration::from_secs(5), |status| {
        matches!(status.state, LinkState::Online { .. })
    });

    drop(server);
    wait_for(&connection, Duration::from_secs(10), |status| {
        matches!(status.state, LinkState::Reconnecting(_))
    });
    connection.send(Command::ConnectClip(CLIP_ID));
    // Not answering: the cue goes out over OSC at once (lost if Arena is really gone)...
    let mut buffer = [0; 256];
    let size = osc.recv(&mut buffer).unwrap_or_else(|error| {
        panic!(
            "no OSC cue ({error}); worker error: {:?}",
            connection.status().last_error
        )
    });
    let (_, packet) = rosc::decoder::decode_udp(&buffer[..size]).unwrap();
    let OscPacket::Message(message) = packet else {
        panic!("expected a message")
    };
    assert_eq!(message.addr, "/composition/layers/1/clips/2/connect");

    // ...and is never replayed over REST when Arena comes back.
    let server = FakeArena::start_on(port);
    wait_for(&connection, Duration::from_secs(10), |status| {
        matches!(status.state, LinkState::Online { .. })
    });
    assert_no_posts(&server, Duration::from_millis(500));
}

#[test]
fn a_cue_held_up_behind_a_hung_poll_is_dropped() {
    let osc = udp_receiver();
    osc.set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    let server = FakeArena::start();
    let port = server.address.port();
    let config = ResolumeConfig {
        osc_port: osc.local_addr().unwrap().port(),
        ..server.remote_config()
    };
    let connection = Connection::start_with(
        config,
        fast_timing(Duration::from_millis(300)),
        Box::new(|| {}),
    );
    wait_for(&connection, Duration::from_secs(5), |status| {
        matches!(status.state, LinkState::Online { .. })
    });

    // Arena hangs: it accepts the poll's connection and never answers.
    drop(server);
    let hung = TcpListener::bind(("127.0.0.1", port)).unwrap();
    let (accepted, polled) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let hung_worker = thread::spawn(move || {
        let (stream, _) = hung.accept().unwrap();
        accepted.send(()).unwrap();
        let _ = released.recv();
        drop((stream, hung));
    });
    polled.recv_timeout(Duration::from_secs(5)).unwrap();
    // The worker is stuck in that poll; this cue waits behind it.
    connection.send(Command::ConnectClip(CLIP_ID));
    let status = wait_for(&connection, Duration::from_secs(10), |status| {
        status.last_error.is_some()
    });
    assert_eq!(
        status.last_error.as_deref(),
        Some(crate::connection::DROPPED_CUE)
    );
    release.send(()).unwrap();
    hung_worker.join().unwrap();

    let server = FakeArena::start_on(port);
    wait_for(&connection, Duration::from_secs(10), |status| {
        matches!(status.state, LinkState::Online { .. })
    });
    assert_no_posts(&server, Duration::from_millis(500));
    assert!(
        osc.recv(&mut [0; 256]).is_err(),
        "dropped cue went out over OSC"
    );
}

#[test]
fn values_are_not_cues() {
    assert!(Command::ConnectClip(1).is_cue());
    assert!(Command::SelectDeck(1).is_cue());
    assert!(Command::SetMaster(0.5).is_cue());
    assert!(!Command::SetTempo(120.0).is_cue());
    assert!(!Command::SetClipText(1, "x".into()).is_cue());
    assert!(!Command::Refresh.is_cue());
}

#[test]
fn test_connection_gives_up_at_its_overall_deadline() {
    // Accepts the connection, never answers; each step alone would wait far longer.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let config = ResolumeConfig {
        host: "127.0.0.1".into(),
        rest_port: silent.local_addr().unwrap().port(),
        remote: true,
        ..ResolumeConfig::default()
    };
    let started = Instant::now();
    let result =
        Client::new(config).probe_with(Duration::from_secs(30), Duration::from_millis(500));
    assert_eq!(result, ProbeResult::Timeout);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "took {:?}",
        started.elapsed()
    );
    drop(silent);
}

#[test]
fn localhost_is_tried_over_ipv4_first() {
    // `localhost` often resolves to ::1 first; the mock, like Arena, listens on IPv4 only.
    let server = FakeArena::start();
    let config = ResolumeConfig {
        host: "localhost".into(),
        ..server.remote_config()
    };
    let started = Instant::now();
    assert_eq!(
        Client::new(config.clone()).probe_within(Duration::from_millis(400)),
        ProbeResult::Reachable {
            product: "Arena 7.29.0".into()
        }
    );
    Client::new(config)
        .run(&Command::DisconnectAll, None)
        .unwrap();
    assert_eq!(server.request().path, "/api/v1/product");
    assert_eq!(server.request().path, "/api/v1/composition/disconnect-all");
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "took {:?}",
        started.elapsed()
    );
    assert_eq!(crate::client::url_host("LocalHost"), "127.0.0.1");
}

#[test]
fn probe_connect_failures_name_the_likely_cause() {
    use crate::client::probe_addresses;
    use std::io::{Error, ErrorKind};
    let loopback: SocketAddr = ([127, 0, 0, 1], 8080).into();
    let loopback6: SocketAddr = "[::1]:8080".parse().unwrap();
    let lan: SocketAddr = ([192, 168, 1, 20], 8080).into();
    let step = Duration::from_millis(400);
    let probe = |addresses: &[SocketAddr], kind: ErrorKind| {
        let deadline = Instant::now() + step * 3;
        probe_addresses(addresses, step, deadline, |_, _| Err(Error::from(kind)))
    };
    // A closed port on this computer, however slowly Windows says so, is a closed port.
    assert_eq!(
        probe(&[loopback], ErrorKind::ConnectionRefused),
        Some(ProbeResult::WebserverOff)
    );
    assert_eq!(
        probe(&[loopback6, loopback], ErrorKind::TimedOut),
        Some(ProbeResult::WebserverOff)
    );
    // Another computer that doesn't answer may be off, asleep or firewalled.
    assert_eq!(
        probe(&[lan], ErrorKind::TimedOut),
        Some(ProbeResult::Timeout)
    );
    assert_eq!(
        probe(&[lan], ErrorKind::ConnectionRefused),
        Some(ProbeResult::WebserverOff)
    );
    assert!(matches!(
        probe(&[lan], ErrorKind::HostUnreachable),
        Some(ProbeResult::Unreachable(_))
    ));
    // A refusal from any address wins over another address timing out.
    let deadline = Instant::now() + step * 3;
    let mut tried = Vec::new();
    let refused_then_timeout = probe_addresses(&[lan, loopback6], step, deadline, |address, _| {
        tried.push(*address);
        Err(Error::from(if address.is_ipv6() {
            ErrorKind::TimedOut
        } else {
            ErrorKind::ConnectionRefused
        }))
    });
    assert_eq!(refused_then_timeout, Some(ProbeResult::WebserverOff));
    assert_eq!(tried, [lan, loopback6]);
    // The first address that connects ends the step.
    let deadline = Instant::now() + step * 3;
    assert_eq!(
        probe_addresses(&[loopback, lan], step, deadline, |_, _| Ok(())),
        None
    );
}

#[test]
fn rest_to_a_closed_local_arena_fails_fast_once_it_is_known_down() {
    let client = Client::new(ResolumeConfig {
        rest_port: free_port(),
        osc_port: free_port(),
        ..ResolumeConfig::default()
    });
    // The first failure may wait out the connect timeout on Windows; later ones must not.
    let _ = client.run(&Command::Refresh, None);
    for _ in 0..3 {
        let started = Instant::now();
        assert!(client.run(&Command::Refresh, None).is_err());
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "took {:?}",
            started.elapsed()
        );
    }
    // Arena coming back is noticed on the next request.
    let server = FakeArena::start();
    let client = Client::new(server.config());
    client.run(&Command::DisconnectAll, None).unwrap();
    assert_eq!(server.request().path, "/api/v1/composition/disconnect-all");
}

#[test]
fn bracketed_ipv6_hosts_resolve_like_the_link_addresses_them() {
    use crate::client::{bare_host, url_host};
    assert_eq!(bare_host(" [::1] "), "::1");
    assert_eq!(bare_host("arena-pc.local"), "arena-pc.local");
    assert_eq!(url_host("[::1]"), "[::1]");
    assert_eq!(url_host("::1"), "[::1]");
    assert_eq!(url_host(" 10.0.0.5 "), "10.0.0.5");
}

// ---- Dashboards, effects and looks ----------------------------------------------------

mod controls {
    use super::*;
    use crate::connection::{coalesce, run_command, Queued, DROPPED_CUE};
    use crate::controls::{missing_note, ParamAddress, Slot};
    use crate::{Composition, Look, ParamThrottle, ParamValue, ParamWrite};
    use std::collections::VecDeque;

    const CONTROLS: &str = include_str!("../tests/fixtures/controls.json");
    const BLUR_AMOUNT: i64 = 3000000001103;
    const BLUR_BYPASS: i64 = 3000000001101;

    fn fixture() -> Composition {
        crate::parse_composition_json(CONTROLS).unwrap()
    }

    fn range(value: f32, min: f32, max: f32) -> ParamValue {
        ParamValue::Range { value, min, max }
    }

    #[test]
    fn parses_dashboards_and_effects_from_the_composition() {
        let composition = fixture();
        let links: Vec<_> = composition
            .dashboard
            .iter()
            .map(|param| (param.label.as_str(), param.id, param.value.clone()))
            .collect();
        assert_eq!(
            links,
            [
                ("Warmth", 3000000000101, range(0.25, 0.0, 1.0)),
                ("Motion", 3000000000102, range(0.5, 0.0, 1.0)),
                ("Link 3", 3000000000103, range(0.0, 0.0, 1.0)),
                ("Link 10", 3000000000110, range(1.0, 0.0, 1.0)),
            ]
        );

        let hue = &composition.effects[0];
        assert_eq!((hue.id, hue.name.as_str()), (3000000000300, "Hue Rotate"));
        assert!(!hue.bypassed());
        let mix = hue.mix.as_ref().unwrap();
        assert_eq!(
            (mix.id, mix.value.clone()),
            (3000000000303, range(0.8, 0.0, 1.0))
        );
        let params: Vec<_> = hue
            .params
            .iter()
            .map(|param| (param.label.as_str(), param.value.clone()))
            .collect();
        assert_eq!(
            params,
            [
                (
                    "Blend Mode",
                    ParamValue::ReadOnly {
                        value_type: "ParamChoice".into(),
                        text: "Alpha".into()
                    }
                ),
                ("Hue", range(0.1, 0.0, 1.0)),
                ("Shift", range(45.0, -180.0, 180.0)),
            ]
        );

        let background = &composition.layers[0];
        assert_eq!(background.dashboard[0].label, "Drift");
        assert_eq!(background.dashboard[1].label, "Link 2");
        let blur = &background.effects[0];
        assert!(blur.bypassed());
        assert_eq!(blur.bypass.as_ref().unwrap().id, BLUR_BYPASS);
        assert_eq!(blur.params[0].id, BLUR_AMOUNT);
        assert!(matches!(blur.params[1].value, ParamValue::ReadOnly { .. }));
        // No mixer: a range parameter called "Mix" is the effect's mix.
        let colorize = &background.effects[1];
        assert_eq!(colorize.mix.as_ref().unwrap().id, 3000000001203);
        assert_eq!(colorize.params[2].value, range(8.0, 1.0, 32.0));
        // A ParamNumber is a whole number with no limits, not a 0–1 slider.
        assert_eq!(colorize.params[1].label, "Seed");
        assert_eq!(colorize.params[1].value, ParamValue::Integer(6));
        assert!(colorize.user_removable);
        assert_eq!(
            colorize.params[0].value,
            ParamValue::ReadOnly {
                value_type: "ParamColor".into(),
                text: "#3a4a6bff".into()
            }
        );
        // The built-in Transform can't be removed in Arena.
        let transform = &composition.layers[1].effects[0];
        assert_eq!(transform.name, "Transform");
        assert!(!transform.user_removable);
        assert!(composition.layers[1].dashboard.is_empty());
        assert!(composition.has_controls());
        // The older fixture has neither, and still parses the same.
        let plain = parse_composition(&serde_json::from_str(COMPOSITION).unwrap()).unwrap();
        assert!(!plain.has_controls());
    }

    #[test]
    fn sets_parameters_by_id_over_rest() {
        let server = FakeArena::serve(0, CONTROLS);
        let client = Client::new(server.remote_config());
        client
            .run(
                &Command::SetParameter(BLUR_AMOUNT, ParamWrite::Number(0.5)),
                None,
            )
            .unwrap();
        client
            .run(
                &Command::SetParameter(BLUR_BYPASS, ParamWrite::Bool(false)),
                None,
            )
            .unwrap();
        for (id, body) in [
            (BLUR_AMOUNT, json!({ "value": 0.5 })),
            (BLUR_BYPASS, json!({ "value": false })),
        ] {
            let request = server.request();
            assert_eq!(request.method, "PUT");
            assert_eq!(request.path, format!("/api/v1/parameter/by-id/{id}"));
            assert_eq!(
                serde_json::from_slice::<Value>(&request.body).unwrap(),
                body
            );
        }
        assert!(client
            .run(
                &Command::SetParameter(1, ParamWrite::Number(f32::NAN)),
                None
            )
            .is_err());
    }

    #[test]
    fn slider_moves_are_throttled_latest_wins() {
        let start = Instant::now();
        let ms = |n| start + Duration::from_millis(n);
        let mut throttle = ParamThrottle::new(Duration::from_millis(50));
        let n = ParamWrite::Number;
        // The first move goes at once; moves inside the interval are held, newest only.
        assert_eq!(throttle.offer(1, n(0.1), ms(0)), Some(n(0.1)));
        assert_eq!(throttle.offer(1, n(0.2), ms(10)), None);
        assert_eq!(throttle.offer(1, n(0.3), ms(20)), None);
        // Another parameter has its own pace.
        assert_eq!(throttle.offer(2, n(0.9), ms(20)), Some(n(0.9)));
        assert!(throttle.has_pending());
        assert!(throttle.flush(ms(40)).is_empty());
        assert_eq!(throttle.flush(ms(50)), [(1, n(0.3))]);
        assert!(!throttle.has_pending());
        // A move after the interval goes straight out and drops anything held.
        assert_eq!(throttle.offer(1, n(0.4), ms(60)), None);
        assert_eq!(throttle.offer(1, n(0.5), ms(100)), Some(n(0.5)));
        assert!(throttle.flush(ms(500)).is_empty());
        // A drag of 100 moves in 100 ms sends a handful of values, ending on the last.
        let mut sent = Vec::new();
        for step in 0..100u64 {
            if let Some(value) = throttle.offer(3, n(step as f32), ms(1000 + step)) {
                sent.push(value);
            }
            sent.extend(throttle.flush(ms(1000 + step)).into_iter().map(|(_, v)| v));
        }
        sent.extend(throttle.flush(ms(2000)).into_iter().map(|(_, v)| v));
        assert!(sent.len() <= 4, "{sent:?}");
        assert_eq!(sent.last(), Some(&n(99.0)));
    }

    #[test]
    fn queued_parameter_moves_coalesce_and_keep_cue_order() {
        let at = Instant::now();
        let queued = |command| Queued { command, at };
        let n = ParamWrite::Number;
        let mut queue: VecDeque<Queued> = [
            Command::SetParameter(1, n(0.1)),
            Command::ConnectClip(7),
            Command::SetParameter(2, n(0.5)),
            Command::SetParameter(1, n(0.2)),
            Command::DisconnectAll,
            Command::SetParameter(1, n(0.3)),
        ]
        .into_iter()
        .map(queued)
        .collect();
        coalesce(&mut queue);
        let commands: Vec<_> = queue.into_iter().map(|queued| queued.command).collect();
        assert_eq!(
            commands,
            [
                Command::ConnectClip(7),
                Command::SetParameter(2, n(0.5)),
                Command::DisconnectAll,
                Command::SetParameter(1, n(0.3)),
            ]
        );
    }

    fn address(
        layer: Option<(i64, &str)>,
        effect: Option<(i64, &str)>,
        slot: Slot,
    ) -> ParamAddress {
        let item = |(id, name): (i64, &str)| crate::controls::ItemRef {
            id,
            name: name.into(),
        };
        ParamAddress {
            layer: layer.map(item),
            effect: effect.map(item),
            slot,
        }
    }

    #[test]
    fn looks_save_and_recall_and_skip_what_is_missing() {
        let composition = fixture();
        let look = Look::capture("look-1", "Warm", &composition);
        // Every range, whole number and toggle, none of the read-only parameters, and
        // nothing of the built-in Transform.
        assert_eq!(look.values.len(), 4 + 4 + 2 + 3 + 4);
        assert!(look.values.iter().all(|saved| saved
            .address
            .layer
            .as_ref()
            .map(|l| l.name.as_str())
            != Some("Lyrics")));
        assert!(look
            .values
            .iter()
            .all(|saved| composition.find_param(&saved.address).is_some()));
        // It survives a save and load.
        let saved: Look = serde_json::from_str(&serde_json::to_string(&look).unwrap()).unwrap();
        assert_eq!(saved, look);

        // Recall against the same composition: every value has a home.
        let recall = look.resolve(&composition);
        assert!(recall.missing.is_empty());
        assert_eq!(recall.values.len(), look.values.len());
        assert!(recall
            .values
            .contains(&(BLUR_BYPASS, ParamWrite::Bool(true))));
        assert!(recall
            .values
            .contains(&(BLUR_AMOUNT, ParamWrite::Number(0.35))));

        // Arena changed: Blur was removed, a link removed and another renamed (still found
        // by its key), the layer re-created with a new id (found again by name), and
        // Steps' range shrank (the value is clamped).
        let mut changed = composition.clone();
        let layer = &mut changed.layers[0];
        layer.id = 42;
        layer.effects.remove(0);
        if let ParamValue::Range { max, value, .. } = &mut layer.effects[0].params[2].value {
            *max = 4.0;
            *value = 2.0;
        }
        changed.dashboard[0].label = "Speed".into();
        changed.dashboard.remove(1);
        let recall = look.resolve(&changed);
        let missing: Vec<String> = recall.missing.iter().map(ParamAddress::describe).collect();
        assert_eq!(
            missing,
            [
                "Composition › Link 2",
                "Backgrounds › Blur › Bypass",
                "Backgrounds › Blur › Mix",
                "Backgrounds › Blur › Amount",
            ]
        );
        assert_eq!(recall.values.len(), look.values.len() - 4);
        assert!(recall
            .values
            .contains(&(3000000001204, ParamWrite::Number(4.0))));
        assert_eq!(
            missing_note("Warm", &recall.missing).unwrap(),
            "‘Warm’: skipped Composition › Link 2 and 3 more (not in Arena now)"
        );
        assert_eq!(missing_note("Warm", &[]), None);

        // A value of the wrong kind for the parameter now there is skipped, not sent.
        let odd = Look {
            id: "x".into(),
            name: "Odd".into(),
            values: vec![crate::controls::LookValue {
                address: address(
                    Some((3000000001000, "Backgrounds")),
                    Some((3000000001100, "Blur")),
                    Slot::Bypass,
                ),
                value: ParamWrite::Number(1.0),
            }],
        };
        assert_eq!(odd.resolve(&composition).missing.len(), 1);
    }

    const SEED: i64 = 3000000001205;

    #[test]
    fn whole_number_parameters_keep_their_value_in_looks() {
        let composition = fixture();
        let look = Look::capture("look-1", "Steps", &composition);
        let seed = look
            .values
            .iter()
            .find(|saved| saved.address.slot == Slot::Param("Seed".into()))
            .unwrap();
        assert_eq!(seed.value, ParamWrite::Integer(6));
        // Saved and loaded as a whole number.
        let json = serde_json::to_value(seed).unwrap();
        assert_eq!(json["value"], json!({ "integer": 6 }));
        let recall = look.resolve(&composition);
        assert!(recall.values.contains(&(SEED, ParamWrite::Integer(6))));

        // Values far outside 0–1 are kept as they are.
        let mut big = composition.clone();
        big.layers[0].effects[1].params[1].value = ParamValue::Integer(-40);
        let look = Look::capture("look-2", "Big", &big);
        assert!(look
            .resolve(&composition)
            .values
            .contains(&(SEED, ParamWrite::Integer(-40))));

        // A look saved when whole numbers were read as 0–1 numbers: not sent.
        let old = Look {
            id: "old".into(),
            name: "Old".into(),
            values: vec![crate::controls::LookValue {
                address: seed.address.clone(),
                value: ParamWrite::Number(1.0),
            }],
        };
        let recall = old.resolve(&composition);
        assert!(recall.values.is_empty());
        assert_eq!(recall.missing.len(), 1);

        // Sent to Arena as a JSON integer.
        let server = FakeArena::serve(0, CONTROLS);
        let client = Client::new(server.config());
        client
            .run(&Command::SetParameter(SEED, ParamWrite::Integer(12)), None)
            .unwrap();
        let request = server.request();
        assert_eq!(request.path, format!("/api/v1/parameter/by-id/{SEED}"));
        assert_eq!(request.body, br#"{"value":12}"#);
    }

    #[test]
    fn old_looks_leave_built_in_effects_alone() {
        let composition = fixture();
        let transform = &composition.layers[1].effects[0];
        let bypass = transform.bypass.as_ref().unwrap();
        let scale = &transform.params[0];
        let old = Look {
            id: "old".into(),
            name: "Old".into(),
            values: vec![
                crate::controls::LookValue {
                    address: bypass.address.clone(),
                    value: ParamWrite::Bool(true),
                },
                crate::controls::LookValue {
                    address: scale.address.clone(),
                    value: ParamWrite::Number(10.0),
                },
                crate::controls::LookValue {
                    address: composition.dashboard[0].address.clone(),
                    value: ParamWrite::Number(0.5),
                },
            ],
        };
        let recall = old.resolve(&composition);
        assert_eq!(
            recall.values,
            [(composition.dashboard[0].id, ParamWrite::Number(0.5))]
        );
        assert!(recall.missing.is_empty(), "{:?}", recall.missing);
    }

    /// A mock Arena that answers every request after `delay`, and the paths it was asked
    /// for. Loopback only.
    fn slow_arena(delay: Duration) -> (ResolumeConfig, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (send, paths) = mpsc::channel();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                let Some(request) = read_request(&stream) else {
                    continue;
                };
                if send.send(request.path).is_err() {
                    break;
                }
                thread::sleep(delay);
                let _ = stream.write_all(
                    b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        });
        let config = ResolumeConfig {
            rest_port: port,
            ..ResolumeConfig::default()
        };
        (config, paths)
    }

    fn online(composition: Composition) -> Status {
        Status {
            state: LinkState::Online {
                product: "Arena".into(),
            },
            composition: Some(composition),
            ..Status::default()
        }
    }

    #[test]
    fn a_look_recall_that_times_out_stops_at_once() {
        // Arena takes longer to answer than the whole recall may take.
        let (config, paths) = slow_arena(Duration::from_secs(2));
        let client = Client::new(config);
        let values: Vec<_> = (1..=5).map(|id| (id, ParamWrite::Number(0.5))).collect();
        let started = Instant::now();
        let error = run_command(
            &client,
            &Command::RecallLook(values),
            Instant::now(),
            &online(fixture()),
            fast_timing(Duration::from_millis(300)),
        )
        .unwrap_err();
        let took = started.elapsed();
        assert!(
            took < Duration::from_millis(1200),
            "took {took:?}: {error:#}"
        );
        // Only the first value was tried: the rest were dropped, not queued up.
        assert_eq!(
            paths.recv_timeout(Duration::from_secs(1)).unwrap(),
            "/api/v1/parameter/by-id/1"
        );
        assert!(paths.recv_timeout(Duration::from_millis(300)).is_err());
    }

    #[test]
    fn a_slow_look_recall_stops_at_the_stale_cue_limit() {
        // Each value takes a while; together they would hold the queue for seconds.
        let (config, paths) = slow_arena(Duration::from_millis(120));
        let client = Client::new(config);
        let values: Vec<_> = (1..=40).map(|id| (id, ParamWrite::Bool(true))).collect();
        let started = Instant::now();
        let result = run_command(
            &client,
            &Command::RecallLook(values),
            Instant::now(),
            &online(fixture()),
            fast_timing(Duration::from_millis(500)),
        );
        let took = started.elapsed();
        assert!(result.is_err());
        assert!(took < Duration::from_millis(1200), "took {took:?}");
        let tried = paths.try_iter().count();
        assert!((1..40).contains(&tried), "{tried} values tried");
    }

    #[test]
    fn a_stale_look_recall_is_dropped_not_sent() {
        let server = FakeArena::serve(0, CONTROLS);
        let client = Client::new(server.remote_config());
        let status = Status {
            state: LinkState::Online {
                product: "Arena".into(),
            },
            composition: Some(fixture()),
            ..Status::default()
        };
        let recall = Command::RecallLook(vec![(BLUR_AMOUNT, ParamWrite::Number(0.9))]);
        assert!(recall.is_cue());
        assert!(!Command::SetParameter(1, ParamWrite::Bool(true)).is_cue());
        let timing = fast_timing(Duration::from_millis(300));
        let late = Instant::now() - Duration::from_secs(2);
        let error = run_command(&client, &recall, late, &status, timing).unwrap_err();
        assert_eq!(error.to_string(), DROPPED_CUE);
        assert!(server
            .requests
            .recv_timeout(Duration::from_millis(200))
            .is_err());

        // On time, every value goes out.
        let values = vec![
            (BLUR_AMOUNT, ParamWrite::Number(0.9)),
            (BLUR_BYPASS, ParamWrite::Bool(false)),
        ];
        run_command(
            &client,
            &Command::RecallLook(values),
            Instant::now(),
            &status,
            timing,
        )
        .unwrap();
        assert_eq!(
            server.request().path,
            format!("/api/v1/parameter/by-id/{BLUR_AMOUNT}")
        );
        assert_eq!(
            server.request().path,
            format!("/api/v1/parameter/by-id/{BLUR_BYPASS}")
        );

        // Arena on another computer not answering: the recall needs REST, so it is
        // dropped at once instead of waiting on the network.
        let offline = Status {
            state: LinkState::Reconnecting("gone".into()),
            ..status.clone()
        };
        let error = run_command(&client, &recall, Instant::now(), &offline, timing).unwrap_err();
        assert!(error.to_string().starts_with(DROPPED_CUE), "{error:#}");
        // A slider value is not held for later either.
        let error = run_command(
            &client,
            &Command::SetParameter(BLUR_AMOUNT, ParamWrite::Number(0.1)),
            Instant::now(),
            &offline,
            timing,
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "Arena is not connected");
        assert!(server
            .requests
            .recv_timeout(Duration::from_millis(200))
            .is_err());
    }

    #[test]
    fn connection_reads_controls_from_its_usual_poll() {
        let server = FakeArena::serve(0, CONTROLS);
        let connection = Connection::start_with(
            server.config(),
            fast_timing(Duration::from_millis(1500)),
            Box::new(|| {}),
        );
        let status = wait_for(&connection, Duration::from_secs(5), |status| {
            status
                .composition
                .as_ref()
                .is_some_and(|composition| composition.has_controls())
        });
        assert_eq!(status.composition.unwrap().layers[0].effects.len(), 2);
        drop(connection);
        // Only the existing routes were polled: no extra per-effect requests.
        while let Ok(request) = server.requests.try_recv() {
            assert!(
                request.path == "/api/v1/product"
                    || request.path == "/api/v1/composition"
                    || request.path.ends_with("/thumbnail"),
                "{}",
                request.path
            );
        }
    }
}

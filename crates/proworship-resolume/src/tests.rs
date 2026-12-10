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
                            ("200 OK", "application/json", COMPOSITION.as_bytes())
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
            host: "localhost".into(),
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
fn bracketed_ipv6_hosts_resolve_like_the_link_addresses_them() {
    use crate::client::{bare_host, url_host};
    assert_eq!(bare_host(" [::1] "), "::1");
    assert_eq!(bare_host("arena-pc.local"), "arena-pc.local");
    assert_eq!(url_host("[::1]"), "[::1]");
    assert_eq!(url_host("::1"), "[::1]");
    assert_eq!(url_host(" 10.0.0.5 "), "10.0.0.5");
}

use std::io::Read;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use reqwest::blocking::{Client as HttpClient, Response};
use reqwest::Method;
use rosc::OscType;
use serde_json::{json, Value};

use crate::controls::{parse_dashboard, parse_effects, ItemRef};
use crate::net::{self, ConnectFailure};
use crate::{
    Client, Clip, Column, Command, Composition, Deck, Layer, ParamWrite, ProbeResult,
    ResolumeConfig,
};

pub(crate) const MAX_THUMBNAIL_BYTES: usize = 1024 * 1024;
/// Arena on this Mac answers in milliseconds; fail fast so the UI notices a quit at once.
const LOCAL_TIMEOUT: Duration = Duration::from_millis(1500);
/// Arena on another computer: allow for Wi-Fi latency spikes and a busy Windows PC.
const REMOTE_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const REMOTE_TIMEOUT: Duration = Duration::from_secs(5);
/// Status polls (product, composition, thumbnails) of Arena on another computer. Shorter
/// than for commands: the worker runs both in turn, so a slow poll holds up cues.
const REMOTE_POLL_CONNECT_TIMEOUT: Duration = Duration::from_millis(1500);
const REMOTE_POLL_TIMEOUT: Duration = Duration::from_millis(2500);
/// How long "Test connection" waits for each step.
const PROBE_TIMEOUT: Duration = Duration::from_secs(4);
/// How long "Test connection" takes at most, name lookup and every address included.
const PROBE_DEADLINE: Duration = Duration::from_secs(12);

/// Which timeouts a REST request gets.
#[derive(Clone, Copy)]
enum Purpose {
    Poll,
    Command,
}

fn http_client(connect: Duration, total: Duration) -> reqwest::Result<HttpClient> {
    HttpClient::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(connect)
        .timeout(total)
        .build()
}

/// How long the quick check of a local Arena that stopped answering waits (see
/// `LOCAL_DOWN`). Loopback answers in well under a millisecond either way.
const LOCAL_PRECHECK_TIMEOUT: Duration = Duration::from_millis(250);

// Reuse the connection pool on each calling thread while preserving Client's public config.
thread_local! {
    /// The last REST request on this thread to Arena on this computer failed to connect.
    static LOCAL_DOWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static LOCAL_HTTP: reqwest::Result<HttpClient> = http_client(LOCAL_TIMEOUT, LOCAL_TIMEOUT);
    static REMOTE_HTTP: reqwest::Result<HttpClient> =
        http_client(REMOTE_CONNECT_TIMEOUT, REMOTE_TIMEOUT);
    static REMOTE_POLL_HTTP: reqwest::Result<HttpClient> =
        http_client(REMOTE_POLL_CONNECT_TIMEOUT, REMOTE_POLL_TIMEOUT);
}

impl Client {
    pub fn new(config: ResolumeConfig) -> Self {
        Self { config }
    }

    /// `GET /api/v1/product`: Arena's name and version, or an error if unreachable.
    pub fn product(&self) -> Result<String> {
        let product: Value = self
            .request(Purpose::Poll, Method::GET, "/product", None)?
            .json()?;
        product_name(&product)
    }

    /// "Test connection": look the host up, open a TCP connection to the REST port, then
    /// ask for `/api/v1/product`, and say which step failed. Blocks for at most about
    /// twelve seconds in all: call from a worker thread.
    pub fn probe(&self) -> ProbeResult {
        self.probe_with(PROBE_TIMEOUT, PROBE_DEADLINE)
    }

    #[cfg(test)]
    pub(crate) fn probe_within(&self, step: Duration) -> ProbeResult {
        self.probe_with(step, step * 3)
    }

    /// Each step waits up to `step`; the whole test gives up after `overall`.
    pub(crate) fn probe_with(&self, step: Duration, overall: Duration) -> ProbeResult {
        use std::net::ToSocketAddrs;
        let deadline = Instant::now() + overall;
        let remaining = || deadline.saturating_duration_since(Instant::now());
        let host = bare_host(&self.config.host).to_owned();
        if host.is_empty() {
            return ProbeResult::HostNotFound("no address entered".into());
        }
        // The system lookup has no timeout of its own: wait for it on another thread.
        let (send, receive) = std::sync::mpsc::channel();
        let lookup = (host.clone(), self.config.rest_port);
        let spawned = std::thread::Builder::new()
            .name("arena-lookup".into())
            .spawn(move || {
                let _ = send.send(lookup.to_socket_addrs().map(Iterator::collect::<Vec<_>>));
            });
        if let Err(error) = spawned {
            return ProbeResult::Unreachable(error.to_string());
        }
        let mut addresses = match receive.recv_timeout(remaining().min(step)) {
            Ok(Ok(addresses)) => addresses,
            Ok(Err(error)) => return ProbeResult::HostNotFound(error.to_string()),
            Err(_) => return ProbeResult::HostNotFound(format!("looking up {host} took too long")),
        };
        if addresses.is_empty() {
            return ProbeResult::HostNotFound(format!("{host} has no address"));
        }
        net::ipv4_first(&mut addresses);
        probe_addresses(&addresses, step, deadline, |address, wait| {
            net::connect(address, wait).map(drop)
        })
        .unwrap_or_else(|| self.probe_product(remaining().min(step)))
    }

    /// The last step of [`Self::probe_with`]: ask for `/api/v1/product`.
    fn probe_product(&self, timeout: Duration) -> ProbeResult {
        if timeout.is_zero() {
            return ProbeResult::Timeout;
        }
        let client = match http_client(timeout, timeout) {
            Ok(client) => client,
            Err(error) => return ProbeResult::Unreachable(error.to_string()),
        };
        let response = match client.get(self.url("/product")).send() {
            Ok(response) => response,
            Err(error) if error.is_timeout() => return ProbeResult::Timeout,
            Err(error) => return ProbeResult::WrongPort(format!("not a web server ({error})")),
        };
        let status = response.status();
        if !status.is_success() {
            return ProbeResult::WrongPort(format!("answered HTTP {status}"));
        }
        match response.json::<Value>() {
            Err(error) if error.is_timeout() => ProbeResult::Timeout,
            Ok(product) => match product_name(&product) {
                Ok(product) => ProbeResult::Reachable { product },
                Err(_) => ProbeResult::WrongPort("not Arena's REST API".into()),
            },
            Err(_) => ProbeResult::WrongPort("not Arena's REST API".into()),
        }
    }

    /// Arena's composition, with status-poll timeouts.
    pub fn composition(&self) -> Result<Composition> {
        parse_composition(&self.composition_json(Purpose::Poll)?)
    }

    /// PNG/JPEG bytes of a clip's thumbnail.
    pub fn thumbnail(&self, clip_id: i64) -> Result<Vec<u8>> {
        let path = format!("/composition/clips/by-id/{clip_id}/thumbnail");
        let response = self.request(Purpose::Poll, Method::GET, &path, None)?;
        let mut bytes = Vec::new();
        response
            .take(MAX_THUMBNAIL_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_THUMBNAIL_BYTES {
            bail!("Arena thumbnail for clip {clip_id} exceeds {MAX_THUMBNAIL_BYTES} bytes");
        }
        Ok(bytes)
    }

    /// Run a command over REST; on connection failure fall back to OSC where possible
    /// (`composition` gives the index the OSC address needs).
    pub fn run(&self, command: &Command, composition: Option<&Composition>) -> Result<()> {
        self.run_before(command, composition, None)
    }

    /// [`Self::run`], giving up on a look recall once `deadline` passes: the requests
    /// still to send are dropped (a cue sent late is worse than one that didn't happen),
    /// and each request waits no longer than the time left.
    pub(crate) fn run_before(
        &self,
        command: &Command,
        composition: Option<&Composition>,
        deadline: Option<Instant>,
    ) -> Result<()> {
        match self.run_rest(command, deadline) {
            Err(error) if is_connection_error(&error) || self.local_port_closed(&error) => self
                .run_osc(command, composition)
                .with_context(|| format!("{error:#}")),
            result => result,
        }
    }

    /// Run a command over OSC only (UDP, never blocks): for Arena that isn't answering
    /// REST right now. Commands that need REST fail.
    pub(crate) fn run_osc_only(
        &self,
        command: &Command,
        composition: Option<&Composition>,
    ) -> Result<()> {
        self.run_osc(command, composition)
    }

    fn composition_json(&self, purpose: Purpose) -> Result<Value> {
        Ok(self
            .request(purpose, Method::GET, "/composition", None)?
            .json()?)
    }

    fn url(&self, path: &str) -> String {
        let host = url_host(&self.config.host);
        format!("http://{host}:{}/api/v1{path}", self.config.rest_port)
    }

    fn request(
        &self,
        purpose: Purpose,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Response> {
        self.request_within(purpose, method, path, body, None)
    }

    /// Arena's REST address when it is on this computer by IP address (or `localhost`).
    fn loopback_address(&self) -> Option<std::net::SocketAddr> {
        let ip: std::net::IpAddr = bare_host(&url_host(&self.config.host)).parse().ok()?;
        ip.is_loopback()
            .then(|| std::net::SocketAddr::new(ip, self.config.rest_port))
    }

    /// A request to Arena on this computer timed out because nothing listens on the
    /// port (Windows can take longer than the timeout to refuse a connect), not because
    /// Arena is busy: check with a quick connect, which refuses at once.
    fn local_port_closed(&self, error: &anyhow::Error) -> bool {
        is_timeout(error)
            && self
                .loopback_address()
                .is_some_and(|address| net::connect(&address, LOCAL_PRECHECK_TIMEOUT).is_err())
    }

    /// The longest a command request waits for Arena.
    fn command_timeout(&self) -> Duration {
        if self.config.remote {
            REMOTE_TIMEOUT
        } else {
            LOCAL_TIMEOUT
        }
    }

    /// [`Self::request`], waiting at most `timeout` when one is given.
    fn request_within(
        &self,
        purpose: Purpose,
        method: Method,
        path: &str,
        body: Option<Value>,
        timeout: Option<Duration>,
    ) -> Result<Response> {
        let url = self.url(path);
        let loopback = self.loopback_address();
        if let Some(address) = loopback.filter(|_| LOCAL_DOWN.get()) {
            // Arena on this computer was not answering: check with a quick connect
            // first, so a closed port fails in milliseconds and commands fall back to
            // OSC at once (Windows would otherwise retry for longer than LOCAL_TIMEOUT).
            match net::connect(&address, LOCAL_PRECHECK_TIMEOUT) {
                Ok(_) => LOCAL_DOWN.set(false),
                Err(error) => {
                    return Err(anyhow::Error::new(error)
                        .context(format!("Arena REST {method} {url} failed")))
                }
            }
        }
        let http = match (self.config.remote, purpose) {
            (false, _) => &LOCAL_HTTP,
            (true, Purpose::Poll) => &REMOTE_POLL_HTTP,
            (true, Purpose::Command) => &REMOTE_HTTP,
        };
        http.with(|client| {
            let client = client
                .as_ref()
                .map_err(|error| anyhow!("Unable to initialize Arena REST client: {error}"))?;
            let mut request = client.request(method.clone(), &url);
            if let Some(body) = body {
                request = request.json(&body);
            }
            if let Some(timeout) = timeout {
                request = request.timeout(timeout);
            }
            let response = request.send().map_err(|error| {
                if loopback.is_some() && (error.is_connect() || error.is_timeout()) {
                    LOCAL_DOWN.set(true);
                }
                anyhow::Error::new(error).context(format!("Arena REST {method} {url} failed"))
            })?;
            let status = response.status();
            if !status.is_success() {
                bail!("Arena REST {method} {path} returned HTTP {status}");
            }
            Ok(response)
        })
    }

    fn run_rest(&self, command: &Command, deadline: Option<Instant>) -> Result<()> {
        let (method, path, body) = match *command {
            Command::ConnectClip(id) => (
                Method::POST,
                format!("/composition/clips/by-id/{id}/connect"),
                None,
            ),
            Command::ConnectColumn(id) => (
                Method::POST,
                format!("/composition/columns/by-id/{id}/connect"),
                None,
            ),
            Command::ClearLayer(id) => (
                Method::POST,
                format!("/composition/layers/by-id/{id}/clear"),
                None,
            ),
            Command::DisconnectAll => (Method::POST, "/composition/disconnect-all".into(), None),
            Command::SelectDeck(id) => (
                Method::POST,
                format!("/composition/decks/by-id/{id}/select"),
                None,
            ),
            Command::SetLayerOpacity(id, opacity) => (
                Method::PUT,
                format!("/composition/layers/by-id/{id}"),
                Some(json!({ "video": { "opacity": { "value": unit_interval(opacity)? } } })),
            ),
            Command::SetMaster(master) => (
                Method::PUT,
                "/composition".into(),
                Some(json!({ "master": { "value": unit_interval(master)? } })),
            ),
            Command::TapTempo => self.trigger_tempo("tempo_tap")?,
            Command::NudgeTempo(ahead) => {
                self.trigger_tempo(if ahead { "tempo_push" } else { "tempo_pull" })?
            }
            Command::ResyncTempo => self.trigger_tempo("resync")?,
            Command::SetTempo(bpm) => {
                if !bpm.is_finite() || bpm <= 0.0 {
                    bail!("Arena tempo must be a positive number of BPM");
                }
                let id = self.tempo_parameter("tempo")?;
                (
                    Method::PUT,
                    format!("/parameter/by-id/{id}"),
                    Some(json!({ "value": bpm })),
                )
            }
            Command::SetClipText(clip, ref text) => {
                let id = self.clip_text_parameter(clip)?;
                (
                    Method::PUT,
                    format!("/parameter/by-id/{id}"),
                    Some(json!({ "value": text })),
                )
            }
            Command::SetParameter(id, value) => (
                Method::PUT,
                format!("/parameter/by-id/{id}"),
                Some(parameter_body(value)?),
            ),
            Command::RecallLook(ref values) => {
                // Every value is tried, until the deadline; the first failure is reported.
                let mut first_error = None;
                for (sent, &(id, value)) in values.iter().enumerate() {
                    let timeout = match deadline {
                        Some(deadline) => {
                            let left = deadline.saturating_duration_since(Instant::now());
                            if left.is_zero() {
                                bail!(
                                    "Look recall stopped: Arena too slow ({sent} of {} values set)",
                                    values.len()
                                );
                            }
                            Some(left.min(self.command_timeout()))
                        }
                        None => None,
                    };
                    let result = parameter_body(value).and_then(|body| {
                        self.request_within(
                            Purpose::Command,
                            Method::PUT,
                            &format!("/parameter/by-id/{id}"),
                            Some(body),
                            timeout,
                        )
                    });
                    if let Err(error) = result {
                        // Arena is gone or too slow: stop, so the queue moves on and the
                        // fallback can say so at once.
                        if is_connection_error(&error) || is_timeout(&error) {
                            return Err(error);
                        }
                        first_error.get_or_insert(error);
                    }
                }
                return first_error.map_or(Ok(()), Err);
            }
            Command::Refresh => {
                self.composition()?;
                return Ok(());
            }
        };
        self.request(Purpose::Command, method, &path, body)?;
        Ok(())
    }

    /// Id of the text parameter of a clip's video source. Arena's Text Block generator
    /// calls it `Text`; any other `ParamText` source parameter is accepted as a fallback.
    /// Like the tempo ids, parameter ids are per session, so look them up each time.
    fn clip_text_parameter(&self, clip: i64) -> Result<i64> {
        let data: Value = self
            .request(
                Purpose::Command,
                Method::GET,
                &format!("/composition/clips/by-id/{clip}"),
                None,
            )?
            .json()?;
        clip_text_parameter(&data).with_context(|| {
            format!("Arena clip {clip} has no text parameter (use a Text Block clip)")
        })
    }

    /// Id of one of the composition tempo controller's parameters (`tempo`, `tempo_tap`,
    /// `tempo_push`, `tempo_pull`, `resync`). Ids are per session, so look them up each time.
    fn tempo_parameter(&self, key: &str) -> Result<i64> {
        let composition = self.composition_json(Purpose::Command)?;
        integer(&composition["tempocontroller"][key]["id"])
            .with_context(|| format!("Arena composition has no tempo {key} parameter"))
    }

    fn trigger_tempo(&self, key: &str) -> Result<(Method, String, Option<Value>)> {
        let id = self.tempo_parameter(key)?;
        Ok((Method::POST, format!("/parameter/by-id/{id}/trigger"), None))
    }

    fn run_osc(&self, command: &Command, composition: Option<&Composition>) -> Result<()> {
        let layer_index = |id| index_of(&composition?.layers, |layer| layer.id == id && id > 0);
        let trigger = OscType::Int(1);
        let (path, argument) = match *command {
            Command::ConnectClip(id) => {
                let (layer, clip) = composition
                    .and_then(|composition| {
                        composition
                            .layers
                            .iter()
                            .enumerate()
                            .find_map(|(layer, data)| {
                                index_of(&data.clips, |clip| clip.id == id && id > 0)
                                    .map(|clip| (layer + 1, clip))
                            })
                    })
                    .with_context(|| format!("OSC fallback has no position for clip {id}"))?;
                (
                    format!("/composition/layers/{layer}/clips/{clip}/connect"),
                    trigger,
                )
            }
            Command::ConnectColumn(id) => {
                let column = composition
                    .and_then(|composition| {
                        index_of(&composition.columns, |column| column.id == id && id > 0)
                    })
                    .with_context(|| format!("OSC fallback has no position for column {id}"))?;
                (format!("/composition/columns/{column}/connect"), trigger)
            }
            Command::ClearLayer(id) => {
                let layer = layer_index(id)
                    .with_context(|| format!("OSC fallback has no position for layer {id}"))?;
                (format!("/composition/layers/{layer}/clear"), trigger)
            }
            Command::DisconnectAll => ("/composition/disconnectall".into(), trigger),
            Command::SetLayerOpacity(id, opacity) => {
                let layer = layer_index(id)
                    .with_context(|| format!("OSC fallback has no position for layer {id}"))?;
                (
                    format!("/composition/layers/{layer}/video/opacity"),
                    OscType::Float(unit_interval(opacity)?),
                )
            }
            Command::TapTempo => ("/composition/tempocontroller/tempotap".into(), trigger),
            Command::NudgeTempo(ahead) => (
                format!(
                    "/composition/tempocontroller/{}",
                    if ahead { "tempopush" } else { "tempopull" }
                ),
                trigger,
            ),
            Command::ResyncTempo => ("/composition/tempocontroller/resync".into(), trigger),
            Command::SelectDeck(_)
            | Command::SetMaster(_)
            | Command::SetTempo(_)
            | Command::SetClipText(..)
            | Command::SetParameter(..)
            | Command::RecallLook(_)
            | Command::Refresh => {
                bail!("This Arena command requires REST");
            }
        };
        let target = format!("{}:{}", url_host(&self.config.host), self.config.osc_port);
        let send = |argument| {
            canticle_devices::osc::send_message(&target, &path, vec![argument])
                .with_context(|| format!("Arena OSC {path} to {target} failed"))
        };
        send(argument)?;
        // Push and pull bend the tempo for as long as they are held: let go straight away.
        if matches!(command, Command::NudgeTempo(_)) {
            send(OscType::Int(0))?;
        }
        Ok(())
    }
}

/// The connect step of [`Client::probe_with`]: `None` once one address takes a TCP
/// connection, else what went wrong. `connect` opens the connection (a parameter so
/// tests can stand in for sockets that refuse or time out).
pub(crate) fn probe_addresses(
    addresses: &[std::net::SocketAddr],
    step: Duration,
    deadline: Instant,
    mut connect: impl FnMut(&std::net::SocketAddr, Duration) -> std::io::Result<()>,
) -> Option<ProbeResult> {
    let mut failure = ProbeResult::Timeout;
    for address in addresses {
        let wait = deadline.saturating_duration_since(Instant::now()).min(step);
        if wait.is_zero() {
            break;
        }
        let Err(error) = connect(address, wait) else {
            return None;
        };
        // A refusal is the most useful answer: the computer is there.
        if failure == ProbeResult::WebserverOff {
            continue;
        }
        failure = match net::classify(address, error.kind()) {
            ConnectFailure::Refused => ProbeResult::WebserverOff,
            ConnectFailure::TimedOut => ProbeResult::Timeout,
            ConnectFailure::Other => ProbeResult::Unreachable(error.to_string()),
        };
    }
    Some(failure)
}

fn parameter_body(value: ParamWrite) -> Result<Value> {
    Ok(match value {
        ParamWrite::Number(number) if number.is_finite() => json!({ "value": number }),
        ParamWrite::Number(_) => bail!("Arena parameter values must be finite"),
        ParamWrite::Integer(number) => json!({ "value": number }),
        ParamWrite::Bool(on) => json!({ "value": on }),
    })
}

fn product_name(product: &Value) -> Result<String> {
    let name = product["name"]
        .as_str()
        .context("Arena product name is missing")?;
    let version = ["major", "minor", "micro"]
        .into_iter()
        .map_while(|part| integer(&product[part]))
        .map(|part| part.to_string())
        .collect::<Vec<_>>()
        .join(".");
    if version.is_empty() {
        Ok(name.to_owned())
    } else {
        Ok(format!("{name} {version}"))
    }
}

pub(crate) fn clip_text_parameter(clip: &Value) -> Option<i64> {
    let params = clip["video"]["sourceparams"].as_object()?;
    let is_text = |param: &Value| param["valuetype"].as_str() == Some("ParamText");
    params
        .iter()
        .find(|(name, param)| name.eq_ignore_ascii_case("text") && is_text(param))
        .or_else(|| params.iter().find(|(_, param)| is_text(param)))
        .and_then(|(_, param)| integer(&param["id"]))
}

fn index_of<T>(items: &[T], matches: impl FnMut(&T) -> bool) -> Option<usize> {
    items.iter().position(matches).map(|index| index + 1)
}

/// The host without surrounding spaces or IPv6 `[]` brackets: what a name lookup takes.
pub(crate) fn bare_host(host: &str) -> &str {
    let host = host.trim();
    host.strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(host)
}

/// The host as it goes in a URL or `host:port`: IPv6 addresses in brackets, and
/// `localhost` as 127.0.0.1. Arena listens on IPv4, but `localhost` often resolves to
/// `::1` first, which costs a failed connect (seconds on Windows) or, for OSC over UDP,
/// loses the message.
pub(crate) fn url_host(host: &str) -> String {
    let host = bare_host(host);
    if host.eq_ignore_ascii_case("localhost") {
        return std::net::Ipv4Addr::LOCALHOST.to_string();
    }
    if host.parse::<std::net::Ipv6Addr>().is_ok() {
        format!("[{host}]")
    } else {
        host.to_owned()
    }
}

fn is_connection_error(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<reqwest::Error>()
        .is_some_and(reqwest::Error::is_connect)
        || error.downcast_ref::<std::io::Error>().is_some()
}

fn is_timeout(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<reqwest::Error>()
        .is_some_and(reqwest::Error::is_timeout)
}

fn unit_interval(value: f32) -> Result<f32> {
    if !value.is_finite() {
        bail!("Arena opacity and master values must be finite");
    }
    Ok(value.clamp(0.0, 1.0))
}

// Accept scalar fields as well as Arena's parameter objects.
fn value(parameter: &Value) -> &Value {
    parameter.get("value").unwrap_or(parameter)
}

fn integer(field: &Value) -> Option<i64> {
    field.as_i64().or_else(|| field.as_str()?.parse().ok())
}

fn number(parameter: &Value) -> Option<f32> {
    let value = value(parameter);
    value
        .as_f64()
        .map(|number| number as f32)
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|number| number.is_finite())
}

fn name(item: &Value) -> String {
    value(&item["name"]).as_str().unwrap_or_default().to_owned()
}

/// Arena's default names use `#` for the item's position ("Layer #" is shown as
/// "Layer 3"); fill it in the same way so Canticle matches what Arena displays.
fn numbered_name(item: &Value, position: usize) -> String {
    name(item).replace('#', &position.to_string())
}

fn connected(parameter: &Value) -> bool {
    let value = value(parameter);
    value.as_bool().unwrap_or_else(|| {
        value
            .as_str()
            .is_some_and(|state| state.eq_ignore_ascii_case("Connected"))
    })
}

fn array(field: &Value) -> &[Value] {
    field.as_array().map_or(&[], Vec::as_slice)
}

pub(crate) fn parse_composition(data: &Value) -> Result<Composition> {
    if !data.is_object() {
        bail!("Arena composition response is not an object");
    }
    let layers = array(&data["layers"])
        .iter()
        .enumerate()
        .map(|(index, layer)| {
            let id = integer(&layer["id"]).unwrap_or_default();
            let layer_name = numbered_name(layer, index + 1);
            let item = ItemRef {
                id,
                name: layer_name.clone(),
            };
            Layer {
                dashboard: parse_dashboard(&layer["dashboard"], Some(&item)),
                effects: parse_effects(&layer["video"]["effects"], Some(&item)),
                id,
                name: layer_name,
                opacity: number(&layer["video"]["opacity"])
                    .or_else(|| number(&layer["master"]))
                    .unwrap_or(1.0)
                    .clamp(0.0, 1.0),
                clips: array(&layer["clips"])
                    .iter()
                    .map(|clip| {
                        let state = value(&clip["connected"]).as_str();
                        let has_media = if state
                            .is_some_and(|state| state.eq_ignore_ascii_case("Empty"))
                        {
                            false
                        } else {
                            connected(&clip["connected"])
                                || clip["video"].is_object()
                                || clip["audio"].is_object()
                                || clip["thumbnail"]["is_default"].as_bool() == Some(false)
                                || state
                                    .is_some_and(|state| state.eq_ignore_ascii_case("Disconnected"))
                        };
                        Clip {
                            id: integer(&clip["id"]).unwrap_or_default(),
                            name: name(clip),
                            has_media,
                            connected: connected(&clip["connected"]),
                            has_text: clip_text_parameter(clip).is_some(),
                        }
                    })
                    .collect(),
            }
        })
        .collect();
    Ok(Composition {
        dashboard: parse_dashboard(&data["dashboard"], None),
        effects: parse_effects(&data["video"]["effects"], None),
        name: name(data),
        layers,
        columns: array(&data["columns"])
            .iter()
            .enumerate()
            .map(|(index, column)| Column {
                id: integer(&column["id"]).unwrap_or_default(),
                name: numbered_name(column, index + 1),
                connected: connected(&column["connected"]) || connected(&column["clipconnected"]),
            })
            .collect(),
        decks: array(&data["decks"])
            .iter()
            .enumerate()
            .map(|(index, deck)| Deck {
                id: integer(&deck["id"]).unwrap_or_default(),
                name: numbered_name(deck, index + 1),
                selected: value(&deck["selected"]).as_bool().unwrap_or_default(),
            })
            .collect(),
        bpm: number(&data["tempocontroller"]["tempo"]),
        master: number(&data["master"]).map(|master| master.clamp(0.0, 1.0)),
    })
}

#[cfg(test)]
mod numbered_name_tests {
    #[test]
    fn arena_placeholder_names_get_their_position() {
        let data = serde_json::json!({
            "name": {"value": "Example"},
            "layers": [{"id": 1, "name": {"value": "Layer #"}, "clips": []}, {"id": 2, "name": {"value": "Lyrics"}, "clips": []}],
            "columns": [{"id": 3, "name": {"value": "Column #"}}],
            "decks": [{"id": 4, "name": {"value": "Deck #"}}]
        });
        let composition = super::parse_composition(&data).unwrap();
        assert_eq!(composition.layers[0].name, "Layer 1");
        assert_eq!(composition.layers[1].name, "Lyrics");
        assert_eq!(composition.columns[0].name, "Column 1");
        assert_eq!(composition.decks[0].name, "Deck 1");
    }
}

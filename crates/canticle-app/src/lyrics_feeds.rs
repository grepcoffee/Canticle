//! Lyrics into Resolume Arena ("native first, Arena boost"). Canticle renders every
//! output itself; these feeds hand the live slide's words to Arena as well:
//!
//! - **NDI**: the existing Audience-window feed (`ndi_output`).
//! - **Syphon**: the text layer (lyrics plus the song credits) over a transparent
//!   background, published as a Syphon source for apps on this Mac. Rendered offscreen
//!   with the output compositor and republished only when the words (or the frame size)
//!   change; after a failure it retries at most every [`SYPHON_RETRY`].
//! - **Text Block**: the slide's words alone (no credits) pushed to a chosen Arena
//!   clip's text parameter over Arena's public REST API, once per slide change. Arena's
//!   answer to each write comes back from the connection; a refused write is retried
//!   on the next recheck and shown on the indicator.
//!
//! All three follow the first configured screen, including a virtual one, so Arena can
//! take the lyrics with no Audience window open.

use super::{settings_window, theme, CanticleApp};
use canticle_capture::syphon::{self, SyphonRuntime, SyphonServer};
use canticle_compositor::layer_capture::{self, TextLayer};
use canticle_resolume::{ClipTextOutcome, Command, Composition};
use eframe::{egui, egui_wgpu};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

const DEFAULT_SYPHON_NAME: &str = "Canticle Lyrics";
const SYPHON_SIZES: [[u32; 2]; 3] = [[1280, 720], [1920, 1080], [3840, 2160]];
/// How often Text Block rechecks that Arena is still there, to resend after a reconnect.
const TEXT_BLOCK_RECHECK: Duration = Duration::from_secs(2);
/// After a Syphon render or publish error, wait this long before trying again rather
/// than retrying every frame.
const SYPHON_RETRY: Duration = Duration::from_secs(2);

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct SyphonSettings {
    pub(super) enabled: bool,
    pub(super) name: String,
    pub(super) size: [u32; 2],
}

impl Default for SyphonSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            name: DEFAULT_SYPHON_NAME.to_owned(),
            size: [1920, 1080],
        }
    }
}

impl SyphonSettings {
    fn source_name(&self) -> &str {
        match self.name.trim() {
            "" => DEFAULT_SYPHON_NAME,
            name => name,
        }
    }

    fn frame_size(&self) -> [u32; 2] {
        if SYPHON_SIZES.contains(&self.size) {
            self.size
        } else {
            SyphonSettings::default().size
        }
    }
}

/// One feed's state for the indicator.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum FeedState {
    Off,
    /// Enabled but not delivering, with the reason.
    Waiting(String),
    /// Delivering, with a short detail.
    Live(String),
}

/// The Syphon server and what it last sent. The control process uses one, or the
/// output host does.
#[derive(Default)]
pub(crate) struct SyphonPublisher {
    server: Option<SyphonServer>,
    name: String,
    error: Option<String>,
    /// Earliest time to render again after `error`.
    retry_at: Option<Instant>,
    /// The layer and size last published, so unchanged slides are never re-rendered.
    published: Option<(TextLayer, [u32; 2])>,
}

/// Syphon as the process that publishes it sees it.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct SyphonReport {
    error: Option<String>,
    publishing: bool,
    clients: bool,
}

#[derive(Default)]
pub(super) struct LyricsFeeds {
    pub(crate) syphon: SyphonPublisher,
    /// What the output host says, while it publishes instead of this process.
    pub(crate) hosted: Option<SyphonReport>,
    /// The followed output's text layer and plain text, kept until its slide changes.
    content: super::output_view::FeedContentCache,
    text_block: TextBlockFeed,
}

impl LyricsFeeds {
    pub(crate) fn syphon_running(&self) -> bool {
        self.syphon.server.is_some() || self.hosted.as_ref().is_some_and(|host| host.publishing)
    }
}

/// Text Block delivery: what was queued, and what Arena made of it.
#[derive(Default)]
struct TextBlockFeed {
    /// (clip id, text) queued for Arena or accepted by it; not resent while unchanged.
    sent: Option<(i64, String)>,
    /// (clip id, text) Arena refused; retried on the next recheck, not every frame.
    failed: Option<(i64, String)>,
    /// Arena's last refusal, until a write is accepted.
    error: Option<String>,
    /// Arena has accepted a write since the feed (re)started.
    live: bool,
    checked: Option<Instant>,
}

impl TextBlockFeed {
    /// Whether to send `text` to `clip` now: once per change, and after a refusal only
    /// on a `recheck`. Pure, so the rules are testable without Arena.
    fn due(&self, clip: i64, text: &str, recheck: bool) -> bool {
        let is = |entry: &Option<(i64, String)>| {
            entry
                .as_ref()
                .is_some_and(|(id, sent)| *id == clip && sent == text)
        };
        if is(&self.sent) {
            false
        } else if is(&self.failed) {
            recheck
        } else {
            true
        }
    }

    fn queued(&mut self, clip: i64, text: String) {
        self.sent = Some((clip, text));
    }

    /// Arena's answer to a write. Answers for anything but the latest write are stale.
    fn outcome(&mut self, outcome: ClipTextOutcome) {
        let target = (outcome.clip, outcome.text);
        if self.sent.as_ref() != Some(&target) {
            return;
        }
        match outcome.error {
            None => {
                self.live = true;
                self.error = None;
                self.failed = None;
            }
            Some(error) => {
                self.sent = None;
                self.live = false;
                self.failed = Some(target);
                self.error = Some(error);
            }
        }
    }

    /// Arena went away: resend the slide on reconnect.
    fn offline(&mut self) {
        self.sent = None;
        self.live = false;
    }
}

/// Offscreen resources for the Syphon text layer; never aliases an on-screen surface.
fn capture_resource_key() -> u64 {
    egui::Id::unique("lyrics_feed_syphon_capture").value()
}

impl SyphonPublisher {
    /// Whether a server is up, so this process is publishing under its name.
    pub(crate) fn running(&self) -> bool {
        self.server.is_some()
    }

    pub(crate) fn stop(&mut self, render_state: Option<&egui_wgpu::RenderState>) {
        if self.server.take().is_some() {
            if let Some(render_state) = render_state {
                canticle_compositor::release_surface_resources(
                    &mut render_state.renderer.write().callback_resources,
                    capture_resource_key(),
                );
            }
        }
        self.published = None;
        self.retry_at = None;
    }

    /// Stop, and forget why it last failed: it was turned off.
    pub(crate) fn turn_off(&mut self, render_state: Option<&egui_wgpu::RenderState>) {
        self.stop(render_state);
        self.error = None;
    }

    pub(crate) fn report(&self) -> SyphonReport {
        SyphonReport {
            error: self.error.clone(),
            publishing: self.server.is_some(),
            clients: self.server.as_ref().is_some_and(SyphonServer::has_clients),
        }
    }

    /// Publish `layer` under `name`, if it differs from what was last published.
    pub(crate) fn publish(
        &mut self,
        render_state: Option<&egui_wgpu::RenderState>,
        name: &str,
        size: [u32; 2],
        layer: &TextLayer,
    ) {
        let runtime = match SyphonRuntime::load() {
            Ok(runtime) => runtime,
            Err(error) => {
                self.error = Some(error.to_string());
                return;
            }
        };
        if self.server.is_some() && self.name != name {
            self.stop(render_state);
        }
        if self.server.is_none() {
            if self.error.is_some() && self.name == name {
                return; // creation failed for this name; wait for a settings change
            }
            name.clone_into(&mut self.name);
            match SyphonServer::new(runtime, name) {
                Ok(server) => {
                    self.server = Some(server);
                    self.error = None;
                }
                Err(error) => {
                    self.error = Some(error.to_string());
                    return;
                }
            }
        }

        let now = Instant::now();
        if !self.render_due(now)
            || self
                .published
                .as_ref()
                .is_some_and(|(published, at)| published == layer && *at == size)
        {
            return;
        }
        let Some(render_state) = render_state else {
            self.failed("GPU rendering unavailable".into(), now);
            return;
        };
        let rendered = {
            let mut renderer = render_state.renderer.write();
            layer_capture::render_text_layer(
                &render_state.device,
                &render_state.queue,
                &mut renderer.callback_resources,
                capture_resource_key(),
                layer,
                size,
            )
        };
        let Some(server) = self.server.as_mut() else {
            return;
        };
        match rendered.and_then(|mut pixels| {
            syphon::unpremultiply(&mut pixels);
            server
                .publish_rgba(size[0] as usize, size[1] as usize, &pixels)
                .map_err(|error| error.to_string())
        }) {
            Ok(()) => {
                self.published = Some((layer.clone(), size));
                self.error = None;
                self.retry_at = None;
            }
            Err(error) => self.failed(error, now),
        }
    }

    /// Whether the Syphon layer may be rendered at `now`: always while healthy, and at
    /// most every [`SYPHON_RETRY`] after a render or publish error.
    fn render_due(&self, now: Instant) -> bool {
        self.retry_at.is_none_or(|at| now >= at)
    }

    fn failed(&mut self, error: String, now: Instant) {
        self.error = Some(error);
        self.retry_at = Some(now + SYPHON_RETRY);
    }
}

impl CanticleApp {
    /// The output the lyrics feeds follow: the first configured screen's output (virtual
    /// screens included), else the first output.
    pub(super) fn lyrics_feed_output(&self) -> Option<usize> {
        self.screens
            .screens
            .iter()
            .find_map(|screen| {
                self.outputs
                    .iter()
                    .position(|output| output.screen == screen.id)
            })
            .or_else(|| (!self.outputs.is_empty()).then_some(0))
    }

    pub(super) fn lyrics_feeds_tick(&mut self, frame: &eframe::Frame) {
        if self.capture.is_some() {
            return;
        }
        if !self.allow_output(crate::practice::OutputPath::Syphon) {
            self.lyrics_feeds.syphon.stop(frame.wgpu_render_state());
            return;
        }
        self.syphon_tick(frame);
        self.text_block_tick();
    }

    /// The Syphon feed that should be going out: its name and frame size.
    fn wanted_syphon(&self) -> Option<(String, [u32; 2])> {
        let settings = self.ndi_output.syphon_settings();
        // Syphon only reaches apps on this Mac: with Arena on another computer it can't
        // carry lyrics there, so don't publish (the saved setting is kept for later).
        (settings.enabled && !self.resolume.prefs.is_remote())
            .then(|| (settings.source_name().to_owned(), settings.frame_size()))
    }

    /// What the output host should publish, if anything.
    pub(crate) fn hosted_syphon_feed(&mut self) -> Option<(String, [u32; 2], TextLayer)> {
        if self.capture.is_some() || !self.allow_output(crate::practice::OutputPath::Syphon) {
            return None;
        }
        let (name, size) = self.wanted_syphon()?;
        let output = self.lyrics_feed_output().map(|index| &self.outputs[index]);
        let layer = self.lyrics_feeds.content.get(output).layer.clone();
        Some((name, size, layer))
    }

    fn syphon_tick(&mut self, frame: &eframe::Frame) {
        let render_state = frame.wgpu_render_state();
        let Some((name, size)) = self.wanted_syphon() else {
            self.lyrics_feeds.syphon.turn_off(render_state);
            return;
        };
        // The output host publishes, or one that was told to quit has not gone yet.
        if self.output_process.hosting() || !self.output_process.released() {
            self.lyrics_feeds.syphon.turn_off(render_state);
            return;
        }
        self.lyrics_feeds.hosted = None;
        let output = self.lyrics_feed_output().map(|index| &self.outputs[index]);
        let feeds = &mut self.lyrics_feeds;
        let layer = &feeds.content.get(output).layer;
        feeds.syphon.publish(render_state, &name, size, layer);
    }

    pub(crate) fn text_block_tick(&mut self) {
        // Always drain Arena's answers, so none pile up while the feed is off.
        for outcome in self.resolume.take_clip_text_outcomes() {
            self.lyrics_feeds.text_block.outcome(outcome);
        }
        if !self.allow_output(crate::practice::OutputPath::Arena) {
            return;
        }
        let prefs = &self.resolume.prefs;
        if !prefs.enabled || !prefs.text_block || prefs.text_block_clip == 0 {
            self.lyrics_feeds.text_block = TextBlockFeed::default();
            return;
        }
        let recheck = self
            .lyrics_feeds
            .text_block
            .checked
            .is_none_or(|at| at.elapsed() >= TEXT_BLOCK_RECHECK);
        let clip = prefs.text_block_clip;
        let output = self.lyrics_feed_output().map(|index| &self.outputs[index]);
        let feeds = &mut self.lyrics_feeds;
        let text = &feeds.content.get(output).plain_text;
        let due = feeds.text_block.due(clip, text, recheck);
        if !due && !recheck {
            return;
        }
        let text = text.clone();
        self.lyrics_feeds.text_block.checked = Some(Instant::now());
        // Forget what was sent once Arena goes away, so the slide is resent on reconnect.
        if !self.resolume.is_online() {
            self.lyrics_feeds.text_block.offline();
            return;
        }
        if due {
            self.resolume.send(Command::SetClipText(clip, text.clone()));
            self.lyrics_feeds.text_block.queued(clip, text);
        }
    }

    /// NDI, Syphon and Text Block, in that order, for the indicator.
    pub(super) fn lyrics_feed_states(&self) -> [(&'static str, FeedState); 3] {
        let ndi = if !self.ndi_output.enabled() {
            FeedState::Off
        } else {
            match self.ndi_output.feed_status(!self.outputs.is_empty()) {
                Ok(detail) => FeedState::Live(detail),
                Err(reason) => FeedState::Waiting(reason),
            }
        };
        let feeds = &self.lyrics_feeds;
        let syphon = if !self.ndi_output.syphon_settings().enabled
            || self.resolume.prefs.is_remote()
        {
            FeedState::Off
        } else {
            let report = feeds.hosted.clone();
            let report = report.unwrap_or_else(|| feeds.syphon.report());
            match report.error {
                Some(error) => FeedState::Waiting(error),
                None if report.clients => FeedState::Live("receiver connected".into()),
                None if report.publishing => FeedState::Live("publishing, no receiver yet".into()),
                None => FeedState::Waiting("Starting…".into()),
            }
        };
        let prefs = &self.resolume.prefs;
        let text_block = if !prefs.text_block {
            FeedState::Off
        } else if !prefs.enabled {
            FeedState::Waiting("Arena link is off".into())
        } else if prefs.text_block_clip == 0 {
            FeedState::Waiting("Choose a Text Block clip".into())
        } else if !self.resolume.is_online() {
            FeedState::Waiting("Arena offline".into())
        } else {
            let status = self.resolume.status();
            let composition = super::resolume::online_composition(&status);
            text_block_state(&feeds.text_block, composition, prefs.text_block_clip)
        };
        [("NDI", ndi), ("Syphon", syphon), ("Text Block", text_block)]
    }

    /// The compact indicator: a dot per feed (green live, amber waiting, grey off).
    pub(super) fn lyrics_feed_indicator(&self, ui: &mut egui::Ui) {
        let states = self.lyrics_feed_states();
        // Syphon can't reach Arena on another computer, so it isn't one of its feeds.
        let remote = self.resolume.prefs.is_remote();
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("Lyrics to Arena").color(theme::TEXT_SECONDARY));
            for (name, state) in states
                .iter()
                .filter(|(name, _)| !(remote && *name == "Syphon"))
            {
                let (color, hover) = match state {
                    FeedState::Off => (theme::TEXT_TERTIARY, format!("{name}: off")),
                    FeedState::Waiting(reason) => (theme::SYS_ORANGE, format!("{name}: {reason}")),
                    FeedState::Live(detail) => {
                        (theme::SYS_GREEN, format!("{name}: live ({detail})"))
                    }
                };
                let text_color = if matches!(state, FeedState::Off) {
                    theme::TEXT_TERTIARY
                } else {
                    theme::TEXT_PRIMARY
                };
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                    ui.painter().circle_filled(rect.center(), 4.0, color);
                    ui.label(egui::RichText::new(*name).color(text_color));
                })
                .response
                .on_hover_text(hover);
            }
        });
    }

    /// Settings › Resolume: turn each feed on or off and pick the Text Block clip.
    pub(super) fn lyrics_feeds_settings(&mut self, ui: &mut egui::Ui) {
        settings_window::heading(ui, "Lyrics to Arena");
        let mut ndi = self.ndi_output.enabled();
        let mut prefs = self.resolume.prefs.clone();
        let remote = prefs.is_remote();
        // Demo captures use a placeholder rather than this Mac's real name.
        let machine = if self.resolume.is_demo() {
            "Church-Mac".to_owned()
        } else {
            machine_name()
        };
        let ndi_name = remote.then(|| ndi_network_name(&machine, self.ndi_output.source_name()));
        let status = self.resolume.status();
        let composition = super::resolume::online_composition(&status);
        settings_window::group(ui, |form| {
            if form.toggle("NDI (Audience window)", &mut ndi) {
                self.ndi_output.set_enabled(ndi);
            }
            if let Some(name) = &ndi_name {
                form.row("NDI source in Arena", |ui| {
                    ui.label(egui::RichText::new(name).color(theme::TEXT_PRIMARY))
                        .on_hover_text(
                            "In Arena on the other computer, add this NDI source to a layer.",
                        );
                });
                form.row("Syphon (lyrics only, transparent)", |ui| {
                    ui.add_enabled_ui(false, |ui| {
                        let mut off = false;
                        settings_window::switch(ui, &mut off);
                    })
                    .response
                    .on_disabled_hover_text(SYPHON_REMOTE_NOTE);
                });
            }
            let syphon = self.ndi_output.syphon_settings_mut();
            if !remote {
                form.toggle("Syphon (lyrics only, transparent)", &mut syphon.enabled);
            }
            if syphon.enabled && !remote {
                form.row("Syphon name", |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut syphon.name)
                            .hint_text(DEFAULT_SYPHON_NAME)
                            .desired_width(220.0),
                    );
                });
                form.row("Syphon size", |ui| {
                    egui::ComboBox::from_id_salt("syphon_size")
                        .selected_text(syphon_size_label(syphon.frame_size()))
                        .show_ui(ui, |ui| {
                            for size in SYPHON_SIZES {
                                ui.selectable_value(&mut syphon.size, size, syphon_size_label(size))
                                    .on_hover_text(if size == SYPHON_4K {
                                        "Each slide change renders and reads back a 4K frame, which can \
                                         briefly stall the app. Prefer 1920 × 1080 unless Arena needs 4K."
                                    } else {
                                        "Rendered once per slide change."
                                    });
                            }
                        });
                });
            }
            form.toggle("Arena Text Block", &mut prefs.text_block);
            if prefs.text_block {
                let accepted = self.lyrics_feeds.text_block.live;
                form.row("Text Block clip", |ui| {
                    text_block_picker(ui, composition, &mut prefs.text_block_clip, accepted);
                });
            }
            form.custom(|ui| self.lyrics_feed_indicator(ui));
        });
        if remote {
            settings_window::footnote(ui, SYPHON_REMOTE_NOTE);
            settings_window::footnote(
                ui,
                "In Arena on the other computer, add the NDI source above to a layer (it \
                 carries the whole Audience window, credits included), or a Sources › Text \
                 Block clip and choose it here (lyrics only, once per slide). NDI travels \
                 over the network; a wired connection is steadier than Wi-Fi.",
            );
        } else {
            settings_window::footnote(
            ui,
            "In Arena, add Syphon › “Canticle Lyrics” to a layer above your visuals, or a \
             Sources › Text Block clip and choose it here. Syphon carries the lyrics and the \
             song credits (copyright and CCLI line); Text Block gets the lyrics only, once per \
             slide, so keep the credits on screen another way when Arena shows only the Text Block.",
            );
        }
        let config_dir = self
            .paths
            .as_ref()
            .ok()
            .map(|paths| paths.config_dir.clone());
        self.resolume
            .apply_preferences(prefs, config_dir.as_deref(), ui.ctx());
    }
}

const SYPHON_REMOTE_NOTE: &str = "Syphon only reaches apps on this Mac, so it is off while \
     Arena runs on another computer. Use NDI or Text Block instead.";

/// How an NDI receiver lists this Mac's source: "MACHINE (Sender)", the machine name
/// upper-cased without its `.local` suffix.
fn ndi_network_name(machine: &str, sender: &str) -> String {
    let machine = machine.trim();
    let machine = machine
        .strip_suffix(".local")
        .unwrap_or(machine)
        .to_uppercase();
    if machine.is_empty() {
        sender.to_owned()
    } else {
        format!("{machine} ({sender})")
    }
}

/// This computer's host name, as the network sees it.
#[cfg(windows)]
fn machine_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

/// This computer's host name, as the network sees it.
#[cfg(not(windows))]
fn machine_name() -> String {
    let mut buffer = [0u8; 256];
    // SAFETY: the buffer is valid for its length; gethostname NUL-terminates on success.
    let result = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) };
    if result != 0 {
        return String::new();
    }
    let end = buffer
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(buffer.len());
    String::from_utf8_lossy(&buffer[..end]).into_owned()
}

const SYPHON_4K: [u32; 2] = [3840, 2160];

fn syphon_size_label([width, height]: [u32; 2]) -> String {
    if [width, height] == SYPHON_4K {
        format!("{width} × {height} (may stall briefly on slide changes)")
    } else {
        format!("{width} × {height}")
    }
}

fn find_clip(
    composition: &Composition,
    clip_id: i64,
) -> Option<(&canticle_resolume::Layer, &canticle_resolume::Clip)> {
    composition.layers.iter().find_map(|layer| {
        layer
            .clips
            .iter()
            .find(|clip| clip.id == clip_id)
            .map(|clip| (layer, clip))
    })
}

fn layer_clip_label(layer: &canticle_resolume::Layer, clip: &canticle_resolume::Clip) -> String {
    format!(
        "{} › {}",
        layer.name,
        if clip.name.is_empty() {
            "Clip"
        } else {
            &clip.name
        }
    )
}

/// "Layer › Clip" for a clip id.
fn clip_label(composition: &Composition, clip_id: i64) -> Option<String> {
    find_clip(composition, clip_id).map(|(layer, clip)| layer_clip_label(layer, clip))
}

const NOT_A_TEXT_SOURCE: &str = "not a text source";

/// The Text Block dot: amber with Arena's error when it refused the words, amber while
/// the chosen clip has no text parameter or nothing has been accepted yet, else green.
fn text_block_state(
    feed: &TextBlockFeed,
    composition: Option<&Composition>,
    clip_id: i64,
) -> FeedState {
    let found = composition.and_then(|composition| find_clip(composition, clip_id));
    if let Some(error) = &feed.error {
        return FeedState::Waiting(error.clone());
    }
    let label = found
        .map(|(layer, clip)| layer_clip_label(layer, clip))
        .unwrap_or_else(|| format!("clip {clip_id}"));
    if feed.live {
        FeedState::Live(label)
    } else if found.is_some_and(|(_, clip)| !clip.has_text) {
        FeedState::Waiting(format!(
            "{label} is {NOT_A_TEXT_SOURCE}; choose a Text Block clip"
        ))
    } else {
        FeedState::Waiting(format!("Sending to {label}…"))
    }
}

/// Clips that can take text (Arena reports a text parameter) come first; any other clip
/// is listed after them, marked, in case the composition omits source parameters.
fn text_block_choices(composition: &Composition) -> Vec<(i64, String, bool)> {
    // Top layer first, as Arena shows them.
    let clips = || {
        composition
            .layers
            .iter()
            .rev()
            .flat_map(|layer| layer.clips.iter().map(move |clip| (layer, clip)))
            .filter(|(_, clip)| clip.has_media && clip.id > 0)
    };
    let text = clips().filter(|(_, clip)| clip.has_text);
    let other = clips().filter(|(_, clip)| !clip.has_text);
    text.chain(other)
        .map(|(layer, clip)| {
            let label = layer_clip_label(layer, clip);
            if clip.has_text {
                (clip.id, label, true)
            } else {
                (clip.id, format!("{label} ({NOT_A_TEXT_SOURCE})"), false)
            }
        })
        .collect()
}

/// `accepted`: Arena has taken a write to the chosen clip, which overrides the warning.
fn text_block_picker(
    ui: &mut egui::Ui,
    composition: Option<&Composition>,
    clip_id: &mut i64,
    accepted: bool,
) {
    let Some(composition) = composition else {
        ui.label(if *clip_id == 0 {
            "Connect Arena to choose a clip".to_owned()
        } else {
            format!("Clip {clip_id} (Arena offline)")
        });
        return;
    };
    let selected = match *clip_id {
        0 => "Choose clip…".to_owned(),
        id => clip_label(composition, id)
            .unwrap_or_else(|| format!("Clip {id} (not in this composition)")),
    };
    let choices = text_block_choices(composition);
    ui.vertical(|ui| {
        egui::ComboBox::from_id_salt("arena_text_block_clip")
            .selected_text(selected)
            .width(240.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(clip_id, 0, "None");
                let mut separated = false;
                for (id, label, has_text) in &choices {
                    if !has_text && !separated {
                        ui.separator();
                        separated = true;
                    }
                    let text = if *has_text {
                        egui::RichText::new(label)
                    } else {
                        egui::RichText::new(label).color(theme::TEXT_TERTIARY)
                    };
                    ui.selectable_value(clip_id, *id, text);
                }
            });
        let chosen_without_text =
            find_clip(composition, *clip_id).is_some_and(|(_, clip)| !clip.has_text);
        if chosen_without_text && !accepted {
            ui.label(
                egui::RichText::new(
                    "⚠ This clip has no text parameter, so Arena can't show the lyrics in it. \
                     Choose a Sources › Text Block clip.",
                )
                .color(theme::SYS_ORANGE),
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syphon_settings_default_when_missing_from_old_files() {
        let partial: SyphonSettings = serde_json::from_str(r#"{"enabled":true}"#).unwrap();
        assert_eq!(partial.source_name(), DEFAULT_SYPHON_NAME);
        assert_eq!(partial.frame_size(), [1920, 1080]);
        let odd: SyphonSettings = serde_json::from_str(r#"{"size":[10,10],"name":"  "}"#).unwrap();
        assert_eq!(odd.frame_size(), [1920, 1080]);
    }

    #[test]
    fn syphon_name_saved_before_the_rename_is_kept() {
        // Arena layers that picked Syphon › "ProWorship Lyrics" must keep receiving frames.
        let saved: SyphonSettings = serde_json::from_str(
            r#"{"enabled":true,"name":"ProWorship Lyrics","size":[1920,1080]}"#,
        )
        .unwrap();
        assert_eq!(saved.source_name(), "ProWorship Lyrics");
        assert_eq!(SyphonSettings::default().source_name(), "Canticle Lyrics");
    }

    #[test]
    fn text_block_sends_once_per_change() {
        let mut feed = TextBlockFeed::default();
        assert!(feed.due(5, "Be Thou my vision", false));
        feed.queued(5, "Be Thou my vision".into());
        assert!(!feed.due(5, "Be Thou my vision", false));
        assert!(
            !feed.due(5, "Be Thou my vision", true),
            "queued text is not resent on recheck"
        );
        assert!(feed.due(5, "O Lord of my heart", false));
        assert!(
            feed.due(6, "Be Thou my vision", false),
            "a new clip gets the current slide"
        );
        assert!(feed.due(5, "", false), "clearing the slide clears Arena");
    }

    fn outcome(clip: i64, text: &str, error: Option<&str>) -> ClipTextOutcome {
        ClipTextOutcome {
            clip,
            text: text.into(),
            error: error.map(Into::into),
        }
    }

    #[test]
    fn text_block_is_live_only_once_arena_accepts() {
        let mut feed = TextBlockFeed::default();
        feed.queued(5, "Be Thou my vision".into());
        assert!(!feed.live, "queued is not delivered");
        feed.outcome(outcome(5, "Be Thou my vision", None));
        assert!(feed.live && feed.error.is_none());
        assert!(!feed.due(5, "Be Thou my vision", true));
    }

    #[test]
    fn refused_text_block_write_is_retried_on_recheck_and_shown() {
        let mut feed = TextBlockFeed::default();
        feed.queued(5, "Be Thou my vision".into());
        feed.outcome(outcome(
            5,
            "Be Thou my vision",
            Some("Arena clip 5 has no text parameter"),
        ));
        assert!(!feed.live);
        assert_eq!(
            feed.error.as_deref(),
            Some("Arena clip 5 has no text parameter")
        );
        assert!(!feed.due(5, "Be Thou my vision", false), "not every frame");
        assert!(
            feed.due(5, "Be Thou my vision", true),
            "retried on the next recheck"
        );
        assert!(
            feed.due(5, "O Lord of my heart", false),
            "a new slide goes straight away"
        );
        let state = text_block_state(&feed, None, 5);
        assert_eq!(
            state,
            FeedState::Waiting("Arena clip 5 has no text parameter".into())
        );

        // The retry succeeds: the error clears and the dot turns green.
        feed.queued(5, "Be Thou my vision".into());
        feed.outcome(outcome(5, "Be Thou my vision", None));
        assert!(feed.live && feed.error.is_none());
        assert!(matches!(
            text_block_state(&feed, None, 5),
            FeedState::Live(_)
        ));
    }

    #[test]
    fn stale_text_block_outcomes_are_ignored() {
        let mut feed = TextBlockFeed::default();
        feed.queued(5, "Verse 1".into());
        feed.queued(5, "Verse 2".into());
        feed.outcome(outcome(5, "Verse 1", Some("timeout")));
        assert!(
            feed.error.is_none() && feed.sent.is_some(),
            "an older write's answer changes nothing"
        );
        feed.outcome(outcome(5, "Verse 2", None));
        assert!(feed.live);
    }

    fn composition() -> Composition {
        let clip = |id, name: &str, has_text| canticle_resolume::Clip {
            id,
            name: name.into(),
            has_media: true,
            has_text,
            ..Default::default()
        };
        Composition {
            layers: vec![
                canticle_resolume::Layer {
                    name: "Visuals".into(),
                    clips: vec![clip(1, "Clouds", false), canticle_resolume::Clip::default()],
                    ..Default::default()
                },
                canticle_resolume::Layer {
                    name: "Lyrics".into(),
                    clips: vec![clip(2, "Text Block", true)],
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn picker_lists_text_sources_first_and_marks_the_rest() {
        let choices = text_block_choices(&composition());
        assert_eq!(
            choices,
            vec![
                (2, "Lyrics › Text Block".to_owned(), true),
                (1, "Visuals › Clouds (not a text source)".to_owned(), false),
            ]
        );
    }

    #[test]
    fn indicator_warns_when_the_clip_has_no_text_parameter() {
        let composition = composition();
        let feed = TextBlockFeed::default();
        let FeedState::Waiting(reason) = text_block_state(&feed, Some(&composition), 1) else {
            panic!("a video clip is not live");
        };
        assert!(reason.contains("not a text source"), "{reason}");
        let FeedState::Waiting(reason) = text_block_state(&feed, Some(&composition), 2) else {
            panic!("nothing accepted yet");
        };
        assert!(
            reason.starts_with("Sending to Lyrics › Text Block"),
            "{reason}"
        );
    }

    #[test]
    fn feed_content_is_cached_until_the_slide_changes_and_keeps_credits_for_syphon_only() {
        use canticle_compositor::overlay_paint::{OverlayAlign, OverlayTextItem};
        let mut output =
            super::super::OutputWindow::blank(egui::ViewportId::from_hash_of("lyrics feed test"));
        // A public-domain hymn (Reginald Heber, 1826).
        output.text = "Holy, holy, holy!\nLord God Almighty!".into();
        let credit = OverlayTextItem {
            text: "Words: Reginald Heber. Public domain.".into(),
            box_fraction: (0.05, 0.9, 0.9, 0.06),
            color: [255, 255, 255],
            font_size_fraction: 0.03,
            align: OverlayAlign::Center,
        };
        output.copyright_text_items = vec![credit.clone()];
        let mut cache = crate::output_view::FeedContentCache::default();
        let content = cache.get(Some(&output));
        assert_eq!(
            content.plain_text, "Holy, holy, holy!\nLord God Almighty!",
            "Text Block: lyrics only"
        );
        assert_eq!(
            content.layer.credits,
            vec![credit],
            "Syphon: lyrics and credits"
        );
        for _ in 0..3 {
            cache.get(Some(&output));
        }
        assert_eq!(cache.computed, 1, "unchanged slide is not recomputed");
        output.text = "Early in the morning".into();
        assert_eq!(cache.get(Some(&output)).plain_text, "Early in the morning");
        assert_eq!(cache.computed, 2);
        output.look.slide = false;
        let hidden = cache.get(Some(&output));
        assert!(
            hidden.layer.is_empty() && hidden.plain_text.is_empty(),
            "a Look that hides the slide hides the credits"
        );
        assert!(cache.get(None).layer.is_empty());
    }

    #[test]
    fn syphon_errors_back_off_instead_of_retrying_every_frame() {
        let mut feeds = LyricsFeeds::default();
        let now = Instant::now();
        assert!(feeds.syphon.render_due(now));
        feeds.syphon.failed("publish failed".into(), now);
        assert!(!feeds.syphon.render_due(now + Duration::from_millis(16)));
        assert!(!feeds.syphon.render_due(now + Duration::from_millis(1999)));
        assert!(feeds.syphon.render_due(now + SYPHON_RETRY));
        assert_eq!(feeds.syphon.error.as_deref(), Some("publish failed"));
    }

    #[test]
    fn ndi_network_name_matches_what_receivers_list() {
        assert_eq!(
            super::ndi_network_name("Church-Mac.local", "Canticle"),
            "CHURCH-MAC (Canticle)"
        );
        assert_eq!(super::ndi_network_name("booth", "Lyrics"), "BOOTH (Lyrics)");
        assert_eq!(super::ndi_network_name("", "Canticle"), "Canticle");
    }
}

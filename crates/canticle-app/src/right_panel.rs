//! The right-hand column, laid out like ProPresenter's: the live preview with a strip of
//! clear-layer buttons, a "Screen" menu, a transport area (slide, message or audio), and
//! six tool tabs - Audio, Stage, Timers, Messages, Props and Macros.
//!
//! Timers, messages, macros and the audio bin are Canticle's own and are saved to
//! `proworship-panel.json` in the config folder. Props are FreeShow overlays shown on
//! every output on top of the slide; a message is drawn as a lower-third banner.

use super::countdowns::{self, TimerRun};
use super::{theme, CanticleApp, ClearLayer};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

const PANEL_FILE: &str = "proworship-panel.json";
const RIGHT_SPLITTER_HEIGHT: f32 = 8.0;
const RIGHT_TAB_BAR_HEIGHT: f32 = 27.0;
const RIGHT_MIN_UTILITY_HEIGHT: f32 = 100.0;
const RIGHT_MIN_PREVIEW_HEIGHT: f32 = 100.0;

fn preview_block_height(content_height: f32) -> f32 {
    let pad = (content_height * 0.22).round();
    content_height + 2.0 * pad
}

fn max_preview_content_height(block_height: f32) -> f32 {
    let mut low = 1.0;
    let mut high = block_height.max(1.0);
    for _ in 0..20 {
        let middle = (low + high) * 0.5;
        if preview_block_height(middle) <= block_height {
            low = middle;
        } else {
            high = middle;
        }
    }
    low
}

/// Whether the previewed output has a slide on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PreviewStatus {
    AudienceOff,
    NoSlide,
    Live,
}

/// The live slide and what follows it, shown under the preview.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct PreviewContext {
    pub group: Option<String>,
    pub counter: Option<String>,
    pub current: String,
    pub next: Option<String>,
    pub hidden_by_look: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum RightTab {
    #[default]
    Audio,
    Stage,
    Timers,
    Messages,
    Props,
    Macros,
}

fn visible_right_tabs(show_timers: bool, show_messages: bool, show_look: bool) -> Vec<RightTab> {
    use RightTab::*;
    let mut tabs = vec![Audio, Stage];
    if show_timers {
        tabs.push(Timers);
    }
    if show_messages {
        tabs.push(Messages);
    }
    if show_look {
        tabs.push(Props);
        tabs.push(Macros);
    }
    tabs
}

fn visible_right_tab(tab: RightTab, tabs: &[RightTab]) -> RightTab {
    if tabs.contains(&tab) {
        tab
    } else {
        RightTab::Audio
    }
}

/// What the transport area under the preview controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum TransportMode {
    #[default]
    Slide,
    Message,
    Audio,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub(super) enum TimerKind {
    /// Counts down from a duration.
    Countdown { seconds: u32 },
    /// Counts down to a time of day (24-hour).
    CountdownTo { hour: u32, minute: u32 },
    /// Counts up from zero.
    Elapsed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct TimerDef {
    pub name: String,
    pub kind: TimerKind,
    #[serde(default)]
    pub template: countdowns::Template,
    #[serde(default)]
    pub screen: countdowns::Screen,
    #[serde(default)]
    pub at_zero: countdowns::AtZero,
}

impl TimerDef {
    fn new(name: impl Into<String>, kind: TimerKind) -> Self {
        Self {
            name: name.into(),
            kind,
            template: Default::default(),
            screen: Default::default(),
            at_zero: Default::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct MessageDef {
    pub name: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "target", rename_all = "camelCase")]
pub(super) enum MacroAction {
    ClearAll,
    ClearSlide,
    ClearProps,
    ClearMessage,
    NextSlide,
    PreviousSlide,
    ShowMessage(String),
    StartTimer(String),
    ResetTimer(String),
    ToggleProp(String),
    StopAudio,
}

impl MacroAction {
    fn label(&self) -> String {
        match self {
            MacroAction::ClearAll => "Clear all".into(),
            MacroAction::ClearSlide => "Clear slide".into(),
            MacroAction::ClearProps => "Clear props".into(),
            MacroAction::ClearMessage => "Clear message".into(),
            MacroAction::NextSlide => "Next slide".into(),
            MacroAction::PreviousSlide => "Previous slide".into(),
            MacroAction::ShowMessage(m) => format!("Show message “{m}”"),
            MacroAction::StartTimer(t) => format!("Start timer “{t}”"),
            MacroAction::ResetTimer(t) => format!("Reset timer “{t}”"),
            MacroAction::ToggleProp(p) => format!("Toggle prop {p}"),
            MacroAction::StopAudio => "Stop audio".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct MacroDef {
    pub name: String,
    pub actions: Vec<MacroAction>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct AudioItem {
    pub path: String,
}

impl AudioItem {
    fn name(&self) -> String {
        std::path::Path::new(&self.path)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.clone())
    }
}

/// Everything the panel saves between launches.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct PanelData {
    pub audio: Vec<AudioItem>,
    pub timers: Vec<TimerDef>,
    pub messages: Vec<MessageDef>,
    #[serde(default)]
    pub recent_messages: Vec<MessageDef>,
    pub macros: Vec<MacroDef>,
    /// Height of the live preview in the right column. `None` uses the
    /// preview's responsive 16:9 height.
    #[serde(default)]
    pub preview_height: Option<f32>,
}

impl PanelData {
    /// The starter set a new install sees (ProPresenter ships similar examples).
    fn starter() -> Self {
        PanelData {
            audio: Vec::new(),
            timers: vec![
                TimerDef::new("Segment Countdown", TimerKind::Countdown { seconds: 300 }),
                TimerDef::new(
                    "Service Start",
                    TimerKind::CountdownTo {
                        hour: 10,
                        minute: 0,
                    },
                ),
                TimerDef::new("Sermon", TimerKind::Elapsed),
            ],
            recent_messages: Vec::new(),
            messages: vec![MessageDef {
                name: "Parent Pickup".into(),
                text: "Parent of child #123, please come to the kids check-in desk".into(),
            }],
            macros: vec![MacroDef {
                name: "Clear Everything".into(),
                actions: vec![MacroAction::ClearAll, MacroAction::StopAudio],
            }],
            preview_height: None,
        }
    }

    /// The saved panel (or the starter set) and a message when the file had to be recovered.
    pub fn load(config_dir: &std::path::Path) -> (Self, Option<String>) {
        let (data, warning) = canticle_store::load_with_backup(&config_dir.join(PANEL_FILE));
        (data.unwrap_or_else(Self::starter), warning)
    }

    pub fn save(&self, config_dir: &std::path::Path) -> anyhow::Result<()> {
        canticle_store::save_prefs(&config_dir.join(PANEL_FILE), self)
    }
}

fn local_seconds_of_day() -> u32 {
    #[cfg(unix)]
    {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0) as libc::time_t;
        // SAFETY: `localtime_r` writes only into the `tm` we own.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if unsafe { !libc::localtime_r(&now, &mut tm).is_null() } {
            return tm.tm_hour as u32 * 3600 + tm.tm_min as u32 * 60 + tm.tm_sec as u32;
        }
    }
    (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        % 86_400) as u32
}

/// What is being edited in a tab (the row's disclosure arrow).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Editing {
    Timer(usize),
    Message(usize),
    Macro(usize),
}

pub(super) struct RightPanel {
    pub tab: RightTab,
    pub mode: TransportMode,
    pub data: PanelData,
    saved: PanelData,
    timer_runs: Vec<TimerRun>,
    pub active_message: Option<usize>,
    pub recent_message: Option<MessageDef>,
    pub active_props: Vec<String>,
    track: Option<(usize, canticle_app::audio::Track)>,
    /// Tests can mark audio live without opening an output device.
    #[cfg(test)]
    pub audio_live_for_test: bool,
    audio_volume: f32,
    editing: Option<Editing>,
    import_rx: Option<std::sync::mpsc::Receiver<Result<Vec<String>, String>>>,
    pub error: Option<String>,
    /// Saving is off for tests and screenshot runs.
    pub persist: bool,
    /// Effective preview height used during the current frame's layout.
    preview_height_for_frame: f32,
}

impl Default for RightPanel {
    fn default() -> Self {
        let data = PanelData::starter();
        RightPanel {
            tab: RightTab::default(),
            mode: TransportMode::default(),
            saved: data.clone(),
            data,
            timer_runs: Vec::new(),
            active_message: None,
            recent_message: None,
            active_props: Vec::new(),
            track: None,
            #[cfg(test)]
            audio_live_for_test: false,
            audio_volume: 1.0,
            editing: None,
            import_rx: None,
            error: None,
            persist: false,
            preview_height_for_frame: 0.0,
        }
    }
}

impl RightPanel {
    pub fn load(config_dir: &std::path::Path) -> Self {
        let (data, error) = PanelData::load(config_dir);
        RightPanel {
            saved: data.clone(),
            data,
            error,
            persist: true,
            ..Default::default()
        }
    }

    /// Reload saved panel data without dropping timer runs, messages, props or audio.
    pub fn reload_persisted(&mut self, config_dir: &std::path::Path) {
        let persist = self.persist;
        let (data, error) = PanelData::load(config_dir);
        self.saved = data.clone();
        self.data = data;
        self.error = error;
        self.persist = persist;
        self.timer_runs
            .resize(self.data.timers.len(), TimerRun::default());
        if self
            .active_message
            .is_some_and(|index| index >= self.data.messages.len())
        {
            self.active_message = None;
        }
    }

    #[cfg(test)]
    pub(crate) fn timer_is_running(&mut self, index: usize) -> bool {
        self.run(index).running()
    }

    pub fn set_tab_by_name(&mut self, name: &str) {
        self.tab = match name.to_ascii_lowercase().as_str() {
            "stage" => RightTab::Stage,
            "timers" => RightTab::Timers,
            "messages" => RightTab::Messages,
            "props" => RightTab::Props,
            "macros" => RightTab::Macros,
            _ => RightTab::Audio,
        };
    }

    fn run(&mut self, index: usize) -> &mut TimerRun {
        if self.timer_runs.len() <= index {
            self.timer_runs.resize(index + 1, TimerRun::default());
        }
        &mut self.timer_runs[index]
    }

    fn toggle_timer(&mut self, index: usize) {
        let kind = self.data.timers[index].kind.clone();
        self.run(index)
            .toggle(&kind, local_seconds_of_day(), Instant::now());
    }
}

impl CanticleApp {
    /// Start or pause a countdown from the timers tab. Starting one ends a test pattern
    /// so the countdown is visible on the audience screens.
    pub(crate) fn toggle_timer_for_live(&mut self, index: usize) {
        if self.refuse_output(crate::practice::OutputPath::Timer) {
            return;
        }
        #[cfg(test)]
        {
            self.practice.timers_started += 1;
        }
        if !self.rp.run(index).running() {
            self.screen_test.end_for_live_or_clear();
        }
        self.rp.toggle_timer(index);
    }
}

impl RightPanel {
    /// The layout's Timer element remains available for the elapsed clock.
    pub fn stage_timer(&self) -> Option<(String, String)> {
        self.data
            .timers
            .iter()
            .zip(&self.timer_runs)
            .find(|(def, run)| matches!(def.kind, TimerKind::Elapsed) && run.visible())
            .map(|(def, run)| {
                (
                    def.name.clone(),
                    countdowns::display_time(run.seconds(&def.kind, 0, Instant::now())),
                )
            })
    }

    /// Wall-clock start of the clock `stage_timer` shows, while it runs.
    pub fn stage_timer_since_ms(&self) -> Option<u64> {
        self.data
            .timers
            .iter()
            .zip(&self.timer_runs)
            .find(|(def, run)| matches!(def.kind, TimerKind::Elapsed) && run.visible())
            .and_then(|(_, run)| run.counting_from())
            .map(super::output_host::wall_ms)
    }

    pub fn visible_countdowns(&self, screen: countdowns::Screen) -> Vec<countdowns::Countdown> {
        let now = Instant::now();
        self.data
            .timers
            .iter()
            .zip(&self.timer_runs)
            .filter(|(def, run)| {
                run.visible()
                    && !matches!(def.kind, TimerKind::Elapsed)
                    && (def.screen == screen || def.screen == countdowns::Screen::Both)
            })
            .map(|(def, run)| countdowns::Countdown {
                name: def.name.clone(),
                value: countdowns::display_time(run.seconds(&def.kind, 0, now)),
                template: def.template,
                clock: run.ends_at().map(|at| countdowns::CountdownClock {
                    ends_ms: super::output_host::wall_ms(at),
                    clear: !matches!(def.at_zero, countdowns::AtZero::Hold),
                }),
            })
            .collect()
    }

    pub fn tick_timers(&mut self, ctx: &egui::Context) -> bool {
        let mut go_to_first = false;
        let now = Instant::now();
        for (def, run) in self.data.timers.iter().zip(&mut self.timer_runs) {
            if run.tick(now, def.at_zero) == Some(countdowns::AtZero::FirstPlanItem) {
                go_to_first = true;
            }
            if run.running() {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        go_to_first
    }

    pub fn stop_audio(&mut self) {
        self.track = None;
    }

    pub fn audio_volume(&self) -> f32 {
        self.audio_volume
    }

    pub fn clear_finished_audio(&mut self) {
        if self
            .track
            .as_ref()
            .is_some_and(|(_, track)| track.finished())
        {
            self.stop_audio();
        }
    }

    pub fn resume_audio(&self) {
        if let Some((_, track)) = &self.track {
            track.resume();
        }
    }

    pub fn playing_audio_index(&self) -> Option<usize> {
        self.track.as_ref().map(|(index, _)| *index)
    }

    /// True while a track is loaded, including paused, so Practice can treat it as live.
    pub fn audio_output_active(&self) -> bool {
        #[cfg(test)]
        {
            self.track.is_some() || self.audio_live_for_test
        }
        #[cfg(not(test))]
        {
            self.track.is_some()
        }
    }

    pub fn audio_clock(&self) -> Option<super::auto_advance::AudioClock<'_>> {
        let (index, track) = self.track.as_ref()?;
        Some(super::auto_advance::AudioClock {
            path: &self.data.audio.get(*index)?.path,
            position: track.position().as_secs_f64(),
            duration: track.duration().map(|duration| duration.as_secs_f64()),
            paused: track.is_paused(),
            finished: track.finished(),
        })
    }

    pub fn prepare_audio(&mut self, index: usize) -> bool {
        let Some(item) = self.data.audio.get(index) else {
            return false;
        };
        match canticle_app::audio::Track::prepare_file(std::path::Path::new(&item.path)) {
            Ok(track) => {
                track.set_volume(self.audio_volume);
                self.track = Some((index, track));
                self.mode = TransportMode::Audio;
                self.error = None;
                true
            }
            Err(e) => {
                self.error = Some(format!("Could not play {}: {e}", item.name()));
                false
            }
        }
    }

    fn add_audio_paths(&mut self, paths: impl IntoIterator<Item = String>) {
        for path in paths {
            if is_audio_file(&path) && !self.data.audio.iter().any(|a| a.path == path) {
                self.data.audio.push(AudioItem { path });
            }
        }
    }

    /// Ask the system file picker for audio files, off the UI thread.
    fn start_audio_import(&mut self, ctx: &egui::Context) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.import_rx = Some(rx);
        // The picker blocks on a worker thread. Ask egui to run another frame
        // when it returns so cancellation, imported paths, and picker errors
        // become visible even when no other UI event occurs.
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(pick_audio_files().map_err(|e| e.to_string()));
            ctx.request_repaint();
        });
    }

    /// Add the files the picker returned, or say why nothing was added.
    fn finish_audio_import(&mut self, picked: Result<Vec<String>, String>) {
        match picked {
            Ok(paths) => {
                if let Some(error) = &self.error {
                    if error.starts_with("Could not import audio.")
                        || error.starts_with("None of those files are audio.")
                    {
                        self.error = None;
                    }
                }
                let picked_any = !paths.is_empty();
                let audio: Vec<String> = paths.into_iter().filter(|p| is_audio_file(p)).collect();
                if picked_any && audio.is_empty() {
                    self.error = Some(
                        "None of those files are audio. Pick MP3, WAV, M4A, AAC, FLAC, OGG or AIFF files."
                            .into(),
                    );
                }
                self.add_audio_paths(audio);
            }
            Err(e) => self.error = Some(format!("Could not import audio. {e}")),
        }
    }

    /// Save when anything persistent changed.
    pub fn save_if_changed(&mut self, config_dir: Option<&std::path::Path>) {
        if !self.persist || self.data == self.saved {
            return;
        }
        if let Some(dir) = config_dir {
            if let Err(e) = self.data.save(dir) {
                self.error = Some(format!("Could not save panel: {e}"));
                return;
            }
        }
        self.saved = self.data.clone();
    }
}

/// macOS: the system picker, limited to audio files. Cancel picks nothing.
#[cfg(target_os = "macos")]
fn pick_audio_files() -> anyhow::Result<Vec<String>> {
    let _dialog = super::watchdog::file_dialog_guard();
    let script = r#"set picked to choose file with prompt "Import Audio" of type {"public.audio"} with multiple selections allowed
set out to ""
repeat with f in picked
set out to out & POSIX path of f & linefeed
end repeat
return out"#;
    let output = std::process::Command::new("/usr/bin/osascript")
        .arg("-e")
        .arg(script)
        .output()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        // -128 is "User canceled".
        anyhow::ensure!(
            stderr.contains("-128"),
            "Could not open the file picker. {}",
            stderr.trim()
        );
        return Ok(Vec::new());
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect())
}

/// Windows and Linux: the same system picker the library import uses.
#[cfg(not(target_os = "macos"))]
fn pick_audio_files() -> anyhow::Result<Vec<String>> {
    Ok(super::library_import::pick_import_paths(false)?
        .into_iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect())
}

fn is_audio_file(path: &str) -> bool {
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "mp3" | "wav" | "m4a" | "aac" | "flac" | "ogg" | "aif" | "aiff"
    )
}

impl CanticleApp {
    /// Props and the shown message, on every output above the slide.
    pub(super) fn refresh_global_overlays(&mut self) {
        let (texts, boxes) = match &self.overlays {
            Some(overlays) => super::resolve_overlay_items(overlays, &self.rp.active_props),
            None => Default::default(),
        };
        let (message_text, message_box) = self
            .rp
            .audience_message()
            .map(|message| super::messages::overlay(&message.text))
            .unwrap_or_default();
        for output in &mut self.outputs {
            output.global_text_items = texts.clone();
            output.global_box_items = boxes.clone();
            output.message_text_items.clone_from(&message_text);
            output.message_box_items.clone_from(&message_box);
        }
    }

    pub(crate) fn run_macro(&mut self, index: usize) {
        if self.refuse_output(crate::practice::OutputPath::Macro) {
            return;
        }
        #[cfg(test)]
        {
            self.practice.macros_ran += 1;
        }
        let Some(def) = self.rp.data.macros.get(index).cloned() else {
            return;
        };
        for action in def.actions {
            match action {
                MacroAction::ClearAll => {
                    self.apply_live_command(super::live_commands::LiveCommand::ClearAll)
                }
                MacroAction::ClearSlide => self
                    .apply_live_command(super::live_commands::LiveCommand::Clear(ClearLayer::Text)),
                MacroAction::ClearProps => {
                    self.rp.active_props.clear();
                    self.refresh_global_overlays();
                }
                MacroAction::ClearMessage => self.clear_messages(),
                MacroAction::NextSlide => {
                    self.apply_live_command(super::live_commands::LiveCommand::Next)
                }
                MacroAction::PreviousSlide => {
                    self.apply_live_command(super::live_commands::LiveCommand::Previous)
                }
                MacroAction::ShowMessage(name) => {
                    if let Some(i) = self.rp.data.messages.iter().position(|m| m.name == name) {
                        self.show_audience_message(i);
                    }
                }
                MacroAction::StartTimer(name) => {
                    if let Some(i) = self.rp.data.timers.iter().position(|t| t.name == name) {
                        if !self.rp.run(i).running() {
                            self.toggle_timer_for_live(i);
                        }
                    }
                }
                MacroAction::ResetTimer(name) => {
                    if let Some(i) = self.rp.data.timers.iter().position(|t| t.name == name) {
                        self.rp.run(i).reset();
                    }
                }
                MacroAction::ToggleProp(id) => self.toggle_prop(&id),
                MacroAction::StopAudio => self.rp.stop_audio(),
            }
        }
    }

    pub(super) fn toggle_prop(&mut self, id: &str) {
        if let Some(at) = self.rp.active_props.iter().position(|p| p == id) {
            self.rp.active_props.remove(at);
        } else {
            self.screen_test.end_for_live_or_clear();
            self.rp.active_props.push(id.to_string());
        }
        self.refresh_global_overlays();
    }

    pub(super) fn clear_outputs(&mut self, layer: ClearLayer) {
        self.screen_test.end_for_live_or_clear();
        if matches!(layer, ClearLayer::Text | ClearLayer::All) {
            self.drop_pending_scripture();
            self.smart.engine.live_content.clear();
            self.fence_heard_scripture();
        }
        for output in &mut self.outputs {
            output.clear(layer);
        }
    }

    /// ProPresenter's "Clear All": every output layer, props, message and audio.
    /// Visual layers stay independent in Setup, where the Visuals drawer can stop them.
    /// When Presenter hides that drawer, Clear All also stops visuals so the room can
    /// always be cleared.
    pub(super) fn clear_everything(&mut self) {
        self.screen_test.end_for_live_or_clear();
        self.drop_pending_scripture();
        self.clear_outputs(ClearLayer::All);
        // Drawings too, even when no slide was live (the slide key won't change).
        self.draw.clear();
        self.rp.active_props.clear();
        self.rp.timer_runs.clear();
        for output in &mut self.outputs {
            output.countdowns.clear();
        }
        self.rp.stop_audio();
        self.clear_messages();
        if !self.shows(super::app_mode::Panel::Visuals) {
            self.stop_all_visuals();
        }
    }

    fn right_tabs(&self) -> Vec<RightTab> {
        visible_right_tabs(
            self.shows(super::app_mode::Panel::Countdowns),
            self.shows(super::app_mode::Panel::Messages),
            self.shows(super::app_mode::Panel::ShowLookEditing),
        )
    }

    /// The whole right column.
    pub(super) fn show_right_panel(&mut self, ui: &mut egui::Ui) {
        let tabs = self.right_tabs();
        self.rp.tab = visible_right_tab(self.rp.tab, &tabs);
        if let Some(rx) = &self.rp.import_rx {
            if let Ok(picked) = rx.try_recv() {
                self.rp.finish_audio_import(picked);
                self.rp.import_rx = None;
            }
        }
        if self.rp.tab == RightTab::Audio {
            let dropped: Vec<String> = ui.ctx().input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .map(|f| f.path().to_string_lossy().into_owned())
                    .filter(|p| !p.is_empty())
                    .collect()
            });
            if dropped.iter().any(|p| is_audio_file(p)) {
                self.rp.add_audio_paths(dropped);
            }
        }
        if self.rp.track.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }

        self.preview_header(ui);
        self.preview_with_clear_strip(ui);
        self.clear_all_bar(ui);
        self.screen_menu_row(ui);
        let next_preview = self.next_preview();
        self.next_slide_preview(ui, &next_preview);
        self.preview_context_card(ui);
        self.transport_area(ui);
        let item_spacing_y = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = 0.0;
        let current_block = preview_block_height(self.rp.preview_height_for_frame);
        let (splitter, resize) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), RIGHT_SPLITTER_HEIGHT),
            egui::Sense::drag(),
        );
        let resize = resize
            .on_hover_and_drag_cursor(egui::CursorIcon::ResizeVertical)
            .on_hover_text("Drag to resize the live preview and utility panel");
        ui.painter().rect_filled(
            splitter,
            0.0,
            if resize.hovered() || resize.dragged() {
                theme::ACCENT.gamma_multiply(0.65)
            } else {
                theme::PRIMARY_LIGHTER
            },
        );
        let grip_color = if resize.hovered() || resize.dragged() {
            theme::TEXT_PRIMARY
        } else {
            theme::TEXT_SECONDARY
        };
        let grip_y = splitter.center().y;
        ui.painter().line_segment(
            [
                egui::pos2(splitter.center().x - 14.0, grip_y),
                egui::pos2(splitter.center().x + 14.0, grip_y),
            ],
            egui::Stroke::new(2.0, grip_color),
        );
        for offset in [-8.0, 0.0, 8.0] {
            ui.painter().circle_filled(
                egui::pos2(splitter.center().x + offset, grip_y),
                1.5,
                grip_color,
            );
        }
        if resize.dragged() && resize.drag_delta().y != 0.0 {
            // Allocation with zero spacing removes the normal trailing gap
            // from available_height; put it back for the bounds calculation.
            let room_below = (ui.available_height() - item_spacing_y).max(0.0);
            let max_block =
                (current_block + room_below - RIGHT_TAB_BAR_HEIGHT - RIGHT_MIN_UTILITY_HEIGHT)
                    .max(1.0);
            let max_content = max_preview_content_height(max_block);
            let min_content = if max_content >= RIGHT_MIN_PREVIEW_HEIGHT {
                RIGHT_MIN_PREVIEW_HEIGHT
            } else {
                max_content
            };
            let desired_block = current_block + resize.drag_delta().y;
            let desired_content = max_preview_content_height(desired_block);
            self.rp.data.preview_height = Some(desired_content.clamp(min_content, max_content));
        }
        self.tab_bar(ui);
        // Keep the splitter and tab bar flush, but do not let that compact
        // spacing leak into the utility panel's row layout.
        ui.spacing_mut().item_spacing.y = item_spacing_y;
        egui::ScrollArea::vertical()
            .id_salt("right_tab_body")
            .auto_shrink([false, false])
            .show(ui, |ui| match self.rp.tab {
                RightTab::Audio => self.audio_tab(ui),
                RightTab::Stage => self.stage_tab(ui),
                RightTab::Timers => self.timers_tab(ui),
                RightTab::Messages => self.messages_tab(ui),
                RightTab::Props => self.props_tab(ui),
                RightTab::Macros => self.macros_tab(ui),
            });
        let dir = self.paths.as_ref().ok().map(|p| p.config_dir.clone());
        if !self.practice_active() {
            self.rp.save_if_changed(dir.as_deref());
        }
    }

    pub(super) fn preview_status(&self) -> PreviewStatus {
        match self.preview_output_index() {
            None => PreviewStatus::AudienceOff,
            Some(i) if self.outputs[i].live_show_id().is_some() => PreviewStatus::Live,
            Some(_) => PreviewStatus::NoSlide,
        }
    }

    pub(super) fn preview_context(&mut self) -> Option<PreviewContext> {
        let output = &self.outputs[self.preview_output_index()?];
        let hidden_by_look = !output.look.slide;
        self.listing_index_for_show_id(output.live_show_id()?)?;
        let snapshot = self.stage_snapshot();
        Some(PreviewContext {
            group: snapshot.group,
            counter: snapshot.counter,
            current: snapshot.current,
            next: snapshot.next,
            hidden_by_look,
        })
    }

    fn preview_header(&mut self, ui: &mut egui::Ui) {
        let is_virtual = self
            .preview_output_index()
            .and_then(|i| self.screens.by_id(&self.outputs[i].screen))
            .is_some_and(|config| config.is_virtual());
        let title = if is_virtual {
            "Virtual screen preview"
        } else {
            "Audience preview"
        };
        let (label, color) = match self.preview_status() {
            PreviewStatus::Live => ("LIVE", theme::SYS_RED),
            PreviewStatus::NoSlide => ("NO SLIDE", theme::TEXT_SECONDARY),
            PreviewStatus::AudienceOff => ("OFF", theme::TEXT_SECONDARY),
        };
        let (bar, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::hover());
        ui.painter().rect_filled(bar, 0.0, theme::PRIMARY_DARKEST);
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(bar.shrink2(egui::vec2(8.0, 0.0))),
            |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(
                        egui::RichText::new(title)
                            .size(12.0)
                            .color(theme::TEXT_PRIMARY),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        status_pill(ui, label, color);
                    });
                });
            },
        );
    }

    /// Still of the slide Next will present. Uses the thumbnail path so a video
    /// background never starts a second decoder.
    fn next_slide_preview(&mut self, ui: &mut egui::Ui, preview: &super::next_slide::NextPreview) {
        const HEIGHT: f32 = 86.0;
        let (area, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), HEIGHT),
            egui::Sense::hover(),
        );
        ui.painter().rect_filled(area, 0.0, theme::PRIMARY_DARKEST);
        let card = area.shrink2(egui::vec2(8.0, 4.0));
        ui.painter().rect_filled(card, 6.0, theme::GROUP_BG);
        ui.painter().rect_stroke(
            card,
            6.0,
            egui::Stroke::new(1.0, theme::ACCENT),
            egui::StrokeKind::Inside,
        );
        let thumb_w = ((HEIGHT - 16.0) * 16.0 / 9.0).min(card.width() * 0.42);
        let thumb = egui::Rect::from_min_size(
            egui::pos2(card.left() + 6.0, card.top() + 6.0),
            egui::vec2(thumb_w, HEIGHT - 20.0),
        );
        ui.painter().rect_filled(thumb, 2.0, theme::PRIMARY_DARKEST);
        match preview {
            super::next_slide::NextPreview::Slide { snapshot, caption } => {
                super::next_slide::paint_next_thumbnail(
                    ui,
                    thumb,
                    snapshot,
                    self.output_target_format,
                );
                ui.painter().rect_stroke(
                    thumb,
                    2.0,
                    egui::Stroke::new(1.0, theme::ACCENT),
                    egui::StrokeKind::Inside,
                );
                let text_left = thumb.right() + 8.0;
                ui.painter().text(
                    egui::pos2(text_left, card.top() + 14.0),
                    egui::Align2::LEFT_CENTER,
                    "NEXT",
                    egui::FontId::proportional(10.0),
                    theme::ACCENT,
                );
                let mut job = egui::text::LayoutJob::simple(
                    caption.clone(),
                    egui::FontId::proportional(12.0),
                    theme::TEXT_PRIMARY,
                    (card.right() - thumb.right() - 16.0).max(20.0),
                );
                job.wrap = egui::text::TextWrapping {
                    max_width: (card.right() - text_left - 8.0).max(20.0),
                    max_rows: 2,
                    break_anywhere: true,
                    overflow_character: Some('…'),
                };
                let galley = ui.painter().layout_job(job);
                ui.painter().galley(
                    egui::pos2(text_left, card.top() + 24.0),
                    galley,
                    theme::TEXT_PRIMARY,
                );
            }
            super::next_slide::NextPreview::Hidden(reason) => {
                ui.painter().text(
                    card.left_center() + egui::vec2(10.0, 0.0),
                    egui::Align2::LEFT_CENTER,
                    format!("NEXT  ·  {reason}"),
                    egui::FontId::proportional(12.0),
                    theme::TEXT_SECONDARY,
                );
            }
            super::next_slide::NextPreview::End | super::next_slide::NextPreview::None => {
                ui.painter().text(
                    card.left_center() + egui::vec2(10.0, 0.0),
                    egui::Align2::LEFT_CENTER,
                    "NEXT  ·  End",
                    egui::FontId::proportional(12.0),
                    theme::TEXT_SECONDARY,
                );
            }
        }
    }

    fn preview_context_card(&mut self, ui: &mut egui::Ui) {
        let context = self.preview_context();
        let (area, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 62.0), egui::Sense::hover());
        ui.painter().rect_filled(area, 0.0, theme::PRIMARY_DARKEST);
        let card = area.shrink2(egui::vec2(8.0, 4.0));
        ui.painter().rect_filled(card, 6.0, theme::GROUP_BG);
        ui.painter().rect_stroke(
            card,
            6.0,
            egui::Stroke::new(1.0, theme::SEPARATOR),
            egui::StrokeKind::Inside,
        );
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(card.shrink2(egui::vec2(8.0, 5.0))),
            |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                let Some(context) = context else {
                    ui.centered_and_justified(|ui| {
                        ui.label(
                            egui::RichText::new("No live slide")
                                .size(11.5)
                                .color(theme::TEXT_SECONDARY),
                        );
                    });
                    return;
                };
                let heading = [
                    context.group,
                    context.counter,
                    context.hidden_by_look.then(|| "hidden by Look".to_owned()),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(heading)
                            .size(10.0)
                            .color(theme::TEXT_SECONDARY),
                    )
                    .truncate(),
                );
                context_line(ui, "Now", &context.current, theme::TEXT_PRIMARY);
                context_line(
                    ui,
                    "Next",
                    context.next.as_deref().unwrap_or("End"),
                    theme::TEXT_SECONDARY,
                );
            },
        );
    }

    fn preview_with_clear_strip(&mut self, ui: &mut egui::Ui) {
        const ICON_COL: f32 = 44.0;
        const X_COL: f32 = 28.0;
        const INSET: f32 = 6.0;
        let width = ui.available_width();
        let preview_w = (width - INSET - ICON_COL - X_COL).max(40.0);
        let natural_preview_height = preview_w * 9.0 / 16.0;
        let total_height = ui.available_height();
        // Reserve the fixed chrome above and below the splitter. The extra
        // 20px covers the optional typing-status row in Clear All.
        let fixed_height = 34.0
            + 25.0
            + 148.0
            + 20.0
            + 62.0
            + 86.0
            + ui.spacing().item_spacing.y
            + RIGHT_SPLITTER_HEIGHT
            + RIGHT_TAB_BAR_HEIGHT
            + RIGHT_MIN_UTILITY_HEIGHT;
        let max_block = (total_height - fixed_height).max(1.0);
        let max_content = max_preview_content_height(max_block);
        let min_content = if max_content >= RIGHT_MIN_PREVIEW_HEIGHT {
            RIGHT_MIN_PREVIEW_HEIGHT
        } else {
            max_content
        };
        let preview_h = self
            .rp
            .data
            .preview_height
            .unwrap_or(natural_preview_height)
            .clamp(min_content, max_content);
        self.rp.preview_height_for_frame = preview_h;
        let pad = (preview_h * 0.22).round();
        let (area, _) = ui.allocate_exact_size(
            egui::vec2(width, preview_h + 2.0 * pad),
            egui::Sense::hover(),
        );
        let preview = egui::Rect::from_min_size(
            area.min + egui::vec2(INSET, pad),
            egui::vec2(preview_w, preview_h),
        );
        ui.painter().rect_filled(area, 0.0, theme::PRIMARY_DARKEST);
        let index = self.preview_output_index();
        let blank = super::OutputWindow::blank(egui::ViewportId::ROOT);
        let output = index.and_then(|i| self.outputs.get(i)).unwrap_or(&blank);
        let key = super::output_view::preview_resource_key(index.map(|_| output.id));
        super::output_view::paint_live(
            ui,
            preview,
            output,
            self.output_target_format,
            key,
            &self.visuals_frames(),
            self.visuals_deck.override_slide_backgrounds,
        );
        if let (Some(show), Some(layout), Some(position)) =
            (&output.source, &output.show_layout, output.slide_index)
        {
            super::auto_advance::paint_progress(
                ui,
                preview,
                self.timing_progress(show, layout, position),
            );
        }
        self.draw_preview(ui, preview, area);
        // Test pattern and Identify on the previewed screen. Virtual screens have no
        // OS window, so the preview is the only place they appear. The pattern covers
        // Draw marks the same way the audience window does.
        if let Some(i) = index {
            if let Some(screen_index) = self.screens.index_of(&self.outputs[i].screen) {
                let config = &self.screens.screens[screen_index];
                super::screen_test::paint_on_output(
                    &self.screen_test,
                    ui,
                    preview,
                    &config.id,
                    &config.name,
                );
                if self.screens.identifying() && config.is_virtual() {
                    super::screens::paint_identify(ui, preview, screen_index, config);
                }
            }
        }
        if self.outputs.is_empty() {
            self.audience_off_notice(ui, preview);
        }
        let edge = if self.preview_status() == PreviewStatus::Live {
            theme::SYS_RED.gamma_multiply(0.7)
        } else {
            theme::MENU_EDGE
        };
        ui.painter().rect_stroke(
            preview,
            2.0,
            egui::Stroke::new(1.0, edge),
            egui::StrokeKind::Outside,
        );

        // Clear strip: the round clear-all button, then a column of layer buttons
        // (audio, message, props, slide, media, effect).
        let strip = egui::Rect::from_min_max(egui::pos2(preview.right(), area.top()), area.max);
        ui.painter().rect_filled(strip, 0.0, theme::PRIMARY_DARKEST);
        let col =
            egui::Rect::from_min_max(egui::pos2(area.right() - ICON_COL, area.top()), area.max);
        ui.painter().vline(
            col.left(),
            col.y_range(),
            egui::Stroke::new(1.0, egui::Color32::from_gray(0x2a)),
        );
        let mut clicked = None;
        let buttons: [(egui::ImageSource<'_>, &str, u8, bool); 6] = [
            (
                egui::include_image!("../assets/icons/fs_audio.svg"),
                "Clear audio",
                0,
                self.rp.track.is_some(),
            ),
            (
                egui::include_image!("../assets/icons/fs_message.svg"),
                "Clear Messages",
                1,
                self.rp.audience_message().is_some() || self.stage.message_shown,
            ),
            (
                egui::include_image!("../assets/icons/fs_overlays.svg"),
                "Clear props",
                2,
                !self.rp.active_props.is_empty(),
            ),
            (
                egui::include_image!("../assets/icons/fs_text.svg"),
                "Clear slide",
                3,
                index
                    .and_then(|i| self.outputs.get(i))
                    .is_some_and(|o| o.slide_index.is_some()),
            ),
            (
                egui::include_image!("../assets/icons/fs_media.svg"),
                "Clear media",
                4,
                index
                    .and_then(|i| self.outputs.get(i))
                    .is_some_and(|o| o.background_path.is_some()),
            ),
            (
                egui::include_image!("../assets/icons/fs_effect.svg"),
                "Clear effect",
                5,
                index.and_then(|i| self.outputs.get(i)).is_some_and(|o| {
                    o.effect != canticle_compositor::effects_paint::EffectKind::None
                }),
            ),
        ];
        let step = col.height() / buttons.len() as f32;
        for (n, (icon, label, id, active)) in buttons.into_iter().enumerate() {
            let r = egui::Rect::from_min_size(
                egui::pos2(col.left(), col.top() + n as f32 * step),
                egui::vec2(col.width(), step),
            );
            if n > 0 {
                ui.painter().hline(
                    r.x_range(),
                    r.top(),
                    egui::Stroke::new(1.0, egui::Color32::from_gray(0x2a)),
                );
            }
            let resp = ui
                .interact(
                    r,
                    ui.scope_id().with(("clear_strip", id)),
                    egui::Sense::click(),
                )
                .on_hover_text(label);
            if resp.hovered() {
                ui.painter()
                    .rect_filled(r.shrink(1.0), 0.0, egui::Color32::from_white_alpha(14));
            }
            // A layer that is on the output (so there is something to clear) reads as a
            // selected row: neutral fill, graphite rail, white glyph. No blue.
            let tint = if active {
                ui.painter()
                    .rect_filled(r.shrink(1.0), 0.0, theme::SELECTION);
                ui.painter().rect_filled(
                    egui::Rect::from_min_size(r.left_top(), egui::vec2(2.0, r.height())),
                    0.0,
                    theme::ACCENT,
                );
                egui::Color32::WHITE
            } else {
                egui::Color32::from_gray(0x8e)
            };
            egui::Image::new(icon).tint(tint).paint_at(
                ui,
                egui::Rect::from_center_size(r.center(), egui::vec2(18.0, 18.0)),
            );
            if resp.clicked() {
                clicked = Some(id);
            }
        }
        let x_center = egui::pos2(preview.right() + X_COL / 2.0, preview.center().y);
        let x_rect = egui::Rect::from_center_size(x_center, egui::vec2(20.0, 20.0));
        let x_resp = ui
            .interact(
                x_rect,
                ui.scope_id().with("clear_all_x"),
                egui::Sense::click(),
            )
            .on_hover_text("Clear all (⇧Esc)");
        ui.painter().circle_filled(
            x_center,
            10.0,
            if x_resp.hovered() {
                egui::Color32::from_gray(0xd8)
            } else {
                egui::Color32::WHITE
            },
        );
        egui::Image::new(egui::include_image!("../assets/icons/fs_close.svg"))
            .tint(egui::Color32::BLACK)
            .paint_at(ui, x_rect.shrink(3.5));
        if x_resp.clicked() {
            self.apply_live_command(super::live_commands::LiveCommand::ClearAll);
        }
        match clicked {
            Some(0) => self.rp.stop_audio(),
            Some(1) => self.clear_messages(),
            Some(2) => {
                self.rp.active_props.clear();
                self.refresh_global_overlays();
            }
            Some(3) => {
                self.apply_live_command(super::live_commands::LiveCommand::Clear(ClearLayer::Text))
            }
            Some(4) => self.apply_live_command(super::live_commands::LiveCommand::Clear(
                ClearLayer::Background,
            )),
            Some(5) => self
                .apply_live_command(super::live_commands::LiveCommand::Clear(ClearLayer::Effect)),
            _ => {}
        }
    }

    /// Over the preview when no audience screen is open: say so, and offer to turn them on.
    fn audience_off_notice(&mut self, ui: &mut egui::Ui, preview: egui::Rect) {
        ui.painter().text(
            preview.center() - egui::vec2(0.0, 14.0),
            egui::Align2::CENTER_CENTER,
            "Audience screen is off",
            egui::FontId::proportional(13.0),
            theme::TEXT_PRIMARY,
        );
        let button = egui::Rect::from_center_size(
            preview.center() + egui::vec2(0.0, 14.0),
            egui::vec2(84.0, 22.0),
        );
        if ui
            .place(button, egui::Button::new("Turn On"))
            .on_hover_text("Open the audience screens (⌘3)")
            .clicked()
        {
            self.toggle_audience();
        }
    }

    /// A labelled, full-width Clear All button under the preview (same as the round
    /// button and Shift+Esc), plus a note while slide keys are paused for typing.
    fn clear_all_bar(&mut self, ui: &mut egui::Ui) {
        let (bar, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::hover());
        ui.painter().rect_filled(bar, 0.0, theme::PRIMARY_DARKEST);
        let button = bar.shrink2(egui::vec2(8.0, 4.0));
        let resp = ui
            .interact(
                button,
                ui.scope_id().with("clear_all_bar"),
                egui::Sense::click(),
            )
            .on_hover_text("Clear everything from the audience screens (Shift+Esc)");
        let fill = if resp.is_pointer_button_down_on() {
            theme::FILL_STRONG
        } else if resp.hovered() {
            egui::Color32::from_white_alpha(22)
        } else {
            egui::Color32::from_white_alpha(12)
        };
        ui.painter().rect_filled(button, 4.0, fill);
        ui.painter().rect_stroke(
            button,
            4.0,
            egui::Stroke::new(1.0, theme::ACCENT.gamma_multiply(0.5)),
            egui::StrokeKind::Inside,
        );
        ui.painter().text(
            button.left_center() + egui::vec2(10.0, 0.0),
            egui::Align2::LEFT_CENTER,
            "Clear All · ⇧Esc",
            egui::FontId::proportional(13.0),
            theme::TEXT_PRIMARY,
        );
        if resp.clicked() {
            self.apply_live_command(super::live_commands::LiveCommand::ClearAll);
        }
        if !self.edit_mode && ui.ctx().text_edit_focused() {
            let (note, _) = ui
                .allocate_exact_size(egui::vec2(ui.available_width(), 20.0), egui::Sense::hover());
            ui.painter().rect_filled(note, 0.0, theme::PRIMARY_DARKEST);
            ui.painter().text(
                note.center(),
                egui::Align2::CENTER_CENTER,
                "Slide keys paused while typing · Esc leaves the field",
                egui::FontId::proportional(11.0),
                theme::TEXT_SECONDARY,
            );
        }
    }

    /// "Screen ▾": which screen the preview shows, plus adding, removing and effects.
    fn screen_menu_row(&mut self, ui: &mut egui::Ui) {
        let (bar, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 25.0), egui::Sense::hover());
        ui.painter().rect_filled(bar, 0.0, theme::PRIMARY_DARKEST);
        let index = self.preview_output_index();
        let screen_name = |app: &Self, i: usize| {
            let Some(config) = app.screens.by_id(&app.outputs[i].screen) else {
                return format!("Screen {}", i + 1);
            };
            if config.is_virtual() {
                format!("{} (Virtual)", config.name)
            } else {
                config.name.clone()
            }
        };
        let title = index.map_or("Screen".to_string(), |i| screen_name(self, i));
        let names: Vec<String> = (0..self.outputs.len())
            .map(|i| screen_name(self, i))
            .collect();
        let mut configure = false;
        let mut add = false;
        let mut remove = None;
        let mut effect = None;
        let mut source = None;
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(bar.shrink2(egui::vec2(8.0, 1.0))),
            |ui| {
                ui.horizontal_centered(|ui| {
                    ui.visuals_mut().widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
                    ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::NONE;
                    super::mac_menu_button(
                        ui,
                        egui::RichText::new(format!("{title} ⌄"))
                            .size(12.5)
                            .color(egui::Color32::from_gray(0xc8)),
                        |ui| {
                            for (i, output) in self.outputs.iter().enumerate() {
                                if ui.selectable_label(index == Some(i), &names[i]).clicked() {
                                    self.preview_output = Some(output.id);
                                }
                            }
                            if !self.outputs.is_empty() {
                                ui.separator();
                            }
                            if ui.button("Add screen").clicked() {
                                add = true;
                                ui.close();
                            }
                            if let Some(i) = index {
                                ui.menu_button("Show on this screen", |ui| {
                                    if ui.button("Nothing").clicked() {
                                        source = Some((i, None));
                                    }
                                    for (li, listing) in self.listings.iter().enumerate() {
                                        if ui.button(&listing.name).clicked() {
                                            source = Some((i, Some(li)));
                                        }
                                    }
                                });
                                ui.menu_button("Effect", |ui| {
                                    for kind in canticle_compositor::effects_paint::EffectKind::ALL
                                    {
                                        if ui
                                            .selectable_label(
                                                self.outputs[i].effect == kind,
                                                kind.label(),
                                            )
                                            .clicked()
                                        {
                                            effect = Some((i, kind));
                                        }
                                    }
                                });
                                if ui.button(format!("Close {}", names[i])).clicked() {
                                    remove = Some(i);
                                    ui.close();
                                }
                            }
                            ui.separator();
                            if ui.button("Configure Screens…").clicked() {
                                configure = true;
                                ui.close();
                            }
                        },
                    );
                    if let Some(output) = index.and_then(|i| self.outputs.get(i)) {
                        let name = output
                            .source
                            .as_ref()
                            .and_then(|id| self.listings.iter().find(|l| &l.id == id))
                            .map_or("Nothing assigned", |l| l.name.as_str());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(name)
                                        .size(11.5)
                                        .color(theme::TEXT_SECONDARY),
                                )
                                .truncate(),
                            );
                        });
                    }
                });
            },
        );
        if add {
            self.add_output_window();
            self.refresh_global_overlays();
        }
        if let Some((i, s)) = source {
            self.assign_output_source(i, s);
        }
        if let Some((i, kind)) = effect {
            self.outputs[i].set_effect(kind);
        }
        if let Some(i) = remove {
            self.outputs.remove(i);
        }
        if configure {
            self.open_configure_screens();
        }
    }

    fn transport_area(&mut self, ui: &mut egui::Ui) {
        // mode bar: what the transport below controls
        let (bar, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::hover());
        ui.painter().rect_filled(bar, 0.0, theme::BAR_BG);
        ui.painter().hline(
            bar.x_range(),
            bar.top(),
            egui::Stroke::new(1.0, theme::PRIMARY_LIGHTER),
        );
        ui.painter().hline(
            bar.x_range(),
            bar.bottom(),
            egui::Stroke::new(1.0, theme::PRIMARY_LIGHTER),
        );
        let modes: [(egui::ImageSource<'_>, &str, TransportMode); 3] = [
            (
                egui::include_image!("../assets/icons/fs_text.svg"),
                "Slides",
                TransportMode::Slide,
            ),
            (
                egui::include_image!("../assets/icons/fs_message.svg"),
                "Message",
                TransportMode::Message,
            ),
            (
                egui::include_image!("../assets/icons/fs_audio.svg"),
                "Audio",
                TransportMode::Audio,
            ),
        ];
        let w = 26.0;
        let start = bar.center().x - w * 1.5;
        for (n, (icon, label, mode)) in modes.into_iter().enumerate() {
            let r = egui::Rect::from_min_size(
                egui::pos2(start + n as f32 * w, bar.top()),
                egui::vec2(w, bar.height()),
            );
            let resp = ui
                .interact(r, ui.scope_id().with(("mode", n)), egui::Sense::click())
                .on_hover_text(label);
            let on = self.rp.mode == mode;
            let tint = if on {
                egui::Color32::WHITE
            } else if resp.hovered() {
                egui::Color32::from_gray(0xc8)
            } else {
                egui::Color32::from_gray(0x8a)
            };
            egui::Image::new(icon).tint(tint).paint_at(
                ui,
                egui::Rect::from_center_size(r.center(), egui::vec2(17.0, 17.0)),
            );
            if resp.clicked() {
                self.rp.mode = mode;
            }
        }
        egui::Frame::new()
            .inner_margin(egui::Margin {
                left: 12,
                right: 12,
                top: 14,
                bottom: 10,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(96.0);
                match self.rp.mode {
                    TransportMode::Slide => self.show_transport_bar(ui),
                    TransportMode::Message => match self.rp.audience_message() {
                        Some(m) => {
                            ui.label(egui::RichText::new(&m.name).strong());
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&m.text)
                                        .size(12.0)
                                        .color(theme::TEXT_SECONDARY),
                                )
                                .truncate(),
                            );
                            if ui.button("Clear Messages").clicked() {
                                self.clear_messages();
                            }
                        }
                        None => {
                            ui.vertical_centered(|ui| {
                                ui.add_space(30.0);
                                ui.weak("No message on screen");
                            });
                        }
                    },
                    TransportMode::Audio => self.audio_transport(ui),
                }
            });
    }

    fn audio_transport(&mut self, ui: &mut egui::Ui) {
        let can_seek = !self.recording_slide_timings();
        let (name, pos, len, paused) = match &self.rp.track {
            Some((i, t)) => (
                self.rp
                    .data
                    .audio
                    .get(*i)
                    .map(AudioItem::name)
                    .unwrap_or_default(),
                t.position(),
                t.duration(),
                t.is_paused(),
            ),
            None => (String::new(), Duration::ZERO, None, true),
        };
        ui.add(
            egui::Label::new(
                egui::RichText::new(if name.is_empty() {
                    "No audio playing".to_string()
                } else {
                    name
                })
                .size(12.0),
            )
            .truncate(),
        );
        let (bar, resp) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.0), egui::Sense::click());
        ui.painter().rect_filled(bar, 3.0, theme::PRIMARY_LIGHTER);
        if let Some(len) = len.filter(|l| !l.is_zero()) {
            let f = (pos.as_secs_f32() / len.as_secs_f32()).clamp(0.0, 1.0);
            ui.painter().rect_filled(
                egui::Rect::from_min_size(bar.min, egui::vec2(bar.width() * f, bar.height())),
                3.0,
                theme::ACCENT,
            );
            if let (true, Some(p), Some((_, t))) = (
                resp.clicked() && can_seek,
                resp.interact_pointer_pos(),
                &self.rp.track,
            ) {
                t.seek(len.mul_f32(((p.x - bar.left()) / bar.width()).clamp(0.0, 1.0)));
            }
        }
        ui.horizontal(|ui| {
            let fmt = |d: Duration| format!("{}:{:02}", d.as_secs() / 60, d.as_secs() % 60);
            ui.label(
                egui::RichText::new(fmt(pos))
                    .size(11.0)
                    .color(theme::TEXT_SECONDARY),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new(
                        len.map(|l| format!("-{}", fmt(l.saturating_sub(pos))))
                            .unwrap_or_default(),
                    )
                    .size(11.0)
                    .color(theme::TEXT_SECONDARY),
                );
            });
        });
        let has = self.rp.track.is_some();
        ui.horizontal(|ui| {
            ui.add_space(((ui.available_width() - 4.0 * 34.0) / 2.0).max(0.0));
            let icon_button =
                |ui: &mut egui::Ui, icon: egui::ImageSource<'_>, tip: &str, enabled: bool| {
                    ui.add_enabled(
                        enabled,
                        egui::Button::image(
                            egui::Image::new(icon).fit_to_exact_size(egui::vec2(16.0, 16.0)),
                        )
                        .frame(false)
                        .min_size(egui::vec2(30.0, 26.0)),
                    )
                    .on_hover_text(tip)
                    .clicked()
                };
            if icon_button(
                ui,
                egui::include_image!("../assets/icons/fs_rewind.svg"),
                "Back 15 seconds",
                has && can_seek,
            ) {
                if let Some((_, t)) = &self.rp.track {
                    t.seek(pos.saturating_sub(Duration::from_secs(15)));
                }
            }
            let play_icon = if paused {
                egui::include_image!("../assets/icons/fs_play.svg")
            } else {
                egui::include_image!("../assets/icons/fs_pause.svg")
            };
            if icon_button(
                ui,
                play_icon,
                if paused { "Play" } else { "Pause" },
                has || !self.rp.data.audio.is_empty(),
            ) {
                match self.rp.track.as_ref().map(|(_, t)| t.is_paused()) {
                    Some(true) => {
                        if !self.refuse_output(crate::practice::OutputPath::Audio) {
                            self.rp.resume_audio();
                        }
                    }
                    Some(false) => {
                        if let Some((_, t)) = &self.rp.track {
                            t.pause();
                        }
                    }
                    None => self.play_service_audio(0),
                }
            }
            if icon_button(
                ui,
                egui::include_image!("../assets/icons/fs_forward.svg"),
                "Forward 15 seconds",
                has && can_seek,
            ) {
                if let Some((_, t)) = &self.rp.track {
                    t.seek(pos + Duration::from_secs(15));
                }
            }
            if icon_button(
                ui,
                egui::include_image!("../assets/icons/fs_restart.svg"),
                "Stop",
                has,
            ) {
                self.rp.stop_audio();
            }
        });
    }

    fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let tabs = self.right_tabs();
        let (bar, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 27.0), egui::Sense::hover());
        ui.painter().rect_filled(bar, 0.0, theme::TAB_BAR);
        let w = bar.width() / tabs.len() as f32;
        for (n, &tab) in tabs.iter().enumerate() {
            let (icon, label) = match tab {
                RightTab::Audio => (
                    egui::include_image!("../assets/icons/fs_audio.svg"),
                    "Audio",
                ),
                RightTab::Stage => (
                    egui::include_image!("../assets/icons/fs_stage.svg"),
                    "Stage",
                ),
                RightTab::Timers => (
                    egui::include_image!("../assets/icons/fs_clock.svg"),
                    "Timers",
                ),
                RightTab::Messages => (
                    egui::include_image!("../assets/icons/fs_message.svg"),
                    "Messages",
                ),
                RightTab::Props => (
                    egui::include_image!("../assets/icons/fs_overlays.svg"),
                    "Props",
                ),
                RightTab::Macros => (
                    egui::include_image!("../assets/icons/fs_macro.svg"),
                    "Macros",
                ),
            };
            let r = egui::Rect::from_min_size(
                egui::pos2(bar.left() + n as f32 * w, bar.top()),
                egui::vec2(w, bar.height()),
            );
            let resp = ui
                .interact(
                    r,
                    ui.scope_id().with(("right_tab", n)),
                    egui::Sense::click(),
                )
                .on_hover_text(label);
            let on = self.rp.tab == tab;
            if on {
                ui.painter().rect_filled(r, 0.0, theme::ACCENT);
            } else if resp.hovered() {
                ui.painter()
                    .rect_filled(r, 0.0, egui::Color32::from_white_alpha(10));
            }
            if n > 0 {
                ui.painter().vline(
                    r.left(),
                    r.y_range(),
                    egui::Stroke::new(1.0, theme::TAB_DIVIDER),
                );
            }
            // Wide enough (fewer tabs, or a wide panel): the name sits beside the icon.
            let text = ui.painter().layout_no_wrap(
                label.to_owned(),
                egui::FontId::proportional(11.5),
                egui::Color32::WHITE,
            );
            let icon_size = egui::vec2(17.0, 17.0);
            let labelled = text.size().x + icon_size.x + 5.0 + 12.0 <= r.width();
            let icon_rect = if labelled {
                let start = r.center().x - (icon_size.x + 5.0 + text.size().x) / 2.0;
                let icon_rect = egui::Rect::from_min_size(
                    egui::pos2(start, r.center().y - icon_size.y / 2.0),
                    icon_size,
                );
                ui.painter().galley(
                    egui::pos2(icon_rect.right() + 5.0, r.center().y - text.size().y / 2.0),
                    text,
                    egui::Color32::WHITE,
                );
                icon_rect
            } else {
                egui::Rect::from_center_size(r.center(), icon_size)
            };
            egui::Image::new(icon)
                .tint(egui::Color32::WHITE)
                .paint_at(ui, icon_rect);
            if resp.clicked() {
                self.rp.tab = tab;
            }
        }
    }

    // ---------------- tabs ----------------

    fn audio_tab(&mut self, ui: &mut egui::Ui) {
        if tab_header(ui, "Audio", Some("Import Audio…")) {
            self.rp.start_audio_import(ui.ctx());
        }
        self.timing_audio_controls(ui);
        let playing = self.rp.playing_audio_index();
        if self.rp.data.audio.is_empty() {
            ui.vertical_centered(|ui| ui.weak("Drop audio files here"));
        }
        let mut play = None;
        let mut remove = None;
        for (i, item) in self.rp.data.audio.iter().enumerate() {
            let resp = tab_row(ui, playing == Some(i), &item.name(), None);
            if resp.double_clicked() || resp.clicked() {
                play = Some(i);
            }
            egui::Popup::context_menu(&resp)
                .style(super::mac_menu_style)
                .show(|ui| {
                    if ui.button("Remove from bin").clicked() {
                        remove = Some(i);
                    }
                });
        }
        if let Some(i) = play {
            self.play_service_audio(i);
        }
        if let Some(i) = remove {
            if playing == Some(i) {
                self.rp.stop_audio();
            }
            self.rp.data.audio.remove(i);
            if let Some((index, _)) = &mut self.rp.track {
                if i < *index {
                    *index -= 1;
                }
            }
        }
        if !self.rp.data.audio.is_empty() {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new("Volume")
                        .size(11.5)
                        .color(theme::TEXT_SECONDARY),
                );
                if ui
                    .add(egui::Slider::new(&mut self.rp.audio_volume, 0.0..=1.0).show_value(false))
                    .changed()
                {
                    if let Some((_, t)) = &self.rp.track {
                        t.set_volume(self.rp.audio_volume);
                    }
                }
            });
        }
        if let Some(e) = &self.rp.error {
            ui.colored_label(theme::SYS_RED, e);
        }
    }

    fn stage_tab(&mut self, ui: &mut egui::Ui) {
        tab_header(ui, "Stage", None);
        if let Some(e) = &self.stage.error {
            ui.colored_label(theme::SYS_RED, e);
        }
        if self.stage.screens.is_empty()
            && big_add(
                ui,
                egui::include_image!("../assets/icons/fs_add.svg"),
                "Add Stage Screen",
            )
        {
            self.try_open_stage();
            return;
        }
        self.stage_screens_tab(ui);
    }

    fn timers_tab(&mut self, ui: &mut egui::Ui) {
        if tab_header(ui, "Timers", Some("Add")) {
            self.rp.data.timers.push(TimerDef::new(
                format!("Countdown {}", self.rp.data.timers.len() + 1),
                TimerKind::Countdown { seconds: 300 },
            ));
            self.rp.editing = Some(Editing::Timer(self.rp.data.timers.len() - 1));
        }
        let now = local_seconds_of_day();
        let mut delete = None;
        for i in 0..self.rp.data.timers.len() {
            let run = self.rp.timer_runs.get(i).cloned().unwrap_or_default();
            let def = self.rp.data.timers[i].clone();
            let value = run.seconds(&def.kind, now, Instant::now());
            let expanded = self.rp.editing == Some(Editing::Timer(i));
            let (row, _) = ui
                .allocate_exact_size(egui::vec2(ui.available_width(), 50.0), egui::Sense::hover());
            ui.painter().hline(
                row.x_range(),
                row.bottom(),
                egui::Stroke::new(1.0, egui::Color32::BLACK),
            );
            let arrow = egui::Rect::from_min_size(row.min, egui::vec2(22.0, row.height()));
            if ui
                .interact(
                    arrow,
                    ui.scope_id().with(("timer_arrow", i)),
                    egui::Sense::click(),
                )
                .clicked()
            {
                self.rp.editing = if expanded {
                    None
                } else {
                    Some(Editing::Timer(i))
                };
            }
            ui.painter().text(
                arrow.center(),
                egui::Align2::CENTER_CENTER,
                if expanded { "⏷" } else { "⏵" },
                egui::FontId::proportional(11.0),
                theme::TEXT_SECONDARY,
            );
            ui.painter().text(
                row.left_top() + egui::vec2(26.0, 7.0),
                egui::Align2::LEFT_TOP,
                &def.name,
                egui::FontId::proportional(13.0),
                theme::TEXT_PRIMARY,
            );
            let detail = match def.kind {
                TimerKind::CountdownTo { hour, minute } => format!(
                    "{} · to {hour:02}:{minute:02}",
                    countdowns::display_time(value)
                ),
                _ => countdowns::display_time(value),
            };
            let color = if run.running() {
                egui::Color32::WHITE
            } else {
                theme::TEXT_PRIMARY
            };
            let size = 15.0;
            egui::Image::new(egui::include_image!("../assets/icons/fs_clock.svg"))
                .tint(theme::TEXT_SECONDARY)
                .paint_at(
                    ui,
                    egui::Rect::from_min_size(
                        row.left_top() + egui::vec2(26.0, 28.0),
                        egui::vec2(13.0, 13.0),
                    ),
                );
            ui.painter().text(
                row.left_top() + egui::vec2(43.0, 25.0),
                egui::Align2::LEFT_TOP,
                detail,
                egui::FontId::proportional(size),
                color,
            );
            // reset and play/pause on the right
            let play_r = egui::Rect::from_center_size(
                egui::pos2(row.right() - 18.0, row.center().y),
                egui::vec2(24.0, 24.0),
            );
            let reset_r = play_r.translate(egui::vec2(-28.0, 0.0));
            let clear_r = reset_r.translate(egui::vec2(-28.0, 0.0));
            let play = ui
                .interact(
                    play_r,
                    ui.scope_id().with(("timer_play", i)),
                    egui::Sense::click(),
                )
                .on_hover_text(if run.running() { "Pause" } else { "Start" });
            let reset = ui
                .interact(
                    reset_r,
                    ui.scope_id().with(("timer_reset", i)),
                    egui::Sense::click(),
                )
                .on_hover_text("Reset");
            let play_icon = if run.running() {
                egui::include_image!("../assets/icons/fs_pause.svg")
            } else {
                egui::include_image!("../assets/icons/fs_play.svg")
            };
            egui::Image::new(play_icon)
                .tint(if play.hovered() {
                    egui::Color32::WHITE
                } else {
                    theme::TEXT_PRIMARY
                })
                .paint_at(ui, play_r.shrink(4.0));
            egui::Image::new(egui::include_image!("../assets/icons/fs_restart.svg"))
                .tint(if reset.hovered() {
                    egui::Color32::WHITE
                } else {
                    theme::TEXT_PRIMARY
                })
                .paint_at(ui, reset_r.shrink(5.0));
            if run.visible() {
                let clear = ui
                    .interact(
                        clear_r,
                        ui.scope_id().with(("timer_clear", i)),
                        egui::Sense::click(),
                    )
                    .on_hover_text("Clear timer");
                egui::Image::new(egui::include_image!("../assets/icons/fs_close.svg"))
                    .tint(if clear.hovered() {
                        egui::Color32::WHITE
                    } else {
                        theme::TEXT_PRIMARY
                    })
                    .paint_at(ui, clear_r.shrink(6.0));
                if clear.clicked() {
                    self.rp.run(i).reset();
                }
            }
            if play.clicked() {
                self.toggle_timer_for_live(i);
            }
            if reset.clicked() {
                self.rp.run(i).rewind(&def.kind, now, Instant::now());
            }
            if expanded {
                edit_frame(ui, |ui| {
                    let t = &mut self.rp.data.timers[i];
                    ui.horizontal(|ui| {
                        ui.label("Name");
                        ui.text_edit_singleline(&mut t.name);
                    });
                    let kind_name = match t.kind {
                        TimerKind::Countdown { .. } => "Countdown",
                        TimerKind::CountdownTo { .. } => "Countdown to time",
                        TimerKind::Elapsed => "Elapsed time",
                    };
                    egui::ComboBox::from_id_salt(("timer_kind", i))
                        .selected_text(kind_name)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(
                                    matches!(t.kind, TimerKind::Countdown { .. }),
                                    "Countdown",
                                )
                                .clicked()
                            {
                                t.kind = TimerKind::Countdown { seconds: 300 };
                            }
                            if ui
                                .selectable_label(
                                    matches!(t.kind, TimerKind::CountdownTo { .. }),
                                    "Countdown to time",
                                )
                                .clicked()
                            {
                                t.kind = TimerKind::CountdownTo {
                                    hour: 10,
                                    minute: 0,
                                };
                            }
                            if ui
                                .selectable_label(
                                    matches!(t.kind, TimerKind::Elapsed),
                                    "Elapsed time",
                                )
                                .clicked()
                            {
                                t.kind = TimerKind::Elapsed;
                            }
                        });
                    match &mut t.kind {
                        TimerKind::Countdown { seconds } => {
                            let (mut m, mut s) = (*seconds / 60, *seconds % 60);
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut m).range(0..=600).suffix(" min"));
                                ui.add(egui::DragValue::new(&mut s).range(0..=59).suffix(" sec"));
                            });
                            *seconds = m * 60 + s;
                        }
                        TimerKind::CountdownTo { hour, minute } => {
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(hour).range(0..=23).prefix("hour "));
                                ui.add(egui::DragValue::new(minute).range(0..=59).prefix("min "));
                            });
                        }
                        TimerKind::Elapsed => {}
                    }
                    if !matches!(t.kind, TimerKind::Elapsed) {
                        countdowns::edit_options(
                            ui,
                            &mut t.template,
                            &mut t.screen,
                            &mut t.at_zero,
                        );
                    }
                    if ui.button("Delete timer").clicked() {
                        delete = Some(i);
                    }
                });
                if self.rp.data.timers[i].kind != def.kind {
                    self.rp.run(i).reset();
                }
            }
        }
        if let Some(i) = delete {
            self.rp.data.timers.remove(i);
            if i < self.rp.timer_runs.len() {
                self.rp.timer_runs.remove(i);
            }
            self.rp.editing = None;
        }
    }

    fn messages_tab(&mut self, ui: &mut egui::Ui) {
        let add = tab_header(ui, "Audience Messages", Some("Add"));
        self.message_controls(ui);
        if self.rp.data.messages.is_empty()
            && big_add(
                ui,
                egui::include_image!("../assets/icons/fs_add.svg"),
                "Add Message",
            )
            || add
        {
            self.rp.data.messages.push(MessageDef {
                name: format!("Message {}", self.rp.data.messages.len() + 1),
                text: String::new(),
            });
            self.rp.editing = Some(Editing::Message(self.rp.data.messages.len() - 1));
        }
        let mut toggle = None;
        let mut delete = None;
        for i in 0..self.rp.data.messages.len() {
            let showing = self.rp.active_message == Some(i);
            let m = self.rp.data.messages[i].clone();
            let resp = tab_row(
                ui,
                showing,
                &m.name,
                Some(if m.text.is_empty() {
                    "(no text)"
                } else {
                    &m.text
                }),
            );
            if resp.clicked() {
                toggle = Some(i);
            }
            if resp.secondary_clicked() || resp.double_clicked() {
                self.rp.editing = Some(Editing::Message(i));
            }
            if self.rp.editing == Some(Editing::Message(i)) {
                edit_frame(ui, |ui| {
                    let m = &mut self.rp.data.messages[i];
                    ui.horizontal(|ui| {
                        ui.label("Name");
                        ui.text_edit_singleline(&mut m.name);
                    });
                    ui.add(
                        egui::TextEdit::multiline(&mut m.text)
                            .hint_text("Message text shown at the bottom of the screen")
                            .desired_rows(2)
                            .desired_width(f32::INFINITY),
                    );
                    ui.horizontal(|ui| {
                        if ui.button("Done").clicked() {
                            self.rp.editing = None;
                        }
                        // Explicit, so it is clear whether the message is on screen.
                        if ui
                            .button(if showing {
                                "Hide from Screen"
                            } else {
                                "Show on Screen"
                            })
                            .clicked()
                        {
                            toggle = Some(i);
                        }
                        if ui.button("Delete").clicked() {
                            delete = Some(i);
                        }
                    });
                });
            }
        }
        hint(
            ui,
            "Click a message to show or hide it on screen; double-click to edit.",
        );
        if let Some(i) = toggle {
            if self.rp.active_message == Some(i) {
                self.rp.active_message = None;
                self.refresh_global_overlays();
            } else {
                self.show_audience_message(i);
            }
        }
        if let Some(i) = delete {
            self.rp.data.messages.remove(i);
            self.rp.active_message =
                self.rp
                    .active_message
                    .and_then(|active| match active.cmp(&i) {
                        std::cmp::Ordering::Equal => None,
                        std::cmp::Ordering::Greater => Some(active - 1),
                        std::cmp::Ordering::Less => Some(active),
                    });
            self.rp.editing = None;
            self.refresh_global_overlays();
        }
        // keep the shown message's text live while editing it
        if matches!(self.rp.editing, Some(Editing::Message(i)) if self.rp.active_message == Some(i))
        {
            self.refresh_global_overlays();
        }
    }

    fn props_tab(&mut self, ui: &mut egui::Ui) {
        tab_header(ui, "Default Collection", None);
        let props: Vec<(String, String)> = self
            .overlays
            .as_ref()
            .map(|o| {
                o.iter()
                    .map(|(id, ov)| (id.clone(), ov.name.clone()))
                    .collect()
            })
            .unwrap_or_default();
        if props.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(30.0);
                ui.weak("No props yet.");
                ui.weak("Props are your overlays (logos, lower thirds, bugs).");
            });
            return;
        }
        let mut toggle = None;
        for (id, name) in &props {
            let on = self.rp.active_props.contains(id);
            if tab_row(
                ui,
                on,
                name,
                Some(if on { "On screen" } else { "Click to show" }),
            )
            .clicked()
            {
                toggle = Some(id.clone());
            }
        }
        if let Some(id) = toggle {
            self.toggle_prop(&id);
        }
    }

    fn macros_tab(&mut self, ui: &mut egui::Ui) {
        let add = tab_header(ui, "Default Collection", Some("Add"));
        if self.rp.data.macros.is_empty()
            && big_add(
                ui,
                egui::include_image!("../assets/icons/fs_add.svg"),
                "Add Macro",
            )
            || add
        {
            self.rp.data.macros.push(MacroDef {
                name: format!("Macro {}", self.rp.data.macros.len() + 1),
                actions: Vec::new(),
            });
            self.rp.editing = Some(Editing::Macro(self.rp.data.macros.len() - 1));
        }
        let mut run = None;
        let mut delete = None;
        let messages: Vec<String> = self
            .rp
            .data
            .messages
            .iter()
            .map(|m| m.name.clone())
            .collect();
        let timers: Vec<String> = self.rp.data.timers.iter().map(|t| t.name.clone()).collect();
        let props: Vec<(String, String)> = self
            .overlays
            .as_ref()
            .map(|o| {
                o.iter()
                    .map(|(id, ov)| (id.clone(), ov.name.clone()))
                    .collect()
            })
            .unwrap_or_default();
        for i in 0..self.rp.data.macros.len() {
            let m = self.rp.data.macros[i].clone();
            let summary = if m.actions.is_empty() {
                "No actions yet".to_string()
            } else {
                m.actions
                    .iter()
                    .map(MacroAction::label)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let resp = tab_row(ui, false, &m.name, Some(&summary));
            if resp.clicked() {
                run = Some(i);
            }
            if resp.secondary_clicked() || resp.double_clicked() {
                self.rp.editing = Some(Editing::Macro(i));
            }
            if self.rp.editing == Some(Editing::Macro(i)) {
                edit_frame(ui, |ui| {
                    let mac = &mut self.rp.data.macros[i];
                    ui.horizontal(|ui| {
                        ui.label("Name");
                        ui.text_edit_singleline(&mut mac.name);
                    });
                    let mut remove_action = None;
                    for (n, a) in mac.actions.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(format!("{}. {}", n + 1, a.label()));
                            if ui.small_button("Remove").clicked() {
                                remove_action = Some(n);
                            }
                        });
                    }
                    if let Some(n) = remove_action {
                        mac.actions.remove(n);
                    }
                    super::mac_menu_button(ui, "+ Add action", |ui| {
                        for a in [
                            MacroAction::ClearAll,
                            MacroAction::ClearSlide,
                            MacroAction::ClearProps,
                            MacroAction::ClearMessage,
                            MacroAction::NextSlide,
                            MacroAction::PreviousSlide,
                            MacroAction::StopAudio,
                        ] {
                            if ui.button(a.label()).clicked() {
                                mac.actions.push(a);
                                ui.close();
                            }
                        }
                        ui.menu_button("Show message", |ui| {
                            for m in &messages {
                                if ui.button(m).clicked() {
                                    mac.actions.push(MacroAction::ShowMessage(m.clone()));
                                }
                            }
                        });
                        ui.menu_button("Start timer", |ui| {
                            for t in &timers {
                                if ui.button(t).clicked() {
                                    mac.actions.push(MacroAction::StartTimer(t.clone()));
                                }
                            }
                        });
                        ui.menu_button("Reset timer", |ui| {
                            for t in &timers {
                                if ui.button(t).clicked() {
                                    mac.actions.push(MacroAction::ResetTimer(t.clone()));
                                }
                            }
                        });
                        ui.menu_button("Toggle prop", |ui| {
                            for (id, name) in &props {
                                if ui.button(name).clicked() {
                                    mac.actions.push(MacroAction::ToggleProp(id.clone()));
                                }
                            }
                        });
                    });
                    ui.horizontal(|ui| {
                        if ui.button("Done").clicked() {
                            self.rp.editing = None;
                        }
                        if ui.button("Delete macro").clicked() {
                            delete = Some(i);
                        }
                    });
                });
            }
        }
        if !self.rp.data.macros.is_empty() {
            hint(ui, "Click a macro to run it; double-click to edit.");
        }
        if let Some(i) = run {
            self.run_macro(i);
        }
        if let Some(i) = delete {
            self.rp.data.macros.remove(i);
            self.rp.editing = None;
        }
    }
}

/// Section header row ("TIMERS  +"); returns true when + was clicked.
fn tab_header(ui: &mut egui::Ui, title: &str, add_tooltip: Option<&str>) -> bool {
    let (bar, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::hover());
    if title.starts_with("Default") {
        ui.painter().text(
            bar.left_center() + egui::vec2(10.0, 0.0),
            egui::Align2::LEFT_CENTER,
            format!("{title} ⌃"),
            egui::FontId::proportional(13.5),
            egui::Color32::from_gray(0xc8),
        );
    } else {
        ui.painter().text(
            bar.left_center() + egui::vec2(10.0, 0.0),
            egui::Align2::LEFT_CENTER,
            title.to_uppercase(),
            egui::FontId::new(11.5, egui::FontFamily::Name("bold".into())),
            egui::Color32::from_gray(0xc8),
        );
    }
    let Some(tooltip) = add_tooltip else {
        return false;
    };
    let r = egui::Rect::from_center_size(
        bar.right_center() - egui::vec2(14.0, 0.0),
        egui::vec2(20.0, 20.0),
    );
    let resp = ui
        .interact(
            r,
            ui.scope_id().with(("tab_plus", title)),
            egui::Sense::click(),
        )
        .on_hover_text(tooltip);
    ui.painter().text(
        r.center(),
        egui::Align2::CENTER_CENTER,
        "+",
        egui::FontId::proportional(17.0),
        if resp.hovered() {
            theme::TEXT_PRIMARY
        } else {
            theme::TEXT_SECONDARY
        },
    );
    resp.clicked()
}

/// One list row: title, optional detail under it; blue when `selected`.
fn tab_row(ui: &mut egui::Ui, selected: bool, title: &str, detail: Option<&str>) -> egui::Response {
    let h = if detail.is_some() { 42.0 } else { 28.0 };
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), h), egui::Sense::click());
    if selected {
        ui.painter().rect_filled(rect, 0.0, theme::SELECTION);
    } else if resp.hovered() {
        ui.painter()
            .rect_filled(rect, 0.0, egui::Color32::from_white_alpha(8));
    }
    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        egui::Stroke::new(1.0, egui::Color32::from_black_alpha(120)),
    );
    let width = rect.width() - 20.0;
    let mut job = egui::text::LayoutJob::single_section(
        title.to_string(),
        egui::TextFormat::simple(egui::FontId::proportional(13.0), theme::TEXT_PRIMARY),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    let g = ui.painter().layout_job(job);
    let top = if detail.is_some() {
        rect.top() + 6.0
    } else {
        rect.center().y - g.size().y / 2.0
    };
    ui.painter()
        .galley(egui::pos2(rect.left() + 10.0, top), g, theme::TEXT_PRIMARY);
    if let Some(d) = detail {
        let c = if selected {
            egui::Color32::from_white_alpha(190)
        } else {
            theme::TEXT_SECONDARY
        };
        let mut job = egui::text::LayoutJob::single_section(
            d.replace('\n', " "),
            egui::TextFormat::simple(egui::FontId::proportional(11.5), c),
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(width);
        let g = ui.painter().layout_job(job);
        ui.painter()
            .galley(egui::pos2(rect.left() + 10.0, rect.top() + 23.0), g, c);
    }
    resp
}

/// ProPresenter's big square "+" button for an empty list.
fn big_add(ui: &mut egui::Ui, icon: egui::ImageSource<'_>, label: &str) -> bool {
    let mut clicked = false;
    ui.vertical_centered(|ui| {
        let space = ui.clip_rect().bottom() - ui.cursor().top();
        ui.add_space(((space - 130.0) / 2.0).clamp(24.0, 400.0));
        let (r, resp) = ui.allocate_exact_size(egui::vec2(80.0, 80.0), egui::Sense::click());
        ui.painter().rect_filled(
            r,
            10.0,
            if resp.hovered() {
                egui::Color32::from_gray(0x58)
            } else {
                theme::TILE
            },
        );
        egui::Image::new(icon).tint(egui::Color32::WHITE).paint_at(
            ui,
            egui::Rect::from_center_size(r.center(), egui::vec2(34.0, 34.0)),
        );
        ui.add_space(4.0);
        ui.label(egui::RichText::new(label).size(12.5));
        clicked = resp.clicked();
    });
    clicked
}

/// Small grey help text under a list.
fn hint(ui: &mut egui::Ui, text: &str) {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.weak(text);
        });
}

fn edit_frame(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(theme::PRIMARY_DARKEST)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

fn status_pill(ui: &mut egui::Ui, label: &str, color: egui::Color32) {
    let font = egui::FontId::new(10.5, egui::FontFamily::Name("bold".into()));
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, color);
    let (rect, response) =
        ui.allocate_exact_size(galley.size() + egui::vec2(12.0, 4.0), egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, label));
    ui.painter()
        .rect_filled(rect, 4.0, color.gamma_multiply(0.16));
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, color);
}

fn context_line(ui: &mut egui::Ui, role: &str, text: &str, color: egui::Color32) {
    let line = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" / ");
    let line = if line.is_empty() { "(no text)" } else { &line };
    ui.add(
        egui::Label::new(
            egui::RichText::new(format!("{role}: {line}"))
                .size(12.0)
                .color(color),
        )
        .truncate(),
    )
    .on_hover_text(text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_import_keeps_audio_and_reports_problems() {
        let mut panel = RightPanel::default();
        let before = panel.data.audio.len();
        panel.finish_audio_import(Ok(vec![
            "/music/hymn.mp3".into(),
            "/music/notes.txt".into(),
        ]));
        assert_eq!(panel.data.audio.len(), before + 1);
        assert!(panel.error.is_none());

        panel.finish_audio_import(Ok(vec!["/music/notes.txt".into()]));
        assert!(panel
            .error
            .as_deref()
            .unwrap()
            .contains("None of those files are audio"));

        panel.finish_audio_import(Ok(Vec::new()));
        assert!(
            panel.error.is_none(),
            "cancelling the picker clears the last import error"
        );

        panel.error = Some("Could not play hymn.mp3: busy".into());
        panel.finish_audio_import(Ok(vec!["/music/psalm.wav".into()]));
        assert!(
            panel.error.is_some(),
            "a playback error is not an import error"
        );
        panel.error = None;

        panel.finish_audio_import(Err("Install zenity or kdialog".into()));
        assert!(panel.error.unwrap().contains("Install zenity or kdialog"));
    }

    #[test]
    fn presenter_mode_falls_back_to_audio_for_hidden_tabs() {
        use RightTab::*;
        let presenter = visible_right_tabs(true, true, false);
        assert_eq!(presenter, [Audio, Stage, Timers, Messages]);
        let setup = visible_right_tabs(true, true, true);
        assert_eq!(setup, [Audio, Stage, Timers, Messages, Props, Macros]);
        for &tab in &presenter {
            assert_eq!(visible_right_tab(tab, &presenter), tab);
        }
        for tab in [Props, Macros] {
            assert_eq!(visible_right_tab(tab, &presenter), Audio);
            assert_eq!(visible_right_tab(tab, &setup), tab);
        }
        let no_timers = visible_right_tabs(false, true, false);
        assert_eq!(no_timers, [Audio, Stage, Messages]);
        assert_eq!(visible_right_tab(Timers, &no_timers), Audio);
        let no_messages = visible_right_tabs(true, false, false);
        assert_eq!(no_messages, [Audio, Stage, Timers]);
        assert_eq!(visible_right_tab(Messages, &no_messages), Audio);
    }

    #[test]
    fn panel_data_round_trips() {
        let data = PanelData::starter();
        let json = serde_json::to_string(&data).unwrap();
        assert_eq!(serde_json::from_str::<PanelData>(&json).unwrap(), data);
        assert!(json.contains("\"countdownTo\""), "{json}");
        let dir = std::env::temp_dir().join(format!("canticle-panel-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(PanelData::load(&dir), (PanelData::starter(), None));
        data.save(&dir).unwrap();
        assert_eq!(PanelData::load(&dir), (data, None));
        let _ = std::fs::remove_dir_all(&dir);

        assert!(is_audio_file("/x/Song.MP3") && !is_audio_file("/x/notes.txt"));
    }
}

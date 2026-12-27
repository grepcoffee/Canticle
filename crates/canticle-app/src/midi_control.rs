//! MIDI input, presentation mappings, and the MIDI settings page.

use std::{
    collections::{HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::mpsc::TryRecvError,
    time::{Duration, Instant},
};

use canticle_devices::midi::{input_ports, MidiListener, MidiMessage};
use eframe::egui;
use serde::{Deserialize, Serialize};

use super::{
    menu_bar::MenuCommand,
    settings_window::{footnote, group, heading, SettingsTab},
    theme, CanticleApp,
};

const SETTINGS_FILE: &str = "midi.json";
const PORT_SCAN_INTERVAL: Duration = Duration::from_millis(750);
const MESSAGE_POLL_INTERVAL: Duration = Duration::from_millis(16);
const MONITOR_LIMIT: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct MidiSettings {
    enabled: bool,
    input_port: Option<String>,
    /// MIDI channel 1–16, or all channels when omitted.
    channel: Option<u8>,
    mappings: Vec<MidiMapping>,
}

impl Default for MidiSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            input_port: None,
            channel: None,
            mappings: [
                (60, MenuCommand::PreviousSlide),
                (62, MenuCommand::NextSlide),
                (64, MenuCommand::ClearAll),
            ]
            .into_iter()
            .map(|(note, command)| MidiMapping {
                trigger: MidiTrigger::Note { note },
                command,
            })
            .collect(),
        }
    }
}

impl MidiSettings {
    fn accepts_channel(&self, message: MidiMessage) -> bool {
        self.channel
            .is_none_or(|channel| message.channel() + 1 == channel)
    }

    fn has_duplicate_triggers(&self) -> bool {
        let mut seen = HashSet::new();
        self.mappings
            .iter()
            .any(|mapping| !seen.insert(mapping.trigger.address()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct MidiMapping {
    trigger: MidiTrigger,
    #[serde(with = "command_names")]
    command: MenuCommand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum MidiTrigger {
    Note { note: u8 },
    Control { controller: u8, min_value: u8 },
}

impl MidiTrigger {
    fn matches(self, message: MidiMessage) -> bool {
        match (self, message) {
            (
                Self::Note { note },
                MidiMessage::NoteOn {
                    note: received,
                    velocity,
                    ..
                },
            ) => note == received && velocity > 0,
            (
                Self::Control {
                    controller,
                    min_value,
                },
                MidiMessage::Control {
                    controller: received,
                    value,
                    ..
                },
            ) => controller == received && value >= min_value,
            _ => false,
        }
    }

    fn learned(message: MidiMessage) -> Option<Self> {
        match message {
            MidiMessage::NoteOn { note, velocity, .. } if velocity > 0 => Some(Self::Note { note }),
            MidiMessage::Control {
                controller, value, ..
            } => Some(Self::Control {
                controller,
                min_value: value.max(1),
            }),
            _ => None,
        }
    }

    fn address(self) -> Self {
        match self {
            Self::Control { controller, .. } => Self::Control {
                controller,
                min_value: 0,
            },
            note => note,
        }
    }
}

mod command_names {
    use super::*;
    use MenuCommand::*;

    // Keep the serialized names stable when changing labels or Rust variants.
    pub(super) const ALL: &[(MenuCommand, &str, &str)] = &[
        (PreviousSlide, "previous_slide", "Previous Slide"),
        (NextSlide, "next_slide", "Next Slide"),
        (ClearSlide, "clear_slide", "Clear Slide"),
        (ClearMedia, "clear_media", "Clear Media"),
        (ClearProps, "clear_props", "Clear Props"),
        (ClearAudio, "clear_audio", "Clear Audio"),
        (ClearAll, "clear_all", "Clear All"),
        (ToggleAudience, "toggle_audience", "Toggle Audience"),
        (ToggleStage, "toggle_stage", "Toggle Stage"),
        (ToggleListening, "toggle_listening", "Toggle Listening"),
        (ShowMode, "show_mode", "Show Mode"),
        (EditMode, "edit_mode", "Edit Mode"),
    ];

    pub(super) fn label(command: MenuCommand) -> &'static str {
        ALL.iter()
            .find(|entry| entry.0 == command)
            .map_or("Choose Command", |entry| entry.2)
    }

    pub(super) fn serialize<S: serde::Serializer>(
        command: &MenuCommand,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let (_, name, _) = ALL
            .iter()
            .find(|entry| entry.0 == *command)
            .ok_or_else(|| serde::ser::Error::custom("unsupported MIDI command"))?;
        serializer.serialize_str(name)
    }

    pub(super) fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<MenuCommand, D::Error> {
        let name = String::deserialize(deserializer)?;
        ALL.iter()
            .find(|entry| entry.1 == name)
            .map(|entry| entry.0)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown MIDI command {name:?}")))
    }
}

#[derive(Default)]
pub(super) struct MidiState {
    settings: MidiSettings,
    path: Option<PathBuf>,
    listener: Option<MidiListener>,
    ports: Vec<String>,
    last_port_scan: Option<Instant>,
    learning: Option<usize>,
    recent: VecDeque<MidiMessage>,
    input_error: Option<String>,
    save_error: Option<String>,
}

impl MidiState {
    pub(super) fn load(config_dir: &Path) -> Self {
        let path = config_dir.join(SETTINGS_FILE);
        let (settings, save_error) = canticle_store::load_with_backup(&path);
        Self {
            settings: settings.unwrap_or_default(),
            path: Some(path),
            save_error,
            ..Self::default()
        }
    }

    /// Reload saved MIDI mappings without dropping the open input.
    pub(super) fn reload_persisted(&mut self, config_dir: &Path) {
        let loaded = Self::load(config_dir);
        self.settings = loaded.settings;
        self.path = loaded.path;
        self.save_error = loaded.save_error;
        self.learning = None;
    }

    fn save(&mut self) {
        if let Some(path) = &self.path {
            self.save_error = canticle_store::save_prefs(path, &self.settings)
                .err()
                .map(|error| format!("Couldn’t save MIDI settings. {error:#}"));
        }
    }

    fn update_input(&mut self, ctx: &egui::Context, visible: bool) {
        let requested = self
            .settings
            .input_port
            .as_deref()
            .filter(|_| self.settings.enabled);
        if self
            .listener
            .as_ref()
            .is_some_and(|listener| Some(listener.port().name.as_str()) != requested)
        {
            self.listener = None;
            self.learning = None;
        }
        if !visible && requested.is_none() {
            self.last_port_scan = None;
            return;
        }
        let now = Instant::now();
        let until_scan = self.last_port_scan.map_or(Duration::ZERO, |last_scan| {
            PORT_SCAN_INTERVAL.saturating_sub(now.duration_since(last_scan))
        });
        if !until_scan.is_zero() {
            ctx.request_repaint_after(until_scan);
            return;
        }
        self.last_port_scan = Some(now);
        ctx.request_repaint_after(PORT_SCAN_INTERVAL);

        self.input_error = None;
        let ports = match input_ports() {
            Ok(ports) => ports,
            Err(error) => {
                self.input_error = Some(format!("Couldn’t list MIDI devices. {error}"));
                return;
            }
        };
        if self
            .listener
            .as_ref()
            .is_some_and(|listener| !ports.contains(listener.port()))
        {
            self.listener = None;
            self.learning = None;
        }
        self.ports = ports.into_iter().map(|port| port.name).collect();
        self.ports.sort();
        self.ports.dedup();
        if let Some(name) = requested
            .filter(|name| self.listener.is_none() && self.ports.iter().any(|port| port == name))
        {
            match MidiListener::open(name) {
                Ok(listener) => self.listener = Some(listener),
                Err(error) => self.input_error = Some(error.to_string()),
            }
        }
    }

    fn handle_message(&mut self, message: MidiMessage) -> Option<MenuCommand> {
        if self.recent.len() == MONITOR_LIMIT {
            self.recent.pop_back();
        }
        self.recent.push_front(message);

        if !self.settings.accepts_channel(message) {
            return None;
        }
        if let Some(index) = self.learning {
            if let Some(trigger) = MidiTrigger::learned(message) {
                self.settings.mappings[index].trigger = trigger;
                self.learning = None;
                self.save();
            }
            return None;
        }
        self.settings
            .mappings
            .iter()
            .find(|mapping| mapping.trigger.matches(message))
            .map(|mapping| mapping.command)
    }

    fn input_ui(&mut self, ui: &mut egui::Ui) {
        heading(ui, "MIDI Input");
        group(ui, |form| {
            form.toggle("Enable MIDI Input", &mut self.settings.enabled);
            form.row("Input device", |ui| {
                if self.last_port_scan.is_none() {
                    ui.weak("Looking for MIDI devices…");
                    ui.ctx().request_repaint();
                } else if self.ports.is_empty() && self.settings.input_port.is_none() {
                    ui.weak("No MIDI devices found");
                } else {
                    let selected = self
                        .settings
                        .input_port
                        .as_deref()
                        .unwrap_or("Choose Device");
                    egui::ComboBox::from_id_salt("midi_input")
                        .selected_text(selected)
                        .width(210.0)
                        .truncate()
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.settings.input_port, None, "None");
                            for port in &self.ports {
                                ui.selectable_value(
                                    &mut self.settings.input_port,
                                    Some(port.clone()),
                                    port,
                                );
                            }
                        });
                }
            });
            form.row("Channel", |ui| {
                egui::ComboBox::from_id_salt("midi_channel")
                    .selected_text(
                        self.settings
                            .channel
                            .map_or_else(|| "Any Channel".into(), |ch| ch.to_string()),
                    )
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.settings.channel, None, "Any Channel");
                        for channel in 1..=16 {
                            ui.selectable_value(
                                &mut self.settings.channel,
                                Some(channel),
                                channel.to_string(),
                            );
                        }
                    });
            });
        });
        if let Some(error) = &self.input_error {
            footnote(ui, error);
        } else if self.ports.is_empty()
            && self.last_port_scan.is_some()
            && self.settings.input_port.is_some()
        {
            footnote(ui, "No MIDI devices found");
        } else if let Some(port) = &self.settings.input_port {
            if !self.ports.contains(port) {
                footnote(ui, "The selected MIDI device is unavailable.");
            } else if self.listener.is_some() {
                footnote(ui, "Connected");
            }
        }
    }

    fn mappings_ui(&mut self, ui: &mut egui::Ui) {
        heading(ui, "Mappings");
        let can_learn = self.listener.is_some();
        let mut remove = None;
        let mut add = false;
        let mut reset = false;
        group(ui, |form| {
            for (index, mapping) in self.settings.mappings.iter_mut().enumerate() {
                form.custom(|ui| {
                    ui.push_id(index, |ui| {
                        egui::ComboBox::from_id_salt("command")
                            .selected_text(command_names::label(mapping.command))
                            .width(116.0)
                            .show_ui(ui, |ui| {
                                for &(command, _, label) in command_names::ALL {
                                    ui.selectable_value(&mut mapping.command, command, label);
                                }
                            });
                        trigger_picker(ui, &mut mapping.trigger);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Remove").clicked() {
                                remove = Some(index);
                            }
                            let learning = self.learning == Some(index);
                            let button =
                                egui::Button::new(if learning { "Cancel" } else { "Learn" })
                                    .selected(learning);
                            if ui
                                .add_enabled(can_learn, button)
                                .on_disabled_hover_text(
                                    "Enable MIDI input and connect a device to learn.",
                                )
                                .clicked()
                            {
                                self.learning = (!learning).then_some(index);
                            }
                        });
                    });
                });
            }
            form.custom(|ui| {
                add = ui.button("Add Mapping").clicked();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    reset = ui.button("Reset to Defaults").clicked();
                });
            });
        });
        if let Some(index) = remove {
            self.settings.mappings.remove(index);
            self.learning = self
                .learning
                .filter(|&row| row != index)
                .map(|row| row - usize::from(row > index));
        }
        if add {
            let note = (60..=127)
                .chain(0..60)
                .find(|note| {
                    self.settings
                        .mappings
                        .iter()
                        .all(|m| m.trigger != MidiTrigger::Note { note: *note })
                })
                .unwrap_or(60);
            self.settings.mappings.push(MidiMapping {
                trigger: MidiTrigger::Note { note },
                command: MenuCommand::NextSlide,
            });
        }
        if reset {
            self.settings.mappings = MidiSettings::default().mappings;
            self.learning = None;
        }
        if self.settings.has_duplicate_triggers() {
            footnote(ui, "Duplicate MIDI triggers. The first matching row runs.");
        }
        if self.learning.is_some() {
            footnote(ui, "Play a note or send a Control Change on the selected channel to learn its trigger.");
        } else {
            footnote(ui, "Click Learn to capture a trigger, or edit it in the row. Control Change values at or above the minimum run the command.");
        }
    }

    fn monitor_ui(&self, ui: &mut egui::Ui) {
        heading(ui, "MIDI Monitor");
        group(ui, |form| {
            if self.recent.is_empty() {
                form.row("No MIDI messages received", |_| {});
            }
            for message in &self.recent {
                let (label, detail) = match *message {
                    MidiMessage::NoteOn { note, velocity, .. } => {
                        ("Note On", format!("Note {note}   Velocity {velocity}"))
                    }
                    MidiMessage::NoteOff { note, velocity, .. } => {
                        ("Note Off", format!("Note {note}   Velocity {velocity}"))
                    }
                    MidiMessage::Control {
                        controller, value, ..
                    } => ("Control Change", format!("CC {controller}   Value {value}")),
                };
                form.row(label, |ui| {
                    ui.label(
                        egui::RichText::new(format!("Ch {}   ·   {detail}", message.channel() + 1))
                            .monospace()
                            .color(theme::TEXT_SECONDARY),
                    );
                });
            }
        });
        footnote(ui, "Recent messages from the selected MIDI device appear here on all channels, newest first.");
    }
}

fn trigger_picker(ui: &mut egui::Ui, trigger: &mut MidiTrigger) {
    let label = match *trigger {
        MidiTrigger::Note { note } => format!("Note {note}"),
        MidiTrigger::Control {
            controller,
            min_value,
        } => format!("CC {controller} ≥ {min_value}"),
    };
    egui::ComboBox::from_id_salt("trigger")
        .selected_text(label)
        .width(102.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            let mut use_note = matches!(trigger, MidiTrigger::Note { .. });
            ui.horizontal(|ui| {
                ui.selectable_value(&mut use_note, true, "Note");
                ui.selectable_value(&mut use_note, false, "Control Change");
            });
            match *trigger {
                MidiTrigger::Note { note } if !use_note => {
                    *trigger = MidiTrigger::Control {
                        controller: note,
                        min_value: 64,
                    };
                }
                MidiTrigger::Control { controller, .. } if use_note => {
                    *trigger = MidiTrigger::Note { note: controller };
                }
                _ => {}
            }
            match trigger {
                MidiTrigger::Note { note } => {
                    ui.add(egui::DragValue::new(note).range(0..=127).prefix("Note "));
                }
                MidiTrigger::Control {
                    controller,
                    min_value,
                } => {
                    ui.add(
                        egui::DragValue::new(controller)
                            .range(0..=127)
                            .prefix("Controller "),
                    );
                    ui.add(
                        egui::DragValue::new(min_value)
                            .range(0..=127)
                            .prefix("Minimum Value "),
                    );
                }
            }
        });
}

impl CanticleApp {
    pub(super) fn midi_tick(&mut self, ctx: &egui::Context) {
        let visible = self.show_settings && self.settings_tab == SettingsTab::Midi;
        if !visible {
            self.midi.learning = None;
        }
        self.midi.update_input(ctx, visible);
        if self.midi.listener.is_some() {
            ctx.request_repaint_after(MESSAGE_POLL_INTERVAL);
        }
        let restoring = self.restore_running();
        // Bound work per frame even if a controller is continuously sending messages.
        for _ in 0..256 {
            let Some(listener) = &self.midi.listener else {
                break;
            };
            match listener.try_recv() {
                Ok(message) => {
                    // A restore is swapping the library: controller messages are dropped.
                    if restoring {
                        continue;
                    }
                    if let Some(command) = self.midi.handle_message(message) {
                        self.run_menu_command(ctx, command);
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.midi.listener = None;
                    self.midi.learning = None;
                    break;
                }
            }
        }
    }

    pub(super) fn midi_settings_ui(&mut self, ui: &mut egui::Ui) {
        let midi = &mut self.midi;
        let before = midi.settings.clone();
        midi.input_ui(ui);
        midi.mappings_ui(ui);
        midi.monitor_ui(ui);
        if before != midi.settings {
            if before.enabled != midi.settings.enabled
                || before.input_port != midi.settings.input_port
            {
                midi.last_port_scan = None;
                midi.learning = None;
            }
            if before.input_port != midi.settings.input_port {
                midi.recent.clear();
            }
            midi.save();
            ui.ctx().request_repaint();
        }
        if let Some(error) = &midi.save_error {
            footnote(ui, error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note_on(channel: u8, note: u8) -> MidiMessage {
        MidiMessage::NoteOn {
            channel,
            note,
            velocity: 127,
        }
    }

    fn control(channel: u8, controller: u8, value: u8) -> MidiMessage {
        MidiMessage::Control {
            channel,
            controller,
            value,
        }
    }

    #[test]
    fn defaults_are_disabled_and_map_previous_next_and_clear_all() {
        let mut state = MidiState::default();
        assert!(!state.settings.enabled);
        assert_eq!(state.settings.input_port, None);
        assert_eq!(state.settings.channel, None);
        assert!(!state.settings.has_duplicate_triggers());
        assert_eq!(
            state.handle_message(note_on(0, 60)),
            Some(MenuCommand::PreviousSlide)
        );
        assert_eq!(
            state.handle_message(note_on(15, 62)),
            Some(MenuCommand::NextSlide)
        );
        assert_eq!(
            state.handle_message(note_on(1, 64)),
            Some(MenuCommand::ClearAll)
        );
        let release = MidiMessage::from_bytes(&[0x90, 60, 0]).unwrap();
        assert_eq!(state.handle_message(release), None);
        assert_eq!(state.handle_message(note_on(1, 61)), None);
    }

    #[test]
    fn filters_by_channel_and_matches_cc_at_or_above_minimum() {
        let settings = MidiSettings {
            channel: Some(3),
            mappings: vec![MidiMapping {
                trigger: MidiTrigger::Control {
                    controller: 7,
                    min_value: 64,
                },
                command: MenuCommand::NextSlide,
            }],
            ..MidiSettings::default()
        };
        let mut state = MidiState {
            settings,
            ..MidiState::default()
        };
        assert_eq!(state.handle_message(control(3, 7, 127)), None);
        assert_eq!(state.handle_message(control(2, 8, 127)), None);
        assert_eq!(state.handle_message(control(2, 7, 63)), None);
        assert_eq!(
            state.handle_message(control(2, 7, 64)),
            Some(MenuCommand::NextSlide)
        );
        assert_eq!(
            state.handle_message(control(2, 7, 127)),
            Some(MenuCommand::NextSlide)
        );
        assert_eq!(state.recent.len(), 5);
    }

    #[test]
    fn duplicate_addresses_warn_and_first_matching_mapping_runs() {
        let mut state = MidiState::default();
        state.settings.mappings.push(MidiMapping {
            trigger: MidiTrigger::Control {
                controller: 60,
                min_value: 64,
            },
            command: MenuCommand::NextSlide,
        });
        assert!(!state.settings.has_duplicate_triggers());
        state.settings.mappings.push(MidiMapping {
            trigger: MidiTrigger::Control {
                controller: 60,
                min_value: 32,
            },
            command: MenuCommand::ClearAll,
        });
        assert!(state.settings.has_duplicate_triggers());
        assert_eq!(
            state.handle_message(control(0, 60, 100)),
            Some(MenuCommand::NextSlide)
        );
        assert_eq!(
            state.handle_message(control(0, 60, 50)),
            Some(MenuCommand::ClearAll)
        );

        state.settings.mappings.truncate(3);
        state.settings.mappings.push(MidiMapping {
            trigger: MidiTrigger::Note { note: 60 },
            command: MenuCommand::ClearAll,
        });
        assert!(state.settings.has_duplicate_triggers());
        assert_eq!(
            state.handle_message(note_on(0, 60)),
            Some(MenuCommand::PreviousSlide)
        );
    }

    #[test]
    fn settings_json_round_trips_with_stable_command_names() {
        let settings = MidiSettings {
            enabled: true,
            input_port: Some("Stage Keyboard".to_owned()),
            channel: Some(16),
            mappings: vec![
                MidiMapping {
                    trigger: MidiTrigger::Note { note: 64 },
                    command: MenuCommand::ClearAll,
                },
                MidiMapping {
                    trigger: MidiTrigger::Control {
                        controller: 7,
                        min_value: 64,
                    },
                    command: MenuCommand::NextSlide,
                },
            ],
        };
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "enabled": true,
                "input_port": "Stage Keyboard",
                "channel": 16,
                "mappings": [
                    { "trigger": { "type": "note", "note": 64 }, "command": "clear_all" },
                    { "trigger": { "type": "control", "controller": 7, "min_value": 64 }, "command": "next_slide" }
                ]
            })
        );
        assert_eq!(
            serde_json::from_value::<MidiSettings>(json).unwrap(),
            settings
        );
        assert_eq!(
            serde_json::from_str::<MidiSettings>("{}").unwrap(),
            MidiSettings::default()
        );
    }

    #[test]
    fn learn_waits_for_eligible_input_and_consumes_the_capture() {
        let mut state = MidiState {
            learning: Some(0),
            ..MidiState::default()
        };
        state.settings.channel = Some(2);
        assert_eq!(state.handle_message(note_on(0, 72)), None);
        assert_eq!(
            state.handle_message(MidiMessage::from_bytes(&[0x91, 72, 0]).unwrap()),
            None
        );
        assert_eq!(state.learning, Some(0));

        assert_eq!(state.handle_message(note_on(1, 72)), None);
        assert_eq!(state.learning, None);
        assert_eq!(
            state.settings.mappings[0].trigger,
            MidiTrigger::Note { note: 72 }
        );
        assert_eq!(
            state.handle_message(note_on(1, 72)),
            Some(MenuCommand::PreviousSlide)
        );

        state.learning = Some(1);
        assert_eq!(state.handle_message(control(1, 10, 98)), None);
        assert_eq!(
            state.settings.mappings[1].trigger,
            MidiTrigger::Control {
                controller: 10,
                min_value: 98
            }
        );
        assert_eq!(state.handle_message(control(1, 10, 97)), None);
        assert_eq!(
            state.handle_message(control(1, 10, 98)),
            Some(MenuCommand::NextSlide)
        );
    }

    #[test]
    fn monitor_keeps_only_the_most_recent_messages() {
        let mut state = MidiState::default();
        for value in 0..=MONITOR_LIMIT as u8 {
            state.handle_message(control(0, 7, value));
        }
        assert_eq!(state.recent.len(), MONITOR_LIMIT);
        assert_eq!(
            state.recent.front(),
            Some(&control(0, 7, MONITOR_LIMIT as u8))
        );
        assert_eq!(state.recent.back(), Some(&control(0, 7, 1)));
    }
}

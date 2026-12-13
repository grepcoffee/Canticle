//! MIDI input and output port discovery and channel message encoding.

use std::sync::mpsc::{self, Receiver, TryRecvError};

use midir::{Ignore, MidiInput, MidiInputConnection};

pub fn list_input_ports() -> anyhow::Result<Vec<String>> {
    Ok(input_ports()?.into_iter().map(|port| port.name).collect())
}

/// A snapshot of an input endpoint. The identity detects a replacement device
/// even when it advertises the same name as the old device.
#[derive(PartialEq, Eq)]
pub struct MidiInputPort {
    pub name: String,
    id: String,
}

pub fn input_ports() -> anyhow::Result<Vec<MidiInputPort>> {
    let input = MidiInput::new("Canticle MIDI")?;
    Ok(named_ports(&input)
        .map(|(name, port)| MidiInputPort {
            name,
            id: port.id(),
        })
        .collect())
}

fn named_ports(input: &MidiInput) -> impl Iterator<Item = (String, midir::MidiInputPort)> + '_ {
    input.ports().into_iter().filter_map(|port| {
        let name = input.port_name(&port).ok()?;
        Some((name, port))
    })
}

pub fn list_output_ports() -> anyhow::Result<Vec<String>> {
    let midi_out = midir::MidiOutput::new("canticle-devices")?;
    Ok(midi_out
        .ports()
        .iter()
        .map(|p| midi_out.port_name(p).unwrap_or_default())
        .collect())
}

/// Supported channel messages. Channels use the wire representation, 0–15.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MidiMessage {
    NoteOn {
        channel: u8,
        note: u8,
        velocity: u8,
    },
    NoteOff {
        channel: u8,
        note: u8,
        velocity: u8,
    },
    Control {
        channel: u8,
        controller: u8,
        value: u8,
    },
}

impl MidiMessage {
    /// Parse a complete MIDI message from the input callback.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let &[status, data, value] = bytes else {
            return None;
        };
        if data > 127 || value > 127 {
            return None;
        }
        let channel = status & 0x0F;
        match status & 0xF0 {
            0x90 if value > 0 => Some(Self::NoteOn {
                channel,
                note: data,
                velocity: value,
            }),
            0x80 | 0x90 => Some(Self::NoteOff {
                channel,
                note: data,
                velocity: value,
            }),
            0xB0 => Some(Self::Control {
                channel,
                controller: data,
                value,
            }),
            _ => None,
        }
    }

    pub fn channel(&self) -> u8 {
        match *self {
            Self::NoteOn { channel, .. }
            | Self::NoteOff { channel, .. }
            | Self::Control { channel, .. } => channel,
        }
    }

    pub fn to_bytes(&self) -> [u8; 3] {
        match *self {
            MidiMessage::NoteOn {
                channel,
                note,
                velocity,
            } => [0x90 | (channel & 0x0F), note, velocity],
            MidiMessage::NoteOff {
                channel,
                note,
                velocity,
            } => [0x80 | (channel & 0x0F), note, velocity],
            MidiMessage::Control {
                channel,
                controller,
                value,
            } => [0xB0 | (channel & 0x0F), controller, value],
        }
    }
}

/// Holds an input connection open and lets the caller read messages without blocking.
pub struct MidiListener {
    port: MidiInputPort,
    receiver: Receiver<MidiMessage>,
    _connection: MidiInputConnection<()>,
}

impl MidiListener {
    pub fn open(port_name: &str) -> anyhow::Result<Self> {
        let mut input = MidiInput::new("Canticle MIDI")?;
        input.ignore(Ignore::All);
        let (name, port) = named_ports(&input)
            .find(|(name, _)| name == port_name)
            .ok_or_else(|| anyhow::anyhow!("MIDI input \"{port_name}\" is unavailable"))?;
        let id = port.id();
        // Keep the driver callback nonblocking, and bound the backlog if the UI is busy.
        let (sender, receiver) = mpsc::sync_channel(1024);
        let connection = input
            .connect(
                &port,
                "Canticle MIDI input",
                move |_, bytes, _| {
                    if let Some(message) = MidiMessage::from_bytes(bytes) {
                        let _ = sender.try_send(message);
                    }
                },
                (),
            )
            .map_err(|error| {
                anyhow::anyhow!("Couldn't open MIDI input \"{port_name}\": {error}")
            })?;
        Ok(Self {
            port: MidiInputPort { name, id },
            receiver,
            _connection: connection,
        })
    }

    pub fn port(&self) -> &MidiInputPort {
        &self.port
    }

    pub fn try_recv(&self) -> Result<MidiMessage, TryRecvError> {
        self.receiver.try_recv()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real-world verification without requiring any attached hardware: enumerating
    /// ports on this machine must not error, whether or not any MIDI devices exist here.
    #[test]
    fn lists_real_midi_ports_without_erroring() {
        // Linux MIDI goes through the ALSA sequencer; a machine without it (a headless CI
        // runner has no /dev/snd/seq) cannot enumerate ports at all.
        #[cfg(target_os = "linux")]
        if !std::path::Path::new("/dev/snd/seq").exists() {
            eprintln!("no ALSA sequencer on this machine; skipping");
            return;
        }
        let inputs = list_input_ports().expect("enumerate MIDI input ports");
        let outputs = list_output_ports().expect("enumerate MIDI output ports");
        println!("MIDI inputs on this machine: {inputs:?}");
        println!("MIDI outputs on this machine: {outputs:?}");
    }

    #[test]
    fn encodes_messages_matching_the_real_apps_byte_layout() {
        assert_eq!(
            MidiMessage::NoteOn {
                channel: 0,
                note: 60,
                velocity: 127
            }
            .to_bytes(),
            [0x90, 60, 127]
        );
        assert_eq!(
            MidiMessage::NoteOff {
                channel: 1,
                note: 60,
                velocity: 0
            }
            .to_bytes(),
            [0x81, 60, 0]
        );
        assert_eq!(
            MidiMessage::Control {
                channel: 2,
                controller: 7,
                value: 100
            }
            .to_bytes(),
            [0xB2, 7, 100]
        );
    }

    #[test]
    fn parses_notes_and_controls() {
        assert_eq!(
            MidiMessage::from_bytes(&[0x9F, 60, 127]),
            Some(MidiMessage::NoteOn {
                channel: 15,
                note: 60,
                velocity: 127
            })
        );
        assert_eq!(
            MidiMessage::from_bytes(&[0x91, 62, 0]),
            Some(MidiMessage::NoteOff {
                channel: 1,
                note: 62,
                velocity: 0
            })
        );
        assert_eq!(
            MidiMessage::from_bytes(&[0x80, 0, 50]),
            Some(MidiMessage::NoteOff {
                channel: 0,
                note: 0,
                velocity: 50
            })
        );
        assert_eq!(
            MidiMessage::from_bytes(&[0xB2, 7, 100]),
            Some(MidiMessage::Control {
                channel: 2,
                controller: 7,
                value: 100
            })
        );
    }

    #[test]
    fn ignores_unsupported_and_malformed_messages() {
        for bytes in [
            &[][..],
            &[0xF8],
            &[0xF0, 1, 0xF7],
            &[0xE0, 0, 0],
            &[0x90, 60],
            &[0x90, 60, 127, 0],
            &[0x90, 128, 127],
            &[0xB0, 7, 255],
            &[60, 63, 127],
        ] {
            assert_eq!(MidiMessage::from_bytes(bytes), None, "{bytes:?}");
        }
    }
}

//! MIDI I/O, matching the real app's note-on/note-off/control-change convention
//! (`src/electron/utils/midi.ts`'s `jzz` usage - `midir` is the direct Rust equivalent).

pub fn list_input_ports() -> anyhow::Result<Vec<String>> {
    let midi_in = midir::MidiInput::new("freeshow-devices")?;
    Ok(midi_in.ports().iter().map(|p| midi_in.port_name(p).unwrap_or_default()).collect())
}

pub fn list_output_ports() -> anyhow::Result<Vec<String>> {
    let midi_out = midir::MidiOutput::new("freeshow-devices")?;
    Ok(midi_out.ports().iter().map(|p| midi_out.port_name(p).unwrap_or_default()).collect())
}

/// Matches `MidiValues` in the real app's `Action` model: note-on/off (channel, note,
/// velocity) or control-change (channel, controller, value).
pub enum MidiMessage {
    NoteOn { channel: u8, note: u8, velocity: u8 },
    NoteOff { channel: u8, note: u8, velocity: u8 },
    Control { channel: u8, controller: u8, value: u8 },
}

impl MidiMessage {
    pub fn to_bytes(&self) -> [u8; 3] {
        match *self {
            MidiMessage::NoteOn { channel, note, velocity } => [0x90 | (channel & 0x0F), note, velocity],
            MidiMessage::NoteOff { channel, note, velocity } => [0x80 | (channel & 0x0F), note, velocity],
            MidiMessage::Control { channel, controller, value } => [0xB0 | (channel & 0x0F), controller, value],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real-world verification without requiring any attached hardware: enumerating
    /// ports on this machine must not error, whether or not any MIDI devices exist here.
    #[test]
    fn lists_real_midi_ports_without_erroring() {
        let inputs = list_input_ports().expect("enumerate MIDI input ports");
        let outputs = list_output_ports().expect("enumerate MIDI output ports");
        println!("MIDI inputs on this machine: {inputs:?}");
        println!("MIDI outputs on this machine: {outputs:?}");
    }

    #[test]
    fn encodes_messages_matching_the_real_apps_byte_layout() {
        assert_eq!(MidiMessage::NoteOn { channel: 0, note: 60, velocity: 127 }.to_bytes(), [0x90, 60, 127]);
        assert_eq!(MidiMessage::NoteOff { channel: 1, note: 60, velocity: 0 }.to_bytes(), [0x81, 60, 0]);
        assert_eq!(MidiMessage::Control { channel: 2, controller: 7, value: 100 }.to_bytes(), [0xB2, 7, 100]);
    }
}

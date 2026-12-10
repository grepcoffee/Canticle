//! Task #18 (full audio engine): the channel-mapping *decision* layer, ported from the
//! real app's `src/types/AudioRouting.ts` and
//! `src/frontend/audio/routing/audioRoutingHelpers.ts`. The real `AudioRoutingManager`
//! (806 lines) builds and wires live Web Audio `AudioNode`s directly - there's no
//! separable "pure function" version of that in the original, since the channel mapping
//! *is* the live audio graph there. This module instead treats `connections` as a graph
//! to resolve ahead of time - "which final output(s) does signal from this input reach,
//! and through which channels" - which is the actual decision the acceptance criterion
//! means by "channel mapping behavior," kept independent of any specific audio backend
//! (rodio today, potentially a raw `cpal` graph later for real multichannel hardware
//! fan-out - seeding the real rendering side of this is intentionally out of scope here,
//! see the task's verification note).

use crate::Extra;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AudioRoutingItem {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub item_type: String,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub channels: Option<i64>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AudioRoutingChannel {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub output_link: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AudioRoutingConnection {
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub channel_index: Option<i64>,
    #[serde(default)]
    pub from_channel_index: Option<i64>,
    #[serde(default)]
    pub to_channel_index: Option<i64>,
    #[serde(default)]
    #[serde(rename = "type")]
    pub connection_type: Option<String>, // "audio" | "sidechain"
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct AudioRoutingConfig {
    #[serde(default)]
    pub channels: Vec<AudioRoutingChannel>,
    #[serde(default)]
    pub connections: Vec<AudioRoutingConnection>,
    #[serde(default)]
    pub inputs: Vec<AudioRoutingItem>,
    #[serde(default)]
    pub outputs: Vec<AudioRoutingItem>,
    #[serde(default)]
    pub desktop_audio_enabled: Option<bool>,
    #[serde(default)]
    pub show_multichannel: Option<bool>,
}

/// Port of `getConnectionFromChannel`: a mic sub-channel connection's source channel index
/// falls back to its shared `channelIndex` when `fromChannelIndex` isn't set explicitly.
pub fn get_connection_from_channel(c: &AudioRoutingConnection) -> Option<i64> {
    c.from_channel_index.or_else(|| {
        if c.from.starts_with("mic_sub_") {
            c.channel_index
        } else {
            None
        }
    })
}

/// Port of `getConnectionToChannel`: same fallback, for a speaker sub-channel's target.
pub fn get_connection_to_channel(c: &AudioRoutingConnection) -> Option<i64> {
    c.to_channel_index.or_else(|| {
        if c.to.starts_with("speaker_sub_") {
            c.channel_index
        } else {
            None
        }
    })
}

/// Port of `isStereoConnection`: a connection carries the full stereo signal (not a single
/// routed channel) when it has no resolved source channel, and it's either a sidechain
/// link or also has no resolved target channel.
pub fn is_stereo_connection(c: &AudioRoutingConnection) -> bool {
    get_connection_from_channel(c).is_none()
        && (c.connection_type.as_deref() == Some("sidechain")
            || get_connection_to_channel(c).is_none())
}

/// One endpoint signal from `input_id` ultimately reaches, found by following
/// `connections` edges (input -> channel -> ... -> output) - the actual "channel mapping"
/// for a real show's audio: e.g. the real default config routes a show's `drawer_audio`
/// input through the `main` channel out to `speaker_default`.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedTarget {
    pub output_id: String,
    /// The specific channel index on that output, if this signal path pins one (via
    /// `toChannelIndex`/a `speaker_sub_*` connection) - `None` means "whatever that
    /// output's default/stereo channels are."
    pub channel_index: Option<i64>,
}

/// Follows every path from `input_id` through `connections` to each terminal node with no
/// further outgoing connection, collecting the channel index pinned (if any) along the
/// way. Cycle-safe (a malformed/edited-by-hand config could loop); each node is visited
/// once per traversal.
pub fn resolve_signal_path(config: &AudioRoutingConfig, input_id: &str) -> Vec<ResolvedTarget> {
    let mut results = Vec::new();
    let mut visited = std::collections::HashSet::new();
    walk(config, input_id, None, &mut visited, &mut results);
    results
}

fn walk(
    config: &AudioRoutingConfig,
    node_id: &str,
    inherited_channel: Option<i64>,
    visited: &mut std::collections::HashSet<String>,
    out: &mut Vec<ResolvedTarget>,
) {
    if !visited.insert(node_id.to_string()) {
        return;
    }

    let outgoing: Vec<&AudioRoutingConnection> = config
        .connections
        .iter()
        .filter(|c| c.from == node_id)
        .collect();
    if outgoing.is_empty() {
        out.push(ResolvedTarget {
            output_id: node_id.to_string(),
            channel_index: inherited_channel,
        });
        return;
    }

    for conn in outgoing {
        let channel = get_connection_to_channel(conn).or(inherited_channel);
        walk(config, &conn.to, channel, visited, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn(from: &str, to: &str) -> AudioRoutingConnection {
        AudioRoutingConnection {
            from: from.to_string(),
            to: to.to_string(),
            channel_index: None,
            from_channel_index: None,
            to_channel_index: None,
            connection_type: None,
        }
    }

    /// The exact default routing graph found in this machine's real `settings.json`.
    fn real_default_config() -> AudioRoutingConfig {
        AudioRoutingConfig {
            channels: vec![
                AudioRoutingChannel {
                    id: "main".to_string(),
                    name: "Main".to_string(),
                    color: None,
                    output_link: None,
                },
                AudioRoutingChannel {
                    id: "channel_metronome".to_string(),
                    name: "Metronome".to_string(),
                    color: None,
                    output_link: None,
                },
            ],
            connections: vec![
                conn("drawer_audio", "main"),
                conn("playlists_default", "main"),
                conn("mic_default", "main"),
                conn("metronome", "channel_metronome"),
                conn("main", "speaker_default"),
                conn("channel_metronome", "speaker_default"),
                conn("output_win_sub_f5a6a053b4f", "main"),
            ],
            inputs: Vec::new(),
            outputs: Vec::new(),
            desktop_audio_enabled: None,
            show_multichannel: None,
        }
    }

    #[test]
    fn a_shows_drawer_audio_resolves_to_the_real_default_speaker_output() {
        let config = real_default_config();
        let targets = resolve_signal_path(&config, "drawer_audio");
        assert_eq!(
            targets,
            vec![ResolvedTarget {
                output_id: "speaker_default".to_string(),
                channel_index: None
            }]
        );
    }

    #[test]
    fn metronome_resolves_through_its_own_channel_to_the_same_speaker() {
        let config = real_default_config();
        let targets = resolve_signal_path(&config, "metronome");
        assert_eq!(
            targets,
            vec![ResolvedTarget {
                output_id: "speaker_default".to_string(),
                channel_index: None
            }]
        );
    }

    #[test]
    fn an_unconnected_input_resolves_to_itself_as_a_dead_end() {
        let config = real_default_config();
        let targets = resolve_signal_path(&config, "nothing_connects_here");
        assert_eq!(
            targets,
            vec![ResolvedTarget {
                output_id: "nothing_connects_here".to_string(),
                channel_index: None
            }]
        );
    }

    #[test]
    fn to_channel_index_on_a_speaker_sub_connection_pins_the_output_channel() {
        let config = AudioRoutingConfig {
            channels: vec![],
            connections: vec![AudioRoutingConnection {
                from: "main".to_string(),
                to: "speaker_sub_0".to_string(),
                channel_index: Some(3),
                from_channel_index: None,
                to_channel_index: None,
                connection_type: None,
            }],
            inputs: vec![],
            outputs: vec![],
            desktop_audio_enabled: None,
            show_multichannel: None,
        };
        let targets = resolve_signal_path(&config, "main");
        assert_eq!(
            targets,
            vec![ResolvedTarget {
                output_id: "speaker_sub_0".to_string(),
                channel_index: Some(3)
            }]
        );
    }

    #[test]
    fn is_stereo_connection_matches_the_real_default_main_to_speaker_link() {
        assert!(is_stereo_connection(&conn("main", "speaker_default")));
    }

    #[test]
    fn cyclic_connections_do_not_infinite_loop() {
        let config = AudioRoutingConfig {
            channels: vec![],
            connections: vec![conn("a", "b"), conn("b", "a")],
            inputs: vec![],
            outputs: vec![],
            desktop_audio_enabled: None,
            show_multichannel: None,
        };
        let targets = resolve_signal_path(&config, "a");
        assert!(
            targets.is_empty(),
            "a pure cycle with no terminal node resolves to nothing, not an infinite loop"
        );
    }

    #[test]
    fn real_default_config_round_trips_through_json() {
        let raw = serde_json::json!({
            "channels": [{ "id": "main", "name": "Main" }, { "id": "channel_metronome", "name": "Metronome" }],
            "connections": [
                { "from": "drawer_audio", "to": "main" },
                { "from": "playlists_default", "to": "main" },
                { "from": "mic_default", "to": "main" },
                { "from": "metronome", "to": "channel_metronome" },
                { "from": "main", "to": "speaker_default" },
                { "from": "channel_metronome", "to": "speaker_default" },
                { "from": "output_win_sub_f5a6a053b4f", "to": "main" }
            ]
        });
        let config: AudioRoutingConfig = serde_json::from_value(raw).unwrap();
        assert_eq!(config, real_default_config());
    }
}

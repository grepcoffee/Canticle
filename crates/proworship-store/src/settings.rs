//! Task #16: read/write the real `settings.json` - an electron-store file with a large,
//! free-form set of keys (drawer sizing, server ports, per-output bounds, etc.). Rather
//! than modeling every key (most of this session's real sample has ~50, and the real app
//! adds more over versions), this follows the same `extra` catch-all convention as
//! `proworship-model`: only the handful of fields the three Settings tabs (General,
//! Outputs, Styles) actually read/write are modeled explicitly; everything else survives
//! a load -> save round trip unchanged via `extra`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Bounds {
    // pixel coordinates - always whole numbers in real data; `i64` (not `f64`) for the
    // same reason `proworship_model::Chords::pos` is `i64` - an integer round-tripped
    // through `f64` reserializes as `1920.0`, silently corrupting the stored file.
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
}

/// One entry of the real `outputs` map (keyed by a random id, e.g. `"f5a6a053b4f"`) -
/// what the Outputs settings tab lists and edits.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OutputSetting {
    pub enabled: bool,
    pub active: bool,
    pub name: String,
    pub color: String,
    pub bounds: Bounds,
    #[serde(default)]
    pub screen: Option<serde_json::Value>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// The subset of `settings.json` the Settings UI (task #16) models explicitly - General
/// tab (`language`/`timeFormat`/`labelsDisabled`/`fullColors`), Outputs tab
/// (`autoOutput` and the `outputs` map), and a basic Styles tab (`groupNumbers`/`formatNewShow`, the two
/// real top-level style-adjacent toggles that exist in a real sample file). Every other
/// key in the file - drawer sizing, server ports, media folder prefs, etc. - round-trips
/// unchanged through `extra`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_time_format")]
    pub time_format: String,
    #[serde(default)]
    pub labels_disabled: bool,
    #[serde(default)]
    pub full_colors: bool,
    #[serde(
        default = "default_lines_per_slide",
        skip_serializing_if = "is_default_lines_per_slide"
    )]
    pub default_lines_per_slide: usize,
    #[serde(default)]
    pub auto_output: bool,
    #[serde(default)]
    pub group_numbers: bool,
    #[serde(default)]
    pub format_new_show: bool,
    #[serde(default)]
    pub outputs: BTreeMap<String, OutputSetting>,
    /// Task #18: the real audio channel-routing graph - see
    /// `proworship_model::audio_routing` for the mapping-resolution logic that reads this.
    #[serde(default)]
    pub audio_routing: proworship_model::AudioRoutingConfig,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// Phone/tablet remote control: whether the LAN server runs, and the pairing PIN it asks for.
/// Kept in ProWorship's own `proworship-remote.json`, never in FreeShow's `settings.json`,
/// so turning it on can't rewrite (or lose) FreeShow's settings.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct RemoteControlSettings {
    pub enabled: bool,
    /// Empty until remote control is first turned on.
    pub pin: String,
}

pub const REMOTE_CONTROL_FILE: &str = "proworship-remote.json";

/// Loads remote control settings (off when the file doesn't exist), plus a message when
/// the file had to be recovered.
pub fn load_remote_control(config_dir: &Path) -> (RemoteControlSettings, Option<String>) {
    let (value, message) = crate::atomic::load_with_backup(&config_dir.join(REMOTE_CONTROL_FILE));
    (value.unwrap_or_default(), message)
}

pub fn save_remote_control(
    config_dir: &Path,
    remote: &RemoteControlSettings,
) -> anyhow::Result<()> {
    crate::atomic::save_with_backup(
        &config_dir.join(REMOTE_CONTROL_FILE),
        &serde_json::to_vec_pretty(remote)?,
    )
}

fn default_language() -> String {
    "en".to_string()
}
fn default_time_format() -> String {
    "24".to_string()
}

fn default_lines_per_slide() -> usize {
    proworship_model::resplit::DEFAULT_LINES_PER_SLIDE
}

fn is_default_lines_per_slide(lines: &usize) -> bool {
    *lines == default_lines_per_slide()
}

pub fn load_settings(config_dir: &Path) -> anyhow::Result<Settings> {
    let raw = std::fs::read_to_string(config_dir.join("settings.json"))?;
    Ok(serde_json::from_str(&raw)?)
}

/// Writes `settings.json` back as a single flat object (explicit fields merged with
/// `extra`) - the same shape electron-store itself writes, so a round trip through this
/// crate is indistinguishable on disk from one through the real Electron app.
pub fn save_settings(config_dir: &Path, settings: &Settings) -> anyhow::Result<()> {
    crate::atomic::save_json(&config_dir.join("settings.json"), settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unmodeled_keys_round_trip_through_extra() {
        let raw = serde_json::json!({
            "language": "en",
            "timeFormat": "24",
            "labelsDisabled": false,
            "fullColors": false,
            "autoOutput": false,
            "groupNumbers": true,
            "formatNewShow": false,
            "outputs": {},
            "audioRouting": { "channels": [], "connections": [], "inputs": [], "outputs": [], "desktopAudioEnabled": null, "showMultichannel": null },
            "drawer": { "height": 300, "stored": null },
            "ports": { "remote": 5510 },
        });
        let settings: Settings = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(settings.extra.get("drawer"), raw.get("drawer"));
        assert_eq!(settings.extra.get("ports"), raw.get("ports"));

        let reserialized = serde_json::to_value(&settings).unwrap();
        assert_eq!(reserialized, raw);
    }

    #[test]
    fn missing_explicit_fields_fall_back_to_real_app_defaults() {
        let settings: Settings = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(settings.language, "en");
        assert_eq!(settings.time_format, "24");
        assert!(!settings.labels_disabled);
        assert!(settings.outputs.is_empty());
        assert_eq!(settings.default_lines_per_slide, 2);
    }

    #[test]
    fn remote_control_lives_in_its_own_file_and_is_off_by_default() {
        let dir =
            std::env::temp_dir().join(format!("freeshow-remote-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(
            load_remote_control(&dir),
            (RemoteControlSettings::default(), None)
        );
        let remote = RemoteControlSettings {
            enabled: true,
            pin: "048213".into(),
        };
        save_remote_control(&dir, &remote).unwrap();
        assert_eq!(load_remote_control(&dir).0, remote);
        assert!(
            !dir.join("settings.json").exists(),
            "FreeShow's settings.json is never written"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn output_setting_round_trips_with_unmodeled_fields_preserved() {
        let raw = serde_json::json!({
            "enabled": true,
            "active": true,
            "name": "theme.primary",
            "color": "#F0008C",
            "bounds": { "x": 0, "y": 0, "width": 1920, "height": 1080 },
            "screen": null,
            "someFutureField": 42,
        });
        let output: OutputSetting = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(output.name, "theme.primary");
        assert_eq!(
            output.extra.get("someFutureField"),
            Some(&serde_json::json!(42))
        );
        assert_eq!(serde_json::to_value(&output).unwrap(), raw);
    }
}

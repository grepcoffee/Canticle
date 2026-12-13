//! Moving between app versions never loses settings: every prefs file this app rewrites
//! keeps keys a newer (or older) build wrote that this build doesn't know about.

use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};

/// Writes `seed` plus unknown keys (top level and nested) to `file`, loads it the way the
/// app does, saves it back the way the app does, and checks the unknown keys survived.
fn assert_keeps_unknown_keys<T: Serialize + DeserializeOwned>(file: &str, seed: Value) {
    let dir = std::env::temp_dir().join(format!(
        "canticle-forward-compat-{}-{file}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(file);

    let mut on_disk = seed;
    let object = on_disk
        .as_object_mut()
        .expect("prefs files are JSON objects");
    object.insert(
        "proworshipFromTheFuture".into(),
        json!({"mode": "hologram", "levels": [1, 2, 3]}),
    );
    object.insert("anotherNewSetting".into(), json!(true));
    std::fs::write(&path, serde_json::to_vec(&on_disk).unwrap()).unwrap();

    let (loaded, warning) = canticle_store::load_with_backup::<T>(&path);
    assert_eq!(warning, None, "{file} loads without recovery");
    let loaded = loaded.unwrap_or_else(|| panic!("{file} loads"));
    canticle_store::save_prefs(&path, &loaded).unwrap();

    let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let (reloaded, warning) = canticle_store::load_with_backup::<T>(&path);
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(
        saved["proworshipFromTheFuture"],
        json!({"mode": "hologram", "levels": [1, 2, 3]}),
        "{file} keeps an unknown key"
    );
    assert_eq!(
        saved["anotherNewSetting"],
        json!(true),
        "{file} keeps every unknown key"
    );
    assert!(
        reloaded.is_some() && warning.is_none(),
        "{file} still loads after the save"
    );
}

#[test]
fn app_mode_keeps_unknown_keys() {
    assert_keeps_unknown_keys::<super::app_mode::ModesFile>(
        "proworship-modes.json",
        json!({"mode": "presenter"}),
    );
}

#[test]
fn ai_settings_keep_unknown_keys() {
    assert_keeps_unknown_keys::<super::ai_chat::AiSettings>("proworship-ai.json", json!({}));
}

#[test]
fn bundled_songs_state_keeps_unknown_keys() {
    assert_keeps_unknown_keys::<super::bundled_songs::State>(
        "proworship-bundled-songs.json",
        json!({"version": "0.1.0", "songs": 3}),
    );
}

#[test]
fn song_numbers_keep_unknown_keys() {
    assert_keeps_unknown_keys::<super::song_numbers::Index>(
        "proworship-song-numbers.json",
        json!({"songs": {"abc": {"number": "123", "book": "Hymns", "tune": "Nicaea"}}}),
    );
    let index: super::song_numbers::Index =
        serde_json::from_value(json!({"songs": {"abc": {"number": "7", "tune": "Nicaea"}}}))
            .unwrap();
    let saved = serde_json::to_value(&index).unwrap();
    assert_eq!(saved["songs"]["abc"]["tune"], json!("Nicaea"));
    assert!(saved["songs"]["abc"].get("book").is_none());
}

#[test]
fn ndi_settings_keep_unknown_keys() {
    assert_keeps_unknown_keys::<super::ndi_output::Settings>("proworship-ndi.json", json!({}));
}

#[test]
fn pco_settings_keep_unknown_keys() {
    assert_keeps_unknown_keys::<super::pco_sidebar::PcoSettings>("proworship-pco.json", json!({}));
}

#[test]
fn resolume_preferences_keep_unknown_keys() {
    assert_keeps_unknown_keys::<super::resolume::Preferences>(
        "proworship-resolume.json",
        json!({}),
    );
}

#[test]
fn panel_data_keeps_unknown_keys() {
    assert_keeps_unknown_keys::<super::right_panel::PanelData>("proworship-panel.json", json!({}));
}

#[test]
fn screens_keep_unknown_keys() {
    assert_keeps_unknown_keys::<super::screens::ScreensFile>("proworship-screens.json", json!({}));
}

#[test]
fn artwork_settings_keep_unknown_keys() {
    assert_keeps_unknown_keys::<super::sermon_artwork::ArtworkSettings>(
        "proworship-artwork.json",
        json!({"backend": "open_a_i", "local_url": "http://127.0.0.1:7860"}),
    );
}

#[test]
fn smart_settings_keep_unknown_keys() {
    assert_keeps_unknown_keys::<super::smart::SmartSettings>("proworship-smart.json", json!({}));
}

#[test]
fn song_follow_preferences_keep_unknown_keys() {
    assert_keeps_unknown_keys::<super::song_follow::Preferences>(
        "proworship-song-follow.json",
        json!({"enabled": true}),
    );
}

#[test]
fn stage_layouts_keep_unknown_keys() {
    assert_keeps_unknown_keys::<super::stage_layouts::StageFile>(
        "proworship-stage.json",
        json!({}),
    );
}

#[test]
fn update_snooze_keeps_unknown_keys() {
    assert_keeps_unknown_keys::<super::update_check::SnoozeFile>(
        "proworship-update.json",
        json!({"version": "0.1.0", "until": 0}),
    );
}

#[test]
fn ui_prefs_keep_unknown_keys() {
    assert_keeps_unknown_keys::<super::startup::UiPrefs>("proworship-ui.json", json!({}));
}

#[test]
fn remote_control_keeps_unknown_keys() {
    assert_keeps_unknown_keys::<canticle_store::RemoteControlSettings>(
        canticle_store::REMOTE_CONTROL_FILE,
        json!({}),
    );
}

#[test]
fn copyright_display_keeps_unknown_keys() {
    assert_keeps_unknown_keys::<super::copyright_display::CopyrightSettings>(
        "copyright_display.json",
        json!({}),
    );
}

#[test]
fn midi_settings_keep_unknown_keys() {
    assert_keeps_unknown_keys::<super::midi_control::MidiSettings>("midi.json", json!({}));
}

#[test]
fn youversion_settings_keep_unknown_keys() {
    assert_keeps_unknown_keys::<super::youversion::Settings>("youversion.json", json!({}));
}

#[test]
fn ccli_settings_keep_unknown_keys() {
    assert_keeps_unknown_keys::<super::ccli_report::CcliSettings>("ccli_settings.json", json!({}));
}

/// The real save paths, not just the shared helper: a prefs struct saved through its own
/// module keeps a key it doesn't know.
#[test]
fn real_save_paths_keep_unknown_keys() {
    let dir = std::env::temp_dir().join(format!(
        "canticle-forward-compat-real-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let ui = dir.join("proworship-ui.json");
    std::fs::write(&ui, r#"{"presenterMode": true, "futureToggle": 7}"#).unwrap();
    let mut prefs = super::startup::UiPrefs::load(&dir);
    prefs.drawer_collapsed = true;
    prefs.save(&dir).unwrap();
    let saved: Value = serde_json::from_slice(&std::fs::read(&ui).unwrap()).unwrap();
    assert_eq!(saved["futureToggle"], json!(7));
    assert_eq!(saved["drawerCollapsed"], json!(true));

    let remote = dir.join(canticle_store::REMOTE_CONTROL_FILE);
    std::fs::write(
        &remote,
        r#"{"enabled": false, "pin": "", "allowGuests": true}"#,
    )
    .unwrap();
    let (mut settings, _) = canticle_store::load_remote_control(&dir);
    settings.enabled = true;
    canticle_store::save_remote_control(&dir, &settings).unwrap();
    let saved: Value = serde_json::from_slice(&std::fs::read(&remote).unwrap()).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(saved["allowGuests"], json!(true));
    assert_eq!(saved["enabled"], json!(true));
}

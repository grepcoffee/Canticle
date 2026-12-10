//! Integration test against this machine's real, live FreeShow installation (the same
//! one used throughout this project's earlier feature work) - not a committed fixture.
//! This is intentionally a local-machine test: it proves proworship-store works against
//! actual production data at real scale (thousands of shows), which the small
//! proworship-model fixtures can't exercise on their own.

use proworship_store::{
    list_bibles, list_shows, load_bible, load_overlays, load_projects, load_settings, load_show,
    load_templates, save_projects, save_settings, save_show,
};

fn real_paths() -> proworship_store::DataPaths {
    proworship_store::resolve(None).expect("resolve real FreeShow paths - requires a local install")
}

#[test]
#[ignore = "needs a real FreeShow data directory on this machine"]
fn lists_thousands_of_real_shows() {
    let paths = real_paths();
    let shows = list_shows(&paths).expect("list real shows.json");
    assert!(
        shows.len() > 1000,
        "expected a real, populated shows.json, got {} entries",
        shows.len()
    );
}

#[test]
#[ignore = "needs a real FreeShow data directory on this machine"]
fn loads_and_resaves_a_real_show_without_data_loss() {
    let paths = real_paths();
    let shows_dir = paths.shows_dir();

    let (id, show) = load_show(&shows_dir, "Here I Am to Worship").expect("load real show file");
    assert_eq!(show.name, "Here I Am to Worship");
    assert_eq!(show.category.as_deref(), Some("song"));
    assert!(!show.slides.is_empty());

    // round trip through a scratch copy so this test never mutates the real library
    let scratch_dir = std::env::temp_dir().join("proworship-store-test-scratch");
    save_show(&scratch_dir, &id, "Here I Am to Worship - scratch", &show)
        .expect("save to scratch dir");
    let (reloaded_id, reloaded) =
        load_show(&scratch_dir, "Here I Am to Worship - scratch").expect("reload from scratch dir");

    assert_eq!(reloaded_id, id);
    assert_eq!(reloaded, show);

    std::fs::remove_dir_all(&scratch_dir).ok();
}

#[test]
#[ignore = "needs a real FreeShow data directory on this machine"]
fn loads_and_resaves_real_settings_json_without_data_loss() {
    let paths = real_paths();
    let settings = load_settings(&paths.config_dir).expect("load real settings.json");
    assert!(
        !settings.outputs.is_empty(),
        "expected at least one real configured output"
    );

    // round trip through a scratch copy so this test never mutates the real settings file
    let scratch_dir = std::env::temp_dir().join("proworship-store-settings-test-scratch");
    save_settings(&scratch_dir, &settings).expect("save to scratch dir");
    let reloaded = load_settings(&scratch_dir).expect("reload from scratch dir");

    assert_eq!(reloaded, settings);
    std::fs::remove_dir_all(&scratch_dir).ok();
}

#[test]
#[ignore = "needs a real FreeShow data directory on this machine"]
fn loads_real_overlays_and_templates() {
    let paths = real_paths();

    let overlays = load_overlays(&paths).expect("load real overlays.json");
    let watermark = overlays
        .get("watermark")
        .expect("real install has a watermark overlay");
    assert_eq!(watermark.name, "Watermark");
    assert!(!watermark.items.is_empty());

    let templates = load_templates(&paths).expect("load real templates.json");
    assert!(!templates.is_empty(), "expected at least one real template");
}

#[test]
#[ignore = "needs a real FreeShow data directory on this machine"]
fn scans_real_media_files_on_this_machine() {
    // Not the FreeShow data dir itself (this dev machine's is media-empty) - proving the
    // scanner against a real, substantial directory tree rather than synthetic fixtures,
    // same rationale as task #22 testing device I/O against real hardware.
    let downloads = dirs_home().join("Downloads");
    if !downloads.is_dir() {
        return; // environment without a Downloads folder - nothing to assert
    }

    let found = proworship_store::scan_media_folder(&downloads, 2);
    assert!(
        !found.is_empty(),
        "expected real media files under {downloads:?}"
    );
    assert!(found.iter().all(|e| e.path.is_file()));
}

fn dirs_home() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var("HOME").expect("HOME not set"))
}

#[test]
#[ignore = "needs a real FreeShow data directory on this machine"]
fn loads_and_resaves_real_projects_json_without_data_loss() {
    let paths = real_paths();
    let projects = load_projects(&paths).expect("load real projects.json");
    assert!(
        !projects.projects.is_empty(),
        "expected at least one real project"
    );

    let scratch_dir = std::env::temp_dir().join("proworship-store-projects-test-scratch");
    save_projects(&scratch_dir, &projects).expect("save to scratch dir");
    let reloaded = load_projects_from(&scratch_dir).expect("reload from scratch dir");

    assert_eq!(reloaded, projects);
    std::fs::remove_dir_all(&scratch_dir).ok();
}

fn load_projects_from(
    config_dir: &std::path::Path,
) -> anyhow::Result<proworship_model::ProjectsFile> {
    let raw = std::fs::read_to_string(config_dir.join("projects.json"))?;
    Ok(serde_json::from_str(&raw)?)
}

#[test]
#[ignore = "needs a real FreeShow data directory on this machine"]
fn loads_the_real_kjv_bible_and_builds_a_scripture_show_from_it() {
    let paths = real_paths();
    let bibles = list_bibles(&paths);
    assert!(
        !bibles.is_empty(),
        "expected at least one real .fsb Bible file"
    );

    let (id, bible) = load_bible(&bibles[0]).expect("load real .fsb file");
    assert_eq!(id, "kjv");
    assert!(
        bible.books.len() >= 60,
        "a real Bible should have dozens of books, got {}",
        bible.books.len()
    );

    let genesis_1_1 = bible
        .book_by_id("GEN")
        .and_then(|b| b.chapter(1))
        .and_then(|c| c.verses.first())
        .expect("Genesis 1:1 should exist");
    assert!(genesis_1_1.text.contains("beginning"));

    // exercise the full real pipeline: build a show from real verse text, save it to a
    // scratch dir, reload it, and confirm the verse text survived unchanged
    let show = proworship_model::build_scripture_show(&bible, "GEN", 1, 1..=3)
        .expect("build show from real verses");
    assert_eq!(show.slides.len(), 3);

    let scratch_dir = std::env::temp_dir().join("proworship-store-scripture-test-scratch");
    save_show(&scratch_dir, "scratch-id", "Genesis 1:1-3", &show)
        .expect("save real scripture show");
    let (_, reloaded) =
        load_show(&scratch_dir, "Genesis 1:1-3").expect("reload real scripture show");
    assert_eq!(reloaded, show);

    std::fs::remove_dir_all(&scratch_dir).ok();
}

#[test]
#[ignore = "needs a real FreeShow data directory on this machine"]
fn resolves_the_real_audio_routing_graph_from_settings_json() {
    let paths = real_paths();
    let settings = load_settings(&paths.config_dir).expect("load real settings.json");
    let routing = &settings.audio_routing;
    assert!(
        !routing.connections.is_empty(),
        "expected a real, non-empty audio routing graph"
    );

    let targets = proworship_model::resolve_signal_path(routing, "drawer_audio");
    assert!(
        targets.iter().any(|t| t.output_id == "speaker_default"),
        "a show's drawer audio should reach the real default speaker output, got {targets:?}"
    );
}

#[test]
#[ignore = "needs a real FreeShow data directory on this machine"]
fn timer_id_falls_back_to_legacy_field() {
    use proworship_model::Item;
    use serde_json::json;

    let with_new_field: Item = serde_json::from_value(json!({
        "style": "",
        "timer": { "id": "new-style-id" }
    }))
    .unwrap();
    assert_eq!(with_new_field.timer_id(), Some("new-style-id"));

    let with_legacy_field: Item = serde_json::from_value(json!({
        "style": "",
        "timerId": "pre-1.5.0-id"
    }))
    .unwrap();
    assert_eq!(with_legacy_field.timer_id(), Some("pre-1.5.0-id"));
}

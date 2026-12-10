//! Synthetic libraries only: never resolve or write real FreeShow user data.
use proworship_model::{ProjectsFile, Show};
use proworship_store::{
    list_shows, load_projects, load_settings, load_show, register_new_show, save_projects,
    save_settings, save_show, DataPaths, Settings,
};
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);
struct Library {
    root: PathBuf,
    paths: DataPaths,
}
impl Library {
    fn new() -> Self {
        let root = loop {
            let root = std::env::temp_dir().join(format!(
                "freeshow-safety-{}-{}",
                std::process::id(),
                NEXT_DIR.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&root) {
                Ok(()) => break root,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create scratch library: {error}"),
            }
        };
        Self {
            paths: DataPaths {
                config_dir: root.join("config"),
                data_dir: root.join("data"),
            },
            root,
        }
    }
    fn catalog(&self, bytes: &[u8]) {
        fs::create_dir_all(&self.paths.config_dir).unwrap();
        fs::write(self.paths.config_dir.join("shows.json"), bytes).unwrap();
    }
    fn catalog_bytes(&self) -> Vec<u8> {
        fs::read(self.paths.config_dir.join("shows.json")).unwrap()
    }
}
impl Drop for Library {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
fn show(name: &str) -> Show {
    serde_json::from_value(json!({
        "name": name, "category": "old-category", "origin": "hymnary", "locked": true,
        "settings": {"activeLayout": "default", "template": null},
        "timestamps": {"created": 123, "modified": 456, "used": null},
        "slides": {}, "layouts": {}, "futureShowField": {"retain": [1, 2, 3]}
    }))
    .unwrap()
}

#[test]
fn registration_roundtrip_preserves_show_and_catalog_unknown_fields() {
    let library = Library::new();
    let old = json!({"name": "Old", "category": null,
        "timestamps": {"created": 1, "futureTime": 999}, "futureCatalogField": ["x"]});
    library.catalog(&serde_json::to_vec(&json!({"old": old})).unwrap());
    let incoming = show("New");
    assert_eq!(
        register_new_show(&library.paths, "new", &incoming, Some("song")).unwrap(),
        "New"
    );
    let (id, stored) = load_show(&library.paths.shows_dir(), "New").unwrap();
    assert_eq!(id, "new");
    assert_eq!(stored.extra, incoming.extra);
    assert_eq!(stored.category.as_deref(), Some("song"));
    assert_eq!(incoming.category.as_deref(), Some("old-category"));
    let raw: Value = serde_json::from_slice(&library.catalog_bytes()).unwrap();
    assert_eq!(raw["old"], old);
    let index = list_shows(&library.paths).unwrap();
    assert_eq!(index["new"].timestamps.created, 123);
    assert_eq!(index["new"].locked, Some(true));
    assert_eq!(index["old"].timestamps.extra["futureTime"], 999);
    let tuple: Value =
        serde_json::from_slice(&fs::read(library.paths.shows_dir().join("New.show")).unwrap())
            .unwrap();
    assert_eq!(tuple.as_array().unwrap().len(), 2);
    assert_eq!(tuple[0], "new");
    assert_eq!(tuple[1]["name"], "New");
}

#[test]
fn duplicate_names_respect_catalog_reservations_and_orphan_files() {
    let library = Library::new();
    library.catalog(br#"{"catalog-only":{"name":"Song","timestamps":{"created":1}}}"#);
    save_show(
        &library.paths.shows_dir(),
        "orphan",
        "Song (2)",
        &show("Song (2)"),
    )
    .unwrap();
    let orphan = fs::read(library.paths.shows_dir().join("Song (2).show")).unwrap();
    assert_eq!(
        register_new_show(&library.paths, "new", &show("Song"), None).unwrap(),
        "Song (3)"
    );
    assert_eq!(
        fs::read(library.paths.shows_dir().join("Song (2).show")).unwrap(),
        orphan
    );
    assert_eq!(
        load_show(&library.paths.shows_dir(), "Song (3)")
            .unwrap()
            .1
            .name,
        "Song (3)"
    );
    assert_eq!(
        register_new_show(&library.paths, "another", &show("song"), None).unwrap(),
        "song (4)"
    );
}

#[test]
fn duplicate_ids_in_catalog_and_orphans_fail_without_changes() {
    let library = Library::new();
    register_new_show(&library.paths, "first", &show("One"), None).unwrap();
    let catalog = library.catalog_bytes();
    assert!(register_new_show(&library.paths, "first", &show("Two"), None).is_err());
    assert!(!library.paths.shows_dir().join("Two.show").exists());
    save_show(
        &library.paths.shows_dir(),
        "orphan",
        "Orphan",
        &show("Orphan"),
    )
    .unwrap();
    assert!(register_new_show(&library.paths, "orphan", &show("Other"), None).is_err());
    assert_eq!(library.catalog_bytes(), catalog);
    assert!(!library.paths.shows_dir().join("Other.show").exists());
}

#[test]
fn malformed_catalog_is_never_reset_and_unreadable_catalog_fails() {
    for bytes in [
        b"{truncated".as_slice(),
        b"null",
        b"[]",
        br#"{"bad":{"name":3}}"#,
    ] {
        let library = Library::new();
        library.catalog(bytes);
        assert!(register_new_show(&library.paths, "new", &show("New"), None).is_err());
        assert_eq!(library.catalog_bytes(), bytes);
        assert!(!library.paths.shows_dir().exists());
    }
    let library = Library::new();
    fs::create_dir_all(library.paths.config_dir.join("shows.json")).unwrap();
    assert!(register_new_show(&library.paths, "new", &show("New"), None).is_err());
    assert!(library.paths.config_dir.join("shows.json").is_dir());
    assert!(!library.paths.shows_dir().exists());
}

#[test]
fn safe_save_rejects_different_identity_and_corrupt_file_but_allows_edits() {
    let library = Library::new();
    let directory = library.paths.shows_dir();
    save_show(&directory, "one", "Same", &show("Same")).unwrap();
    let original = fs::read(directory.join("Same.show")).unwrap();
    assert!(save_show(&directory, "two", "Same", &show("Same")).is_err());
    assert_eq!(fs::read(directory.join("Same.show")).unwrap(), original);
    let mut edit = show("Same");
    edit.extra.insert("edited".into(), json!(true));
    save_show(&directory, "one", "Same", &edit).unwrap();
    assert_eq!(load_show(&directory, "Same").unwrap().1, edit);
    fs::write(directory.join("Same.show"), b"broken").unwrap();
    assert!(save_show(&directory, "one", "Same", &edit).is_err());
    assert_eq!(fs::read(directory.join("Same.show")).unwrap(), b"broken");
}

#[test]
fn invalid_names_and_conflicting_embedded_ids_are_rejected() {
    let library = Library::new();
    for name in [
        "",
        " ",
        ".",
        "..",
        "../escape",
        "a/b",
        "a\\b",
        "/absolute",
        "nul\0byte",
    ] {
        assert!(save_show(&library.paths.shows_dir(), "id", name, &show(name)).is_err());
        assert!(register_new_show(&library.paths, "id", &show(name), None).is_err());
        assert!(load_show(&library.paths.shows_dir(), name).is_err());
    }
    let mut conflicting = show("Valid");
    conflicting.id = Some("different".into());
    assert!(register_new_show(&library.paths, "id", &conflicting, None).is_err());
    assert!(save_show(&library.paths.shows_dir(), "id", "Valid", &conflicting).is_err());
    assert!(!library.paths.data_dir.exists());
}

#[test]
fn settings_and_projects_save_roundtrip_unknown_fields_without_staging_files() {
    let library = Library::new();
    let settings: Settings =
        serde_json::from_value(json!({"futureSetting": {"keep": true}})).unwrap();
    save_settings(&library.paths.config_dir, &settings).unwrap();
    let mut edit = settings.clone();
    edit.language = "fr".into();
    save_settings(&library.paths.config_dir, &edit).unwrap();
    assert_eq!(load_settings(&library.paths.config_dir).unwrap(), edit);
    let projects: ProjectsFile = serde_json::from_value(json!({"futureProjects": [1, 2]})).unwrap();
    save_projects(&library.paths.config_dir, &projects).unwrap();
    save_projects(&library.paths.config_dir, &projects).unwrap();
    assert_eq!(load_projects(&library.paths).unwrap(), projects);
    assert_eq!(fs::read_dir(&library.paths.config_dir).unwrap().count(), 2);
}

#[cfg(unix)]
#[test]
fn symlink_targets_are_not_overwritten_and_dangling_names_are_reserved() {
    use std::os::unix::fs::symlink;
    let library = Library::new();
    let outside = library.root.join("outside.show");
    fs::write(&outside, b"untouched").unwrap();
    fs::create_dir_all(library.paths.shows_dir()).unwrap();
    symlink(&outside, library.paths.shows_dir().join("Link.show")).unwrap();
    symlink(
        library.root.join("missing"),
        library.paths.shows_dir().join("Dangling.show"),
    )
    .unwrap();
    assert!(save_show(&library.paths.shows_dir(), "id", "Link", &show("Link")).is_err());
    assert_eq!(
        register_new_show(&library.paths, "id", &show("Dangling"), None).unwrap(),
        "Dangling (2)"
    );
    assert_eq!(fs::read(&outside).unwrap(), b"untouched");
    symlink(&outside, library.paths.config_dir.join("settings.json")).unwrap();
    let settings: Settings = serde_json::from_value(json!({})).unwrap();
    assert!(save_settings(&library.paths.config_dir, &settings).is_err());
    assert_eq!(fs::read(outside).unwrap(), b"untouched");
}

//! Read/write the shows.json trimmed index and individual full `.show` files, matching
//! FreeShow's split: `shows.json` holds lightweight metadata for every show (so the app
//! can list thousands of shows without loading their full slide content), while each
//! show's actual slides/layouts live in its own file under `Shows/`.

use crate::atomic::{regular_file_metadata, save_json, StagedFile};
use crate::paths::DataPaths;
use anyhow::Context;
use canticle_model::Show;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

// Serialize this process's show edits and registrations, including rollback.
static SHOW_WRITES: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrimmedTimestamps {
    pub created: i64,
    pub modified: Option<i64>,
    pub used: Option<i64>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrimmedShow {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    pub category: Option<String>,
    pub timestamps: TrimmedTimestamps,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quick_access: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub private: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

pub type TrimmedShows = HashMap<String, TrimmedShow>;

pub fn list_shows(paths: &DataPaths) -> anyhow::Result<TrimmedShows> {
    let raw = std::fs::read_to_string(paths.config_dir.join("shows.json"))?;
    Ok(serde_json::from_str(&raw)?)
}

/// Delete one catalog item and its full `.show` file after verifying its ID.
/// The ID check prevents a stale UI selection from deleting a replacement item.
pub fn delete_show(paths: &DataPaths, name: &str, expected_id: &str) -> anyhow::Result<()> {
    delete_shows(paths, &[(expected_id.to_owned(), name.to_owned())])
}

/// Delete several catalog items in one catalog transaction. If removing a file or saving
/// the catalog fails, previously removed files are restored and the catalog is left alone.
pub fn delete_shows(paths: &DataPaths, items: &[(String, String)]) -> anyhow::Result<()> {
    crate::refuse_if_library_writes_blocked()?;
    if items.is_empty() {
        return Ok(());
    }
    let _guard = SHOW_WRITES
        .lock()
        .map_err(|_| anyhow::anyhow!("show write lock poisoned"))?;
    let mut catalog = list_shows(paths)?;
    let mut prepared: Vec<(String, std::path::PathBuf, Vec<u8>)> = Vec::with_capacity(items.len());
    for (expected_id, name) in items {
        validate_name(name)?;
        catalog
            .values()
            .find(|listing| listing.name == *name)
            .with_context(|| format!("item {name:?} is not in the library"))?;
        anyhow::ensure!(
            listing_name_id(&catalog, name) == Some(expected_id.as_str()),
            "item changed before it could be deleted"
        );
        let path = paths.shows_dir().join(format!("{name}.show"));
        let bytes = std::fs::read(&path)
            .with_context(|| format!("could not read item file {}", path.display()))?;
        let (file_id, _) = load_show(&paths.shows_dir(), name)?;
        anyhow::ensure!(
            file_id == *expected_id,
            "item file identity changed before deletion"
        );
        prepared.push((expected_id.clone(), path, bytes));
    }
    let mut removed: Vec<(std::path::PathBuf, Vec<u8>)> = Vec::with_capacity(items.len());
    for (expected_id, path, bytes) in prepared {
        if let Err(error) = std::fs::remove_file(&path) {
            let rollback = restore_deleted_files(&removed);
            return Err(anyhow::anyhow!(
                "could not remove item file {}: {error}; rollback: {rollback}",
                path.display()
            ));
        }
        removed.push((path, bytes));
        catalog.remove(&expected_id);
    }
    if let Err(error) = save_json(&paths.config_dir.join("shows.json"), &catalog) {
        let rollback = restore_deleted_files(&removed);
        return Err(anyhow::anyhow!(
            "could not save the library after deleting items: {error}; rollback: {rollback}"
        ));
    }
    Ok(())
}

fn restore_deleted_files(removed: &[(std::path::PathBuf, Vec<u8>)]) -> String {
    let errors: Vec<String> = removed
        .iter()
        .filter_map(|(path, bytes)| {
            std::fs::write(path, bytes)
                .err()
                .map(|error| format!("{}: {error}", path.display()))
        })
        .collect();
    if errors.is_empty() {
        "completed".to_owned()
    } else {
        format!("failed ({})", errors.join("; "))
    }
}

fn listing_name_id<'a>(catalog: &'a TrimmedShows, name: &str) -> Option<&'a str> {
    catalog
        .iter()
        .find(|(_, listing)| listing.name == name)
        .map(|(id, _)| id.as_str())
}

/// Full show files are saved as `<name>.show` containing a top-level `[id, show]` tuple.
pub fn load_show(shows_dir: &Path, name: &str) -> anyhow::Result<(String, Show)> {
    validate_name(name)?;
    let path = shows_dir.join(format!("{name}.show"));
    let raw = std::fs::read_to_string(&path)?;
    serde_json::from_str(&raw)
        .with_context(|| format!("{} is not a valid [id, show] tuple", path.display()))
}

/// Writes back in the same `[id, show]` shape, so a round trip through this crate is
/// indistinguishable on disk from one through the real Electron app (modulo key order,
/// which FreeShow itself doesn't guarantee either since JS object key order isn't
/// semantically meaningful here).
/// Existing files must parse successfully and have the same tuple ID. Callers
/// must exclude external writers while checking identity and replacing the file.
pub fn save_show(shows_dir: &Path, id: &str, name: &str, show: &Show) -> anyhow::Result<()> {
    crate::refuse_if_library_writes_blocked()?;
    validate_name(name)?;
    validate_identity(id, show)?;
    let _guard = SHOW_WRITES
        .lock()
        .map_err(|_| anyhow::anyhow!("show write lock poisoned"))?;
    let path = shows_dir.join(format!("{name}.show"));
    let existing = regular_file_metadata(&path)?.is_some();
    if existing {
        let (old_id, _) = load_show(shows_dir, name)?;
        anyhow::ensure!(
            old_id == id,
            "refusing to overwrite show {old_id:?} with {id:?} at {}",
            path.display()
        );
    }
    let bytes = serde_json::to_vec(&(id, show))?;
    let staged = StagedFile::write(&path, &bytes)?;
    if existing {
        staged.replace(&path)?;
    } else {
        staged.publish_new(&path)?;
    }
    Ok(())
}

fn validate_identity(id: &str, show: &Show) -> anyhow::Result<()> {
    anyhow::ensure!(!id.trim().is_empty(), "show ID must not be empty");
    anyhow::ensure!(
        show.id.as_deref().is_none_or(|embedded| embedded == id),
        "embedded show ID differs from tuple ID"
    );
    Ok(())
}

fn validate_name(name: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        !name.trim().is_empty()
            && name != "."
            && name != ".."
            && !name
                .chars()
                .any(|c| c == '/' || c == '\\' || c.is_control()),
        "invalid show filename {name:?}"
    );
    #[cfg(windows)]
    {
        anyhow::ensure!(
            !name.contains([':', '<', '>', '"', '|', '?', '*']) && !name.ends_with(['.', ' ']),
            "invalid Windows show filename"
        );
        let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
        anyhow::ensure!(
            !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                && !(stem.len() == 4
                    && (stem.starts_with("COM") || stem.starts_with("LPT"))
                    && matches!(stem.as_bytes()[3], b'1'..=b'9')),
            "reserved Windows show filename"
        );
    }
    Ok(())
}

/// Create a new `[id, show]` file and add its trimmed metadata to `shows.json`.
/// Returns the filename stem (also stored as the show's name), using `Name (2)`
/// etc. for names already reserved by the catalog or filesystem. `category`
/// overrides the incoming show's category, including clearing it with `None`.
/// Only a missing catalog starts an empty library; malformed/unreadable catalogs
/// fail without changes. Existing catalog entries are retained as raw JSON.
///
/// File creation never clobbers an existing path. A catalog-save error rolls back
/// the new file if it is still ours and unchanged. A process crash between the two
/// publications can leave an orphan `.show` (or staging `.tmp`); recover by checking
/// its tuple ID against the catalog before registering/removing it. Directory entry
/// durability after power loss is not guaranteed. Calls within this process are
/// serialized; callers must exclude other processes/external writers during edits
/// and registration. This is not a cross-process or two-file transaction.
pub fn register_new_show(
    paths: &DataPaths,
    id: &str,
    show: &Show,
    category: Option<&str>,
) -> anyhow::Result<String> {
    register_with_catalog_writer(paths, id, show, category, |path, catalog| {
        save_json(path, catalog)
    })
}

fn register_with_catalog_writer(
    paths: &DataPaths,
    id: &str,
    show: &Show,
    category: Option<&str>,
    write_catalog: impl FnOnce(&Path, &serde_json::Value) -> anyhow::Result<()>,
) -> anyhow::Result<String> {
    crate::refuse_if_library_writes_blocked()?;
    validate_name(&show.name)?;
    validate_identity(id, show)?;
    let _guard = SHOW_WRITES
        .lock()
        .map_err(|_| anyhow::anyhow!("show write lock poisoned"))?;
    let catalog_path = paths.config_dir.join("shows.json");
    let mut catalog = if regular_file_metadata(&catalog_path)?.is_some() {
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(&catalog_path)?)
            .context("invalid shows.json; refusing to reset catalog")?
    } else {
        serde_json::json!({})
    };
    let index: TrimmedShows =
        serde_json::from_value(catalog.clone()).context("invalid shows.json catalog entries")?;
    anyhow::ensure!(
        !index.contains_key(id),
        "show ID {id:?} already exists in catalog"
    );
    let shows_dir = paths.shows_dir();
    let mut names: std::collections::HashSet<String> = index
        .values()
        .map(|entry| entry.name.to_lowercase())
        .collect();
    match std::fs::read_dir(&shows_dir) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry?;
                let path = entry.path();
                if !path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("show"))
                {
                    continue;
                }
                if let Some(name) = path.file_stem().and_then(|name| name.to_str()) {
                    names.insert(name.to_lowercase());
                }
                // Orphans from an interrupted registration still reserve their IDs.
                // Non-files reserve their names but cannot contain a show tuple.
                if !entry.file_type()?.is_file() {
                    continue;
                }
                let value: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)
                    .with_context(|| format!("cannot check show ID in {}", path.display()))?;
                anyhow::ensure!(
                    value.get(0).and_then(|id| id.as_str()) != Some(id),
                    "show ID {id:?} already exists in {}",
                    path.display()
                );
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let mut suffix = 1u64;
    loop {
        let name = if suffix == 1 {
            show.name.clone()
        } else {
            format!("{} ({suffix})", show.name)
        };
        suffix = suffix
            .checked_add(1)
            .context("show name suffix exhausted")?;
        if names.contains(&name.to_lowercase()) {
            continue;
        }
        let path = shows_dir.join(format!("{name}.show"));
        // Includes dangling symlinks, which must reserve a name without following it.
        match std::fs::symlink_metadata(&path) {
            Ok(_) => continue,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let mut stored = show.clone();
        stored.name = name.clone();
        stored.category = category.map(str::to_owned);
        let trimmed = TrimmedShow {
            name: name.clone(),
            origin: stored.origin.clone(),
            category: stored.category.clone(),
            timestamps: TrimmedTimestamps {
                created: stored.timestamps.created,
                modified: stored.timestamps.modified,
                used: stored.timestamps.used,
                extra: Default::default(),
            },
            quick_access: stored.quick_access.clone(),
            private: stored.private,
            locked: stored.locked,
            extra: Default::default(),
        };
        catalog
            .as_object_mut()
            .context("shows.json must be an object")?
            .insert(id.to_owned(), serde_json::to_value(trimmed)?);
        // Serialize both artifacts before publishing either one.
        let bytes = serde_json::to_vec(&(id, &stored))?;
        serde_json::to_vec(&catalog)?;
        let staged = StagedFile::write(&path, &bytes)?;
        match staged.publish_new(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
        if let Err(error) = write_catalog(&catalog_path, &catalog) {
            if let Err(rollback) = staged.rollback(&path, &bytes) {
                return Err(error.context(format!(
                    "catalog save failed; rollback failed: {rollback:#}; inspect {}",
                    path.display()
                )));
            }
            return Err(error.context("catalog save failed; newly created show rolled back"));
        }
        return Ok(name);
    }
}

/// What [`add_new_shows`] did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct AddedShows {
    pub added: usize,
    /// Already in the library: same ID in the catalog, or a show of the same name.
    pub skipped: usize,
}

fn trimmed(show: &Show) -> TrimmedShow {
    TrimmedShow {
        name: show.name.clone(),
        origin: show.origin.clone(),
        category: show.category.clone(),
        timestamps: TrimmedTimestamps {
            created: show.timestamps.created,
            modified: show.timestamps.modified,
            used: show.timestamps.used,
            extra: Default::default(),
        },
        quick_access: show.quick_access.clone(),
        private: show.private,
        locked: show.locked,
        extra: Default::default(),
    }
}

/// Add many `(id, show)` pairs at once, keeping each show's own name and category, and
/// skipping any whose ID is already in the catalog or whose name (case-insensitive) is
/// already taken. One folder scan and one catalog write, so thousands of songs are fast;
/// running it again adds nothing. If the catalog can't be saved, the files it created
/// are rolled back.
pub fn add_new_shows(paths: &DataPaths, shows: &[(String, Show)]) -> anyhow::Result<AddedShows> {
    crate::refuse_if_library_writes_blocked()?;
    let _guard = SHOW_WRITES
        .lock()
        .map_err(|_| anyhow::anyhow!("show write lock poisoned"))?;
    let catalog_path = paths.config_dir.join("shows.json");
    let mut catalog = if regular_file_metadata(&catalog_path)?.is_some() {
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(&catalog_path)?)
            .context("invalid shows.json; refusing to reset catalog")?
    } else {
        serde_json::json!({})
    };
    let index: TrimmedShows =
        serde_json::from_value(catalog.clone()).context("invalid shows.json catalog entries")?;
    let shows_dir = paths.shows_dir();
    std::fs::create_dir_all(&shows_dir)?;
    let mut names: std::collections::HashSet<String> = index
        .values()
        .map(|entry| entry.name.to_lowercase())
        .collect();
    for entry in std::fs::read_dir(&shows_dir)? {
        let path = entry?.path();
        if let Some(name) = path.file_stem().and_then(|name| name.to_str()) {
            names.insert(name.to_lowercase());
        }
    }
    let mut result = AddedShows::default();
    let mut created = Vec::new();
    let object = catalog
        .as_object_mut()
        .context("shows.json must be an object")?;
    for (id, show) in shows {
        if validate_name(&show.name).is_err()
            || validate_identity(id, show).is_err()
            || index.contains_key(id)
            || object.contains_key(id)
            || !names.insert(show.name.to_lowercase())
        {
            result.skipped += 1;
            continue;
        }
        let path = shows_dir.join(format!("{}.show", show.name));
        let bytes = serde_json::to_vec(&(id, show))?;
        let staged = StagedFile::write(&path, &bytes)?;
        match staged.publish_new(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                result.skipped += 1;
                continue;
            }
            Err(error) => return Err(error.into()),
        }
        object.insert(id.clone(), serde_json::to_value(trimmed(show))?);
        created.push((staged, path, bytes));
        result.added += 1;
    }
    if result.added > 0 {
        if let Err(error) = save_json(&catalog_path, &catalog) {
            for (staged, path, bytes) in &created {
                let _ = staged.rollback(path, bytes);
            }
            return Err(error.context("catalog save failed; added shows rolled back"));
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_failure_rolls_back_only_unchanged_created_show() {
        let root = std::env::temp_dir().join(format!(
            "freeshow-registration-rollback-{}",
            std::process::id()
        ));
        let paths = DataPaths {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
        };
        std::fs::create_dir_all(&paths.config_dir).unwrap();
        std::fs::write(paths.config_dir.join("shows.json"), b"{}\n").unwrap();
        let show: Show = serde_json::from_value(serde_json::json!({
            "name": "New", "settings": {"activeLayout": "default", "template": null},
            "timestamps": {"created": 1}, "slides": {}, "layouts": {}
        }))
        .unwrap();
        let error = register_with_catalog_writer(&paths, "new", &show, None, |_, _| {
            assert!(paths.shows_dir().join("New.show").is_file());
            anyhow::bail!("injected catalog write failure")
        })
        .unwrap_err();
        assert!(error.to_string().contains("rolled back"));
        assert_eq!(
            std::fs::read(paths.config_dir.join("shows.json")).unwrap(),
            b"{}\n"
        );
        assert_eq!(std::fs::read_dir(paths.shows_dir()).unwrap().count(), 0);
        let error = register_with_catalog_writer(&paths, "new", &show, None, |_, _| {
            // A concurrent external edit must survive our failed registration.
            std::fs::write(paths.shows_dir().join("New.show"), b"external edit")?;
            anyhow::bail!("injected catalog write failure")
        })
        .unwrap_err();
        assert!(error.to_string().contains("rollback failed"));
        assert_eq!(
            std::fs::read(paths.shows_dir().join("New.show")).unwrap(),
            b"external edit"
        );
        assert_eq!(
            std::fs::read(paths.config_dir.join("shows.json")).unwrap(),
            b"{}\n"
        );
        assert_eq!(std::fs::read_dir(paths.shows_dir()).unwrap().count(), 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn add_new_shows_skips_existing_ids_and_names() {
        let root = std::env::temp_dir().join(format!("freeshow-add-shows-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = DataPaths {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
        };
        std::fs::create_dir_all(&paths.config_dir).unwrap();
        let show = |name: &str| -> Show {
            serde_json::from_value(serde_json::json!({
                "name": name, "category": "Hymns", "settings": {"activeLayout": "default", "template": null},
                "timestamps": {"created": 1}, "slides": {}, "layouts": {}
            }))
            .unwrap()
        };
        let batch = vec![
            ("a".to_owned(), show("Amazing Grace")),
            ("b".to_owned(), show("Holy, Holy, Holy")),
            ("c".to_owned(), show("amazing grace")),
        ];
        assert_eq!(
            add_new_shows(&paths, &batch).unwrap(),
            AddedShows {
                added: 2,
                skipped: 1
            }
        );
        let listed = list_shows(&paths).unwrap();
        assert_eq!(listed["a"].category.as_deref(), Some("Hymns"));
        assert!(paths.shows_dir().join("Holy, Holy, Holy.show").is_file());
        // Running again adds nothing.
        assert_eq!(
            add_new_shows(&paths, &batch).unwrap(),
            AddedShows {
                added: 0,
                skipped: 3
            }
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn delete_show_removes_catalog_entry_and_file_only_for_matching_id() {
        let root = std::env::temp_dir().join(format!(
            "freeshow-delete-show-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let paths = DataPaths {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
        };
        std::fs::create_dir_all(&paths.config_dir).unwrap();
        std::fs::write(paths.config_dir.join("shows.json"), b"{}\n").unwrap();
        let show: Show = serde_json::from_value(serde_json::json!({
            "name": "Delete Me", "id": "delete-id",
            "settings": {"activeLayout": "default", "template": null},
            "timestamps": {"created": 1}, "slides": {}, "layouts": {}
        }))
        .unwrap();
        register_new_show(&paths, "delete-id", &show, Some("Hymns")).unwrap();
        assert!(delete_show(&paths, "Delete Me", "wrong-id").is_err());
        assert!(paths.shows_dir().join("Delete Me.show").is_file());
        let second: Show = serde_json::from_value(serde_json::json!({
            "name": "Also Delete", "id": "second-id",
            "settings": {"activeLayout": "default", "template": null},
            "timestamps": {"created": 1}, "slides": {}, "layouts": {}
        }))
        .unwrap();
        register_new_show(&paths, "second-id", &second, Some("Hymns")).unwrap();
        let catalog_before = std::fs::read(paths.config_dir.join("shows.json")).unwrap();
        std::fs::write(paths.shows_dir().join("Also Delete.show"), b"broken").unwrap();
        assert!(delete_shows(
            &paths,
            &[
                ("delete-id".to_owned(), "Delete Me".to_owned()),
                ("second-id".to_owned(), "Also Delete".to_owned()),
            ]
        )
        .is_err());
        assert!(paths.shows_dir().join("Delete Me.show").is_file());
        assert_eq!(
            std::fs::read(paths.config_dir.join("shows.json")).unwrap(),
            catalog_before
        );
        delete_show(&paths, "Delete Me", "delete-id").unwrap();
        assert!(!paths.shows_dir().join("Delete Me.show").exists());
        assert_eq!(list_shows(&paths).unwrap().len(), 1);
        std::fs::remove_dir_all(root).unwrap();
    }
}

//! Forward compatibility for files this app rewrites: keys this build doesn't know about
//! (written by a newer version, or by hand) are carried over into the next save instead
//! of being dropped, so moving between app versions never loses settings.
//!
//! A key counts as unknown when it is in the file on disk but disappears when the file is
//! read into `T` and written back out. Only those keys are carried over, so a known field
//! the user cleared (an `Option` that is now skipped, a map entry they removed) stays
//! cleared. Nested objects are merged the same way, and so are arrays whose elements all
//! have a string `"id"` (matched by id, since order and length can change). When the file
//! on disk doesn't parse as `T`, nothing is carried over: there is no way to tell which
//! keys are unknown, and [`crate::load_with_backup`] has already moved such a file aside.

use serde::{de::DeserializeOwned, Serialize};
use serde_json::{Map, Value};
use std::path::Path;

/// `value` as JSON, plus any keys in the file at `path` that `T` doesn't model.
pub fn with_unknown_keys<T: Serialize + DeserializeOwned>(
    path: &Path,
    value: &T,
) -> anyhow::Result<Value> {
    let mut next = serde_json::to_value(value)?;
    let Some(on_disk) = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
    else {
        return Ok(next);
    };
    let Some(known) = serde_json::from_value::<T>(on_disk.clone())
        .ok()
        .and_then(|old| serde_json::to_value(&old).ok())
    else {
        return Ok(next);
    };
    carry_unknown(&on_disk, &known, &mut next);
    Ok(next)
}

/// Copies into `next` what is in `on_disk` but not in `known` (`on_disk` read and
/// re-serialized by this build).
fn carry_unknown(on_disk: &Value, known: &Value, next: &mut Value) {
    match (on_disk, known, next) {
        (Value::Object(on_disk), Value::Object(known), Value::Object(next)) => {
            for (key, value) in on_disk {
                match (known.get(key), next.get_mut(key)) {
                    (None, None) => {
                        next.insert(key.clone(), value.clone());
                    }
                    (Some(known), Some(next)) => carry_unknown(value, known, next),
                    _ => {}
                }
            }
        }
        (Value::Array(on_disk), Value::Array(known), Value::Array(next)) => {
            let (Some(on_disk), Some(known)) = (by_id(on_disk), by_id(known)) else {
                return;
            };
            for element in next.iter_mut() {
                let Some(id) = id_of(element).map(str::to_owned) else {
                    continue;
                };
                if let (Some(old), Some(known)) = (on_disk.get(&id), known.get(&id)) {
                    carry_unknown(old, known, element);
                }
            }
        }
        _ => {}
    }
}

fn id_of(value: &Value) -> Option<&str> {
    value.get("id")?.as_str()
}

/// Elements by their `"id"`, when every element has a distinct string id.
fn by_id(elements: &[Value]) -> Option<Map<String, Value>> {
    let mut map = Map::new();
    for element in elements {
        if map
            .insert(id_of(element)?.to_owned(), element.clone())
            .is_some()
        {
            return None;
        }
    }
    Some(map)
}

/// [`crate::save_with_backup`] of `value` as pretty JSON, keeping unknown keys from the
/// file it replaces.
pub fn save_prefs<T: Serialize + DeserializeOwned>(path: &Path, value: &T) -> anyhow::Result<()> {
    let merged = with_unknown_keys(path, value)?;
    crate::atomic::save_with_backup(path, &serde_json::to_vec_pretty(&merged)?)
}

/// [`crate::save_json`] of `value`, keeping unknown keys from the file it replaces.
pub fn save_json_keeping_unknown<T: Serialize + DeserializeOwned>(
    path: &Path,
    value: &T,
) -> anyhow::Result<()> {
    crate::atomic::save_json(path, &with_unknown_keys(path, value)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use serde_json::json;

    #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    struct Prefs {
        name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        color: Option<String>,
        outputs: std::collections::BTreeMap<String, Output>,
        layouts: Vec<Layout>,
    }

    #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    struct Output {
        width: u32,
    }

    #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    struct Layout {
        id: String,
        name: String,
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("canticle-forward-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn unknown_keys_survive_a_save_at_every_level() {
        let dir = temp("levels");
        let path = dir.join("prefs.json");
        std::fs::write(
            &path,
            json!({
                "name": "Old",
                "color": "red",
                "fromTheFuture": {"x": 1},
                "outputs": {"main": {"width": 1920, "hdr": true}, "gone": {"width": 1}},
                "layouts": [{"id": "a", "name": "A", "grid": 3}, {"id": "b", "name": "B"}],
            })
            .to_string(),
        )
        .unwrap();
        let (loaded, _) = crate::load_with_backup::<Prefs>(&path);
        let mut prefs = loaded.unwrap();
        prefs.name = "New".into();
        prefs.color = None;
        prefs.outputs.remove("gone");
        prefs.layouts.reverse();
        save_prefs(&path, &prefs).unwrap();

        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            saved,
            json!({
                "name": "New",
                "fromTheFuture": {"x": 1},
                "outputs": {"main": {"width": 1920, "hdr": true}},
                "layouts": [{"id": "b", "name": "B"}, {"id": "a", "name": "A", "grid": 3}],
            }),
            "unknown keys kept; cleared and removed known values stay gone"
        );
    }

    #[test]
    fn nothing_is_carried_from_a_file_that_does_not_parse() {
        let dir = temp("unparsed");
        let path = dir.join("prefs.json");
        std::fs::write(&path, r#"{"name": 7, "extra": true}"#).unwrap();
        save_prefs(&path, &Prefs::default()).unwrap();
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(saved.get("extra").is_none());
    }
}

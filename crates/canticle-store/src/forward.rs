//! Forward compatibility for files this app rewrites: keys this build doesn't know about
//! (written by a newer version, or by hand) are carried over into the next save instead
//! of being dropped, so moving between app versions never loses settings.
//!
//! A key counts as unknown when it is in the file on disk but disappears when the file is
//! read into `T` and written back out. Only those keys are carried over, so a known field
//! the user cleared (an `Option` that is now skipped, a map entry they removed) stays
//! cleared. Nested objects are merged the same way, and so are arrays whose elements all
//! have a string `"id"` (matched by id, since order and length can change); in other arrays
//! an element unchanged at the same index keeps its unknown keys (once the array's length
//! has changed, only if no other element is identical to it). When the file
//! on disk doesn't parse as `T`, nothing is carried over: there is no way to tell which
//! keys are unknown, and [`crate::load_with_backup`] has already moved such a file aside.

use serde::{de::DeserializeOwned, Serialize};
use serde_json::{Map, Value};
use std::path::Path;

/// `value` as JSON, plus any keys in the file at `path` that `T` doesn't model.
///
/// A carried key is kept only if `T` still reads the merged result as `value`. That drops
/// a key `T` reads under another name: a field renamed with `#[serde(alias = "old")]` leaves
/// `"old"` on disk, and saving it next to the new name would make the next load fail with
/// a `duplicate field` error (or bring back a value the user has since cleared).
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
    let Some(known) = round_trip::<T>(&on_disk) else {
        return Ok(next);
    };
    let Some(expected) = round_trip::<T>(&next) else {
        return Ok(next);
    };
    let mut carries = Vec::new();
    carry_unknown(&on_disk, &known, &next, &mut Vec::new(), &mut carries);
    keep_safe_carries::<T>(&mut next, &carries, &expected);
    Ok(next)
}

/// Applies to `next` the `carries` that leave it reading as `expected`.
///
/// All of them are tried at once with a single round trip, which is what almost every save
/// needs. Only when that fails is the set split in half and each half tried the same way,
/// so a few rejected keys (an alias, say) cost O(rejected × log n) round trips rather than
/// one round trip of the whole document per carried key.
fn keep_safe_carries<T: Serialize + DeserializeOwned>(
    next: &mut Value,
    carries: &[Carry],
    expected: &Value,
) {
    if carries.is_empty() {
        return;
    }
    let mut candidate = next.clone();
    for carry in carries {
        carry.apply(&mut candidate);
    }
    if round_trip::<T>(&candidate).as_ref() == Some(expected) {
        *next = candidate;
        return;
    }
    if carries.len() == 1 {
        return;
    }
    let (left, right) = carries.split_at(carries.len() / 2);
    keep_safe_carries::<T>(next, left, expected);
    keep_safe_carries::<T>(next, right, expected);
}

#[cfg(test)]
thread_local! {
    /// How many times [`round_trip`] ran on this thread, for tests that bound save cost.
    static ROUND_TRIPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `value` read as `T` and written back out.
fn round_trip<T: Serialize + DeserializeOwned>(value: &Value) -> Option<Value> {
    #[cfg(test)]
    ROUND_TRIPS.with(|count| count.set(count.get() + 1));
    serde_json::from_value::<T>(value.clone())
        .ok()
        .and_then(|read| serde_json::to_value(&read).ok())
}

/// One step down into a JSON value.
#[derive(Clone)]
enum Step {
    Key(String),
    /// The array element with this `"id"`.
    Id(String),
    /// The array element at this index.
    Index(usize),
}

/// An unknown key to put back: `key: value` in the object found by following `at`.
struct Carry {
    at: Vec<Step>,
    key: String,
    value: Value,
}

impl Carry {
    fn apply(&self, root: &mut Value) {
        let mut target = root;
        for step in &self.at {
            let found = match (step, target) {
                (Step::Key(key), Value::Object(map)) => map.get_mut(key),
                (Step::Id(id), Value::Array(elements)) => elements
                    .iter_mut()
                    .find(|element| id_of(element) == Some(id.as_str())),
                (Step::Index(index), Value::Array(elements)) => elements.get_mut(*index),
                _ => None,
            };
            let Some(found) = found else { return };
            target = found;
        }
        if let Value::Object(map) = target {
            map.insert(self.key.clone(), self.value.clone());
        }
    }
}

/// Lists what is in `on_disk` but not in `known` (`on_disk` read and re-serialized by this
/// build), where `next` has a place for it.
fn carry_unknown(
    on_disk: &Value,
    known: &Value,
    next: &Value,
    at: &mut Vec<Step>,
    out: &mut Vec<Carry>,
) {
    match (on_disk, known, next) {
        (Value::Object(on_disk), Value::Object(known), Value::Object(next)) => {
            for (key, value) in on_disk {
                match (known.get(key), next.get(key)) {
                    (None, None) => out.push(Carry {
                        at: at.clone(),
                        key: key.clone(),
                        value: value.clone(),
                    }),
                    (Some(known), Some(next)) => {
                        at.push(Step::Key(key.clone()));
                        carry_unknown(value, known, next, at, out);
                        at.pop();
                    }
                    _ => {}
                }
            }
        }
        (Value::Array(on_disk_list), Value::Array(known_list), Value::Array(next_list)) => {
            if let (Some(on_disk), Some(known)) = (by_id(on_disk_list), by_id(known_list)) {
                for element in next_list {
                    let Some(id) = id_of(element) else { continue };
                    if let (Some(old), Some(known)) = (on_disk.get(id), known.get(id)) {
                        at.push(Step::Id(id.to_owned()));
                        carry_unknown(old, known, element, at, out);
                        at.pop();
                    }
                }
            } else if on_disk_list.len() == known_list.len() {
                // Without ids, only an element that is unchanged at the same place is
                // known to be the same one (an append-only log, say). When the length
                // changed, an element that has a twin may have been shifted into its twin's
                // place (`[A, A]` with the first deleted), so only unique ones are matched.
                let resized = known_list.len() != next_list.len();
                let counts = if resized {
                    counts(known_list)
                } else {
                    Default::default()
                };
                for (index, ((old, known), element)) in on_disk_list
                    .iter()
                    .zip(known_list)
                    .zip(next_list)
                    .enumerate()
                {
                    let unique = !resized || counts.get(&known.to_string()) == Some(&1);
                    if known == element && unique {
                        at.push(Step::Index(index));
                        carry_unknown(old, known, element, at, out);
                        at.pop();
                    }
                }
            }
        }
        _ => {}
    }
}

/// How many times each element occurs, keyed by its JSON text.
fn counts(elements: &[Value]) -> std::collections::HashMap<String, usize> {
    let mut counts = std::collections::HashMap::new();
    for element in elements {
        *counts.entry(element.to_string()).or_insert(0) += 1;
    }
    counts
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

    #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    struct Renamed {
        #[serde(alias = "colour")]
        color: String,
        #[serde(alias = "oldNote", skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    }

    #[test]
    fn a_key_renamed_with_an_alias_is_not_carried() {
        let dir = temp("alias");
        let path = dir.join("prefs.json");
        std::fs::write(&path, r#"{"colour": "red", "oldNote": "hi", "future": 1}"#).unwrap();
        let (loaded, _) = crate::load_with_backup::<Renamed>(&path);
        let mut prefs = loaded.unwrap();
        assert_eq!(prefs.color, "red");
        prefs.color = "blue".into();
        prefs.note = None;
        save_prefs(&path, &prefs).unwrap();

        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved, json!({"color": "blue", "future": 1}));
        let (reloaded, _) = crate::load_with_backup::<Renamed>(&path);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            reloaded.unwrap(),
            Renamed {
                color: "blue".into(),
                note: None,
            },
            "the next load neither fails on a duplicate field nor revives the cleared note"
        );
    }

    #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    struct Entry {
        title: String,
    }

    #[test]
    fn unchanged_elements_of_an_array_without_ids_keep_unknown_keys() {
        let dir = temp("log");
        let path = dir.join("log.json");
        std::fs::write(
            &path,
            r#"[{"title": "A", "extra": 1}, {"title": "B", "extra": 2}]"#,
        )
        .unwrap();
        let (loaded, _) = crate::load_with_backup::<Vec<Entry>>(&path);
        let mut log = loaded.unwrap();
        log[1].title = "B2".into();
        log.push(Entry { title: "C".into() });
        save_json_keeping_unknown(&path, &log).unwrap();
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            saved,
            json!([{"title": "A", "extra": 1}, {"title": "B2"}, {"title": "C"}])
        );
    }

    #[test]
    fn a_duplicate_shifted_into_place_does_not_take_its_twins_keys() {
        let dir = temp("twins");
        let path = dir.join("log.json");
        std::fs::write(
            &path,
            r#"[{"title": "A", "x": 1}, {"title": "A", "x": 2}, {"title": "B", "y": 3}]"#,
        )
        .unwrap();
        let (loaded, _) = crate::load_with_backup::<Vec<Entry>>(&path);
        let mut log = loaded.unwrap();
        log.remove(0);
        save_json_keeping_unknown(&path, &log).unwrap();
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            saved,
            json!([{"title": "A"}, {"title": "B"}]),
            "the remaining A must not inherit the deleted A's x:1"
        );
    }

    #[test]
    fn a_large_log_is_saved_with_a_constant_number_of_round_trips() {
        let dir = temp("large");
        let path = dir.join("usage.json");
        let entries: Vec<Value> = (0..5_000)
            .map(|i| json!({"title": format!("Song {i}"), "future": i}))
            .collect();
        std::fs::write(&path, Value::Array(entries).to_string()).unwrap();
        let (loaded, _) = crate::load_with_backup::<Vec<Entry>>(&path);
        let mut log = loaded.unwrap();
        log.push(Entry {
            title: "New".into(),
        });

        ROUND_TRIPS.with(|count| count.set(0));
        save_json_keeping_unknown(&path, &log).unwrap();
        let round_trips = ROUND_TRIPS.with(|count| count.get());

        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let saved = saved.as_array().unwrap();
        assert_eq!(saved.len(), 5_001);
        assert_eq!(saved[4_999], json!({"title": "Song 4999", "future": 4999}));
        assert_eq!(saved[5_000], json!({"title": "New"}));
        assert!(
            round_trips <= 3,
            "{round_trips} round trips for 5,000 carried keys; expected O(1)"
        );
    }

    #[test]
    fn a_rejected_key_among_many_costs_a_logarithmic_number_of_round_trips() {
        let dir = temp("one-bad");
        let path = dir.join("prefs.json");
        let mut file = serde_json::Map::new();
        file.insert("colour".into(), json!("red"));
        for i in 0..1_000 {
            file.insert(format!("future{i}"), json!(i));
        }
        std::fs::write(&path, Value::Object(file).to_string()).unwrap();
        let (loaded, _) = crate::load_with_backup::<Renamed>(&path);
        let mut prefs = loaded.unwrap();
        prefs.color = "blue".into();

        ROUND_TRIPS.with(|count| count.set(0));
        save_prefs(&path, &prefs).unwrap();
        let round_trips = ROUND_TRIPS.with(|count| count.get());

        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(saved.get("colour").is_none());
        assert_eq!(saved["color"], "blue");
        assert_eq!(saved.as_object().unwrap().len(), 1_001);
        assert!(
            round_trips <= 2 + 2 * 11,
            "{round_trips} round trips; expected O(log n)"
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

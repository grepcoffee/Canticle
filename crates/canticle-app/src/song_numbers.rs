//! Hymnal numbers: a song's number (and optional book) lives in its file's
//! `meta.number` / `meta.songBook`; `proworship-song-numbers.json` indexes them by show id
//! so the library can list, search and jump to numbers without opening every song.

use std::collections::{BTreeMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Mutex};

use canticle_model::ShowMeta;
use canticle_store::DataPaths;
use eframe::egui;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::CanticleApp;

const FILE: &str = "proworship-song-numbers.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SongNumber {
    pub number: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub book: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl SongNumber {
    fn new(number: &str, book: Option<&str>) -> Option<Self> {
        let number = number.trim().trim_start_matches('#').trim();
        (!number.is_empty()).then(|| Self {
            number: number.to_owned(),
            book: book
                .map(str::trim)
                .filter(|book| !book.is_empty())
                .map(str::to_owned),
            extra: Map::new(),
        })
    }

    fn from_meta(meta: &ShowMeta) -> Option<Self> {
        Self::new(meta.number.as_deref()?, meta.song_book.as_deref())
    }

    fn same(&self, other: &Self) -> bool {
        self.number == other.number && self.book == other.book
    }
}

/// What `proworship-song-numbers.json` holds.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Index {
    pub songs: BTreeMap<String, SongNumber>,
    /// Show id → the catalog time its file was last read at, so a song that was added
    /// or changed since (an import, a sync) is read again.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub scanned: BTreeMap<String, i64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A typed number lookup: `123`, `#45a`, or `Hymns 123`.
#[derive(Debug, PartialEq)]
struct NumberQuery {
    book: Option<String>,
    number: String,
}

fn parse_query(query: &str) -> Option<NumberQuery> {
    let query = query.trim();
    let (book, number) = match query.rsplit_once(char::is_whitespace) {
        Some((book, number)) => (Some(book.trim()), number),
        None => (None, query),
    };
    let number = number.trim_start_matches('#');
    let starts_with_digit = number.chars().next().is_some_and(|c| c.is_ascii_digit());
    (starts_with_digit && number.chars().all(char::is_alphanumeric)).then(|| NumberQuery {
        book: book.filter(|b| !b.is_empty()).map(str::to_lowercase),
        number: number.to_lowercase(),
    })
}

impl Index {
    fn book_matches(entry: &SongNumber, book: Option<&str>) -> bool {
        book.is_none_or(|book| {
            entry
                .book
                .as_deref()
                .is_some_and(|b| b.to_lowercase().starts_with(book))
        })
    }

    /// Songs numbered exactly as typed (case-insensitive), by book then show id.
    pub fn lookup(&self, query: &str) -> Vec<String> {
        let Some(query) = parse_query(query) else {
            return Vec::new();
        };
        let mut found: Vec<_> = self
            .songs
            .iter()
            .filter(|(_, entry)| {
                entry.number.to_lowercase() == query.number
                    && Self::book_matches(entry, query.book.as_deref())
            })
            .collect();
        found.sort_by(|a, b| (&a.1.book, a.0).cmp(&(&b.1.book, b.0)));
        found.into_iter().map(|(id, _)| id.clone()).collect()
    }

    /// Songs whose number starts with what's typed, for the library filter.
    pub fn starting_with(&self, query: &str) -> Vec<String> {
        let Some(query) = parse_query(query) else {
            return Vec::new();
        };
        self.songs
            .iter()
            .filter(|(_, entry)| {
                entry.number.to_lowercase().starts_with(&query.number)
                    && Self::book_matches(entry, query.book.as_deref())
            })
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Brings the index in line with a song's file. Returns whether it changed.
    pub fn observe(&mut self, id: &str, meta: &ShowMeta) -> bool {
        match (SongNumber::from_meta(meta), self.songs.get_mut(id)) {
            (Some(new), Some(old)) if old.same(&new) => false,
            (Some(new), Some(old)) => {
                old.number = new.number;
                old.book = new.book;
                true
            }
            (Some(new), None) => {
                self.songs.insert(id.to_owned(), new);
                true
            }
            (None, Some(_)) => {
                self.songs.remove(id);
                true
            }
            (None, None) => false,
        }
    }

    /// Drops songs that are no longer in the library.
    pub fn retain_shows<'a>(&mut self, ids: impl IntoIterator<Item = &'a str>) -> bool {
        let keep: HashSet<&str> = ids.into_iter().collect();
        let before = (self.songs.len(), self.scanned.len());
        self.songs.retain(|id, _| keep.contains(id.as_str()));
        self.scanned.retain(|id, _| keep.contains(id.as_str()));
        (self.songs.len(), self.scanned.len()) != before
    }

    /// Songs whose file hasn't been read since the catalog last changed it.
    fn stale<'a>(&self, listed: impl IntoIterator<Item = Listed<'a>>) -> Vec<ToRead> {
        listed
            .into_iter()
            .filter(|song| self.scanned.get(song.id) != Some(&song.stamp))
            .map(|song| ToRead {
                id: song.id.to_owned(),
                name: song.name.to_owned(),
                stamp: song.stamp,
            })
            .collect()
    }

    /// Merges what a scan read. Songs in `touched` were observed or saved while it ran,
    /// so their newer number wins. Returns whether anything changed.
    fn merge(&mut self, read: Vec<Read>, touched: &HashSet<String>) -> bool {
        let mut changed = false;
        for Read { id, stamp, number } in read {
            if !touched.contains(&id) {
                changed |= match (number, self.songs.get(&id)) {
                    (Some(new), Some(old)) if old.same(&new) => false,
                    (Some(new), _) => {
                        self.songs.insert(id.clone(), new);
                        true
                    }
                    (None, old) => {
                        let had = old.is_some();
                        self.songs.remove(&id);
                        had
                    }
                };
            }
            changed |= self.scanned.insert(id, stamp) != Some(stamp);
        }
        changed
    }
}

/// A library entry, as the scan needs it.
pub(super) struct Listed<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub stamp: i64,
}

struct ToRead {
    id: String,
    name: String,
    stamp: i64,
}

/// One song file's number, as a scan found it.
struct Read {
    id: String,
    stamp: i64,
    number: Option<SongNumber>,
}

/// Reads the given song files' numbers. A file that can't be read is left out, so it is
/// tried again next time.
fn scan(shows_dir: &Path, songs: Vec<ToRead>) -> Vec<Read> {
    songs
        .into_iter()
        .filter_map(|song| {
            let (file_id, show) = canticle_store::load_show(shows_dir, &song.name).ok()?;
            (file_id == song.id).then(|| Read {
                number: SongNumber::from_meta(&show.meta),
                id: song.id,
                stamp: song.stamp,
            })
        })
        .collect()
}

/// Songs imported since the last frame, from any thread.
static IMPORTED: Mutex<Vec<(String, ShowMeta)>> = Mutex::new(Vec::new());

/// Records an imported song's number so it is searchable right away.
pub(super) fn imported(id: &str, meta: &ShowMeta) {
    if meta.number.is_some() {
        if let Ok(mut imported) = IMPORTED.lock() {
            imported.push((id.to_owned(), meta.clone()));
        }
    }
}

fn take_imported() -> Vec<(String, ShowMeta)> {
    IMPORTED
        .lock()
        .map(|mut imported| std::mem::take(&mut *imported))
        .unwrap_or_default()
}

fn fingerprint<'a>(listed: impl IntoIterator<Item = Listed<'a>>) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for song in listed {
        (song.id, song.name, song.stamp).hash(&mut hasher);
    }
    hasher.finish()
}

/// An edit or sync queued from the UI, applied by [`CanticleApp::song_numbers_tick`].
#[derive(Clone)]
enum Request {
    Save {
        id: String,
        name: String,
        number: String,
        book: String,
    },
    Observe {
        id: String,
        meta: Box<ShowMeta>,
    },
}

fn requests_id() -> egui::Id {
    egui::Id::unique("song_numbers_requests")
}

fn push_request(ctx: &egui::Context, request: Request) {
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<Vec<Request>>(requests_id())
            .push(request)
    });
}

#[derive(Default)]
pub(super) struct SongNumbers {
    pub index: Index,
    path: Option<PathBuf>,
    shows_dir: Option<PathBuf>,
    scan: Option<mpsc::Receiver<Vec<Read>>>,
    /// Songs observed or saved while a scan runs.
    touched: HashSet<String>,
    /// The library listing the index was last brought in line with.
    synced: Option<u64>,
    pub error: Option<String>,
}

impl SongNumbers {
    pub(super) fn load(paths: Option<&DataPaths>) -> Self {
        let Some(paths) = paths else {
            return Self::default();
        };
        let path = paths.config_dir.join(FILE);
        let mut numbers = Self {
            path: Some(path.clone()),
            shows_dir: Some(paths.shows_dir()),
            ..Self::default()
        };
        if path.exists() {
            let (index, warning) = canticle_store::load_with_backup::<Index>(&path);
            numbers.index = index.unwrap_or_default();
            numbers.error = warning;
        }
        numbers
    }

    pub(super) fn reload_persisted(&mut self, paths: &DataPaths) {
        let scan = self.scan.take();
        let touched = std::mem::take(&mut self.touched);
        *self = Self::load(Some(paths));
        self.scan = scan;
        self.touched = touched;
    }

    /// Notes a number the UI saw or saved; it wins over a scan that is running.
    fn observe(&mut self, id: &str, meta: &ShowMeta) -> bool {
        if self.scan.is_some() {
            self.touched.insert(id.to_owned());
        }
        self.index.observe(id, meta)
    }

    /// When the library listing has changed, reads the songs added or changed since
    /// the index last saw them, in the background, and forgets removed ones. Returns
    /// whether the index changed now.
    fn sync_with<'a, I>(&mut self, listed: impl Fn() -> I) -> bool
    where
        I: Iterator<Item = Listed<'a>>,
    {
        if self.scan.is_some() {
            return false;
        }
        let print = fingerprint(listed());
        if self.synced == Some(print) {
            return false;
        }
        self.synced = Some(print);
        // An empty listing is more likely a library that failed to load than an empty
        // one; keep the index rather than wipe it.
        let changed =
            listed().next().is_some() && self.index.retain_shows(listed().map(|song| song.id));
        let stale = self.index.stale(listed());
        if let (false, Some(shows_dir)) = (stale.is_empty(), self.shows_dir.clone()) {
            let (send, receive) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = send.send(scan(&shows_dir, stale));
            });
            self.scan = Some(receive);
        }
        changed
    }

    fn save(&mut self) {
        if let Some(path) = &self.path {
            self.error = canticle_store::save_prefs(path, &self.index)
                .err()
                .map(|e| format!("Could not save song numbers: {e}"));
        }
    }

    /// The library row text: "123 · Title" for numbered songs.
    pub(super) fn label<'a>(&self, id: &str, name: &'a str) -> std::borrow::Cow<'a, str> {
        match self.index.songs.get(id) {
            Some(entry) => format!("{} · {name}", entry.number).into(),
            None => name.into(),
        }
    }

    /// Merges a finished scan. Returns whether the index changed.
    fn finish_scan(&mut self) -> bool {
        let Some(receive) = &self.scan else {
            return false;
        };
        let read = match receive.try_recv() {
            Ok(read) => read,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => Vec::new(),
        };
        self.scan = None;
        let touched = std::mem::take(&mut self.touched);
        self.index.merge(read, &touched)
    }
}

fn save_to_song(
    shows_dir: &Path,
    id: &str,
    name: &str,
    number: &str,
    book: &str,
) -> anyhow::Result<ShowMeta> {
    let (file_id, mut show) = canticle_store::load_show(shows_dir, name)?;
    anyhow::ensure!(file_id == id, "{name} is a different song now");
    let entry = SongNumber::new(number, Some(book));
    show.meta.number = entry.as_ref().map(|e| e.number.clone());
    show.meta.song_book = entry.and_then(|e| e.book);
    canticle_store::save_show(shows_dir, id, name, &show)?;
    Ok(show.meta)
}

/// "No. 123" / "Number…" beside a song's title, with a small editor popover. Also keeps
/// the index in step with the song's file.
pub(super) fn number_button(
    ui: &mut egui::Ui,
    numbers: &SongNumbers,
    id: &str,
    name: &str,
    meta: &ShowMeta,
) {
    let indexed = numbers.index.songs.get(id);
    let in_file = SongNumber::from_meta(meta);
    let in_step = match (indexed, &in_file) {
        (Some(a), Some(b)) => a.same(b),
        (None, None) => true,
        _ => false,
    };
    if !in_step {
        push_request(
            ui.ctx(),
            Request::Observe {
                id: id.to_owned(),
                meta: Box::new(meta.clone()),
            },
        );
    }
    let text = match &in_file {
        Some(entry) => match &entry.book {
            Some(book) => format!("{book} {}", entry.number),
            None => format!("No. {}", entry.number),
        },
        None => "Number…".to_owned(),
    };
    let button = ui
        .small_button(text)
        .on_hover_text("Song number in your hymnal or song book");
    let draft_id = egui::Id::unique(("song_number_draft", id));
    if button.clicked() {
        let draft = (
            meta.number.clone().unwrap_or_default(),
            meta.song_book.clone().unwrap_or_default(),
        );
        ui.data_mut(|data| data.insert_temp(draft_id, draft));
    }
    egui::Popup::menu(&button)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            let (mut number, mut book) = ui
                .data(|data| data.get_temp::<(String, String)>(draft_id))
                .unwrap_or_default();
            let mut save = false;
            egui::Grid::new("song_number_fields")
                .num_columns(2)
                .show(ui, |ui| {
                    ui.label("Number");
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut number)
                            .hint_text("123")
                            .desired_width(80.0),
                    );
                    save |= field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.end_row();
                    ui.label("Book");
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut book)
                            .hint_text("Optional")
                            .desired_width(160.0),
                    );
                    save |= field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.end_row();
                });
            ui.horizontal(|ui| {
                save |= ui.button("Save").clicked();
                if ui.button("Clear").clicked() {
                    number.clear();
                    book.clear();
                    save = true;
                }
            });
            ui.data_mut(|data| data.insert_temp(draft_id, (number.clone(), book.clone())));
            if save {
                push_request(
                    ui.ctx(),
                    Request::Save {
                        id: id.to_owned(),
                        name: name.to_owned(),
                        number,
                        book,
                    },
                );
                ui.close();
            }
        });
}

impl CanticleApp {
    /// Applies queued number edits and imports, and keeps the index in line with the
    /// library listing. Call once a frame.
    pub(super) fn song_numbers_tick(&mut self, ctx: &egui::Context) {
        let mut changed = self.song_numbers.finish_scan();
        let listings = &self.listings;
        changed |= self.song_numbers.sync_with(|| {
            listings.iter().map(|l| Listed {
                id: &l.id,
                name: &l.name,
                stamp: l.stamp,
            })
        });
        if self.song_numbers.scan.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        for (id, meta) in take_imported() {
            changed |= self.song_numbers.observe(&id, &meta);
        }
        let requests = ctx.data_mut(|data| {
            data.remove_temp::<Vec<Request>>(requests_id())
                .unwrap_or_default()
        });
        for request in requests {
            match request {
                Request::Observe { id, meta } => {
                    changed |= self.song_numbers.observe(&id, &meta);
                }
                Request::Save {
                    id,
                    name,
                    number,
                    book,
                } => {
                    let Ok(paths) = &self.paths else { continue };
                    match save_to_song(&paths.shows_dir(), &id, &name, &number, &book) {
                        Ok(meta) => changed |= self.song_numbers.observe(&id, &meta),
                        Err(e) => {
                            self.song_numbers.error =
                                Some(format!("Could not save the number: {e}"))
                        }
                    }
                }
            }
        }
        if changed {
            self.song_numbers.save();
        }
    }

    /// Enter in the library filter with a number ("123", "Hymns 45") opens that song.
    pub(super) fn song_number_enter(&mut self, filter: &egui::Response) -> Option<usize> {
        let entered = filter.lost_focus() && filter.ctx.input(|i| i.key_pressed(egui::Key::Enter));
        if !entered {
            return None;
        }
        let query = self.library_query.trim();
        let index = &self.song_numbers.index;
        let found: Vec<(&String, usize)> = index
            .lookup(query)
            .iter()
            .filter_map(|id| {
                let at = self.listings.iter().position(|l| &l.id == id)?;
                Some((&self.listings[at].id, at))
            })
            .collect();
        match found.as_slice() {
            [] => {
                let search = super::library_search::LibrarySearch::new(query, index);
                let shown = self.listings.iter().any(|l| search.matches(&l.id, &l.name));
                if parse_query(query).is_some() && !shown {
                    self.library_message = Some(super::LibraryNotice::warn(format!(
                        "No song is numbered {query}."
                    )));
                }
                None
            }
            [_] => Some(found[0].1),
            [(first, at), ..] => {
                let book = index.songs.get(*first).and_then(|e| e.book.as_deref());
                self.library_message = Some(super::LibraryNotice::ok(shared_number_notice(
                    found.len(),
                    query,
                    book,
                )));
                Some(*at)
            }
        }
    }
}

/// The notice when several songs share the number that was typed.
fn shared_number_notice(count: usize, query: &str, book: Option<&str>) -> String {
    let opened = match book {
        Some(book) => format!("opened the one in {book}"),
        None => "opened the one with no book".to_owned(),
    };
    let mut notice = format!("{count} songs are numbered {query}; {opened}.");
    if parse_query(query).is_some_and(|q| q.book.is_none()) {
        notice.push_str(&format!(
            " Type the book first to pick another, like \"Hymns {query}\"."
        ));
    }
    notice
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(number: Option<&str>, book: Option<&str>) -> ShowMeta {
        ShowMeta {
            number: number.map(Into::into),
            song_book: book.map(Into::into),
            ..Default::default()
        }
    }

    fn index() -> Index {
        let mut index = Index::default();
        index.observe("amazing", &meta(Some("123"), Some("Hymns")));
        index.observe("holy", &meta(Some("12"), None));
        index.observe("yeshu", &meta(Some("123"), Some("Malayalam Songs")));
        index.observe("grace", &meta(Some("45a"), None));
        index.observe("none", &meta(None, Some("Hymns")));
        index
    }

    #[test]
    fn parses_number_queries() {
        assert_eq!(
            parse_query(" 123 "),
            Some(NumberQuery {
                book: None,
                number: "123".into()
            })
        );
        assert_eq!(
            parse_query("#45A"),
            Some(NumberQuery {
                book: None,
                number: "45a".into()
            })
        );
        assert_eq!(
            parse_query("Malayalam Songs 7"),
            Some(NumberQuery {
                book: Some("malayalam songs".into()),
                number: "7".into()
            })
        );
        assert_eq!(parse_query("yeshu"), None);
        assert_eq!(parse_query("a12"), None);
        assert_eq!(parse_query(""), None);
        assert_eq!(parse_query("12-3"), None);
    }

    #[test]
    fn looks_up_exact_numbers_by_book() {
        let index = index();
        assert_eq!(index.lookup("123"), vec!["amazing", "yeshu"]);
        assert_eq!(index.lookup("hymns 123"), vec!["amazing"]);
        assert_eq!(index.lookup("Mal 123"), vec!["yeshu"]);
        assert_eq!(index.lookup("45A"), vec!["grace"]);
        assert_eq!(index.lookup("12"), vec!["holy"]);
        assert!(index.lookup("999").is_empty());
        assert!(index.lookup("Psalter 123").is_empty());
        assert!(index.lookup("yeshu").is_empty());
    }

    #[test]
    fn filter_matches_number_prefixes() {
        let index = index();
        assert_eq!(index.starting_with("12"), vec!["amazing", "holy", "yeshu"]);
        assert_eq!(index.starting_with("4"), vec!["grace"]);
        assert!(index.starting_with("grace").is_empty());
    }

    #[test]
    fn observing_a_song_keeps_the_index_in_step() {
        let mut index = index();
        assert!(!index.observe("holy", &meta(Some("12"), None)));
        assert!(index.observe("holy", &meta(Some("13"), Some("Hymns"))));
        assert_eq!(index.lookup("Hymns 13"), vec!["holy"]);
        assert!(index.observe("holy", &meta(None, None)));
        assert!(index.lookup("13").is_empty());
        assert!(!index.observe("holy", &meta(Some("  "), None)));
        assert!(index.retain_shows(["amazing"]));
        assert_eq!(index.songs.len(), 1);
    }

    #[test]
    fn number_and_book_are_trimmed() {
        let entry = SongNumber::new(" #7 ", Some("  ")).unwrap();
        assert_eq!(entry.number, "7");
        assert_eq!(entry.book, None);
        assert!(SongNumber::new("#", None).is_none());
    }

    #[test]
    fn labels_prefix_the_number() {
        let numbers = SongNumbers {
            index: index(),
            ..SongNumbers::default()
        };
        assert_eq!(
            numbers.label("holy", "Holy, Holy, Holy"),
            "12 · Holy, Holy, Holy"
        );
        assert_eq!(numbers.label("other", "Other"), "Other");
    }

    fn read(id: &str, stamp: i64, number: Option<&str>) -> Read {
        Read {
            id: id.into(),
            stamp,
            number: number.and_then(|n| SongNumber::new(n, None)),
        }
    }

    #[test]
    fn only_new_or_changed_songs_are_read_again() {
        let mut index = Index::default();
        let listed = |stamp| {
            [("a", "A", 1), ("b", "B", stamp)].map(|(id, name, stamp)| Listed { id, name, stamp })
        };
        assert_eq!(index.stale(listed(1)).len(), 2);
        assert!(index.merge(
            vec![read("a", 1, Some("1")), read("b", 1, None)],
            &HashSet::new()
        ));
        assert!(index.stale(listed(1)).is_empty());
        let stale = index.stale(listed(2));
        assert_eq!(stale.len(), 1);
        assert_eq!((stale[0].id.as_str(), stale[0].name.as_str()), ("b", "B"));
        assert!(!index.merge(vec![read("a", 1, Some("1"))], &HashSet::new()));
    }

    #[test]
    fn a_scan_does_not_undo_what_was_observed_while_it_ran() {
        let mut index = Index::default();
        index.observe("a", &meta(Some("2"), None));
        let touched = HashSet::from(["a".to_owned()]);
        index.merge(
            vec![read("a", 5, Some("1")), read("b", 5, Some("3"))],
            &touched,
        );
        assert_eq!(index.lookup("2"), vec!["a"]);
        assert_eq!(index.lookup("3"), vec!["b"]);
        assert_eq!(index.scanned.get("a"), Some(&5));
        // A song whose number was removed in its file leaves the index.
        index.merge(vec![read("b", 6, None)], &HashSet::new());
        assert!(index.lookup("3").is_empty());
    }

    fn temp_paths(name: &str) -> DataPaths {
        let root = std::env::temp_dir().join(format!(
            "canticle-song-numbers-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let paths = DataPaths {
            config_dir: root.join("catalog"),
            data_dir: root.join("data"),
        };
        std::fs::create_dir_all(&paths.config_dir).unwrap();
        paths
    }

    fn import_opensong(paths: &DataPaths, title: &str, number: &str) -> String {
        let file = paths.data_dir.join(format!("{title}.xml"));
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        std::fs::write(
            &file,
            format!(
                "<song><title>{title}</title><hymn_number>{number}</hymn_number>\
                 <lyrics>[V1]\n Line one</lyrics></song>"
            ),
        )
        .unwrap();
        crate::library_import::import_show(paths, &file).unwrap().0
    }

    /// Lists the library and lets any scan that starts finish.
    fn sync(numbers: &mut SongNumbers, paths: &DataPaths) {
        let listed: Vec<(String, String, i64)> = canticle_store::list_shows(paths)
            .unwrap()
            .into_iter()
            .map(|(id, t)| {
                (
                    id,
                    t.name,
                    t.timestamps.modified.unwrap_or(t.timestamps.created),
                )
            })
            .collect();
        numbers.sync_with(|| {
            listed.iter().map(|(id, name, stamp)| Listed {
                id,
                name,
                stamp: *stamp,
            })
        });
        if let Some(receive) = &numbers.scan {
            let read = receive.recv().unwrap();
            numbers.scan = None;
            numbers.index.merge(read, &HashSet::new());
        }
    }

    #[test]
    fn songs_imported_after_the_index_exists_are_found_by_number() {
        let paths = temp_paths("import");
        let first = import_opensong(&paths, "First", "101");
        let mut numbers = SongNumbers::load(Some(&paths));
        sync(&mut numbers, &paths);
        assert_eq!(numbers.index.lookup("101"), vec![first.clone()]);
        numbers.save();

        // Imported later, with the index file already written (as an OpenSong library
        // import or a sync would): the changed listing gets it read.
        let second = import_opensong(&paths, "Second", "202");
        let mut numbers = SongNumbers::load(Some(&paths));
        assert!(numbers.index.lookup("202").is_empty());
        sync(&mut numbers, &paths);
        assert_eq!(numbers.index.lookup("202"), vec![second.clone()]);
        assert_eq!(numbers.index.lookup("101"), vec![first]);
        std::fs::remove_dir_all(paths.config_dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn imports_are_observed_right_away() {
        imported("queued-import", &meta(Some("303"), Some("Hymns")));
        imported("unnumbered-import", &meta(None, None));
        let queued = take_imported();
        assert!(queued.iter().any(|(id, _)| id == "queued-import"));
        assert!(!queued.iter().any(|(id, _)| id == "unnumbered-import"));
        let mut numbers = SongNumbers::default();
        for (id, meta) in &queued {
            numbers.observe(id, meta);
        }
        assert_eq!(numbers.index.lookup("Hymns 303"), vec!["queued-import"]);
    }

    #[test]
    fn shared_numbers_name_the_book_that_opened() {
        assert_eq!(
            shared_number_notice(2, "123", Some("Hymns")),
            "2 songs are numbered 123; opened the one in Hymns. \
             Type the book first to pick another, like \"Hymns 123\"."
        );
        assert_eq!(
            shared_number_notice(2, "Hymns 123", None),
            "2 songs are numbered Hymns 123; opened the one with no book."
        );
    }

    #[test]
    fn saving_writes_the_song_file_and_keeps_old_songs_loading() {
        let dir =
            std::env::temp_dir().join(format!("canticle-song-numbers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let raw = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../canticle-model/tests/fixtures/holy_holy_holy.show.json"
        ))
        .unwrap();
        let (id, show): (String, canticle_model::Show) = serde_json::from_str(&raw).unwrap();
        canticle_store::save_show(&dir, &id, "Holy", &show).unwrap();

        let meta = save_to_song(&dir, &id, "Holy", "1", "Hymns").unwrap();
        assert_eq!(meta.number.as_deref(), Some("1"));
        let (_, saved) = canticle_store::load_show(&dir, "Holy").unwrap();
        assert_eq!(saved.meta.song_book.as_deref(), Some("Hymns"));

        let meta = save_to_song(&dir, &id, "Holy", "", "Hymns").unwrap();
        assert_eq!(meta.number, None);
        assert_eq!(meta.song_book, None);
        let on_disk: Value =
            serde_json::from_slice(&std::fs::read(dir.join("Holy.show")).unwrap()).unwrap();
        assert!(on_disk[1]["meta"].get("number").is_none());
        assert!(on_disk[1]["meta"].get("songBook").is_none());

        assert!(save_to_song(&dir, "someone-else", "Holy", "2", "").is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

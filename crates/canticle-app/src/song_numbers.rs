//! Hymnal numbers: a song's number (and optional book) lives in its file's
//! `meta.number` / `meta.songBook`; `proworship-song-numbers.json` indexes them by show id
//! so the library can list, search and jump to numbers without opening every song.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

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
        let keep: std::collections::HashSet<&str> = ids.into_iter().collect();
        let before = self.songs.len();
        self.songs.retain(|id, _| keep.contains(id.as_str()));
        self.songs.len() != before
    }
}

/// Reads every song file once, for a library that has no index yet.
fn scan(paths: &DataPaths) -> Index {
    let mut index = Index::default();
    let Ok(listed) = canticle_store::list_shows(paths) else {
        return index;
    };
    let shows_dir = paths.shows_dir();
    for (id, trimmed) in listed {
        if let Ok((_, show)) = canticle_store::load_show(&shows_dir, &trimmed.name) {
            index.observe(&id, &show.meta);
        }
    }
    index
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
    scan: Option<mpsc::Receiver<Index>>,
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
            ..Self::default()
        };
        if path.exists() {
            let (index, warning) = canticle_store::load_with_backup::<Index>(&path);
            numbers.index = index.unwrap_or_default();
            numbers.error = warning;
        } else {
            let (send, receive) = mpsc::channel();
            let paths = paths.clone();
            std::thread::spawn(move || {
                let _ = send.send(scan(&paths));
            });
            numbers.scan = Some(receive);
        }
        numbers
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

    fn finish_scan(&mut self) {
        let Some(receive) = &self.scan else { return };
        match receive.try_recv() {
            Ok(scanned) => {
                self.scan = None;
                for (id, entry) in scanned.songs {
                    self.index.songs.entry(id).or_insert(entry);
                }
                self.save();
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => self.scan = None,
        }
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
    if !in_step && numbers.scan.is_none() {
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
    /// Applies queued number edits and finishes the first-run scan. Call once a frame.
    pub(super) fn song_numbers_tick(&mut self, ctx: &egui::Context) {
        self.song_numbers.finish_scan();
        if self.song_numbers.scan.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        let requests = ctx.data_mut(|data| {
            data.remove_temp::<Vec<Request>>(requests_id())
                .unwrap_or_default()
        });
        let mut changed = false;
        for request in requests {
            match request {
                Request::Observe { id, meta } => {
                    changed |= self.song_numbers.index.observe(&id, &meta);
                }
                Request::Save {
                    id,
                    name,
                    number,
                    book,
                } => {
                    let Ok(paths) = &self.paths else { continue };
                    match save_to_song(&paths.shows_dir(), &id, &name, &number, &book) {
                        Ok(meta) => changed |= self.song_numbers.index.observe(&id, &meta),
                        Err(e) => {
                            self.song_numbers.error =
                                Some(format!("Could not save the number: {e}"))
                        }
                    }
                }
            }
        }
        if changed {
            if self.song_numbers.scan.is_none() {
                let listed = self.listings.iter().map(|l| l.id.as_str());
                self.song_numbers.index.retain_shows(listed);
            }
            self.song_numbers.save();
        }
    }

    /// Enter in the library filter with a number ("123", "Hymns 45") opens that song.
    pub(super) fn song_number_enter(&mut self, filter: &egui::Response) -> Option<usize> {
        let entered = filter.lost_focus() && filter.ctx.input(|i| i.key_pressed(egui::Key::Enter));
        if !entered {
            return None;
        }
        let found = self.song_numbers.index.lookup(&self.library_query);
        let index = found
            .iter()
            .find_map(|id| self.listings.iter().position(|l| &l.id == id));
        if index.is_none() && parse_query(&self.library_query).is_some() {
            self.library_message = Some(super::LibraryNotice::warn(format!(
                "No song is numbered {}.",
                self.library_query.trim()
            )));
        }
        index
    }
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

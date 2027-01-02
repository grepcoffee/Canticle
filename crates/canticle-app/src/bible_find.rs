//! The search box in the Bible drawer: words, story names and references.
//!
//! Loading and scanning Bibles happens on one worker thread; the drawer only draws the
//! newest answer. Choosing a result fills the drawer's book, chapter and verse pickers
//! and nothing else, so nothing reaches the projector until the usual button is pressed.

use super::{cue_pad::parse_reference, theme, CanticleApp};
use canticle_model::bible_search::{BibleIndex, Found};
use canticle_model::bible_stories::{find_stories, Story};
use eframe::egui;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::SystemTime;

const VERSE_LIMIT: usize = 40;
const STORY_LIMIT: usize = 5;

#[derive(Clone, PartialEq, Debug)]
struct Request {
    query: String,
    /// Id of the Bible searched first.
    preferred: Option<String>,
    paths: Vec<PathBuf>,
}

struct Group {
    path: PathBuf,
    id: String,
    name: String,
    found: Found,
}

struct Answer {
    request: Request,
    /// The preferred Bible's hits, or every other Bible's when it has none.
    groups: Vec<Group>,
    /// How many Bibles could be read.
    searched: usize,
    /// Last verse of each chapter a story starts in and runs past.
    chapter_ends: HashMap<(String, i64), i64>,
}

struct Indexed {
    modified: Option<SystemTime>,
    id: String,
    name: String,
    index: BibleIndex,
}

/// The worker's indexed Bibles, read again when a file changes.
#[derive(Default)]
struct Library(HashMap<PathBuf, Indexed>);

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

impl Library {
    fn load(&mut self, path: &Path) {
        let modified = modified(path);
        if self.0.get(path).is_some_and(|b| b.modified == modified) {
            return;
        }
        match canticle_store::load_bible(path) {
            Ok((id, bible)) => {
                let indexed = Indexed {
                    modified,
                    id,
                    name: bible.name.clone(),
                    index: BibleIndex::new(&bible),
                };
                self.0.insert(path.to_owned(), indexed);
            }
            Err(_) => {
                self.0.remove(path);
            }
        }
    }

    fn answer(&mut self, request: Request) -> Answer {
        for path in &request.paths {
            self.load(path);
        }
        let mut bibles: Vec<(&PathBuf, &Indexed)> = request
            .paths
            .iter()
            .filter_map(|p| self.0.get(p).map(|b| (p, b)))
            .collect();
        bibles.sort_by_key(|(_, b)| request.preferred.as_ref() != Some(&b.id));

        let search = |(path, bible): &(&PathBuf, &Indexed)| {
            let found = bible.index.search(&request.query, VERSE_LIMIT);
            (found.total > 0).then(|| Group {
                path: (*path).clone(),
                id: bible.id.clone(),
                name: bible.name.clone(),
                found,
            })
        };
        let first = bibles
            .first()
            .filter(|(_, b)| request.preferred.as_ref() == Some(&b.id))
            .and_then(search);
        let groups = match first {
            Some(group) => vec![group],
            None => bibles.iter().filter_map(search).collect(),
        };

        let mut chapter_ends = HashMap::new();
        for story in find_stories(&request.query, STORY_LIMIT) {
            let key = (story.book.to_owned(), story.chapter);
            if let Some(end) = bibles
                .iter()
                .find_map(|(_, b)| b.index.last_verse(story.book, story.chapter))
            {
                chapter_ends.insert(key, end);
            }
        }
        Answer {
            searched: bibles.len(),
            groups,
            chapter_ends,
            request,
        }
    }
}

/// What a result puts in the pickers.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Pick {
    book: String,
    chapter: i64,
    start: i64,
    end: i64,
}

fn pick(book: &str, chapter: i64, start: i64, end: i64) -> Pick {
    Pick {
        book: book.to_owned(),
        chapter,
        start,
        end,
    }
}

/// The pickers hold one chapter, so a longer story picks its first one.
fn story_pick(story: &Story, chapter_ends: &HashMap<(String, i64), i64>) -> Pick {
    let end = if story.chapter == story.last_chapter {
        story.last_verse
    } else {
        chapter_ends
            .get(&(story.book.to_owned(), story.chapter))
            .copied()
            .unwrap_or(story.verse)
    };
    pick(story.book, story.chapter, story.verse, end)
}

struct Worker {
    requests: mpsc::Sender<Request>,
    answers: mpsc::Receiver<Answer>,
}

fn spawn_worker(ctx: egui::Context) -> Worker {
    let (requests, incoming) = mpsc::channel::<Request>();
    let (outgoing, answers) = mpsc::channel();
    std::thread::spawn(move || {
        let mut library = Library::default();
        while let Ok(mut request) = incoming.recv() {
            // Only the newest thing typed is worth answering.
            while let Ok(newer) = incoming.try_recv() {
                request = newer;
            }
            if outgoing.send(library.answer(request)).is_err() {
                break;
            }
            ctx.request_repaint();
        }
    });
    Worker { requests, answers }
}

#[derive(Default)]
pub(super) struct BibleFind {
    query: String,
    sent: Option<Request>,
    answer: Option<Answer>,
    worker: Option<Worker>,
    /// Bible names for the chooser, so it does not re-read every file each frame.
    names: HashMap<PathBuf, (Option<SystemTime>, String)>,
}

impl BibleFind {
    /// The name inside a `.fsb` file, read only when the file changes.
    pub(super) fn bible_name(&mut self, path: &Path) -> Option<String> {
        let modified = modified(path);
        if let Some((seen, name)) = self.names.get(path) {
            if *seen == modified {
                return Some(name.clone());
            }
        }
        let (_, bible) = canticle_store::load_bible(path).ok()?;
        self.names
            .insert(path.to_owned(), (modified, bible.name.clone()));
        Some(bible.name)
    }

    /// The answer to `request`, asking the worker for it if needed.
    fn answer_for(&mut self, ctx: &egui::Context, request: Request) -> Option<&Answer> {
        let worker = self.worker.get_or_insert_with(|| spawn_worker(ctx.clone()));
        if self.sent.as_ref() != Some(&request) && worker.requests.send(request.clone()).is_ok() {
            self.sent = Some(request.clone());
        }
        if let Some(answer) = worker.answers.try_iter().last() {
            self.answer = Some(answer);
        }
        self.answer.as_ref().filter(|a| a.request == request)
    }
}

fn book_name(bible: Option<&canticle_model::Bible>, id: &str) -> String {
    bible
        .and_then(|b| b.book_by_id(id))
        .map(|b| b.name.clone())
        .or_else(|| {
            canticle_import::xml_bible::BOOKS
                .iter()
                .find(|(book, _, _)| *book == id)
                .map(|(_, _, name)| (*name).to_owned())
        })
        .unwrap_or_else(|| id.to_owned())
}

fn verses_label(start: i64, end: i64) -> String {
    if start == end {
        start.to_string()
    } else {
        format!("{start}-{end}")
    }
}

fn note(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(
        egui::RichText::new(text)
            .size(11.0)
            .color(theme::TEXT_SECONDARY),
    );
}

impl CanticleApp {
    /// Book, chapter and verses, exactly as if they were chosen by hand.
    pub(super) fn choose_scripture(&mut self, chosen: Pick) {
        self.scripture_book = chosen.book;
        self.scripture_chapter = chosen.chapter;
        self.scripture_verse_start = chosen.start;
        self.scripture_verse_end = chosen.end;
        self.scripture_message = None;
    }

    fn is_chosen(&self, pick: &Pick) -> bool {
        self.scripture_book == pick.book
            && self.scripture_chapter == pick.chapter
            && self.scripture_verse_start == pick.start
            && self.scripture_verse_end == pick.end
    }

    /// The search box. Returns true while it is showing results, which take the place
    /// of the book list.
    pub(super) fn show_bible_find(&mut self, ui: &mut egui::Ui) -> bool {
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.bible_find.query)
                    .id_salt("bible_find")
                    .hint_text("Search words, a story or a reference")
                    .desired_width(320.0),
            );
            if !self.bible_find.query.is_empty() && ui.button("Clear").clicked() {
                self.bible_find.query.clear();
            }
        });
        let query = self.bible_find.query.trim().to_owned();
        if query.is_empty() {
            return false;
        }
        let Ok(paths) = &self.paths else { return false };
        let mut paths = canticle_store::list_bibles(paths);
        paths.sort();
        let online = self.youversion.selected_label();
        let selected = self.bible.as_ref().map(|(id, _)| id.clone());
        let request = Request {
            query: query.clone(),
            preferred: selected.clone(),
            paths,
        };

        let stories = find_stories(&query, STORY_LIMIT);
        let bible = self.bible.as_ref().map(|(_, b)| b);
        let reference = bible.and_then(|b| parse_reference(b, &query));
        let answer = self.bible_find.answer_for(ui.ctx(), request);
        let ready = answer.is_some();

        // (what to choose, the Bible to switch to, label, full text)
        let mut rows: Vec<(Pick, Option<PathBuf>, String, String)> = Vec::new();
        if let Some((book, chapter, start, end)) = reference {
            let label = format!(
                "{} {chapter}:{}",
                book_name(bible, &book),
                verses_label(start, end)
            );
            rows.push((pick(&book, chapter, start, end), None, label, String::new()));
        }
        let no_ends = HashMap::new();
        for story in &stories {
            let title = if query.is_ascii() {
                story.title
            } else {
                story.title_ml
            };
            let label = format!(
                "Story: {title} · {} {}",
                book_name(bible, story.book),
                story.range()
            );
            let chosen = story_pick(story, answer.map_or(&no_ends, |a| &a.chapter_ends));
            rows.push((chosen, None, label, String::new()));
        }
        let mut more = 0;
        let mut elsewhere = false;
        for group in answer.iter().flat_map(|a| &a.groups) {
            let other = selected.as_ref() != Some(&group.id);
            elsewhere |= other;
            more += group.found.total - group.found.hits.len();
            for hit in &group.found.hits {
                let from = if other || online.is_some() {
                    format!(" ({})", group.name)
                } else {
                    String::new()
                };
                let label = format!(
                    "{} {}:{}{from}  {}",
                    hit.book_name, hit.chapter, hit.verse, hit.text
                );
                rows.push((
                    pick(&hit.book, hit.chapter, hit.verse, hit.verse),
                    (other && online.is_none()).then(|| group.path.clone()),
                    label,
                    hit.text.clone(),
                ));
            }
        }

        match (&online, answer) {
            (Some(label), Some(a)) if a.searched > 0 => note(
                ui,
                format!(
                    "{label} is online only, so its words can't be searched. Verses here \
                     come from your installed Bibles; choose one, then Look up."
                ),
            ),
            (Some(label), Some(_)) => note(
                ui,
                format!(
                    "{label} is online only, so its words can't be searched. Story names \
                     still work. Import a Bible to search words."
                ),
            ),
            (None, Some(a)) if elsewhere && !a.groups.is_empty() => note(
                ui,
                "No verses in this Bible. These are from your other Bibles:",
            ),
            _ => {}
        }

        let mut chosen = None;
        egui::ScrollArea::vertical()
            // Shorter under the online note, so Look up stays in view.
            .max_height(if online.is_some() { 96.0 } else { 120.0 })
            .id_salt("bible_find_results")
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (pick, path, label, full) in &rows {
                    let button = egui::Button::selectable(self.is_chosen(pick), label).truncate();
                    let mut response = ui.add(button);
                    if !full.is_empty() {
                        response = response.on_hover_text(full);
                    }
                    if response.clicked() {
                        chosen = Some((pick.clone(), path.clone()));
                    }
                }
                if !ready {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        note(ui, "Searching…");
                    });
                } else if rows.is_empty() {
                    note(ui, "No verses or stories match.");
                }
                if more > 0 {
                    note(ui, format!("{more} more. Add a word to narrow it down."));
                }
            });

        if let Some((pick, path)) = chosen {
            if let Some(loaded) = path.and_then(|p| canticle_store::load_bible(&p).ok()) {
                self.set_bible(loaded);
            }
            self.choose_scripture(pick);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_bible(dir: &std::path::Path, id: &str, text: &str) -> PathBuf {
        let path = dir.join(format!("{id}.fsb"));
        let bible = serde_json::json!([id, {"name": id, "books": [{"number": 43, "name": "John",
            "id": "JHN", "chapters": [{"number": 10, "verses": [
                {"number": 11, "text": text}, {"number": 42, "text": "the end"}]}]}]}]);
        std::fs::write(&path, bible.to_string()).unwrap();
        path
    }

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("canticle-bible-find-{}", super::super::uid()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn request(query: &str, preferred: &str, paths: &[&PathBuf]) -> Request {
        Request {
            query: query.into(),
            preferred: Some(preferred.into()),
            paths: paths.iter().map(|p| (*p).clone()).collect(),
        }
    }

    #[test]
    fn the_selected_bible_is_searched_then_the_others() {
        let dir = temp_dir();
        let english = write_bible(&dir, "english", "I am the good shepherd");
        let other = write_bible(&dir, "other", "the good shepherd and a hireling");
        let broken = dir.join("broken.fsb");
        std::fs::write(&broken, "not json").unwrap();
        let mut library = Library::default();
        let paths = [&other, &broken, &english];

        let answer = library.answer(request("shepherd", "english", &paths));
        assert_eq!(answer.groups.len(), 1);
        assert_eq!(answer.groups[0].id, "english");
        assert_eq!(answer.groups[0].found.total, 1);

        let answer = library.answer(request("hireling", "english", &paths));
        assert_eq!(answer.groups.len(), 1);
        assert_eq!(answer.groups[0].id, "other");
        assert_eq!(answer.searched, 2);

        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_changed_bible_file_is_read_again() {
        let dir = temp_dir();
        let path = write_bible(&dir, "a", "old words");
        let mut library = Library::default();
        assert_eq!(
            library.answer(request("fresh", "a", &[&path])).groups.len(),
            0
        );
        write_bible(&dir, "a", "fresh words");
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert_eq!(
            library.answer(request("fresh", "a", &[&path])).groups.len(),
            1
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_story_picks_its_first_chapter() {
        let dir = temp_dir();
        let path = write_bible(&dir, "a", "x");
        let mut library = Library::default();
        let answer = library.answer(request("x", "a", &[&path]));
        let one = find_stories("good shepherd", 1)[0];
        assert_eq!(
            story_pick(&one, &answer.chapter_ends),
            pick("JHN", 10, one.verse, one.last_verse)
        );
        let long = find_stories("noah's ark", 1)[0];
        // Chapter length unknown: only the first verse is certain.
        assert_eq!(
            story_pick(&long, &answer.chapter_ends),
            pick("GEN", 6, 9, 9)
        );
        let known = [(("GEN".to_owned(), 6), 22)].into();
        assert_eq!(story_pick(&long, &known), pick("GEN", 6, 9, 22));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn choosing_a_result_sets_the_pickers() {
        let mut app = CanticleApp::new();
        app.scripture_message = Some("Added something".into());
        app.choose_scripture(pick("LUK", 15, 11, 32));
        assert_eq!(
            (
                app.scripture_book.as_str(),
                app.scripture_chapter,
                app.scripture_verse_start,
                app.scripture_verse_end
            ),
            ("LUK", 15, 11, 32)
        );
        assert_eq!(app.scripture_message, None);
    }
}

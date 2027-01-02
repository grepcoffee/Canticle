//! The search box in the Bible drawer: words, story names and references.
//!
//! Loading and scanning Bibles happens on one worker thread; the drawer only draws the
//! newest answer. Choosing a result fills the drawer's book, chapter and verse pickers
//! and nothing else, so nothing reaches the projector until the usual button is pressed.

use super::bible_import::{file_stamp, FileStamp};
use super::{cue_pad::parse_reference, theme, CanticleApp};
use canticle_model::bible_search::{BibleIndex, Found};
use canticle_model::bible_stories::{find_stories, Story};
use canticle_model::Bible;
use eframe::egui;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::SystemTime;

const VERSE_LIMIT: usize = 40;
const STORY_LIMIT: usize = 5;

/// A file's modification time, so a replaced Bible is read again.
type Stamp = Option<SystemTime>;

fn modified(path: &Path) -> Stamp {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

#[derive(Clone, PartialEq, Debug)]
struct Request {
    query: String,
    /// File of the Bible searched first. Ids can be shared between files.
    preferred: Option<PathBuf>,
    paths: Vec<(PathBuf, Stamp)>,
}

impl Request {
    fn new(query: String, preferred: Option<PathBuf>, paths: Vec<PathBuf>) -> Self {
        let paths = paths
            .into_iter()
            .map(|path| {
                let stamp = modified(&path);
                (path, stamp)
            })
            .collect();
        Self {
            query,
            preferred,
            paths,
        }
    }
}

struct Group {
    path: PathBuf,
    name: String,
    found: Found,
}

struct Answer {
    request: Request,
    /// The preferred Bible's hits, or every other Bible's when it has none.
    groups: Vec<Group>,
    /// How many Bibles could be read.
    searched: usize,
}

struct Indexed {
    name: String,
    index: BibleIndex,
}

/// The worker's indexed Bibles, read again when a file changes. `None` remembers a file
/// that could not be read.
#[derive(Default)]
struct Library(HashMap<PathBuf, (Stamp, Option<Indexed>)>);

impl Library {
    fn load(&mut self, path: &Path, stamp: Stamp) {
        if self.0.get(path).is_some_and(|(seen, _)| *seen == stamp) {
            return;
        }
        let indexed = canticle_store::load_bible(path)
            .ok()
            .map(|(_, bible)| Indexed {
                name: bible.name.clone(),
                index: BibleIndex::new(&bible),
            });
        self.0.insert(path.to_owned(), (stamp, indexed));
    }

    fn answer(&mut self, request: Request) -> Answer {
        for (path, stamp) in &request.paths {
            self.load(path, *stamp);
        }
        let mut bibles: Vec<(&PathBuf, &Indexed)> = request
            .paths
            .iter()
            .filter_map(|(p, _)| self.0.get(p).and_then(|(_, b)| b.as_ref()).map(|b| (p, b)))
            .collect();
        bibles.sort_by_key(|(p, _)| request.preferred.as_ref() != Some(*p));

        let search = |(path, bible): &(&PathBuf, &Indexed)| {
            let found = bible.index.search(&request.query, VERSE_LIMIT);
            (found.total > 0).then(|| Group {
                path: (*path).clone(),
                name: bible.name.clone(),
                found,
            })
        };
        let first = bibles
            .first()
            .filter(|(p, _)| request.preferred.as_ref() == Some(*p))
            .and_then(search);
        let groups = match first {
            Some(group) => vec![group],
            None => bibles.iter().filter_map(search).collect(),
        };
        Answer {
            searched: bibles.len(),
            groups,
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
    /// The same as `chapter` unless the passage runs over chapters.
    last_chapter: i64,
    end: i64,
}

fn pick(book: &str, chapter: i64, start: i64, end: i64) -> Pick {
    Pick {
        book: book.to_owned(),
        chapter,
        start,
        last_chapter: chapter,
        end,
    }
}

fn story_pick(story: &Story) -> Pick {
    Pick {
        last_chapter: story.last_chapter,
        ..pick(story.book, story.chapter, story.verse, story.last_verse)
    }
}

enum Job {
    Search(Request),
    Name(PathBuf, Stamp),
    Open(PathBuf),
}

type Opened = Result<(String, Bible), String>;

enum Done {
    Search(Answer),
    Name(PathBuf, Stamp, Option<String>),
    Open(PathBuf, Option<FileStamp>, Box<Opened>),
}

struct Worker {
    jobs: mpsc::Sender<Job>,
    done: mpsc::Receiver<Done>,
}

fn load(path: &Path) -> Opened {
    canticle_store::load_bible(path).map_err(|e| format!("{e:#}"))
}

fn spawn_worker(ctx: egui::Context) -> Worker {
    let (jobs, incoming) = mpsc::channel::<Job>();
    let (outgoing, done) = mpsc::channel();
    std::thread::spawn(move || {
        let mut library = Library::default();
        let send = |reply| {
            let sent = outgoing.send(reply).is_ok();
            ctx.request_repaint();
            sent
        };
        while let Ok(job) = incoming.recv() {
            let mut search = None;
            for job in std::iter::once(job).chain(incoming.try_iter()) {
                let sent = match job {
                    // Only the newest thing typed is worth answering, after the rest.
                    Job::Search(request) => {
                        search = Some(request);
                        true
                    }
                    Job::Name(path, stamp) => {
                        let name = load(&path).ok().map(|(_, bible)| bible.name);
                        send(Done::Name(path, stamp, name))
                    }
                    Job::Open(path) => {
                        let stamp = file_stamp(&path);
                        let opened = load(&path);
                        send(Done::Open(path, stamp, Box::new(opened)))
                    }
                };
                if !sent {
                    return;
                }
            }
            if let Some(request) = search {
                if !send(Done::Search(library.answer(request))) {
                    return;
                }
            }
        }
    });
    Worker { jobs, done }
}

/// What the operator had chosen when a hit asked for another Bible.
#[derive(PartialEq)]
pub(super) struct Selection {
    bible: Option<String>,
    online: Option<u32>,
    pickers: Pick,
}

struct Opening {
    path: PathBuf,
    name: String,
    then: Then,
}

/// What to do once the Bible has been read.
pub(super) enum Then {
    /// A search hit: choose its passage, unless something else was chosen since.
    Choose(Pick, Selection),
    /// A choice from the Bible menu, which also leaves any online Bible.
    Menu,
    /// A Smart suggestion or an import.
    Switch,
}

#[derive(Default)]
pub(super) struct BibleFind {
    query: String,
    sent: Option<Request>,
    answer: Option<Answer>,
    worker: Option<Worker>,
    /// The window's context, for choices made where none is at hand.
    pub(super) ctx: egui::Context,
    /// Bible names for the chooser. `None` while it is being read, or if it could not be.
    names: HashMap<PathBuf, (Stamp, Option<String>)>,
    /// The choice waiting for its Bible to be read.
    opening: Option<Opening>,
    opened: Option<(PathBuf, Option<FileStamp>, Opened)>,
}

impl BibleFind {
    fn send(&mut self, ctx: &egui::Context, job: Job) -> bool {
        let worker = self.worker.get_or_insert_with(|| spawn_worker(ctx.clone()));
        worker.jobs.send(job).is_ok()
    }

    fn poll(&mut self) {
        let Some(worker) = &self.worker else { return };
        for done in worker.done.try_iter() {
            match done {
                Done::Search(answer) => self.answer = Some(answer),
                Done::Name(path, stamp, name) => {
                    if let Some(entry) = self.names.get_mut(&path).filter(|e| e.0 == stamp) {
                        entry.1 = name;
                    }
                }
                Done::Open(path, stamp, opened) => self.opened = Some((path, stamp, *opened)),
            }
        }
    }

    /// A newer choice replaces the Bible being opened.
    pub(super) fn cancel_opening(&mut self) {
        self.opening = None;
    }

    #[cfg(test)]
    pub(super) fn is_opening(&self) -> bool {
        self.opening.is_some()
    }

    /// The name inside a `.fsb` file. Never reads it here: `None` until the worker has,
    /// and for good (until the file changes) if it cannot be read.
    pub(super) fn bible_name(&mut self, ctx: &egui::Context, path: &Path) -> Option<String> {
        let stamp = modified(path);
        let entry = self.names.get(path);
        let name = entry.and_then(|(_, name)| name.clone());
        if entry.is_none_or(|(seen, _)| *seen != stamp)
            && self.send(ctx, Job::Name(path.to_owned(), stamp))
        {
            self.names.insert(path.to_owned(), (stamp, name.clone()));
        }
        name
    }

    /// The answer to `request`, asking the worker for it if needed.
    fn answer_for(&mut self, ctx: &egui::Context, request: Request) -> Option<&Answer> {
        if self.sent.as_ref() != Some(&request) && self.send(ctx, Job::Search(request.clone())) {
            self.sent = Some(request.clone());
        }
        self.poll();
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
    pub(super) fn scripture_last_chapter(&self) -> i64 {
        match &self.scripture_span {
            Some((book, chapter, last))
                if *book == self.scripture_book && *chapter == self.scripture_chapter =>
            {
                (*last).max(*chapter)
            }
            _ => self.scripture_chapter,
        }
    }

    /// Chapter and verse pickers, with an end chapter while a passage runs over several.
    pub(super) fn scripture_range_row(&mut self, ui: &mut egui::Ui) {
        let mut last = self.scripture_last_chapter();
        let spans = last != self.scripture_chapter;
        ui.label("Chapter:");
        if ui
            .add(egui::DragValue::new(&mut self.scripture_chapter).range(1..=200))
            .changed()
        {
            self.scripture_span = None;
        }
        ui.label("Verses:");
        ui.add(egui::DragValue::new(&mut self.scripture_verse_start).range(1..=200));
        ui.label("to");
        if spans && self.scripture_span.is_some() {
            ui.label("chapter");
            let range = self.scripture_chapter..=200;
            if ui
                .add(egui::DragValue::new(&mut last).range(range))
                .changed()
            {
                if let Some(span) = &mut self.scripture_span {
                    span.2 = last;
                }
            }
            ui.label("verse");
        }
        ui.add(egui::DragValue::new(&mut self.scripture_verse_end).range(1..=200));
    }

    /// Book, chapter and verses, exactly as if they were chosen by hand.
    pub(super) fn choose_scripture(&mut self, chosen: Pick) {
        self.scripture_span = (chosen.last_chapter > chosen.chapter)
            .then(|| (chosen.book.clone(), chosen.chapter, chosen.last_chapter));
        self.scripture_book = chosen.book;
        self.scripture_chapter = chosen.chapter;
        self.scripture_verse_start = chosen.start;
        self.scripture_verse_end = chosen.end;
        self.scripture_message = None;
        self.bible_find.cancel_opening();
    }

    /// Why the passage picked can't be sent yet.
    pub(super) fn scripture_waiting(&self) -> Option<String> {
        self.bible_find
            .opening
            .as_ref()
            .map(|o| format!("Opening {}…", o.name))
    }

    /// For the ways of sending a verse outside the drawer.
    pub(super) fn ready_to_send_scripture(&mut self) -> Result<(), String> {
        match self.scripture_waiting() {
            Some(why) => Err(why),
            None => self.reread_bible(),
        }
    }

    fn is_chosen(&self, pick: &Pick) -> bool {
        self.scripture_book == pick.book
            && self.scripture_chapter == pick.chapter
            && self.scripture_verse_start == pick.start
            && self.scripture_last_chapter() == pick.last_chapter
            && self.scripture_verse_end == pick.end
    }

    fn selection(&self) -> Selection {
        Selection {
            bible: self.bible.as_ref().map(|(id, _)| id.clone()),
            online: self.youversion.selected,
            pickers: Pick {
                book: self.scripture_book.clone(),
                chapter: self.scripture_chapter,
                start: self.scripture_verse_start,
                last_chapter: self.scripture_last_chapter(),
                end: self.scripture_verse_end,
            },
        }
    }

    /// A clicked result. A hit from another Bible changes nothing until that Bible has
    /// been read, so a failure can't leave its reference on the wrong translation.
    fn choose_result(&mut self, ctx: &egui::Context, pick: Pick, path: Option<PathBuf>) {
        let Some(path) = path else {
            self.choose_scripture(pick);
            return;
        };
        let then = Then::Choose(pick, self.selection());
        if self.open_bible(ctx, path, then) {
            self.scripture_message = None;
        }
    }

    /// Reads a Bible on the worker, then switches to it. Nothing changes until it has
    /// been read, and nothing can be sent meanwhile. The newest choice wins.
    pub(super) fn open_bible(&mut self, ctx: &egui::Context, path: PathBuf, then: Then) -> bool {
        let name = self.bible_find.bible_name(ctx, &path).unwrap_or_else(|| {
            path.file_stem()
                .map_or_else(String::new, |s| s.to_string_lossy().into_owned())
        });
        self.bible_find.cancel_opening();
        if !self.bible_find.send(ctx, Job::Open(path.clone())) {
            self.could_not_open(&then, &name, "");
            return false;
        }
        self.bible_find.opening = Some(Opening { path, name, then });
        true
    }

    fn could_not_open(&mut self, then: &Then, name: &str, error: &str) {
        let message = format!("Couldn't open {name}. Nothing was changed. {error}");
        match then {
            Then::Choose(..) => self.scripture_message = Some(message),
            Then::Menu | Then::Switch => self.bible_message = Some(message),
        }
    }

    /// Takes in what the worker has finished. A Bible that arrives after the operator
    /// chose something else is dropped.
    pub(super) fn poll_bible_find(&mut self) {
        self.poll_bible_reload();
        self.bible_find.poll();
        let Some((path, stamp, opened)) = self.bible_find.opened.take() else {
            return;
        };
        if self
            .bible_find
            .opening
            .as_ref()
            .is_none_or(|o| o.path != path)
        {
            return;
        }
        let Some(opening) = self.bible_find.opening.take() else {
            return;
        };
        if let Then::Choose(_, before) = &opening.then {
            if self.selection() != *before {
                return;
            }
        }
        match opened {
            Ok(loaded) => {
                if matches!(opening.then, Then::Menu) {
                    self.youversion.selected = None;
                    self.bible_message = None;
                }
                self.set_bible(opening.path, stamp, loaded);
                if let Then::Choose(pick, _) = opening.then {
                    self.choose_scripture(pick);
                }
            }
            Err(error) => self.could_not_open(&opening.then, &opening.name, &error),
        }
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
        let selected = self
            .bible_file
            .as_ref()
            .filter(|f| {
                self.bible
                    .as_ref()
                    .is_some_and(|(active, _)| *active == f.id)
            })
            .map(|f| f.path.clone());
        let request = Request::new(query.clone(), selected.clone(), paths);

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
            rows.push((story_pick(story), None, label, String::new()));
        }
        let mut more = 0;
        let mut elsewhere = false;
        for group in answer.iter().flat_map(|a| &a.groups) {
            let other = selected.as_ref() != Some(&group.path);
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
            self.choose_result(ui.ctx(), pick, path);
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
        let file = format!("{preferred}.fsb");
        let preferred = paths
            .iter()
            .find(|p| p.ends_with(&file))
            .map(|p| (*p).clone());
        let paths = paths.iter().map(|p| (*p).clone()).collect();
        Request::new(query.into(), preferred, paths)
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
        assert_eq!(answer.groups[0].name, "english");
        assert_eq!(answer.groups[0].found.total, 1);

        let answer = library.answer(request("hireling", "english", &paths));
        assert_eq!(answer.groups.len(), 1);
        assert_eq!(answer.groups[0].name, "other");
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

    /// Runs the UI thread's polling until `done`, or fails.
    fn wait_until(app: &mut CanticleApp, mut done: impl FnMut(&mut CanticleApp) -> bool) {
        for _ in 0..500 {
            app.poll_bible_find();
            if done(app) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the Bible worker did not answer");
    }

    /// A later save than the one the app read. Windows can give two writes a few
    /// milliseconds apart the same modification time.
    fn replace_bible(path: &Path, text: &str) {
        std::fs::write(path, text).unwrap();
        set_modified(path, SystemTime::now() + std::time::Duration::from_secs(5));
    }

    /// The first send after a change is refused while the file is read again.
    fn wait_for_reread(app: &mut CanticleApp) {
        wait_until(app, |app| {
            !app.bible_file.as_ref().is_some_and(|f| f.is_reading())
        });
    }

    fn set_modified(path: &Path, time: SystemTime) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(time)
            .unwrap();
    }

    fn pickers(app: &CanticleApp) -> (String, i64, i64, i64) {
        (
            app.scripture_book.clone(),
            app.scripture_chapter,
            app.scripture_verse_start,
            app.scripture_verse_end,
        )
    }

    #[test]
    fn a_hit_whose_bible_will_not_open_changes_nothing() {
        let dir = temp_dir();
        let good = write_bible(&dir, "good", "x");
        let broken = dir.join("broken.fsb");
        std::fs::write(&broken, "not json").unwrap();
        let ctx = egui::Context::default();
        let mut app = CanticleApp::new();
        app.bible = Some(canticle_store::load_bible(&good).unwrap());
        app.scripture_message = None;
        let before = pickers(&app);

        app.choose_result(&ctx, pick("JHN", 10, 11, 11), Some(broken));
        wait_until(&mut app, |app| app.scripture_message.is_some());

        assert_eq!(pickers(&app), before);
        assert_eq!(app.bible.as_ref().unwrap().0, "good");
        assert!(app
            .scripture_message
            .as_deref()
            .unwrap()
            .contains("Nothing was changed"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_hit_in_another_bible_opens_it_off_the_ui_thread() {
        let dir = temp_dir();
        let good = write_bible(&dir, "good", "x");
        let other = write_bible(&dir, "other", "y");
        let ctx = egui::Context::default();
        let mut app = CanticleApp::new();
        app.bible = Some(canticle_store::load_bible(&good).unwrap());

        app.choose_result(&ctx, pick("JHN", 10, 11, 11), Some(other));
        assert_eq!(app.bible.as_ref().unwrap().0, "good", "not read here");
        wait_until(&mut app, |app| app.bible.as_ref().unwrap().0 == "other");

        assert_eq!(pickers(&app), ("JHN".to_owned(), 10, 11, 11));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_slow_open_does_not_undo_what_was_chosen_since() {
        let dir = temp_dir();
        let good = write_bible(&dir, "good", "x");
        let other = write_bible(&dir, "other", "y");
        let ctx = egui::Context::default();
        let mut app = CanticleApp::new();
        app.bible = Some(canticle_store::load_bible(&good).unwrap());

        app.choose_result(&ctx, pick("JHN", 10, 11, 11), Some(other));
        app.choose_scripture(pick("LUK", 15, 11, 32));
        wait_until(&mut app, |app| !app.bible_find.is_opening());

        assert_eq!(app.bible.as_ref().unwrap().0, "good");
        assert_eq!(pickers(&app), ("LUK".to_owned(), 15, 11, 32));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn names_are_read_off_the_ui_thread_and_failures_remembered() {
        let dir = temp_dir();
        let good = write_bible(&dir, "good", "x");
        let broken = dir.join("broken.fsb");
        std::fs::write(&broken, "not json").unwrap();
        let stamp = modified(&broken).unwrap();
        let ctx = egui::Context::default();
        let mut app = CanticleApp::new();

        assert_eq!(app.bible_find.bible_name(&ctx, &broken), None);
        assert_eq!(
            app.bible_find.bible_name(&ctx, &good),
            None,
            "not read here"
        );
        wait_until(&mut app, |app| {
            app.bible_find.bible_name(&ctx, &good).as_deref() == Some("good")
        });

        // Same modification time: the failure stands and the file is not read again.
        std::fs::rename(write_bible(&dir, "fixed", "x"), &broken).unwrap();
        set_modified(&broken, stamp);
        app.bible_find.bible_name(&ctx, &broken);
        std::thread::sleep(std::time::Duration::from_millis(100));
        app.poll_bible_find();
        assert_eq!(app.bible_find.bible_name(&ctx, &broken), None);

        set_modified(&broken, stamp + std::time::Duration::from_secs(5));
        wait_until(&mut app, |app| {
            app.bible_find.bible_name(&ctx, &broken).as_deref() == Some("fixed")
        });
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_search_remembers_a_file_it_could_not_read() {
        let dir = temp_dir();
        let path = dir.join("a.fsb");
        std::fs::write(&path, "not json").unwrap();
        let stamp = modified(&path).unwrap();
        let mut library = Library::default();
        assert_eq!(
            library.answer(request("shepherd", "a", &[&path])).searched,
            0
        );

        write_bible(&dir, "a", "shepherd");
        set_modified(&path, stamp);
        assert_eq!(
            library.answer(request("shepherd", "a", &[&path])).searched,
            0
        );
        set_modified(&path, stamp + std::time::Duration::from_secs(5));
        assert_eq!(
            library.answer(request("shepherd", "a", &[&path])).searched,
            1
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn replacing_a_bible_file_makes_the_old_results_stale() {
        let dir = temp_dir();
        let path = write_bible(&dir, "a", "old words");
        let before = Request::new("words".into(), Some(path.clone()), vec![path.clone()]);
        set_modified(&path, SystemTime::now() + std::time::Duration::from_secs(5));
        let after = Request::new("words".into(), Some(path.clone()), vec![path.clone()]);
        assert_ne!(before, after);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A throwaway library whose `Bibles/a.fsb` the app loads as it starts.
    fn library(text: &str) -> (PathBuf, PathBuf, CanticleApp) {
        let dir = temp_dir();
        let paths = canticle_store::DataPaths {
            config_dir: dir.clone(),
            data_dir: dir.clone(),
        };
        super::super::library_actions::initialize(&paths).unwrap();
        std::fs::create_dir_all(dir.join("Bibles")).unwrap();
        let bible = write_bible(&dir.join("Bibles"), "a", text);
        let mut app = CanticleApp::with_config(Some(&dir), false);
        app.choose_scripture(pick("JHN", 10, 11, 11));
        (dir, bible, app)
    }

    fn library_text(dir: &Path) -> String {
        std::fs::read_dir(dir.join("Shows"))
            .unwrap()
            .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect()
    }

    #[test]
    fn a_replaced_bible_file_is_what_gets_inserted() {
        let (dir, bible, mut app) = library("old words");
        let new = std::fs::read_to_string(&bible)
            .unwrap()
            .replace("old words", "new words");
        replace_bible(&bible, &new);

        let message = app.insert_scripture_show();
        assert!(message.contains("Nothing was sent"), "{message}");
        assert!(!library_text(&dir).contains("words"), "not from memory");
        wait_for_reread(&mut app);
        app.insert_scripture_show();

        let text = library_text(&dir);
        assert!(text.contains("new words"), "inserted from the file");
        assert!(!text.contains("old words"), "never from the old copy");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// `:` cannot be in a Windows filename, and a passage is named like `John 10:11`.
    #[test]
    fn an_inserted_passage_has_a_filename_every_platform_accepts() {
        let (dir, _bible, mut app) = library("old words");

        let message = app.insert_scripture_show();

        assert!(dir.join("Shows/John 10-11.show").is_file(), "{message}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_bible_file_that_cannot_be_read_inserts_nothing() {
        let (dir, bible, mut app) = library("old words");
        replace_bible(&bible, "half a fi");

        app.insert_scripture_show();
        wait_for_reread(&mut app);
        let message = app.insert_scripture_show();

        assert!(message.contains("Couldn't read a"), "{message}");
        assert!(message.contains("Nothing was sent"), "{message}");
        assert!(!library_text(&dir).contains("old words"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_replaced_bible_file_is_what_the_cue_window_sends() {
        let (dir, bible, mut app) = library("old words");
        app.cue_verse("JHN", 10, 11, 11);
        let new = std::fs::read_to_string(&bible)
            .unwrap()
            .replace("old words", "new words");
        replace_bible(&bible, &new);

        app.present_cued();
        assert!(!library_text(&dir).contains("words"), "not from memory");
        wait_for_reread(&mut app);
        app.present_cued();

        let text = library_text(&dir);
        assert!(text.contains("new words") && !text.contains("old words"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn scripture_frame(
        app: &mut CanticleApp,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> Vec<(String, egui::Pos2)> {
        fn collect(shape: &egui::Shape, out: &mut Vec<(String, egui::Pos2)>) {
            match shape {
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, out)),
                egui::Shape::Text(text) => out.push((
                    text.galley.text().to_owned(),
                    text.visual_bounding_rect().center(),
                )),
                _ => {}
            }
        }
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 800.0),
            )),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| app.show_scripture_tab(ui));
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut texts);
        }
        output.textures_delta.clear();
        texts
    }

    fn click_insert(app: &mut CanticleApp, ctx: &egui::Context) {
        scripture_frame(app, ctx, Vec::new());
        let texts = scripture_frame(app, ctx, Vec::new());
        let pos = texts
            .iter()
            .find(|(text, _)| text == "Insert as item")
            .expect("the button")
            .1;
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        scripture_frame(app, ctx, vec![egui::Event::PointerMoved(pos), button(true)]);
        scripture_frame(app, ctx, vec![button(false)]);
    }

    #[test]
    fn insert_waits_while_another_translation_is_opening() {
        let (dir, bible, mut app) = library("old words");
        let other = write_bible(bible.parent().unwrap(), "b", "picked words");
        let ctx = egui::Context::default();
        // No job is sent, so the Bible stays "opening" for as long as the test needs.
        app.bible_find.opening = Some(Opening {
            path: other,
            name: "b".into(),
            then: Then::Menu,
        });

        click_insert(&mut app, &ctx);
        app.insert_scripture_show();
        app.cue_verse("JHN", 10, 11, 11);
        app.present_cued();
        assert!(
            !library_text(&dir).contains("old words"),
            "the previous translation must not be sent"
        );

        app.bible_find.opening = None;
        click_insert(&mut app, &ctx);
        assert!(library_text(&dir).contains("old words"), "the click works");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_hit_from_another_file_with_the_same_id_opens_that_file() {
        let (dir, bible, mut app) = library("old words");
        let copy = bible.with_file_name("z.fsb");
        std::fs::write(
            &copy,
            std::fs::read_to_string(&bible)
                .unwrap()
                .replace("old words", "fresh words"),
        )
        .unwrap();
        let ctx = egui::Context::default();
        app.bible_find.query = "fresh".into();
        for _ in 0..500 {
            let texts = scripture_frame(&mut app, &ctx, Vec::new());
            if let Some((_, pos)) = texts.iter().find(|(t, _)| t.contains("fresh words")) {
                let button = |pressed| egui::Event::PointerButton {
                    pos: *pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                };
                let down = vec![egui::Event::PointerMoved(*pos), button(true)];
                scripture_frame(&mut app, &ctx, down);
                scripture_frame(&mut app, &ctx, vec![button(false)]);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        wait_until(&mut app, |app| !app.bible_find.is_opening());

        app.insert_scripture_show();

        assert!(library_text(&dir).contains("fresh words"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_menu_choice_that_will_not_open_says_so_and_changes_nothing() {
        let (dir, bible, mut app) = library("old words");
        let broken = bible.with_file_name("broken.fsb");
        std::fs::write(&broken, "not json").unwrap();
        app.youversion.selected = Some(111);

        app.pick_local_bible(broken);
        wait_until(&mut app, |app| !app.bible_find.is_opening());

        assert_eq!(app.youversion.selected, Some(111));
        assert!(app
            .bible_message
            .as_deref()
            .unwrap()
            .contains("Nothing was changed"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_menu_choice_is_read_off_the_ui_thread_and_blocks_sending_until_then() {
        let (dir, bible, mut app) = library("old words");
        let other = write_bible(bible.parent().unwrap(), "b", "picked words");
        app.youversion.selected = Some(111);

        app.pick_local_bible(other);

        assert_eq!(app.bible.as_ref().unwrap().0, "a", "not read here");
        assert_eq!(app.youversion.selected, Some(111));
        app.insert_scripture_show();
        assert!(!library_text(&dir).contains("words"));

        wait_until(&mut app, |app| app.bible.as_ref().unwrap().0 == "b");
        assert_eq!(app.youversion.selected, None);
        app.insert_scripture_show();
        assert!(library_text(&dir).contains("picked words"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_renamed_translation_in_the_same_file_is_not_sent_unseen() {
        let (dir, bible, mut app) = library("old words");
        let replaced = std::fs::read_to_string(&bible)
            .unwrap()
            .replace("\"name\":\"a\"", "\"name\":\"Another\"")
            .replace("old words", "other words");
        replace_bible(&bible, &replaced);

        app.insert_scripture_show();
        wait_for_reread(&mut app);
        let message = app.insert_scripture_show();

        assert!(message.contains("now holds Another"), "{message}");
        assert!(!library_text(&dir).contains("words"));
        app.insert_scripture_show();
        assert!(library_text(&dir).contains("other words"), "once told");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_story_fills_its_whole_passage() {
        let creation = find_stories("creation", 1)[0];
        let mut app = CanticleApp::new();
        app.choose_scripture(story_pick(&creation));
        assert_eq!(pickers(&app), ("GEN".to_owned(), 1, 1, 3));
        assert_eq!(app.scripture_last_chapter(), 2);
        assert!(app.is_chosen(&story_pick(&creation)));

        // Choosing another chapter by hand leaves the story behind.
        app.scripture_chapter = 5;
        assert_eq!(app.scripture_last_chapter(), 5);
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

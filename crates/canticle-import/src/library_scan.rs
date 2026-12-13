//! Read-only discovery of local presentation libraries and their lyric content.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{ensure, Context, Result};
use canticle_model::{
    Item, Layout, LayoutCursor, Line, Show, ShowMeta, ShowSettings, Slide, SlideData, TextRun,
    Timestamps,
};
use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;
use serde_json::Value;

use crate::{opensong::opensong_to_show, propresenter::pro6_to_show, rtf::rtf_to_text, songselect};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SourceApp {
    ProPresenter,
    OpenLp,
    OpenSong,
    EasyWorship,
    FreeShow,
    SongSelect,
}

impl SourceApp {
    pub const fn name(self) -> &'static str {
        match self {
            Self::ProPresenter => "ProPresenter",
            Self::OpenLp => "OpenLP",
            Self::OpenSong => "OpenSong",
            Self::EasyWorship => "EasyWorship",
            Self::FreeShow => "FreeShow",
            Self::SongSelect => "SongSelect",
        }
    }

    const fn origin(self) -> &'static str {
        match self {
            Self::ProPresenter => "propresenter",
            Self::OpenLp => "openlp",
            Self::OpenSong => "opensong",
            Self::EasyWorship => "easyworship",
            Self::FreeShow => "freeshow",
            Self::SongSelect => "songselect",
        }
    }
}

const UNSUPPORTED: &str = "Not yet importable";

#[derive(Debug, Clone)]
pub struct FoundLibrary {
    pub app: SourceApp,
    pub path: PathBuf,
    pub song_count: usize,
    pub detail: String,
}

impl FoundLibrary {
    pub fn is_importable(&self) -> bool {
        !self.detail.starts_with(UNSUPPORTED)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SongSection {
    pub label: String,
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedSong {
    pub title: String,
    pub author: Option<String>,
    pub ccli: Option<String>,
    pub copyright: Option<String>,
    pub key: Option<String>,
    pub sections: Vec<SongSection>,
}

#[derive(Debug, Default)]
pub struct LibrarySongs {
    pub songs: Vec<ImportedSong>,
    pub skipped: usize,
}

const PRO_DEPTH: usize = 4;
const OPENSONG_DEPTH: usize = 3;
const FREE_SHOW_CONFIG: &str = "Library/Application Support/freeshow";

pub fn scan(home: &Path) -> Vec<FoundLibrary> {
    scan_with_freeshow_dirs(home, &[])
}

/// Extra FreeShow locations may be either data roots or their Shows folders.
pub fn scan_with_freeshow_dirs(home: &Path, extra_dirs: &[PathBuf]) -> Vec<FoundLibrary> {
    let Ok(root) = home.canonicalize() else {
        return Vec::new();
    };
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |app, path, song_count, detail: String| {
        if song_count > 0 && seen.insert((app, PathBuf::from(&path))) {
            found.push(FoundLibrary {
                app,
                path,
                song_count,
                detail,
            });
        }
    };

    let mut pro_roots = vec![
        root.join("Documents/ProPresenter6"),
        root.join("Documents/ProPresenter/Libraries"),
    ];
    for vendor in ["RenewedVision", "Renewed Vision"] {
        let support = root.join("Library/Application Support").join(vendor);
        if safe_metadata(&root, &support).is_some_and(|m| m.is_dir()) {
            pro_roots.extend(entries(&support).into_iter().filter(|path| {
                path.file_name().is_some_and(|name| {
                    name.to_string_lossy()
                        .to_ascii_lowercase()
                        .starts_with("propresenter")
                })
            }));
        }
    }
    for path in pro_roots {
        if !safe_metadata(&root, &path).is_some_and(|m| m.is_dir()) {
            continue;
        }
        let files = collect_files(&path, PRO_DEPTH, |file| {
            extension(file, "pro6") || extension(file, "pro")
        });
        let pro6 = files.iter().filter(|file| extension(file, "pro6")).count();
        let modern = files.len() - pro6;
        let detail = match (pro6, modern) {
            (_, 0) => String::new(),
            (0, _) => format!("{UNSUPPORTED} · ProPresenter 7 (.pro)"),
            _ => format!("{pro6} importable · {modern} ProPresenter 7 (.pro) files unsupported"),
        };
        add(SourceApp::ProPresenter, path, files.len(), detail);
    }

    let support = root.join("Library/Application Support");
    if safe_metadata(&root, &support).is_some_and(|m| m.is_dir()) {
        for openlp_dir in entries(&support)
            .into_iter()
            .filter(|path| file_name_is(path, "openlp"))
        {
            for relative in ["data/songs/songs.sqlite", "songs/songs.sqlite"] {
                let path = openlp_dir.join(relative);
                if safe_metadata(&root, &path).is_some_and(|m| m.is_file()) {
                    let count = count_rows(&path, "songs").unwrap_or(0);
                    add(SourceApp::OpenLp, path, count, String::new());
                }
            }
        }
    }

    let path = root.join("Documents/OpenSong/Songs");
    if safe_metadata(&root, &path).is_some_and(|m| m.is_dir()) {
        let count = collect_files(&path, OPENSONG_DEPTH, opensong_file).len();
        add(SourceApp::OpenSong, path, count, String::new());
    }

    for (path, depth) in [
        (root.join("Downloads"), 1),
        (root.join("Documents/SongSelect"), 4),
    ] {
        if safe_metadata(&root, &path).is_some_and(|m| m.is_dir()) {
            let count = collect_files(&path, depth, songselect::is_download).len();
            add(SourceApp::SongSelect, path, count, String::new());
        }
    }

    let documents = root.join("Documents");
    if safe_metadata(&root, &documents).is_some_and(|m| m.is_dir()) {
        let mut databases = collect_files(&documents, 4, easy_database_name);
        for folder in entries(&documents).into_iter().filter(|path| {
            path.file_name().is_some_and(|name| {
                let name = name.to_string_lossy().to_ascii_lowercase();
                name.starts_with("easyworship") || name == "softouch"
            })
        }) {
            if safe_metadata(&root, &folder).is_some_and(|m| m.is_dir()) {
                databases.extend(collect_files(&folder, 6, easy_database_name));
            }
        }
        databases.sort();
        databases.dedup();
        let mut profiles = HashSet::new();
        // Prefer Songs.db when both metadata and lyrics are present.
        databases.sort_by_key(|path| !file_name_is(path, "Songs.db"));
        for path in databases {
            if let Ok((count, detail)) = easy_library_info(&path) {
                if count > 0 && profiles.insert(path.parent().map(Path::to_path_buf)) {
                    add(SourceApp::EasyWorship, path, count, detail);
                }
            }
        }
    }

    for data_dir in [root.join("Documents/FreeShow"), root.join(FREE_SHOW_CONFIG)]
        .into_iter()
        .chain(extra_dirs.iter().cloned())
    {
        let path = if file_name_is(&data_dir, "Shows") {
            data_dir
        } else {
            data_dir.join("Shows")
        };
        // Default locations stay within home. An explicit external root is also allowed.
        let path = path
            .strip_prefix(home)
            .map_or_else(|_| path.clone(), |relative| root.join(relative));
        let safe = if path.starts_with(&root) {
            safe_metadata(&root, &path).is_some_and(|m| m.is_dir())
        } else {
            safe_absolute(&path).is_some_and(|m| m.is_dir())
        };
        if safe {
            let count = collect_files(&path, 0, |file| extension(file, "show")).len();
            add(SourceApp::FreeShow, path, count, String::new());
        }
    }
    found
}

/// The data root specified by FreeShow's Electron config, if present.
pub fn configured_freeshow_dir(home: &Path) -> Option<PathBuf> {
    let root = home.canonicalize().ok()?;
    let path = root.join(FREE_SHOW_CONFIG).join("config.json");
    if !safe_metadata(&root, &path)?.is_file() {
        return None;
    }
    let raw = fs::read(path).ok()?;
    let config: Value = serde_json::from_slice(&raw).ok()?;
    let path = PathBuf::from(config.get("dataPath")?.as_str()?);
    path.is_absolute().then_some(path)
}

fn safe_metadata(root: &Path, path: &Path) -> Option<fs::Metadata> {
    let mut current = root.to_path_buf();
    let mut metadata = fs::symlink_metadata(root).ok()?;
    for component in path.strip_prefix(root).ok()?.components() {
        let Component::Normal(name) = component else {
            return None;
        };
        current.push(name);
        metadata = fs::symlink_metadata(&current).ok()?;
        if metadata.file_type().is_symlink() {
            return None;
        }
    }
    Some(metadata)
}

fn safe_absolute(path: &Path) -> Option<fs::Metadata> {
    let root = path.ancestors().last()?;
    if !root.is_absolute() {
        return None;
    }
    safe_metadata(root, path)
}

fn entries(path: &Path) -> Vec<PathBuf> {
    fs::read_dir(path)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .collect()
}

fn collect_files(path: &Path, depth: usize, matches: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    fn visit(
        path: &Path,
        depth: usize,
        matches: &impl Fn(&Path) -> bool,
        files: &mut Vec<PathBuf>,
    ) {
        for entry in fs::read_dir(path).into_iter().flatten().flatten() {
            if entry.file_name().as_encoded_bytes().starts_with(b".") {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let entry_path = entry.path();
            if kind.is_dir() && depth > 0 {
                visit(&entry_path, depth - 1, matches, files);
            } else if kind.is_file() && matches(&entry_path) {
                files.push(entry_path);
            }
        }
    }

    let mut files = Vec::new();
    visit(path, depth, &matches, &mut files);
    files.sort();
    files
}

fn extension(path: &Path, ext: &str) -> bool {
    path.extension()
        .is_some_and(|name| name.eq_ignore_ascii_case(ext))
}

fn file_name_is(path: &Path, expected: &str) -> bool {
    path.file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(expected))
}

fn opensong_file(path: &Path) -> bool {
    path.extension().is_none() || extension(path, "xml") || extension(path, "opensong")
}

fn easy_database_name(path: &Path) -> bool {
    ["Songs.db", "SongsWords.db", "SongWords.db"]
        .iter()
        .any(|name| file_name_is(path, name))
}

/// Reads supported songs from a detected library in presentation order.
pub fn read_songs(lib: &FoundLibrary) -> Result<Vec<ImportedSong>> {
    Ok(read_songs_with_skips(lib)?.songs)
}

/// Includes the number of unreadable or lyricless records so bulk imports can report them.
pub fn read_songs_with_skips(lib: &FoundLibrary) -> Result<LibrarySongs> {
    ensure!(lib.is_importable(), "{}", lib.detail);
    let metadata =
        safe_absolute(&lib.path).context("Library location is missing or is a symbolic link")?;
    match lib.app {
        SourceApp::OpenLp | SourceApp::EasyWorship => {
            ensure!(metadata.is_file(), "Expected a song database file");
            match lib.app {
                SourceApp::OpenLp => read_openlp(&lib.path),
                _ => read_easyworship(&lib.path),
            }
        }
        _ => {
            ensure!(metadata.is_dir(), "Expected a song library folder");
            let files = match lib.app {
                SourceApp::ProPresenter => {
                    collect_files(&lib.path, PRO_DEPTH, |file| extension(file, "pro6"))
                }
                SourceApp::OpenSong => collect_files(&lib.path, OPENSONG_DEPTH, opensong_file),
                SourceApp::FreeShow => collect_files(&lib.path, 0, |file| extension(file, "show")),
                SourceApp::SongSelect => {
                    let depth = if file_name_is(&lib.path, "Downloads") {
                        1
                    } else {
                        4
                    };
                    collect_files(&lib.path, depth, songselect::is_download)
                }
                _ => unreachable!(),
            };
            let mut result = LibrarySongs::default();
            for path in files {
                result.push(read_song_file(lib.app, &path).ok().flatten());
            }
            Ok(result)
        }
    }
}

impl LibrarySongs {
    fn push(&mut self, song: Option<ImportedSong>) {
        match song {
            Some(song) if !song.title.trim().is_empty() && !song.sections.is_empty() => {
                self.songs.push(song)
            }
            _ => self.skipped += 1,
        }
    }
}

fn read_song_file(app: SourceApp, path: &Path) -> Result<Option<ImportedSong>> {
    ensure!(
        safe_absolute(path).is_some_and(|m| m.is_file()),
        "Song file is no longer available"
    );
    if app == SourceApp::SongSelect {
        return songselect::read_song(path).map(Some);
    }
    let raw = fs::read_to_string(path)?;
    let file_stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let show = match app {
        SourceApp::ProPresenter => {
            let mut show = pro6_to_show(&raw, &file_stem)?;
            if let Some(root) = first_xml_element(&raw) {
                show.meta.title = xml_attr(&root, "CCLISongTitle");
                show.meta.author = xml_attr(&root, "CCLIAuthor");
                show.meta.ccli = xml_attr(&root, "CCLISongNumber");
            }
            show
        }
        SourceApp::OpenSong => opensong_to_show(&raw)?,
        SourceApp::FreeShow => serde_json::from_str::<(String, Show)>(&raw)?.1,
        _ => unreachable!(),
    };
    let mut song = song_from_show(&show, &file_stem);
    if app == SourceApp::ProPresenter {
        // ProPresenter may use several original slides in one named lyric section.
        let mut combined: Vec<SongSection> = Vec::new();
        for section in song.sections {
            match combined.last_mut() {
                Some(last) if !section.label.is_empty() && last.label == section.label => {
                    last.lines.extend(section.lines)
                }
                _ => combined.push(section),
            }
        }
        song.sections = combined;
    }
    Ok(Some(song))
}

fn first_xml_element(xml: &str) -> Option<BytesStart<'_>> {
    let mut reader = Reader::from_str(xml);
    loop {
        match reader.read_event().ok()? {
            Event::Start(event) | Event::Empty(event) => return Some(event),
            Event::Eof => return None,
            _ => {}
        }
    }
}

#[allow(deprecated)]
fn xml_attr(element: &BytesStart<'_>, key: &str) -> Option<String> {
    let attr = element.try_get_attribute(key).ok()??;
    clean_string(&attr.unescape_value().ok()?)
}

fn song_from_show(show: &Show, fallback_title: &str) -> ImportedSong {
    let mut sections = Vec::new();
    if let Some(layout) = LayoutCursor::new(show).and_then(|cursor| cursor.layout(show)) {
        for entry in &layout.slides {
            if entry.disabled == Some(true) {
                continue;
            }
            let Some(slide) = show.slides.get(&entry.id) else {
                continue;
            };
            let label = slide
                .group
                .clone()
                .or_else(|| slide.global_group.as_deref().map(section_name))
                .unwrap_or_default();
            let mut lines = slide_lines(slide);
            // OpenSong children are stored on the parent. In FreeShow a layout may
            // also include children explicitly. Prefer those occurrences when present.
            if let Some(children) = &slide.children {
                for child in children {
                    if !layout.slides.iter().any(|entry| entry.id == *child) {
                        lines.extend(show.slides.get(child).into_iter().flat_map(slide_lines));
                    }
                }
            }
            if !lines.is_empty() {
                sections.push(SongSection { label, lines });
            }
        }
    }
    ImportedSong {
        title: show
            .meta
            .title
            .as_deref()
            .and_then(clean_string)
            .or_else(|| clean_string(&show.name))
            .unwrap_or_else(|| fallback_title.to_string()),
        author: show.meta.author.as_deref().and_then(clean_string),
        ccli: show.meta.ccli.as_deref().and_then(clean_string),
        copyright: show.meta.copyright.as_deref().and_then(clean_string),
        key: show.meta.key.as_deref().and_then(clean_string),
        sections,
    }
}

fn slide_lines(slide: &Slide) -> Vec<String> {
    slide
        .items
        .iter()
        .filter_map(|item| item.lines.as_ref())
        .flatten()
        .flat_map(|line| {
            let text: String = line.text.iter().map(|run| run.value.as_str()).collect();
            lyric_lines(&text)
        })
        .collect()
}

fn clean_string(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn lyric_lines(text: &str) -> Vec<String> {
    text.split(['\r', '\n', '\u{2028}'])
        .filter_map(clean_string)
        .filter(|line| line != "[--}{--]")
        .collect()
}

pub(crate) fn section_name(label: &str) -> String {
    let (prefix, number) = label.split_at(
        label
            .find(|ch: char| ch.is_ascii_digit())
            .unwrap_or(label.len()),
    );
    let name = match prefix.trim().to_ascii_lowercase().as_str() {
        "v" | "verse" => "Verse",
        "c" | "chorus" => "Chorus",
        "b" | "bridge" => "Bridge",
        "p" | "pc" | "pre_chorus" | "pre-chorus" | "pre chorus" | "prechorus" => "Pre-Chorus",
        "i" | "intro" => "Intro",
        "o" | "outro" => "Outro",
        "e" | "ending" => "Ending",
        "t" | "tag" => "Tag",
        _ => return label.to_owned(),
    };
    if number.is_empty() {
        name.to_owned()
    } else {
        format!("{name} {number}")
    }
}

/// Pack each section into two-line slides, keeping section labels and play order.
pub fn song_to_show(song: &ImportedSong, app: SourceApp) -> Show {
    if app == SourceApp::SongSelect {
        return songselect::song_to_show(song, songselect::LINES_PER_SLIDE);
    }
    build_song_show(song, app, 2)
}

pub(crate) fn build_song_show(song: &ImportedSong, app: SourceApp, lines_per_slide: usize) -> Show {
    let mut slides = HashMap::new();
    let mut order = Vec::new();
    for (index, section) in song.sections.iter().enumerate() {
        let label = clean_string(&section.label).unwrap_or_else(|| format!("Verse {}", index + 1));
        let chunk_size = if lines_per_slide == 0 {
            section.lines.len().max(1)
        } else {
            lines_per_slide
        };
        let first = order.len() + 1;
        let section_size = section.lines.len().div_ceil(chunk_size);
        for (part, lines) in section.lines.chunks(chunk_size).enumerate() {
            let id = format!("slide-{}", order.len() + 1);
            let lyric_lines = lines
                .iter()
                .map(|text| Line {
                    align: String::new(),
                    text: vec![TextRun {
                        value: text.clone(),
                        style: String::new(),
                        custom_type: None,
                        source_dynamic_key: None,
                    }],
                    chords: None,
                })
                .collect();
            let item = Item {
                style: "left:50px;top:120px;width:1820px;height:840px;".into(),
                lines: Some(lyric_lines),
                item_type: Some(canticle_model::ItemType::Text),
                ..Default::default()
            };
            slides.insert(
                id.clone(),
                Slide {
                    id: None,
                    group: Some(label.clone()),
                    color: None,
                    global_group: Some(label.to_lowercase()),
                    locked: None,
                    settings: Default::default(),
                    children: (part == 0).then(|| {
                        (first + 1..first + section_size)
                            .map(|index| format!("slide-{index}"))
                            .collect()
                    }),
                    notes: String::new(),
                    items: vec![item],
                    timeline: None,
                    custom_dynamic_values: None,
                    extra: Default::default(),
                },
            );
            order.push(SlideData {
                id,
                disabled: None,
                parent: None,
                children: None,
                color: None,
                next_timer: None,
                transition: None,
                media_transition: None,
                filter: None,
                end: None,
                timer: None,
                background: None,
                overlays: None,
                effects: None,
                audio: None,
                actions: None,
                bindings: None,
                break_duration: None,
                extra: Default::default(),
            });
        }
    }
    let layout = Layout {
        id: None,
        name: "Default".into(),
        notes: String::new(),
        timeline: None,
        recording: None,
        slides: order,
    };
    Show {
        name: song.title.clone(),
        id: None,
        origin: Some(app.origin().into()),
        private: None,
        locked: None,
        category: Some(app.name().into()),
        quick_access: None,
        reference: None,
        settings: ShowSettings {
            active_layout: "default".into(),
            ..Default::default()
        },
        timestamps: Timestamps {
            created: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |time| time.as_millis() as i64),
            ..Default::default()
        },
        metadata: None,
        meta: ShowMeta {
            title: Some(song.title.clone()),
            author: song.author.clone(),
            ccli: song.ccli.clone(),
            copyright: song.copyright.clone(),
            key: song.key.clone(),
            ..Default::default()
        },
        slides,
        layouts: HashMap::from([("default".into(), layout)]),
        media: HashMap::new(),
        midi: None,
        extra: Default::default(),
    }
}

#[cfg(target_os = "macos")]
const SQLITE: &str = "/usr/bin/sqlite3";
#[cfg(not(target_os = "macos"))]
const SQLITE: &str = "sqlite3";
/// An empty init file for `sqlite3 -init`, so no ~/.sqliterc runs.
#[cfg(windows)]
const NULL_DEVICE: &str = "NUL";
#[cfg(not(windows))]
const NULL_DEVICE: &str = "/dev/null";

fn sqlite_rows(path: &Path, query: &str) -> Result<Vec<Value>> {
    ensure!(
        safe_absolute(path).is_some_and(|m| m.is_file()),
        "Database is missing or is a symbolic link"
    );
    // immutable also prevents creation of WAL/SHM sidecars beside the source.
    let mut uri = String::from("file:");
    // SQLite URIs use forward slashes, and a Windows drive path is written "/C:/...".
    #[cfg(windows)]
    let path_bytes = {
        let text = path.to_string_lossy().replace('\\', "/");
        let text = text.strip_prefix("//?/").map(str::to_owned).unwrap_or(text);
        if text.as_bytes().get(1) == Some(&b':') {
            format!("/{text}")
        } else {
            text
        }
        .into_bytes()
    };
    #[cfg(not(windows))]
    let path_bytes = path.as_os_str().as_encoded_bytes().to_vec();
    for &byte in &path_bytes {
        if byte.is_ascii_alphanumeric() || b"/-._~:".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            use std::fmt::Write;
            write!(uri, "%{byte:02X}")?;
        }
    }
    uri.push_str("?mode=ro&immutable=1");
    let output = Command::new(SQLITE)
        .args([
            "-batch",
            "-bail",
            "-init",
            NULL_DEVICE,
            "-safe",
            "-readonly",
            "-json",
        ])
        .arg(uri)
        .arg(format!("PRAGMA trusted_schema=OFF; {query}"))
        .output()
        .context("Could not start the system SQLite reader")?;
    ensure!(
        output.status.success(),
        "Could not read database: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    if output.stdout.is_empty() {
        return Ok(Vec::new());
    }
    Ok(serde_json::from_slice(&output.stdout)?)
}

fn count_rows(path: &Path, table: &str) -> Result<usize> {
    let rows = sqlite_rows(path, &format!("SELECT count(*) AS n FROM {table};"))?;
    Ok(rows[0]["n"].as_u64().unwrap_or(0) as usize)
}

fn columns(path: &Path, table: &str) -> Result<HashSet<String>> {
    let rows = sqlite_rows(
        path,
        &format!("SELECT lower(name) AS name FROM pragma_table_info('{table}');"),
    )?;
    Ok(rows
        .iter()
        .filter_map(|row| row["name"].as_str().map(str::to_owned))
        .collect())
}

fn column(columns: &HashSet<String>, names: &[&'static str]) -> Option<&'static str> {
    names.iter().copied().find(|name| columns.contains(*name))
}

fn optional_text(columns: &HashSet<String>, names: &[&'static str]) -> String {
    column(columns, names).map_or("NULL".into(), |name| format!("CAST({name} AS TEXT)"))
}

fn field(row: &Value, name: &str) -> Option<String> {
    row[name].as_str().and_then(clean_string)
}

fn read_openlp(path: &Path) -> Result<LibrarySongs> {
    let fields = columns(path, "songs")?;
    let ccli = optional_text(&fields, &["ccli_number", "ccli"]);
    let copyright = optional_text(&fields, &["copyright"]);
    let verse_order = optional_text(&fields, &["verse_order"]);
    let inline_author = optional_text(&fields, &["author"]);
    let rows = sqlite_rows(
        path,
        &format!(
            "SELECT id, title, lyrics, {ccli} AS ccli, {copyright} AS copyright, \
         {verse_order} AS verse_order, {inline_author} AS author FROM songs ORDER BY id;"
        ),
    )?;
    let author_fields = columns(path, "authors")?;
    let mut authors: HashMap<i64, Vec<String>> = HashMap::new();
    let has_author_links = !columns(path, "authors_songs")?.is_empty();
    if let Some(name) =
        column(&author_fields, &["display_name", "name"]).filter(|_| has_author_links)
    {
        let author_rows = sqlite_rows(
            path,
            &format!(
                "SELECT j.song_id, a.{name} AS author FROM authors_songs j \
             JOIN authors a ON a.id = j.author_id ORDER BY j.song_id, a.id;"
            ),
        )?;
        for row in author_rows {
            if let (Some(id), Some(author)) = (row["song_id"].as_i64(), field(&row, "author")) {
                let names = authors.entry(id).or_default();
                if !names.contains(&author) {
                    names.push(author);
                }
            }
        }
    }

    let mut songs = LibrarySongs::default();
    for row in rows {
        songs.push((|| {
            let title = field(&row, "title")?;
            let lyrics = row["lyrics"].as_str()?;
            let verse_order = row["verse_order"].as_str().unwrap_or_default();
            Some(ImportedSong {
                title,
                author: row["id"]
                    .as_i64()
                    .and_then(|id| authors.get(&id))
                    .map(|names| names.join(", "))
                    .or_else(|| field(&row, "author")),
                ccli: field(&row, "ccli"),
                copyright: field(&row, "copyright"),
                key: None,
                sections: openlp_sections(lyrics, verse_order).ok()?,
            })
        })());
    }
    Ok(songs)
}

fn openlp_sections(lyrics: &str, verse_order: &str) -> Result<Vec<SongSection>> {
    if !lyrics.trim_start().starts_with('<') {
        return Ok(text_sections(lyrics));
    }
    let mut reader = Reader::from_str(lyrics);
    let mut verses: Vec<(String, SongSection)> = Vec::new();
    let mut current: Option<(String, String)> = None;
    loop {
        match reader.read_event()? {
            Event::Start(event) if event.local_name().as_ref() == "verse" => {
                let mut name = xml_attr(&event, "name").unwrap_or_default();
                if name.is_empty() {
                    name = format!(
                        "{}{}",
                        xml_attr(&event, "type").unwrap_or_else(|| "v".into()),
                        xml_attr(&event, "label").unwrap_or_default()
                    );
                }
                current = Some((name, String::new()));
            }
            Event::End(event) if event.local_name().as_ref() == "verse" => {
                if let Some((name, text)) = current.take() {
                    let lines = lyric_lines(&text);
                    if !lines.is_empty() {
                        let label = section_name(&name);
                        let key = verse_key(&name);
                        match verses.iter_mut().find(|(existing, _)| existing == &key) {
                            Some((_, section)) => section.lines.extend(lines),
                            None => verses.push((key, SongSection { label, lines })),
                        }
                    }
                }
            }
            Event::Text(text) => {
                if let Some((_, verse)) = &mut current {
                    verse.push_str(&text);
                }
            }
            Event::CData(text) => {
                if let Some((_, verse)) = &mut current {
                    verse.push_str(&text);
                }
            }
            Event::GeneralRef(reference) => {
                if let Some((_, verse)) = &mut current {
                    if let Some(character) = reference.resolve_char_ref()? {
                        verse.push(character);
                    } else if let Some(value) =
                        quick_xml::escape::resolve_xml_entity(reference.as_ref())
                    {
                        verse.push_str(value);
                    }
                }
            }
            Event::Empty(event) if event.local_name().as_ref() == "br" => {
                if let Some((_, verse)) = &mut current {
                    verse.push('\n');
                }
            }
            Event::End(event) if matches!(event.local_name().as_ref(), "br" | "lines") => {
                if let Some((_, verse)) = &mut current {
                    verse.push('\n');
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let order: Vec<_> = verse_order
        .split_whitespace()
        .filter_map(|name| {
            let key = verse_key(name);
            verses
                .iter()
                .find(|(verse, _)| verse == &key)
                .map(|(_, section)| section.clone())
        })
        .collect();
    if order.is_empty() {
        Ok(verses.into_iter().map(|(_, section)| section).collect())
    } else {
        Ok(order)
    }
}

fn verse_key(name: &str) -> String {
    section_name(name)
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

struct EasySchema {
    metadata: Option<(&'static str, HashSet<String>)>,
    words: Option<(PathBuf, &'static str, HashSet<String>)>,
}

fn easy_schema(path: &Path) -> Result<EasySchema> {
    let mut schema = EasySchema {
        metadata: None,
        words: None,
    };
    for table in ["song", "songs"] {
        let fields = columns(path, table)?;
        if fields.contains("title") {
            if column(&fields, &["words", "lyrics", "song_words"]).is_some() {
                schema.words = Some((path.to_owned(), table, fields.clone()));
            }
            schema.metadata = Some((table, fields));
            break;
        }
    }
    let folder = path
        .parent()
        .context("EasyWorship database has no parent folder")?;
    let mut word_files = vec![path.to_owned()];
    word_files.extend(entries(folder).into_iter().filter(|file| {
        file != path
            && easy_database_name(file)
            && !file_name_is(file, "Songs.db")
            && safe_absolute(file).is_some_and(|m| m.is_file())
    }));
    for words in word_files {
        for table in ["word", "words"] {
            let Ok(fields) = columns(&words, table) else {
                continue;
            };
            if fields.contains("song_id") && column(&fields, &["words", "lyrics"]).is_some() {
                schema.words = Some((words, table, fields));
                return Ok(schema);
            }
        }
    }
    Ok(schema)
}

fn easy_library_info(path: &Path) -> Result<(usize, String)> {
    let schema = easy_schema(path)?;
    if let Some((words, table, fields)) = schema.words {
        let count = if fields.contains("song_id") {
            let rows = sqlite_rows(
                &words,
                &format!("SELECT count(DISTINCT song_id) AS n FROM {table};"),
            )?;
            rows[0]["n"].as_u64().unwrap_or(0) as usize
        } else {
            count_rows(&words, table)?
        };
        return Ok((count, String::new()));
    }
    if let Some((table, _)) = schema.metadata {
        return Ok((
            count_rows(path, table)?,
            format!("{UNSUPPORTED} · SongWords.db needed"),
        ));
    }
    Ok((0, String::new()))
}

fn read_easyworship(path: &Path) -> Result<LibrarySongs> {
    let schema = easy_schema(path)?;
    let (words_path, word_table, word_fields) = schema
        .words
        .context("EasyWorship song lyrics database is missing")?;
    let mut metadata = HashMap::new();
    if let Some((table, fields)) = schema.metadata {
        let author = optional_text(&fields, &["author"]);
        let ccli = optional_text(&fields, &["reference_number", "ccli_number", "ccli"]);
        let copyright = optional_text(&fields, &["copyright"]);
        let rows = sqlite_rows(path, &format!(
            "SELECT rowid AS id, title, {author} AS author, {ccli} AS ccli, {copyright} AS copyright FROM {table};"
        ))?;
        for row in rows {
            if let Some(id) = row["id"].as_i64() {
                metadata.insert(id, row);
            }
        }
    }

    let id = if word_fields.contains("song_id") {
        "song_id"
    } else {
        "rowid"
    };
    let lyrics = optional_text(&word_fields, &["words", "lyrics", "song_words"]);
    let rows = sqlite_rows(
        &words_path,
        &format!("SELECT {id} AS id, {lyrics} AS lyrics FROM {word_table} ORDER BY {id}, rowid;"),
    )?;
    let mut song_words: Vec<(i64, Vec<SongSection>)> = Vec::new();
    for row in rows {
        let Some(id) = row["id"].as_i64() else {
            continue;
        };
        let lyrics = row["lyrics"].as_str().unwrap_or_default();
        let sections = if lyrics.trim_start().starts_with("{\\rtf") {
            text_sections(&rtf_to_text(lyrics))
        } else {
            text_sections(lyrics)
        };
        match song_words.last_mut() {
            Some((last_id, last)) if *last_id == id => last.extend(sections),
            _ => song_words.push((id, sections)),
        }
    }
    let mut songs = LibrarySongs::default();
    for (id, sections) in song_words {
        let meta = metadata.get(&id).unwrap_or(&Value::Null);
        let title = field(meta, "title")
            .or_else(|| {
                sections
                    .first()
                    .and_then(|section| section.lines.first())
                    .cloned()
            })
            .unwrap_or_default();
        songs.push(Some(ImportedSong {
            title,
            author: field(meta, "author"),
            ccli: field(meta, "ccli"),
            copyright: field(meta, "copyright"),
            key: None,
            sections,
        }));
    }
    Ok(songs)
}

fn text_sections(text: &str) -> Vec<SongSection> {
    let mut sections = Vec::new();
    let mut section = SongSection {
        label: String::new(),
        lines: Vec::new(),
    };
    for line in text.replace("\r\n", "\n").split(['\r', '\n']) {
        let line = line.trim();
        let heading = line.trim_matches(['[', ']', ':']).trim();
        let name = section_name(heading);
        let is_heading = [
            "Verse",
            "Chorus",
            "Bridge",
            "Pre-Chorus",
            "Intro",
            "Outro",
            "Ending",
            "Tag",
        ]
        .iter()
        .any(|prefix| {
            name.strip_prefix(prefix)
                .is_some_and(|suffix| suffix.trim().chars().all(|ch| ch.is_ascii_digit()))
        });
        if is_heading || line.is_empty() {
            if !section.lines.is_empty() {
                sections.push(SongSection {
                    label: section.label.clone(),
                    lines: std::mem::take(&mut section.lines),
                });
                section.label.clear();
            }
            if is_heading {
                section.label = name;
            }
        } else {
            section.lines.push(line.to_owned());
        }
    }
    if !section.lines.is_empty() {
        sections.push(section);
    }
    sections
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "canticle-library-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn path(&self, relative: &str) -> PathBuf {
            let path = self.0.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            path
        }

        fn file(&self, relative: &str, content: &str) -> PathBuf {
            let path = self.path(relative);
            fs::write(&path, content).unwrap();
            path
        }

        fn database(&self, relative: &str, statements: &str) -> PathBuf {
            let path = self.path(relative);
            let output = Command::new(SQLITE)
                .args(["-batch", "-bail", "-init", NULL_DEVICE])
                .arg(&path)
                .arg(statements)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            path
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn find(libraries: &[FoundLibrary], app: SourceApp) -> &FoundLibrary {
        libraries.iter().find(|lib| lib.app == app).unwrap()
    }

    #[test]
    fn discovers_file_libraries_and_reads_song_sections_in_layout_order() {
        let home = Fixture::new();
        home.file(
            "Documents/OpenSong/Songs/Hymns/Evening",
            "<song><title>Evening</title><author>Ada</author><ccli>950</ccli>\
             <presentation>C V1 C</presentation><lyrics>[V1]\nOne\nTwo||Three\n[C]\nRefrain</lyrics></song>",
        );
        home.file(
            "Library/Application Support/RenewedVision/ProPresenter6/Libraries/Old Hymn.pro6",
            r#"<RVPresentationDocument CCLISongTitle="Old Hymn" CCLIAuthor="Rose" CCLISongNumber="251">
                 <RVSlideGrouping name="Verse 1">
                 <RVDisplaySlide><RVTextElement RTFData="e1xydGYxIEhlbGxvIFdvcmxkfQ=="/></RVDisplaySlide>
                 <RVDisplaySlide><RVTextElement RTFData="e1xydGYxIFNlY29uZCBzbGlkZX0="/></RVDisplaySlide>
                 </RVSlideGrouping></RVPresentationDocument>"#,
        );
        home.file(
            "Documents/ProPresenter/Libraries/Default/New Hymn.pro",
            "opaque protobuf fixture",
        );
        let show = song_to_show(
            &ImportedSong {
                title: "Imported from FreeShow".into(),
                author: Some("Lou".into()),
                ccli: None,
                copyright: None,
                key: None,
                sections: vec![SongSection {
                    label: "Bridge".into(),
                    lines: vec!["Echo".into()],
                }],
            },
            SourceApp::FreeShow,
        );
        home.file(
            "Documents/FreeShow/Shows/FreeShow fixture.show",
            &serde_json::to_string(&("original-id", show)).unwrap(),
        );

        let libraries = scan(&home.0);
        assert_eq!(libraries.len(), 4);
        let opensong = read_songs(find(&libraries, SourceApp::OpenSong)).unwrap();
        assert_eq!(opensong[0].title, "Evening");
        assert_eq!(opensong[0].author.as_deref(), Some("Ada"));
        assert_eq!(opensong[0].ccli.as_deref(), Some("950"));
        assert_eq!(opensong[0].sections[1].lines, ["One", "Two", "Three"]);
        assert_eq!(opensong[0].sections[0], opensong[0].sections[2]);
        let show = song_to_show(&opensong[0], SourceApp::OpenSong);
        let verses = &show.layouts["default"].slides;
        assert_eq!(verses.len(), 4);
        assert_eq!(slide_lines(&show.slides[&verses[1].id]), ["One", "Two"]);
        assert_eq!(slide_lines(&show.slides[&verses[2].id]), ["Three"]);

        let modern = libraries.iter().find(|lib| !lib.is_importable()).unwrap();
        assert_eq!(modern.song_count, 1);
        assert!(modern.detail.contains("ProPresenter 7"));
        assert!(read_songs(modern).is_err());
        let pro6 = libraries
            .iter()
            .find(|lib| lib.app == SourceApp::ProPresenter && lib.is_importable())
            .unwrap();
        let songs = read_songs(pro6).unwrap();
        assert_eq!(songs[0].author.as_deref(), Some("Rose"));
        assert_eq!(songs[0].ccli.as_deref(), Some("251"));
        assert_eq!(songs[0].sections[0].lines, ["Hello World", "Second slide"]);

        let songs = read_songs(find(&libraries, SourceApp::FreeShow)).unwrap();
        assert_eq!(songs[0].title, "Imported from FreeShow");
        assert_eq!(songs[0].sections[0].label, "Bridge");
        assert_eq!(songs[0].sections[0].lines, ["Echo"]);
    }

    #[test]
    fn reads_two_openlp_songs_and_keeps_metadata_and_verse_order() {
        let home = Fixture::new();
        let file = home.database("Library/Application Support/openlp/data/songs/songs.sqlite", r#"
            CREATE TABLE songs (id INTEGER PRIMARY KEY, title TEXT, lyrics TEXT, ccli_number TEXT, verse_order TEXT, copyright TEXT);
            CREATE TABLE authors (id INTEGER PRIMARY KEY, display_name TEXT);
            CREATE TABLE authors_songs (song_id INTEGER, author_id INTEGER);
            INSERT INTO authors VALUES (1, 'Ada'), (2, 'Rose');
            INSERT INTO authors_songs VALUES (1, 1), (1, 2);
            INSERT INTO songs VALUES
                (1, 'Morning', '<song><lyrics><verse type="v" label="1"><![CDATA[One
            Two
            Three]]></verse><verse type="c" label="1">Joy &amp; peace<br/>All day</verse></lyrics></song>', '145', 'c1 v1 c1', '2010'),
                (2, 'Evening', '<song><lyrics><verse name="v1"><lines>Evening song</lines></verse></lyrics></song>', NULL, NULL, NULL);
        "#);
        let original = fs::read(&file).unwrap();
        let libraries = scan(&home.0);
        let lib = find(&libraries, SourceApp::OpenLp);
        assert_eq!(lib.song_count, 2);
        let songs = read_songs(lib).unwrap();
        assert_eq!(songs.len(), 2);
        assert_eq!(songs[0].title, "Morning");
        assert_eq!(songs[0].author.as_deref(), Some("Ada, Rose"));
        assert_eq!(songs[0].ccli.as_deref(), Some("145"));
        assert_eq!(songs[0].sections[0].lines, ["Joy & peace", "All day"]);
        assert_eq!(songs[0].sections[0], songs[0].sections[2]);
        assert_eq!(songs[1].sections[0].lines, ["Evening song"]);
        assert_eq!(fs::read(&file).unwrap(), original);
        assert_eq!(entries(file.parent().unwrap()).len(), 1);
    }

    #[test]
    fn reads_easyworship_profile_and_identifies_a_metadata_only_copy() {
        let home = Fixture::new();
        let profile = "Documents/Softouch/EasyWorship/Default/v7/Databases/Data";
        home.database(
            &format!("{profile}/Songs.db"),
            "
            CREATE TABLE song (title TEXT, author TEXT, reference_number INTEGER);
            INSERT INTO song VALUES ('Still waters', 'Ada', 34);
        ",
        );
        home.database(&format!("{profile}/SongWords.db"), r#"
            CREATE TABLE word (song_id INTEGER, words TEXT);
            INSERT INTO word VALUES (1, '{\rtf1\ansi Verse 1\par Still waters\par Gentle stream\par Chorus\par Lead me}');
        "#);
        home.database(
            "Documents/Songs.db",
            "
            CREATE TABLE song (title TEXT);
            INSERT INTO song VALUES ('No lyrics here');
        ",
        );
        home.database(
            "Documents/Backup/Songs.db",
            "
            CREATE TABLE songs (title TEXT, lyrics TEXT);
            INSERT INTO songs VALUES ('Shine', 'Shine on');
        ",
        );
        let libraries = scan(&home.0);
        assert_eq!(libraries.len(), 3);
        let known: Vec<_> = libraries.iter().filter(|lib| lib.is_importable()).collect();
        assert_eq!(known.len(), 2);
        let profile = known
            .iter()
            .find(|lib| lib.path.ends_with(format!("{profile}/Songs.db")))
            .unwrap();
        let songs = read_songs(profile).unwrap();
        assert_eq!(songs[0].title, "Still waters");
        assert_eq!(songs[0].author.as_deref(), Some("Ada"));
        assert_eq!(songs[0].ccli.as_deref(), Some("34"));
        assert_eq!(songs[0].sections[0].label, "Verse 1");
        assert_eq!(
            songs[0].sections[0].lines,
            ["Still waters", "Gentle stream"]
        );
        assert_eq!(songs[0].sections[1].lines, ["Lead me"]);
        let bare = known
            .iter()
            .find(|lib| lib.path.ends_with("Backup/Songs.db"))
            .unwrap();
        assert_eq!(read_songs(bare).unwrap()[0].title, "Shine");
        assert!(libraries
            .iter()
            .any(|lib| lib.detail.contains("SongWords.db needed")));
    }

    #[cfg(unix)]
    #[test]
    fn skips_symlinked_libraries_and_files_and_searches_explicit_freeshow_dirs() {
        use std::os::unix::fs::symlink;

        let home = Fixture::new();
        let outside = Fixture::new();
        let secret = outside.file("outside.pro6", "not a fixture song");
        let pro = home.path("Documents/ProPresenter6/fake.pro6");
        symlink(&secret, pro).unwrap();
        let open_song = home.path("Documents/OpenSong/Songs");
        symlink(&outside.0, open_song).unwrap();
        assert!(scan(&home.0).is_empty());

        let file = outside.file("FreeShow Data/Shows/Sample.show", "a counted file");
        let real_root = file
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .canonicalize()
            .unwrap();
        let extra = vec![real_root.clone(), real_root.join("Shows")];
        let libraries = scan_with_freeshow_dirs(&home.0, &extra);
        assert_eq!(libraries.len(), 1);
        assert_eq!(libraries[0].song_count, 1);
    }
}

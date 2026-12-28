//! Read-only discovery of local presentation libraries and their lyric content.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{ensure, Context, Result};
use canticle_model::{
    Item, Layout, LayoutCursor, Line, Show, ShowMeta, ShowSettings, Slide, SlideData, TextRun,
    Timestamps,
};
use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;
use serde_json::Value;

use crate::{
    opensong::opensong_to_show,
    probundle::{self, is_probundle},
    propresenter::{pro6_to_show, pro_to_show},
    rtf::rtf_to_text,
    songselect,
};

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

/// Locations outside the home folder that a scan also searches.
#[derive(Debug, Clone, Default)]
pub struct ScanDirs {
    /// FreeShow data roots or their Shows folders.
    pub freeshow: Vec<PathBuf>,
    /// Per-user application data roots that may hold an `openlp` folder, such as `%APPDATA%`
    /// on Windows or `$XDG_DATA_HOME` on Linux.
    pub app_data: Vec<PathBuf>,
    /// Further Documents folders that may hold EasyWorship profiles, such as the Windows
    /// Public Documents folder.
    pub documents: Vec<PathBuf>,
}

impl ScanDirs {
    /// This system's native locations, from the environment.
    pub fn system() -> Self {
        #[cfg_attr(target_os = "macos", allow(unused_mut))]
        let mut dirs = Self::default();
        #[cfg(not(target_os = "macos"))]
        let var = |name: &str| {
            std::env::var_os(name)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        };
        #[cfg(windows)]
        {
            // OpenLP: %APPDATA%\openlp\data. EasyWorship 6 and 7 install their default
            // profile under Public Documents\Softouch\EasyWorship.
            dirs.app_data.extend(var("APPDATA"));
            dirs.documents
                .extend(var("PUBLIC").map(|public| public.join("Documents")));
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            // OpenLP: $XDG_DATA_HOME/openlp (default ~/.local/share/openlp, always searched).
            dirs.app_data.extend(var("XDG_DATA_HOME"));
        }
        dirs
    }
}

/// Home-relative folders that may hold an OpenLP data folder, for each system. OpenLP keeps
/// songs in `<data>/songs/songs.sqlite`, where `<data>` is `openlp/Data` on macOS,
/// `%APPDATA%\openlp\data` on Windows, `~/.local/share/openlp` on Linux and
/// `~/.openlp/data` in OpenLP 1.x and early 2.x on Linux.
const OPENLP_PARENTS: [&str; 4] = [
    "Library/Application Support",
    "AppData/Roaming",
    ".local/share",
    "",
];

pub fn scan(home: &Path) -> Vec<FoundLibrary> {
    scan_with_dirs(home, &ScanDirs::default())
}

/// Extra FreeShow locations may be either data roots or their Shows folders.
pub fn scan_with_freeshow_dirs(home: &Path, extra_dirs: &[PathBuf]) -> Vec<FoundLibrary> {
    scan_with_dirs(
        home,
        &ScanDirs {
            freeshow: extra_dirs.to_vec(),
            ..Default::default()
        },
    )
}

pub fn scan_with_dirs(home: &Path, dirs: &ScanDirs) -> Vec<FoundLibrary> {
    let Ok(root) = home.canonicalize() else {
        return Vec::new();
    };
    let extra_dirs = &dirs.freeshow;
    // An explicit location outside home is resolved once, then checked for links below it.
    let resolve = |paths: &[PathBuf]| -> Vec<PathBuf> {
        paths
            .iter()
            .filter_map(|path| path.canonicalize().ok())
            .collect()
    };
    let app_data = resolve(&dirs.app_data);
    let extra_documents = resolve(&dirs.documents);
    let mut bases = vec![root.clone()];
    bases.extend(app_data.iter().cloned());
    bases.extend(extra_documents.iter().cloned());
    let checked = |path: &Path| -> Option<fs::Metadata> {
        let base = bases
            .iter()
            .filter(|base| path.starts_with(base))
            .max_by_key(|base| base.components().count())?;
        safe_metadata(base, path)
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
        let songs = collect_files(&path, PRO_DEPTH, propresenter_file)
            .iter()
            .map(|file| {
                // An unreadable bundle still counts, so importing reports it as skipped.
                if is_probundle(file) {
                    probundle::song_count(file).unwrap_or(1)
                } else {
                    1
                }
            })
            .sum();
        add(SourceApp::ProPresenter, path, songs, String::new());
    }

    let openlp_parents = OPENLP_PARENTS
        .iter()
        .map(|relative| root.join(relative))
        .chain(app_data.iter().cloned());
    for parent in openlp_parents {
        if !checked(&parent).is_some_and(|m| m.is_dir()) {
            continue;
        }
        for openlp_dir in entries(&parent)
            .into_iter()
            .filter(|path| file_name_is(path, "openlp") || file_name_is(path, ".openlp"))
        {
            // The data folder is "data" or "Data", or the openlp folder itself on Linux.
            let data_dirs = std::iter::once(openlp_dir.clone()).chain(
                entries(&openlp_dir)
                    .into_iter()
                    .filter(|path| file_name_is(path, "data")),
            );
            for data_dir in data_dirs {
                let path = data_dir.join("songs").join("songs.sqlite");
                if checked(&path).is_some_and(|m| m.is_file()) {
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

    let mut databases = Vec::new();
    for documents in std::iter::once(root.join("Documents")).chain(extra_documents.iter().cloned())
    {
        if !checked(&documents).is_some_and(|m| m.is_dir()) {
            continue;
        }
        databases.extend(collect_files(&documents, 4, easy_database_name));
        for folder in entries(&documents).into_iter().filter(|path| {
            path.file_name().is_some_and(|name| {
                let name = name.to_string_lossy().to_ascii_lowercase();
                name.starts_with("easyworship") || name == "softouch"
            })
        }) {
            if checked(&folder).is_some_and(|m| m.is_dir()) {
                databases.extend(collect_files(&folder, 6, easy_database_name));
            }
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

/// Treats a song database the user chose as an OpenLP or EasyWorship library, for
/// libraries kept outside the default locations.
pub fn library_from_database(path: &Path) -> Result<FoundLibrary> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        anyhow::bail!("Choose a song database file");
    };
    let path = parent
        .canonicalize()
        .context("Could not find that folder")?
        .join(name);
    ensure!(
        safe_absolute(&path).is_some_and(|m| m.is_file()),
        "Choose a song database file, not a folder or a link"
    );
    let songs = columns(&path, "songs").context("This file is not a readable song database")?;
    // OpenLP keeps XML lyrics in songs.lyrics and links authors through authors_songs.
    if songs.contains("lyrics")
        && (songs.contains("verse_order") || !columns(&path, "authors_songs")?.is_empty())
    {
        let song_count = count_rows(&path, "songs")?;
        ensure!(song_count > 0, "This OpenLP database has no songs");
        return Ok(FoundLibrary {
            app: SourceApp::OpenLp,
            path,
            song_count,
            detail: String::new(),
        });
    }
    let (song_count, detail) = easy_library_info(&path)?;
    ensure!(
        song_count > 0,
        "No OpenLP or EasyWorship songs were found in this file"
    );
    Ok(FoundLibrary {
        app: SourceApp::EasyWorship,
        path,
        song_count,
        detail,
    })
}

/// A path for display, without the Windows `\\?\` prefix that canonical paths carry.
pub fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
    }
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
                SourceApp::ProPresenter => collect_files(&lib.path, PRO_DEPTH, propresenter_file),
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
                if lib.app == SourceApp::ProPresenter && is_probundle(&path) {
                    read_bundle_songs(&path, &mut result);
                    continue;
                }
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
    let file_stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let show = match app {
        SourceApp::ProPresenter => read_propresenter_show(path, &file_stem)?,
        SourceApp::OpenSong => opensong_to_show(&fs::read_to_string(path)?)?,
        SourceApp::FreeShow => {
            serde_json::from_str::<(String, Show)>(&fs::read_to_string(path)?)?.1
        }
        _ => unreachable!(),
    };
    Ok(Some(if app == SourceApp::ProPresenter {
        song_from_propresenter(&show, &file_stem)
    } else {
        song_from_show(&show, &file_stem)
    }))
}

fn propresenter_file(path: &Path) -> bool {
    extension(path, "pro6") || extension(path, "pro") || is_probundle(path)
}

/// Adds each song of a `.probundle`, counting unreadable songs and bundles as skipped.
fn read_bundle_songs(path: &Path, result: &mut LibrarySongs) {
    if !safe_absolute(path).is_some_and(|m| m.is_file()) {
        result.skipped += 1;
        return;
    }
    let read = probundle::read_probundle(path, |imported| {
        result.push(imported.ok().map(|imported| {
            let title = imported.show.name.clone();
            song_from_propresenter(&imported.show, &title)
        }));
    });
    if read.is_err() {
        result.skipped += 1;
    }
}

fn song_from_propresenter(show: &Show, fallback_title: &str) -> ImportedSong {
    let mut song = song_from_show(show, fallback_title);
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
    song
}

fn read_propresenter_show(path: &Path, file_stem: &str) -> Result<Show> {
    if extension(path, "pro") {
        let bytes = fs::read(path)?;
        if crate::propresenter::looks_like_pro7(&bytes) {
            return pro_to_show(&bytes, file_stem);
        }
        let raw = String::from_utf8(bytes)
            .map_err(|_| anyhow::anyhow!("This .pro file is not readable ProPresenter 7 or XML"))?;
        return pro6_or_xml_show(&raw, file_stem);
    }
    let raw = fs::read_to_string(path)?;
    pro6_or_xml_show(&raw, file_stem)
}

fn pro6_or_xml_show(raw: &str, file_stem: &str) -> Result<Show> {
    let mut show = pro6_to_show(raw, file_stem)?;
    if let Some(root) = first_xml_element(raw) {
        show.meta.title = xml_attr(&root, "CCLISongTitle");
        show.meta.author = xml_attr(&root, "CCLIAuthor");
        show.meta.ccli = xml_attr(&root, "CCLISongNumber");
    }
    Ok(show)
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

/// The `file:` URI for a read-only, immutable view of `path`. Immutable also prevents
/// creation of WAL/SHM sidecars beside the source.
fn sqlite_uri(path: &Path) -> String {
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
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri.push_str("?mode=ro&immutable=1");
    uri
}

fn open_database(path: &Path) -> Result<rusqlite::Connection> {
    use rusqlite::{config::DbConfig, Connection, OpenFlags};
    ensure!(
        safe_absolute(path).is_some_and(|m| m.is_file()),
        "Database is missing or is a symbolic link"
    );
    let connection = Connection::open_with_flags(
        sqlite_uri(path),
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .context("Could not open database")?;
    // Treat the schema as untrusted: no SQL functions with side effects from views or
    // triggers, no writes, and no attaching other files.
    connection.pragma_update(None, "trusted_schema", false)?;
    connection.pragma_update(None, "query_only", true)?;
    connection.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    connection.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
    connection.set_limit(rusqlite::limits::Limit::SQLITE_LIMIT_ATTACHED, 0)?;
    Ok(connection)
}

/// Runs a read-only query and returns each row as a JSON object keyed by column name.
fn sqlite_rows(path: &Path, query: &str) -> Result<Vec<Value>> {
    use rusqlite::types::ValueRef;
    let connection = open_database(path)?;
    let mut statement = connection
        .prepare(query)
        .context("Could not read database")?;
    ensure!(statement.readonly(), "Refusing a query that writes");
    let names: Vec<String> = statement.column_names().map(str::to_owned).collect();
    let mut rows = statement.query([]).context("Could not read database")?;
    let mut result = Vec::new();
    while let Some(row) = rows.next().context("Could not read database")? {
        let mut object = serde_json::Map::new();
        for (index, name) in names.iter().enumerate() {
            let value = match row.get_ref(index)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(value) => Value::from(value),
                ValueRef::Real(value) => Value::from(value),
                ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
                    Value::from(String::from_utf8_lossy(bytes).into_owned())
                }
            };
            object.insert(name.clone(), value);
        }
        result.push(Value::Object(object));
    }
    Ok(result)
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

        fn bytes(&self, relative: &str, content: &[u8]) -> PathBuf {
            let path = self.path(relative);
            fs::write(&path, content).unwrap();
            path
        }

        fn database(&self, relative: &str, statements: &str) -> PathBuf {
            let path = self.path(relative);
            rusqlite::Connection::open(&path)
                .unwrap()
                .execute_batch(statements)
                .unwrap();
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
        home.bytes(
            "Documents/ProPresenter/Libraries/Default/New Hymn.pro",
            &crate::pro7::fixtures::sample_song(),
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

        let pro_libs: Vec<_> = libraries
            .iter()
            .filter(|lib| lib.app == SourceApp::ProPresenter)
            .collect();
        assert_eq!(pro_libs.len(), 2);
        assert!(pro_libs.iter().all(|lib| lib.is_importable()));
        let pro6 = pro_libs
            .iter()
            .find(|lib| lib.path.iter().any(|part| part == "ProPresenter6"))
            .unwrap();
        let songs = read_songs(pro6).unwrap();
        assert_eq!(songs[0].author.as_deref(), Some("Rose"));
        assert_eq!(songs[0].ccli.as_deref(), Some("251"));
        assert_eq!(songs[0].sections[0].lines, ["Hello World", "Second slide"]);
        let pro7 = pro_libs
            .iter()
            .find(|lib| {
                lib.path.iter().any(|part| part == "ProPresenter")
                    && lib.path.iter().any(|part| part == "Libraries")
            })
            .unwrap();
        let songs = read_songs(pro7).unwrap();
        assert_eq!(songs[0].title, "Amazing Grace");
        assert_eq!(
            songs[0].sections[0].lines,
            ["Amazing grace, how sweet the sound"]
        );
        assert_eq!(songs[0].sections[1].label, "Chorus");
        assert_eq!(songs[0].sections[2].lines, ["ദൈവം സ്നേഹമാകുന്നു"]);

        let songs = read_songs(find(&libraries, SourceApp::FreeShow)).unwrap();
        assert_eq!(songs[0].title, "Imported from FreeShow");
        assert_eq!(songs[0].sections[0].label, "Bridge");
        assert_eq!(songs[0].sections[0].lines, ["Echo"]);
    }

    #[test]
    fn counts_and_reads_songs_inside_propresenter_bundles() {
        let home = Fixture::new();
        let song = crate::pro7::fixtures::sample_song();
        home.bytes(
            "Documents/ProPresenter/Libraries/Default/Sunday.probundle",
            &crate::probundle::fixtures::bundle(&[
                ("Amazing Grace.pro", &song),
                ("Broken.pro", b"nope"),
            ]),
        );
        home.bytes(
            "Documents/ProPresenter/Libraries/Default/Damaged.probundle",
            b"not a zip",
        );
        let libraries = scan(&home.0);
        let library = find(&libraries, SourceApp::ProPresenter);
        assert_eq!(library.song_count, 3);
        let read = read_songs_with_skips(library).unwrap();
        assert_eq!(read.songs.len(), 1);
        assert_eq!(read.songs[0].title, "Amazing Grace");
        assert_eq!(read.skipped, 2);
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

    const OPENLP_SCHEMA: &str = r#"
        CREATE TABLE songs (id INTEGER PRIMARY KEY, title TEXT, lyrics TEXT, verse_order TEXT);
        CREATE TABLE authors (id INTEGER PRIMARY KEY, display_name TEXT);
        CREATE TABLE authors_songs (song_id INTEGER, author_id INTEGER);
        INSERT INTO authors VALUES (1, 'Isaac Watts');
        INSERT INTO authors_songs VALUES (1, 1);
        INSERT INTO songs VALUES (1, 'O God, Our Help in Ages Past',
            '<song><lyrics><verse name="v1">O God, our help in ages past,<br/>Our hope for years to come</verse></lyrics></song>',
            'v1');
    "#;

    #[test]
    fn discovers_openlp_in_windows_and_linux_locations() {
        let home = Fixture::new();
        home.database(
            "AppData/Roaming/openlp/data/songs/songs.sqlite",
            OPENLP_SCHEMA,
        );
        home.database(".local/share/openlp/songs/songs.sqlite", OPENLP_SCHEMA);
        home.database(".openlp/data/songs/songs.sqlite", OPENLP_SCHEMA);
        let xdg = Fixture::new();
        let custom = xdg.database("openlp/songs/songs.sqlite", OPENLP_SCHEMA);
        let libraries = scan_with_dirs(
            &home.0,
            &ScanDirs {
                app_data: vec![xdg.0.clone()],
                ..Default::default()
            },
        );
        let openlp: Vec<_> = libraries
            .iter()
            .filter(|lib| lib.app == SourceApp::OpenLp)
            .collect();
        assert_eq!(openlp.len(), 4);
        assert!(openlp
            .iter()
            .any(|lib| lib.path == custom.canonicalize().unwrap()));
        for lib in openlp {
            let songs = read_songs(lib).unwrap();
            assert_eq!(songs[0].author.as_deref(), Some("Isaac Watts"));
            assert_eq!(
                songs[0].sections[0].lines,
                [
                    "O God, our help in ages past,",
                    "Our hope for years to come"
                ]
            );
        }
    }

    #[test]
    fn discovers_easyworship_in_public_documents() {
        let home = Fixture::new();
        let public = Fixture::new();
        let data = "Documents/Softouch/EasyWorship/Default/v6.1/Databases/Data";
        public.database(
            &format!("{data}/Songs.db"),
            "CREATE TABLE song (title TEXT, author TEXT);
             INSERT INTO song VALUES ('Amazing Grace', 'John Newton');",
        );
        public.database(
            &format!("{data}/SongWords.db"),
            "CREATE TABLE word (song_id INTEGER, words TEXT);
             INSERT INTO word VALUES (1, 'Amazing grace! How sweet the sound');",
        );
        let libraries = scan_with_dirs(
            &home.0,
            &ScanDirs {
                documents: vec![public.0.join("Documents")],
                ..Default::default()
            },
        );
        assert_eq!(libraries.len(), 1);
        let songs = read_songs(&libraries[0]).unwrap();
        assert_eq!(songs[0].title, "Amazing Grace");
        assert_eq!(songs[0].author.as_deref(), Some("John Newton"));
    }

    #[test]
    fn opens_a_chosen_database_file() {
        let folder = Fixture::new();
        let openlp = folder.database("Elsewhere/My Songs.sqlite", OPENLP_SCHEMA);
        let lib = library_from_database(&openlp).unwrap();
        assert_eq!(lib.app, SourceApp::OpenLp);
        assert_eq!(lib.song_count, 1);
        assert_eq!(
            read_songs(&lib).unwrap()[0].title,
            "O God, Our Help in Ages Past"
        );

        let easy = folder.database(
            "Backup/Songs.db",
            "CREATE TABLE songs (title TEXT, lyrics TEXT);
             INSERT INTO songs VALUES ('Be Thou My Vision', 'Be Thou my vision, O Lord of my heart');",
        );
        let lib = library_from_database(&easy).unwrap();
        assert_eq!(lib.app, SourceApp::EasyWorship);
        assert_eq!(read_songs(&lib).unwrap()[0].title, "Be Thou My Vision");

        let text = folder.file("notes.sqlite", "not a database");
        assert!(library_from_database(&text).is_err());
        assert!(library_from_database(&folder.0).is_err());
    }

    #[test]
    fn databases_are_opened_read_only() {
        let folder = Fixture::new();
        let file = folder
            .database("songs.sqlite", OPENLP_SCHEMA)
            .canonicalize()
            .unwrap();
        let original = fs::read(&file).unwrap();
        assert!(sqlite_rows(&file, "DELETE FROM songs;").is_err());
        assert!(sqlite_rows(&file, "ATTACH 'other.db' AS other;").is_err());
        assert_eq!(
            sqlite_rows(&file, "SELECT count(*) AS n FROM songs;").unwrap()[0]["n"],
            1
        );
        assert_eq!(fs::read(&file).unwrap(), original);
        assert_eq!(entries(&folder.0).len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_a_chosen_database_that_is_a_link() {
        let folder = Fixture::new();
        let real = folder.database("real.sqlite", OPENLP_SCHEMA);
        let link = folder.path("link.sqlite");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(library_from_database(&link).is_err());
    }
}

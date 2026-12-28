use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use canticle_import::library_scan::{self, FoundLibrary, SourceApp};
use canticle_store::DataPaths;
use eframe::egui;

use super::{theme, uid, CanticleApp};

#[derive(Default)]
pub(super) struct FileImports {
    pub path: String,
    pub message: Option<String>,
    receiver: Option<mpsc::Receiver<FileImportReport>>,
    queued_drops: Vec<PathBuf>,
}

impl FileImports {
    pub(super) fn active(&self) -> bool {
        self.receiver.is_some()
    }
}

pub(super) enum ImportSource {
    Files,
    Folder,
    Paths(Vec<PathBuf>),
}

#[derive(Default)]
struct FileImportReport {
    saved: Vec<(String, usize)>,
    errors: Vec<String>,
    powerpoint: bool,
    /// Multi-language songs to confirm in the line-up window before they're created.
    bilingual: Vec<canticle_import::bilingual::BilingualSong>,
}

impl CanticleApp {
    pub(super) fn start_file_import(&mut self, ctx: &egui::Context, source: ImportSource) {
        if self.refuse_library_change("import files") {
            return;
        }
        let Ok(paths) = &self.paths else {
            self.file_imports.message = Some("Could not find the Canticle library folders.".into());
            return;
        };
        let paths = paths.clone();
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let selecting = !matches!(source, ImportSource::Paths(_));
        match std::thread::Builder::new()
            .name("file-import".into())
            .spawn(move || {
                let mut report = FileImportReport::default();
                let files = match source {
                    ImportSource::Files => pick_import_paths(false),
                    ImportSource::Folder => pick_import_paths(true),
                    ImportSource::Paths(files) => Ok(files),
                };
                match files {
                    Ok(files) => {
                        for path in files {
                            if canticle_import::is_probundle(&path) {
                                import_bundle(&paths, &path, &mut report);
                                continue;
                            }
                            // A file that isn't readable as a multi-language song
                            // imports the usual way, which reports its own errors.
                            if let Ok(Some(song)) =
                                canticle_import::bilingual::read_bilingual(&path)
                            {
                                report.bilingual.push(song);
                                continue;
                            }
                            match import_show(&paths, &path) {
                                Ok((_, name, slides)) => {
                                    report.powerpoint |= path
                                        .extension()
                                        .is_some_and(|ext| ext.eq_ignore_ascii_case("pptx"));
                                    report.saved.push((name, slides));
                                }
                                Err(error) => {
                                    report.errors.push(format!("{}: {error:#}", path.display()))
                                }
                            }
                        }
                    }
                    Err(error) => report.errors.push(format!("{error:#}")),
                }
                let _ = tx.send(report);
                ctx.request_repaint();
            }) {
            Ok(_) => {
                self.file_imports.receiver = Some(rx);
                self.file_imports.message = Some(
                    if selecting {
                        "Choose files or a folder to import…"
                    } else {
                        "Importing files…"
                    }
                    .into(),
                );
            }
            Err(error) => {
                self.file_imports.message = Some(format!("Could not start file import. {error}"))
            }
        }
    }

    pub(super) fn poll_file_import(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.file_imports.receiver else {
            return;
        };
        let report = match rx.try_recv() {
            Ok(report) => report,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => FileImportReport {
                errors: vec!["File import ended unexpectedly.".into()],
                ..Default::default()
            },
        };
        self.file_imports.receiver = None;
        let mut messages = Vec::new();
        match report.saved.as_slice() {
            [] => {}
            [(name, slides)] => messages.push(format!(
                "Imported \"{name}\" ({slides} slides) into your library."
            )),
            many => messages.push(format!("Imported {} shows into your library.", many.len())),
        }
        if !report.saved.is_empty() {
            if let Err(error) = self.refresh_listings() {
                messages.push(format!("Could not refresh the library. {error:#}"));
            }
        }
        if report.powerpoint {
            messages.push(canticle_import::POWERPOINT_IMPORT_NOTE.into());
        }
        if !report.bilingual.is_empty() {
            let count = report.bilingual.len();
            messages.push(format!(
                "{count} multi-language {} opened to line up before saving.",
                if count == 1 { "song" } else { "songs" }
            ));
            self.open_bilingual_imports(report.bilingual);
        }
        messages.extend(report.errors);
        let message = (!messages.is_empty()).then(|| messages.join("\n"));
        self.file_imports.message.clone_from(&message);
        if let Some(text) = message {
            let kind = if text
                .lines()
                .any(|line| line.starts_with("Could not") || line.contains(" failed"))
            {
                crate::notice::NoticeKind::Warn
            } else {
                crate::notice::NoticeKind::Ok
            };
            self.library_message = Some(crate::notice::LibraryNotice { text, kind });
        }
        let queued = std::mem::take(&mut self.file_imports.queued_drops);
        if !queued.is_empty() {
            self.start_file_import(ctx, ImportSource::Paths(queued));
        }
    }

    pub(super) fn import_window_drop(&mut self, ctx: &egui::Context) {
        let files: Vec<_> = ctx.input_mut(|input| {
            input
                .raw
                .dropped_files
                .extract_if(.., |file| canticle_import::can_import(file.path()))
                .filter(|file| {
                    !self.plan_last_drop.as_ref().is_some_and(|(used, at)| {
                        used == file.path() && at.elapsed() < std::time::Duration::from_secs(2)
                    })
                })
                .map(|file| file.path().to_path_buf())
                .collect()
        });
        if files.is_empty() {
            return;
        }
        if !self.shows(super::app_mode::Panel::LibraryEditing) {
            // Presenter does not change the library: a dropped file is ignored.
            self.library_message = Some(crate::notice::LibraryNotice::warn(
                "Presenter does not import files. Switch to Setup to add them to the library.",
            ));
            return;
        }
        let (bibles, files): (Vec<_>, Vec<_>) =
            files.into_iter().partition(|path| is_xml_bible_file(path));
        if !bibles.is_empty() {
            self.import_xml_bibles(&bibles);
            self.library_message = self.bible_message.clone().map(|text| {
                let kind = if text.to_ascii_lowercase().contains("could not")
                    || text.to_ascii_lowercase().contains("fail")
                {
                    crate::notice::NoticeKind::Error
                } else {
                    crate::notice::NoticeKind::Ok
                };
                crate::notice::LibraryNotice { text, kind }
            });
        }
        if files.is_empty() {
            return;
        }
        if self.file_imports.active() {
            self.file_imports.queued_drops.extend(files);
        } else {
            self.start_file_import(ctx, ImportSource::Paths(files));
        }
    }
}

/// An `.xml` file holding a Bible rather than an OpenSong song.
fn is_xml_bible_file(path: &Path) -> bool {
    use std::io::Read;
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("xml"))
    {
        return false;
    }
    let mut head = vec![0; 4096];
    let Ok(read) = std::fs::File::open(path).and_then(|mut f| f.read(&mut head)) else {
        return false;
    };
    canticle_import::xml_bible::is_xml_bible(&String::from_utf8_lossy(&head[..read]))
}

pub(super) fn import_show(
    paths: &DataPaths,
    path: &Path,
) -> anyhow::Result<(String, String, usize)> {
    let id = uid();
    let media_dir = paths.data_dir.join("Media").join(&id);
    let imported = canticle_import::import_file(path, &media_dir)?;
    save_imported(paths, id, imported)
}

/// Saves every song of a `.probundle`, reporting failures without stopping the rest.
fn import_bundle(paths: &DataPaths, path: &Path, report: &mut FileImportReport) {
    let fail = |error: anyhow::Error| format!("{}: {error:#}", path.display());
    let read = canticle_import::read_probundle(path, |song| {
        match song.and_then(|song| save_imported(paths, uid(), song)) {
            Ok((_, name, slides)) => report.saved.push((name, slides)),
            Err(error) => report.errors.push(fail(error)),
        }
    });
    if let Err(error) = read {
        report.errors.push(fail(error));
    }
}

fn save_imported(
    paths: &DataPaths,
    id: String,
    imported: canticle_import::ImportedShow,
) -> anyhow::Result<(String, String, usize)> {
    let canticle_import::ImportedShow {
        mut show,
        category,
        lyrics,
    } = imported;
    show.name = sanitized_name(&show.name);
    if lyrics {
        canticle_model::lyric_style::apply_default_lyric_style(&mut show);
        let split = crate::lyric_layout::song_default(&paths.config_dir);
        show = canticle_model::resplit::resplit_song(&show, split).show;
    }
    let name = canticle_store::register_new_show(paths, &id, &show, Some(category))?;
    crate::song_numbers::imported(&id, &show.meta);
    Ok((id, name, show.slides.len()))
}

/// Shared native picker for library, sermon, Bible, and media-relink dialogs.
/// The freeze watchdog treats the blocked dialog as an expected pause.
pub(super) fn pick_import_paths(folder: bool) -> anyhow::Result<Vec<PathBuf>> {
    pick_paths(
        folder,
        if folder {
            "Import Image Folder"
        } else {
            "Import Files"
        },
    )
}

/// Native folder picker with a caller-supplied prompt.
pub(super) fn pick_folder(prompt: &str) -> anyhow::Result<Option<PathBuf>> {
    Ok(pick_paths(true, prompt)?.into_iter().next())
}

#[cfg(target_os = "macos")]
fn pick_paths(folder: bool, prompt: &str) -> anyhow::Result<Vec<PathBuf>> {
    let _dialog = crate::watchdog::file_dialog_guard();
    let action = if folder { "folder" } else { "files" };
    // JSON preserves spaces and newlines in selected filenames.
    let script = r#"
        function run(argv) {
            const app = Application.currentApplication();
            app.includeStandardAdditions = true;
            try {
                const selected = argv[0] === "folder"
                    ? [app.chooseFolder({withPrompt: argv[1]})]
                    : app.chooseFile({withPrompt: argv[1], multipleSelectionsAllowed: true});
                return JSON.stringify(selected.map(path => path.toString()));
            } catch (error) {
                if (error.errorNumber === -128) return "[]";
                throw error;
            }
        }
    "#;
    let output = std::process::Command::new("/usr/bin/osascript")
        .args(["-l", "JavaScript", "-e", script, action, prompt])
        .output()?;
    anyhow::ensure!(
        output.status.success(),
        "Could not open the file picker. {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(serde_json::from_slice(&output.stdout)?)
}

/// Windows: the system Open dialog through PowerShell (Windows Forms).
/// Shared native picker for library, sermon, Bible, and media-relink dialogs.
#[cfg(windows)]
fn pick_paths(folder: bool, prompt: &str) -> anyhow::Result<Vec<PathBuf>> {
    let _dialog = crate::watchdog::file_dialog_guard();
    let script = if folder {
        "Add-Type -AssemblyName System.Windows.Forms; \
         $d = New-Object System.Windows.Forms.FolderBrowserDialog; \
         $d.Description = $env:CANTICLE_PICKER_PROMPT; \
         if ($d.ShowDialog() -eq 'OK') { $d.SelectedPath }"
    } else {
        "Add-Type -AssemblyName System.Windows.Forms; \
         $d = New-Object System.Windows.Forms.OpenFileDialog; $d.Multiselect = $true; \
         $d.Title = $env:CANTICLE_PICKER_PROMPT; \
         if ($d.ShowDialog() -eq 'OK') { $d.FileNames }"
    };
    let output = std::process::Command::new("powershell")
        .args(["-NoProfile", "-STA", "-Command", script])
        .env("CANTICLE_PICKER_PROMPT", prompt)
        .output()?;
    anyhow::ensure!(
        output.status.success(),
        "Could not open the file picker. {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(picked_paths(&output.stdout, b'\n'))
}

/// Linux and other systems: `zenity` (GNOME) or `kdialog` (KDE), whichever is installed.
/// Shared native picker for library, sermon, Bible, and media-relink dialogs.
#[cfg(not(any(target_os = "macos", windows)))]
fn pick_paths(folder: bool, prompt: &str) -> anyhow::Result<Vec<PathBuf>> {
    let _dialog = crate::watchdog::file_dialog_guard();
    use std::process::Command;
    // Zenity 4 rejects a literal newline as the separator. Use a control
    // character that cannot occur in a Unix filename for multi-select output.
    const ZENITY_SEPARATOR: u8 = 0x1e;
    let mut zenity = Command::new("zenity");
    zenity
        .arg("--file-selection")
        .arg(format!("--title={prompt}"))
        .arg(format!("--separator={}", char::from(ZENITY_SEPARATOR)));
    if folder {
        zenity.arg("--directory");
    } else {
        zenity.arg("--multiple");
    }
    let mut kdialog = Command::new("kdialog");
    kdialog.arg(format!("--title={prompt}"));
    if folder {
        kdialog.args(["--getexistingdirectory", "."]);
    } else {
        kdialog.args(["--getopenfilename", ".", "--multiple", "--separate-output"]);
    }
    let mut errors = Vec::new();
    for (mut picker, separator) in [(zenity, ZENITY_SEPARATOR), (kdialog, b'\n')] {
        match picker.output() {
            Ok(output) if output.status.success() => {
                return Ok(picked_paths(&output.stdout, separator));
            }
            // Both helpers exit 1 when cancelled. Zenity can also emit GTK
            // warnings/messages during a normal cancel, so ignore those but
            // let substantive stderr fall through to the next helper.
            Ok(output)
                if output.status.code() == Some(1)
                    && picker_cancel_stderr_is_noise(&output.stderr) =>
            {
                return Ok(Vec::new());
            }
            Ok(output) => errors.push(String::from_utf8_lossy(&output.stderr).trim().into()),
            Err(error) => errors.push(error.to_string()),
        }
    }
    let detail = errors
        .into_iter()
        .filter(|error| !error.is_empty())
        .collect::<Vec<_>>()
        .join("; ");
    let detail = if detail.is_empty() {
        String::new()
    } else {
        format!(" Details: {detail}")
    };
    anyhow::bail!(
        "Could not open the file picker. Install zenity or kdialog, or drop files into the window.{detail}"
    )
}

#[cfg(not(any(target_os = "macos", windows)))]
fn picker_cancel_stderr_is_noise(stderr: &[u8]) -> bool {
    String::from_utf8_lossy(stderr).lines().all(|line| {
        let line = line.trim();
        line.is_empty() || line.starts_with("Gtk-WARNING") || line.starts_with("Gtk-Message")
    })
}

#[cfg(not(target_os = "macos"))]
fn picked_paths(stdout: &[u8], separator: u8) -> Vec<PathBuf> {
    stdout
        .split(|byte| *byte == separator)
        .filter_map(|line| std::str::from_utf8(line).ok())
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(PathBuf::from)
        .collect()
}

#[derive(Default)]
pub(super) struct LibraryImport {
    pub libraries: Vec<FoundLibrary>,
    pub scanning: bool,
    /// A file picker for a song database is open.
    pub choosing: bool,
    pub active: Option<Progress>,
    pub imported: HashMap<PathBuf, usize>,
    pub message: Option<String>,
    finished: Option<Finished>,
}

pub(super) struct Progress {
    path: PathBuf,
    done: usize,
    total: Option<usize>,
}

struct Finished {
    library: FoundLibrary,
    result: anyhow::Result<Imported>,
}

#[derive(Debug, Default)]
struct Imported {
    saved: usize,
    duplicates: usize,
    unreadable: usize,
    save_error: Option<anyhow::Error>,
}

type SharedImport = Arc<Mutex<LibraryImport>>;

impl CanticleApp {
    pub(super) fn library_import_state(&mut self, ctx: &egui::Context) -> SharedImport {
        let id = egui::Id::unique("library_import_state");
        let existing = ctx.data(|data| data.get_temp::<SharedImport>(id));
        let state = match existing {
            Some(state) => state,
            None => {
                let state = SharedImport::default();
                ctx.data_mut(|data| data.insert_temp(id, state.clone()));
                self.scan_song_libraries(ctx, &state);
                state
            }
        };
        let finished = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .finished
            .take();
        if let Some(Finished { library, result }) = finished {
            let mut state = state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let app = library.app.name();
            match result {
                Ok(result) => {
                    let mut message = format!(
                        "Imported {} {} from {app} ({} skipped as duplicates).",
                        result.saved,
                        song_noun(result.saved),
                        result.duplicates
                    );
                    if result.unreadable > 0 {
                        message.push_str(&format!(
                            " {} unreadable or without lyrics.",
                            result.unreadable
                        ));
                    }
                    if let Some(error) = result.save_error {
                        message
                            .push_str(&format!(" Import stopped while saving a song. {error:#}"));
                    } else if result.saved + result.duplicates > 0 && result.unreadable == 0 {
                        state.imported.insert(library.path, result.saved);
                    }
                    if result.saved > 0 {
                        // The worker has already closed its files. Refresh on the UI thread.
                        if let Err(error) = self.refresh_listings() {
                            message.push_str(&format!(" Could not refresh the library. {error:#}"));
                        }
                    }
                    state.message = Some(message);
                }
                Err(error) => {
                    state.message = Some(format!("Could not import from {app}. {error:#}"))
                }
            }
        }
        state
    }

    pub(super) fn scan_song_libraries(&self, ctx: &egui::Context, state: &SharedImport) {
        let override_home = std::env::var_os("PROWORSHIP_SCAN_HOME").map(PathBuf::from);
        let fixture = override_home.is_some();
        let capture = self.capture.is_some();
        let system_home = canticle_store::paths::home_dir();
        let home = override_home.or_else(|| if capture { None } else { system_home.clone() });
        let Some(home) = home else { return };
        let destination = self.paths.as_ref().ok().map(DataPaths::shows_dir);
        let mut view = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if view.scanning || view.active.is_some() || view.finished.is_some() {
            return;
        }
        view.scanning = true;
        view.message = None;
        drop(view);

        let worker_state = state.clone();
        let ctx = ctx.clone();
        let spawn = std::thread::Builder::new()
            .name("song-library-scan".into())
            .spawn(move || {
                let capture_points_to_home = capture
                    && home.canonicalize().ok().is_some_and(|scan_home| {
                        system_home
                            .and_then(|path| path.canonicalize().ok())
                            .is_some_and(|real_home| real_home == scan_home)
                    });
                let mut libraries = if capture_points_to_home {
                    Vec::new()
                } else {
                    // A fixture home is scanned alone, without this system's own locations.
                    let mut dirs = if fixture {
                        library_scan::ScanDirs::default()
                    } else {
                        library_scan::ScanDirs::system()
                    };
                    dirs.freeshow = library_scan::configured_freeshow_dir(&home)
                        .filter(|path| !fixture || path.starts_with(&home))
                        .into_iter()
                        .collect();
                    library_scan::scan_with_dirs(&home, &dirs)
                };
                if let Some(destination) = destination.and_then(|path| path.canonicalize().ok()) {
                    libraries.retain(|lib| lib.path != destination);
                }
                let mut state = worker_state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                state.libraries = libraries;
                state.imported.clear();
                state.scanning = false;
                drop(state);
                ctx.request_repaint();
            });
        if let Err(error) = spawn {
            let mut state = state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.scanning = false;
            state.message = Some(format!("Could not start library scan. {error}"));
        }
    }

    /// Lets the user pick an OpenLP or EasyWorship database kept outside the usual
    /// locations, and lists it with the found libraries.
    pub(super) fn choose_song_database(&self, ctx: &egui::Context, state: &SharedImport) {
        if !self.library_editing_allowed() {
            return;
        }
        let mut view = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if view.scanning || view.active.is_some() || view.choosing {
            return;
        }
        view.choosing = true;
        view.message = Some("Choose an OpenLP songs.sqlite or EasyWorship Songs.db file…".into());
        drop(view);

        let worker_state = state.clone();
        let ctx = ctx.clone();
        let spawn = std::thread::Builder::new()
            .name("song-database-pick".into())
            .spawn(move || {
                let picked = pick_import_paths(false).and_then(|paths| {
                    paths
                        .into_iter()
                        .next()
                        .map(|path| library_scan::library_from_database(&path))
                        .transpose()
                });
                let mut state = worker_state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                state.choosing = false;
                state.message = match picked {
                    Ok(Some(library)) => {
                        let message = format!(
                            "Found {} {} in {}. Choose Import to add them.",
                            library.song_count,
                            song_noun(library.song_count),
                            library.app.name()
                        );
                        if !state.libraries.iter().any(|lib| lib.path == library.path) {
                            state.libraries.push(library);
                        }
                        Some(message)
                    }
                    Ok(None) => None,
                    Err(error) => Some(format!("Could not open that song database. {error:#}")),
                };
                drop(state);
                ctx.request_repaint();
            });
        if let Err(error) = spawn {
            let mut state = state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.choosing = false;
            state.message = Some(format!("Could not open the file picker. {error}"));
        }
    }

    pub(super) fn import_song_library(
        &self,
        ctx: &egui::Context,
        state: &SharedImport,
        library: FoundLibrary,
    ) {
        let mut view = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !self.library_editing_allowed() {
            view.message = Some(
                "Library changes are off in Presenter. Switch to Setup to import a library.".into(),
            );
            return;
        }
        if view.scanning
            || view.active.is_some()
            || view.finished.is_some()
            || !library.is_importable()
        {
            return;
        }
        let Ok(paths) = self.paths.as_ref().cloned() else {
            view.message = Some("Could not open your Canticle library.".into());
            return;
        };
        view.active = Some(Progress {
            path: library.path.clone(),
            done: 0,
            total: None,
        });
        view.message = None;
        drop(view);

        let worker_state = state.clone();
        let ctx = ctx.clone();
        let writer = super::backups::LibraryWriter::start();
        let spawn = std::thread::Builder::new()
            .name("song-library-import".into())
            .spawn(move || {
                let _writer = writer;
                let result = super::backups::backup_before(
                    &paths,
                    canticle_store::backup::BackupReason::BeforeImport,
                    "import",
                )
                .and_then(|()| {
                    save_library_songs(&library, &paths, |done, total| {
                        if let Some(active) = &mut worker_state
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .active
                        {
                            active.done = done;
                            active.total = Some(total);
                        }
                        ctx.request_repaint();
                    })
                });
                let mut state = worker_state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                state.finished = Some(Finished { library, result });
                state.active = None;
                drop(state);
                ctx.request_repaint();
            });
        if let Err(error) = spawn {
            let mut state = state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.active = None;
            state.message = Some(format!("Could not start library import. {error}"));
        }
    }
}

impl LibraryImport {
    pub(super) fn show_library_row(&self, ui: &mut egui::Ui, library: &FoundLibrary) -> bool {
        let mut clicked = false;
        let full_path = library_scan::display_path(&library.path);
        let path = std::env::var_os("PROWORSHIP_SCAN_HOME")
            .map(PathBuf::from)
            .or_else(canticle_store::paths::home_dir)
            .and_then(|home| {
                // Scanned paths are canonical, so try the canonical home as well.
                let canonical = home.canonicalize().ok();
                library
                    .path
                    .strip_prefix(&home)
                    .ok()
                    .or_else(|| library.path.strip_prefix(canonical?).ok())
                    .map(Path::to_path_buf)
            })
            .map(|path| format!("~{}{}", std::path::MAIN_SEPARATOR, path.display()));
        let display = path.as_deref().unwrap_or(&full_path);
        let action_width = 126.0;
        let count_width = 66.0;
        let path_width =
            (ui.available_width() - action_width - count_width - 2.0 * ui.spacing().item_spacing.x)
                .max(20.0);
        ui.allocate_ui_with_layout(
            egui::vec2(path_width, 32.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(path_width);
                ui.add_space(2.0);
                ui.label(
                    egui::RichText::new(library.app.name())
                        .size(13.0)
                        .color(theme::TEXT_PRIMARY),
                );
                let text = middle_truncate(ui, display, path_width);
                ui.label(
                    egui::RichText::new(text)
                        .size(11.0)
                        .color(theme::TEXT_SECONDARY),
                )
                .on_hover_text(&full_path);
            },
        );
        ui.allocate_ui_with_layout(
            egui::vec2(count_width, 30.0),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                let text = format!("{} {}", library.song_count, song_noun(library.song_count));
                let response = ui.label(
                    egui::RichText::new(text)
                        .size(12.0)
                        .color(theme::TEXT_SECONDARY),
                );
                if !library.detail.is_empty() {
                    response.on_hover_text(&library.detail);
                }
            },
        );
        ui.allocate_ui_with_layout(
            egui::vec2(action_width, 30.0),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                if let Some(active) = self
                    .active
                    .as_ref()
                    .filter(|active| active.path == library.path)
                {
                    let text = match active.total {
                        Some(total) => format!("Importing {} of {total}…", active.done),
                        None => "Reading songs…".into(),
                    };
                    ui.label(
                        egui::RichText::new(text)
                            .size(11.0)
                            .color(theme::TEXT_SECONDARY),
                    );
                } else if !library.is_importable() {
                    ui.label(
                        egui::RichText::new("Not yet importable")
                            .size(11.0)
                            .color(theme::TEXT_SECONDARY),
                    )
                    .on_hover_text(&library.detail);
                } else if let Some(count) = self.imported.get(&library.path) {
                    let status = if *count == 0 {
                        "Already in library".into()
                    } else {
                        format!("Imported ✓ {count}")
                    };
                    ui.label(
                        egui::RichText::new(status)
                            .size(12.0)
                            .color(theme::SYS_GREEN),
                    );
                } else {
                    clicked = ui
                        .add_enabled(
                            self.active.is_none() && !self.scanning,
                            egui::Button::new("Import").min_size(egui::vec2(58.0, 0.0)),
                        )
                        .clicked();
                }
            },
        );
        clicked
    }
}

fn song_noun(count: usize) -> &'static str {
    if count == 1 {
        "song"
    } else {
        "songs"
    }
}

fn middle_truncate(ui: &egui::Ui, path: &str, width: f32) -> String {
    let font = egui::FontId::proportional(11.0);
    let color = theme::TEXT_SECONDARY;
    ui.fonts_mut(|fonts| {
        let mut fits = |text: &str| {
            fonts
                .layout_no_wrap(text.to_owned(), font.clone(), color)
                .size()
                .x
                <= width
        };
        if fits(path) {
            return path.to_owned();
        }
        let mut boundaries: Vec<_> = path.char_indices().map(|(index, _)| index).collect();
        boundaries.push(path.len());
        let length = boundaries.len() - 1;
        let mut low = 0;
        let mut high = length;
        let mut best = String::from("…");
        while low < high {
            let keep = (low + high) / 2;
            let head = keep / 2;
            let tail = length - (keep - head);
            let truncated = format!(
                "{}…{}",
                &path[..boundaries[head]],
                &path[boundaries[tail]..]
            );
            if fits(&truncated) {
                best = truncated;
                low = keep + 1;
            } else {
                high = keep;
            }
        }
        best
    })
}

fn sanitized_name(title: &str) -> String {
    let name: String = title
        .replace(['/', '\\'], "-")
        .chars()
        .filter(|ch| !ch.is_control())
        .collect();
    // Leave room for the extension and the catalog's collision suffix.
    let end = name.floor_char_boundary(220);
    let name = name[..end].trim();
    if name.is_empty() || matches!(name, "." | "..") {
        "Imported Song".into()
    } else {
        name.to_owned()
    }
}

fn save_library_songs(
    library: &FoundLibrary,
    paths: &DataPaths,
    progress: impl Fn(usize, usize),
) -> anyhow::Result<Imported> {
    let shows_dir = paths.shows_dir();
    if let (Ok(source), Ok(destination)) = (library.path.canonicalize(), shows_dir.canonicalize()) {
        anyhow::ensure!(
            source != destination,
            "This library is already your Canticle library"
        );
    }
    let source = library_scan::read_songs_with_skips(library)?;
    let split = super::lyric_layout::song_default(&paths.config_dir);
    let mut titles = existing_titles(paths)?;
    let total = source.songs.len();
    let mut result = Imported {
        unreadable: source.skipped,
        ..Default::default()
    };
    progress(0, total);
    for (index, song) in source.songs.into_iter().enumerate() {
        let title = song.title.trim().to_lowercase();
        if titles.contains(&title) {
            result.duplicates += 1;
        } else {
            let id = uid();
            let mut show = library_scan::song_to_show(&song, library.app);
            show.name = sanitized_name(&song.title);
            show.id = Some(id.clone());
            canticle_model::lyric_style::apply_default_lyric_style(&mut show);
            show = canticle_model::resplit::resplit_song(&show, split).show;
            match canticle_store::register_new_show(paths, &id, &show, Some(library.app.name())) {
                Ok(_) => {
                    titles.insert(title);
                    result.saved += 1;
                }
                Err(error) => {
                    result.save_error =
                        Some(error.context(format!("Could not save {:?}", song.title)));
                    break;
                }
            }
        }
        progress(index + 1, total);
    }
    Ok(result)
}

fn existing_titles(paths: &DataPaths) -> anyhow::Result<HashSet<String>> {
    let index = match canticle_store::list_shows(paths) {
        Ok(index) => index,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(HashSet::new())
        }
        Err(error) => return Err(error),
    };
    let categories = [
        SourceApp::ProPresenter,
        SourceApp::OpenLp,
        SourceApp::OpenSong,
        SourceApp::EasyWorship,
        SourceApp::FreeShow,
        SourceApp::SongSelect,
    ]
    .map(SourceApp::name);
    let shows_dir = paths.shows_dir();
    Ok(index
        .into_values()
        .map(|entry| {
            if let Some(category) = entry.category.as_deref() {
                if categories.contains(&category) {
                    // Imported filenames can contain replacements and collision suffixes.
                    if let Ok((_, show)) = canticle_store::load_show(&shows_dir, &entry.name) {
                        if let Some(title) =
                            show.meta.title.filter(|title| !title.trim().is_empty())
                        {
                            return title.trim().to_lowercase();
                        }
                    }
                }
            }
            entry.name.trim().to_lowercase()
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, fs};

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn picker_output_supports_zenity_and_kdialog_separators() {
        assert_eq!(
            picked_paths(b"/music/one.mp3\x1e/music/two.wav\x1e", 0x1e),
            vec![
                PathBuf::from("/music/one.mp3"),
                PathBuf::from("/music/two.wav")
            ]
        );
        assert_eq!(
            picked_paths(b"/music/one.mp3\n/music/two.wav\n", b'\n'),
            vec![
                PathBuf::from("/music/one.mp3"),
                PathBuf::from("/music/two.wav")
            ]
        );
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    #[test]
    fn picker_cancel_ignores_gtk_noise_but_not_real_errors() {
        assert!(picker_cancel_stderr_is_noise(
            b"Gtk-WARNING **: a normal dialog warning\nGtk-Message: cancelled\n"
        ));
        assert!(!picker_cancel_stderr_is_noise(
            b"zenity: cannot open display\n"
        ));
    }

    #[test]
    fn songselect_downloads_are_discovered_and_saved_with_metadata_and_lyric_style() {
        let root = std::env::temp_dir().join(format!("canticle-songselect-{}", uid()));
        let downloads = root.join("Downloads");
        fs::create_dir_all(&downloads).unwrap();
        fs::write(
            downloads.join("Amazing Grace.usr"),
            "[File]\nType=SongSelect Import File\n[S A1234567]\nTitle=Amazing Grace\nAuthor=John Newton\nKeys=G\nFields=Verse 1\nWords=Amazing grace, how sweet the sound/nThat saved a wretch like me",
        ).unwrap();
        fs::write(
            downloads.join("How Sweet the Name.txt"),
            "How Sweet the Name\n\nVerse 1\nHow sweet the name of Jesus sounds\nIn a believer's ear!\n\nCCLI Song # 2345678\nJohn Newton\nPublic Domain",
        ).unwrap();
        fs::write(downloads.join("notes.txt"), "Unrelated service notes").unwrap();
        let paths = DataPaths {
            config_dir: root.join("target"),
            data_dir: root.join("target"),
        };

        let found = library_scan::scan(&root);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].app, SourceApp::SongSelect);
        assert_eq!(found[0].song_count, 2);
        let imported = save_library_songs(&found[0], &paths, |_, _| {}).unwrap();
        let (_, usr) = canticle_store::load_show(&paths.shows_dir(), "Amazing Grace").unwrap();
        let (_, lyrics) =
            canticle_store::load_show(&paths.shows_dir(), "How Sweet the Name").unwrap();
        fs::remove_dir_all(root).unwrap();

        assert_eq!(imported.saved, 2);
        assert_eq!(usr.meta.key.as_deref(), Some("G"));
        assert_eq!(usr.meta.ccli.as_deref(), Some("1234567"));
        assert_eq!(lyrics.meta.author.as_deref(), Some("John Newton"));
        assert_eq!(lyrics.meta.copyright.as_deref(), Some("Public Domain"));
        let item = &lyrics.slides["slide-1"].items[0];
        assert!(item.lines.as_ref().unwrap()[0].text[0]
            .style
            .contains("font-size:"));
    }

    #[test]
    fn file_import_styles_lyrics_and_registers_self_contained_media() {
        let root = std::env::temp_dir().join(format!("canticle-file-import-{}", uid()));
        let paths = DataPaths {
            config_dir: root.join("catalog"),
            data_dir: root.join("data"),
        };
        fs::create_dir_all(&paths.config_dir).unwrap();
        let lyrics = root.join("lyrics.cho");
        fs::write(
            &lyrics,
            "{t: Amazing Grace}\n[G]Amazing grace, how sweet the sound",
        )
        .unwrap();

        let (id, title, slides) = import_show(&paths, &lyrics).unwrap();
        let (stored_id, song) = canticle_store::load_show(&paths.shows_dir(), &title).unwrap();
        assert_eq!(
            (id, title.as_str(), slides),
            (stored_id, "Amazing Grace", 1)
        );
        assert_eq!(
            song.settings.template.as_deref(),
            Some(canticle_model::lyric_style::LYRIC_THEME_ID)
        );
        let line = song.slides["slide-1"].items[0]
            .lines
            .as_ref()
            .unwrap()
            .first()
            .unwrap();
        assert_eq!(line.text[0].value, "Amazing grace, how sweet the sound");

        let image = root.join("Slide 1.png");
        image::RgbImage::new(2, 2).save(&image).unwrap();
        let (_, title, _) = import_show(&paths, &image).unwrap();
        fs::remove_file(&image).unwrap();
        let (_, show) = canticle_store::load_show(&paths.shows_dir(), &title).unwrap();
        let cursor = canticle_model::LayoutCursor::new(&show).unwrap();
        let slide = cursor.current(&show).unwrap();
        let image = Path::new(
            show.media[slide.background.unwrap()]
                .path
                .as_deref()
                .unwrap(),
        );
        assert!(image.starts_with(paths.data_dir.join("Media")));
        assert!(image.is_file());
        assert!(show.settings.template.is_none());
        assert!(slide.slide.items.is_empty());
        assert_eq!(canticle_store::list_shows(&paths).unwrap().len(), 2);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bulk_save_preserves_distinct_titles_and_skips_case_insensitive_duplicates_on_retry() {
        let root = std::env::temp_dir().join(format!("canticle-bulk-import-{}", uid()));
        let source_dir = root.join("Documents/OpenSong/Songs");
        fs::create_dir_all(&source_dir).unwrap();
        let paths = DataPaths {
            config_dir: root.join("target"),
            data_dir: root.join("target"),
        };
        fs::create_dir_all(&paths.config_dir).unwrap();

        for (file, title) in [
            ("1", "Sing / Together"),
            ("2", "sing / together"),
            ("3", "Sing - Together"),
        ] {
            fs::write(source_dir.join(file), format!(
                "<song><title>{title}</title><author>Ada</author><ccli>41</ccli><lyrics>[V1]\nOne\nTwo\nThree</lyrics></song>"
            )).unwrap();
        }
        let mut libraries = library_scan::scan(&root);
        let library = libraries.pop().unwrap();
        let progress = RefCell::new(Vec::new());
        let first = save_library_songs(&library, &paths, |done, total| {
            progress.borrow_mut().push((done, total))
        })
        .unwrap();
        let second = save_library_songs(&library, &paths, |_, _| {}).unwrap();
        let listings = canticle_store::list_shows(&paths).unwrap();
        let (_, show) = canticle_store::load_show(&paths.shows_dir(), "Sing - Together").unwrap();
        let source_files = fs::read_dir(&source_dir).unwrap().count();
        fs::remove_dir_all(&root).unwrap();

        assert_eq!((first.saved, first.duplicates, first.unreadable), (2, 1, 0));
        assert_eq!(
            (second.saved, second.duplicates, second.unreadable),
            (0, 3, 0)
        );
        assert_eq!(progress.into_inner(), [(0, 3), (1, 3), (2, 3), (3, 3)]);
        assert_eq!(listings.len(), 2);
        assert!(listings
            .values()
            .all(|entry| entry.category.as_deref() == Some("OpenSong")));
        assert_eq!(show.meta.title.as_deref(), Some("Sing / Together"));
        assert_eq!(show.meta.ccli.as_deref(), Some("41"));
        assert_eq!(show.slides.len(), 2);
        assert_eq!(source_files, 3);
    }
}

//! Pre-service missing-media check: scan the current plan and its shows off the UI
//! thread, warn in the plan panel, and relink files that moved or were renamed.

use super::{library_import, theme, CanticleApp};
use canticle_model::{Item, Overlay, Overlays, Project, Show, Template, Templates, VisualsDeck};
use canticle_store::DataPaths;
use eframe::egui;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const FOLDER_SCAN_DEPTH: u32 = 8;
/// Files can vanish or slides change while the plan stays open, so look again.
const RESCAN_EVERY: Duration = Duration::from_secs(30);

/// One stored path and the places that use it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct MediaUse {
    pub path: String,
    pub used_by: String,
}

/// A referenced file that is not on disk, with every place the plan uses it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct MissingFile {
    pub path: String,
    pub filename: String,
    pub uses: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum BannerAction {
    RelinkFile(String),
    RelinkFolder,
}

/// Background scan of the open plan.
#[derive(Default)]
pub(super) struct MediaCheck {
    generation: u64,
    fingerprint: Option<String>,
    started: Option<Instant>,
    completed: bool,
    receiver: Option<mpsc::Receiver<ScanDone>>,
    pub scanning: bool,
    pub missing: Vec<MissingFile>,
    pub error: Option<String>,
}

struct ScanDone {
    generation: u64,
    result: Result<Vec<MissingFile>, String>,
}

/// Snapshot the scan thread needs so it never touches UI state.
#[derive(Clone)]
pub(super) struct ScanInput {
    paths: DataPaths,
    plan: Project,
    listings: Vec<(String, String)>,
    overlays: Overlays,
    templates: Templates,
    visuals: VisualsDeck,
    audio_paths: Vec<String>,
}

pub(super) fn looks_like_file_path(raw: &str) -> bool {
    let path = raw.trim();
    if path.is_empty() {
        return false;
    }
    let lower = path.to_ascii_lowercase();
    !(lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("data:")
        || lower.starts_with("ndi:")
        || lower.starts_with("rtmp:"))
}

pub(super) fn filesystem_path(raw: &str) -> Option<PathBuf> {
    if !looks_like_file_path(raw) {
        return None;
    }
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("file://")
        .or_else(|| trimmed.strip_prefix("FILE://"))
        .unwrap_or(trimmed);
    Some(PathBuf::from(stripped))
}

pub(super) fn file_is_present(raw: &str) -> bool {
    filesystem_path(raw).is_some_and(|path| path.is_file())
}

fn filename_of(raw: &str) -> String {
    filesystem_path(raw)
        .as_ref()
        .and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| raw.trim().to_string())
}

fn push_use(uses: &mut Vec<MediaUse>, path: Option<&str>, used_by: impl Into<String>) {
    let Some(path) = path
        .map(str::trim)
        .filter(|path| looks_like_file_path(path))
    else {
        return;
    };
    uses.push(MediaUse {
        path: path.to_string(),
        used_by: used_by.into(),
    });
}

fn item_media_path(item: &Item) -> Option<&str> {
    item.src.as_deref().or_else(|| {
        item.media
            .as_ref()
            .and_then(|media| media.get("path"))
            .and_then(|path| path.as_str())
    })
}

/// Every file path a show stores: backgrounds, slide media, fonts, and item sources.
pub(super) fn collect_show_uses(show: &Show) -> Vec<MediaUse> {
    let mut uses = Vec::new();
    let show_name = show.name.as_str();

    for media in show.media.values() {
        let label = media
            .name
            .as_deref()
            .filter(|name| !name.is_empty())
            .unwrap_or("media");
        push_use(
            &mut uses,
            media.path.as_deref(),
            format!("{show_name} · {label}"),
        );
    }

    if let Some(fonts) = &show.settings.custom_fonts {
        for font in fonts {
            push_use(
                &mut uses,
                font.path.as_deref(),
                format!("{show_name} · font {}", font.name),
            );
        }
    }

    for (slide_id, slide) in &show.slides {
        let slide_label = slide
            .group
            .as_deref()
            .filter(|group| !group.is_empty())
            .unwrap_or(slide_id);
        push_use(
            &mut uses,
            slide.settings.background_image.as_deref(),
            format!("{show_name} · {slide_label} background"),
        );
        for (index, item) in slide.items.iter().enumerate() {
            push_use(
                &mut uses,
                item_media_path(item),
                format!("{show_name} · {slide_label} item {}", index + 1),
            );
        }
    }

    uses
}

fn collect_drawer_uses(kind: &str, entries: &HashMap<String, Overlay>) -> Vec<MediaUse> {
    let mut uses = Vec::new();
    for entry in entries.values() {
        for (index, item) in entry.items.iter().enumerate() {
            push_use(
                &mut uses,
                item_media_path(item),
                format!("{kind} {} · item {}", entry.name, index + 1),
            );
        }
    }
    uses
}

pub(super) fn collect_visual_uses(deck: &VisualsDeck) -> Vec<MediaUse> {
    let mut uses = Vec::new();
    for clip in &deck.clips {
        if clip.arena.is_some() && clip.path.trim().is_empty() {
            continue;
        }
        let name = if clip.name.trim().is_empty() {
            "clip"
        } else {
            clip.name.as_str()
        };
        push_use(
            &mut uses,
            Some(clip.path.as_str()),
            format!("Visuals · {name}"),
        );
    }
    uses
}

pub(super) fn collect_audio_uses(paths: &[String]) -> Vec<MediaUse> {
    let mut uses = Vec::new();
    for path in paths {
        let name = filename_of(path);
        push_use(&mut uses, Some(path.as_str()), format!("Audio · {name}"));
    }
    uses
}

fn overlay_ids_used_by(show: &Show) -> HashSet<String> {
    let mut ids = HashSet::new();
    for layout in show.layouts.values() {
        for slide in &layout.slides {
            if let Some(overlays) = &slide.overlays {
                ids.extend(overlays.iter().cloned());
            }
        }
    }
    ids
}

fn template_ids_used_by(show: &Show) -> HashSet<String> {
    let mut ids = HashSet::new();
    if let Some(id) = &show.settings.template {
        ids.insert(id.clone());
    }
    for slide in show.slides.values() {
        if let Some(id) = &slide.settings.template {
            ids.insert(id.clone());
        }
    }
    ids
}

fn filter_drawer<T>(all: &HashMap<String, T>, ids: &HashSet<String>) -> HashMap<String, T>
where
    T: Clone,
{
    all.iter()
        .filter(|(id, _)| ids.contains(*id))
        .map(|(id, entry)| (id.clone(), entry.clone()))
        .collect()
}

/// Collect every path the current plan (and the library pieces it uses) points to.
pub(super) fn collect_plan_uses(
    plan: &Project,
    shows: &[(String, Show)],
    overlays: &Overlays,
    templates: &Templates,
    visuals: &VisualsDeck,
    audio_paths: &[String],
) -> Vec<MediaUse> {
    let mut uses = Vec::new();
    let mut overlay_ids = HashSet::new();
    let mut template_ids = HashSet::new();
    let shows_by_id: HashMap<&str, &Show> =
        shows.iter().map(|(id, show)| (id.as_str(), show)).collect();

    for entry in &plan.shows {
        if entry.is_header() || entry.is_placeholder() {
            continue;
        }
        let Some(show) = shows_by_id.get(entry.show_ref.id.as_str()) else {
            continue;
        };
        uses.extend(collect_show_uses(show));
        overlay_ids.extend(overlay_ids_used_by(show));
        template_ids.extend(template_ids_used_by(show));
    }

    let used_overlays = filter_drawer(overlays, &overlay_ids);
    uses.extend(collect_drawer_uses("Overlay", &used_overlays));
    let used_templates: HashMap<String, Template> = filter_drawer(templates, &template_ids);
    uses.extend(collect_drawer_uses("Theme", &used_templates));
    uses.extend(collect_visual_uses(visuals));
    uses.extend(collect_audio_uses(audio_paths));
    uses
}

pub(super) fn missing_from_uses(uses: &[MediaUse]) -> Vec<MissingFile> {
    let mut grouped: BTreeMap<String, MissingFile> = BTreeMap::new();
    for item in uses {
        if file_is_present(&item.path) {
            continue;
        }
        let entry = grouped
            .entry(item.path.clone())
            .or_insert_with(|| MissingFile {
                path: item.path.clone(),
                filename: filename_of(&item.path),
                uses: Vec::new(),
            });
        if !entry.uses.iter().any(|used| used == &item.used_by) {
            entry.uses.push(item.used_by.clone());
        }
    }
    grouped.into_values().collect()
}

fn load_plan_shows(input: &ScanInput) -> Vec<(String, Show)> {
    let names: HashMap<&str, &str> = input
        .listings
        .iter()
        .map(|(id, name)| (id.as_str(), name.as_str()))
        .collect();
    let mut loaded = Vec::new();
    let mut seen = HashSet::new();
    for entry in &input.plan.shows {
        if entry.is_header() || entry.is_placeholder() {
            continue;
        }
        let id = entry.show_ref.id.as_str();
        if !seen.insert(id.to_string()) {
            continue;
        }
        let Some(name) = names.get(id).copied().or(entry.show_ref.name.as_deref()) else {
            continue;
        };
        if let Ok((_, show)) = canticle_store::load_show(&input.paths.shows_dir(), name) {
            loaded.push((id.to_string(), show));
        }
    }
    loaded
}

pub(super) fn scan_plan(input: &ScanInput) -> Vec<MissingFile> {
    let shows = load_plan_shows(input);
    let uses = collect_plan_uses(
        &input.plan,
        &shows,
        &input.overlays,
        &input.templates,
        &input.visuals,
        &input.audio_paths,
    );
    missing_from_uses(&uses)
}

fn walk_folder(dir: &Path, depth: u32, found: &mut HashMap<String, PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if depth < FOLDER_SCAN_DEPTH {
                walk_folder(&path, depth + 1, found);
            }
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        found.entry(name.to_ascii_lowercase()).or_insert(path);
    }
}

/// Map each missing path to a file of the same name under `folder`, if one exists.
pub(super) fn relink_from_folder(
    missing: &[MissingFile],
    folder: &Path,
) -> HashMap<String, String> {
    let mut files = HashMap::new();
    walk_folder(folder, 0, &mut files);
    let mut replacements = HashMap::new();
    for item in missing {
        if let Some(found) = files.get(&item.filename.to_ascii_lowercase()) {
            replacements.insert(item.path.clone(), found.to_string_lossy().into_owned());
        }
    }
    replacements
}

fn rewrite_stored_path(current: &mut String, replacements: &HashMap<String, String>) -> bool {
    if let Some(next) = replacements.get(current) {
        if next != current {
            *current = next.clone();
            return true;
        }
    }
    false
}

fn rewrite_optional_path(
    current: &mut Option<String>,
    replacements: &HashMap<String, String>,
) -> bool {
    let Some(path) = current.as_mut() else {
        return false;
    };
    rewrite_stored_path(path, replacements)
}

fn rewrite_item(item: &mut Item, replacements: &HashMap<String, String>) -> bool {
    let mut changed = rewrite_optional_path(&mut item.src, replacements);
    if let Some(media) = item.media.as_mut() {
        if let Some(path) = media.get("path").and_then(|value| value.as_str()) {
            if let Some(next) = replacements.get(path) {
                media["path"] = serde_json::Value::String(next.clone());
                changed = true;
            }
        }
    }
    changed
}

pub(super) fn rewrite_show(show: &mut Show, replacements: &HashMap<String, String>) -> bool {
    let mut changed = false;
    for media in show.media.values_mut() {
        changed |= rewrite_optional_path(&mut media.path, replacements);
    }
    if let Some(fonts) = show.settings.custom_fonts.as_mut() {
        for font in fonts {
            changed |= rewrite_optional_path(&mut font.path, replacements);
        }
    }
    for slide in show.slides.values_mut() {
        changed |= rewrite_optional_path(&mut slide.settings.background_image, replacements);
        for item in &mut slide.items {
            changed |= rewrite_item(item, replacements);
        }
    }
    changed
}

fn rewrite_drawer_entry(entry: &mut Overlay, replacements: &HashMap<String, String>) -> bool {
    let mut changed = false;
    for item in &mut entry.items {
        changed |= rewrite_item(item, replacements);
    }
    changed
}

pub(super) fn rewrite_visuals(
    deck: &mut VisualsDeck,
    replacements: &HashMap<String, String>,
) -> bool {
    let mut changed = false;
    for clip in &mut deck.clips {
        changed |= rewrite_stored_path(&mut clip.path, replacements);
    }
    changed
}

pub(super) fn rewrite_audio_paths(
    paths: &mut [String],
    replacements: &HashMap<String, String>,
) -> bool {
    let mut changed = false;
    for path in paths {
        changed |= rewrite_stored_path(path, replacements);
    }
    changed
}

pub(super) struct RelinkStore<'a> {
    pub paths: &'a DataPaths,
    pub plan: &'a Project,
    pub listings: &'a [(String, String)],
    pub overlays: &'a mut Overlays,
    pub templates: &'a mut Templates,
    pub visuals: &'a mut VisualsDeck,
    pub audio_paths: &'a mut [String],
}

/// Rewrite every stored path in the library that the replacements name, after a backup.
pub(super) fn persist_relinks(
    store: RelinkStore<'_>,
    replacements: &HashMap<String, String>,
) -> anyhow::Result<usize> {
    let RelinkStore {
        paths,
        plan,
        listings,
        overlays,
        templates,
        visuals,
        audio_paths,
    } = store;
    anyhow::ensure!(!replacements.is_empty(), "nothing to relink");
    super::backups::backup_before(
        paths,
        canticle_store::backup::BackupReason::Manual,
        "relink",
    )?;

    let names: HashMap<&str, &str> = listings
        .iter()
        .map(|(id, name)| (id.as_str(), name.as_str()))
        .collect();
    let mut rewritten = 0usize;
    let mut seen = HashSet::new();

    for entry in &plan.shows {
        if entry.is_header() || entry.is_placeholder() {
            continue;
        }
        let id = entry.show_ref.id.as_str();
        if !seen.insert(id.to_string()) {
            continue;
        }
        let Some(name) = names.get(id).copied().or(entry.show_ref.name.as_deref()) else {
            continue;
        };
        let (show_id, mut show) = canticle_store::load_show(&paths.shows_dir(), name)?;
        if rewrite_show(&mut show, replacements) {
            canticle_store::save_show(&paths.shows_dir(), &show_id, name, &show)?;
            rewritten += 1;
        }
    }

    let mut overlays_changed = false;
    for overlay in overlays.values_mut() {
        overlays_changed |= rewrite_drawer_entry(overlay, replacements);
    }
    if overlays_changed {
        canticle_store::drawer::save_overlays(paths, overlays)?;
        rewritten += 1;
    }

    let mut templates_changed = false;
    for template in templates.values_mut() {
        templates_changed |= rewrite_drawer_entry(template, replacements);
    }
    if templates_changed {
        canticle_store::save_templates(paths, templates)?;
        rewritten += 1;
    }

    if rewrite_visuals(visuals, replacements) {
        canticle_store::save_visuals(&paths.config_dir, visuals)?;
        rewritten += 1;
    }

    if rewrite_audio_paths(audio_paths, replacements) {
        rewritten += 1;
    }

    Ok(rewritten)
}

pub(super) fn warning_text(missing: &[MissingFile]) -> String {
    match missing.len() {
        0 => String::new(),
        1 => "1 media file this plan needs is missing.".into(),
        n => format!("{n} media files this plan needs are missing."),
    }
}

pub(super) fn banner(ui: &mut egui::Ui, state: &MediaCheck) -> Option<BannerAction> {
    if state.scanning && !state.completed {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(
                egui::RichText::new("Checking media files…")
                    .size(12.0)
                    .color(theme::TEXT_SECONDARY),
            );
        });
        ui.add_space(4.0);
        return None;
    }
    if state.missing.is_empty() && state.error.is_none() {
        return None;
    }

    let mut action = None;
    let frame = egui::Frame::new()
        .fill(theme::SYS_YELLOW.gamma_multiply(0.12))
        .stroke(egui::Stroke::new(
            1.0,
            theme::SYS_YELLOW.gamma_multiply(0.55),
        ))
        .inner_margin(egui::Margin::symmetric(8, 6))
        .corner_radius(4);
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        if let Some(error) = &state.error {
            ui.colored_label(theme::SYS_YELLOW, error);
        }
        if !state.missing.is_empty() {
            ui.label(
                egui::RichText::new(warning_text(&state.missing))
                    .size(12.0)
                    .color(theme::SYS_YELLOW),
            );
            ui.label(
                egui::RichText::new("These files will not appear when the slide goes live.")
                    .size(11.0)
                    .color(theme::TEXT_SECONDARY),
            );
            egui::ScrollArea::vertical()
                .max_height(160.0)
                .show(ui, |ui| {
                    for item in &state.missing {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(&item.filename)
                                    .size(12.0)
                                    .color(theme::TEXT_PRIMARY),
                            );
                            if ui
                                .small_button("Relink…")
                                .on_hover_text("Pick a replacement file for this missing media")
                                .clicked()
                            {
                                action = Some(BannerAction::RelinkFile(item.path.clone()));
                            }
                        });
                        let used = item.uses.join("; ");
                        ui.label(
                            egui::RichText::new(used)
                                .size(11.0)
                                .color(theme::TEXT_SECONDARY),
                        );
                    }
                });
            ui.add_space(4.0);
            if ui
                .small_button("Relink from folder…")
                .on_hover_text("Find every missing file in a folder by filename")
                .clicked()
            {
                action = Some(BannerAction::RelinkFolder);
            }
        }
    });
    ui.add_space(6.0);
    action
}

fn fingerprint(
    plan_id: &str,
    plan: &Project,
    visuals: &VisualsDeck,
    audio_paths: &[String],
) -> String {
    let shows: Vec<&str> = plan
        .shows
        .iter()
        .filter(|entry| !entry.is_header() && !entry.is_placeholder())
        .map(|entry| entry.show_ref.id.as_str())
        .collect();
    let clips: Vec<&str> = visuals
        .clips
        .iter()
        .map(|clip| clip.path.as_str())
        .collect();
    format!(
        "{plan_id}|{}|{}|{}",
        shows.join(","),
        clips.join(","),
        audio_paths.join(",")
    )
}

impl CanticleApp {
    fn media_check_input(&self) -> Option<(String, ScanInput, String)> {
        let paths = self.paths.as_ref().ok()?.clone();
        let plan_id = self.selected_plan.clone()?;
        let plan = self.projects.as_ref()?.projects.get(&plan_id)?.clone();
        let listings = self
            .listings
            .iter()
            .map(|listing| (listing.id.clone(), listing.name.clone()))
            .collect::<Vec<_>>();
        let overlays = self.overlays.clone().unwrap_or_default();
        let templates = self.templates.clone().unwrap_or_default();
        let audio_paths = self
            .rp
            .data
            .audio
            .iter()
            .map(|item| item.path.clone())
            .collect::<Vec<_>>();
        let mark = fingerprint(&plan_id, &plan, &self.visuals_deck, &audio_paths);
        Some((
            plan_id,
            ScanInput {
                paths,
                plan,
                listings,
                overlays,
                templates,
                visuals: self.visuals_deck.clone(),
                audio_paths,
            },
            mark,
        ))
    }

    pub(super) fn media_check_tick(&mut self, ctx: &egui::Context) {
        if let Some(receiver) = &self.media_check.receiver {
            match receiver.try_recv() {
                Ok(done) => {
                    self.media_check.receiver = None;
                    self.media_check.scanning = false;
                    self.media_check.completed = true;
                    if done.generation == self.media_check.generation {
                        match done.result {
                            Ok(missing) => {
                                self.media_check.missing = missing;
                                self.media_check.error = None;
                            }
                            Err(error) => {
                                self.media_check.error = Some(error);
                            }
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.media_check.receiver = None;
                    self.media_check.scanning = false;
                    self.media_check.error =
                        Some("The media check stopped before it finished.".into());
                }
            }
        }

        if self.library_tab != super::LibraryTab::Plans {
            return;
        }
        let Some((_, input, mark)) = self.media_check_input() else {
            self.media_check.missing.clear();
            self.media_check.fingerprint = None;
            return;
        };
        if self.media_check.scanning {
            return;
        }
        if self.media_check.fingerprint.as_deref() == Some(mark.as_str()) {
            let age = self.media_check.started.map(|at| at.elapsed());
            if let Some(wait) = age.and_then(|age| RESCAN_EVERY.checked_sub(age)) {
                ctx.request_repaint_after(wait);
                return;
            }
        }

        self.media_check.generation = self.media_check.generation.wrapping_add(1);
        let generation = self.media_check.generation;
        self.media_check.fingerprint = Some(mark);
        self.media_check.started = Some(Instant::now());
        self.media_check.scanning = true;
        let (tx, rx) = mpsc::channel();
        self.media_check.receiver = Some(rx);
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("media-check".into())
            .spawn(move || {
                let result = Ok(scan_plan(&input));
                let _ = tx.send(ScanDone { generation, result });
                ctx.request_repaint();
            });
        if spawned.is_err() {
            self.media_check.receiver = None;
            self.media_check.scanning = false;
            self.media_check.fingerprint = None;
            self.media_check.error = Some("Could not start the media check.".into());
        }
    }

    pub(super) fn apply_media_banner_action(&mut self, action: BannerAction) {
        let result = match action {
            BannerAction::RelinkFile(path) => self.relink_one_media_file(&path),
            BannerAction::RelinkFolder => self.relink_missing_media_from_folder(),
        };
        match result {
            Ok(Some(message)) => {
                self.library_message = Some(super::LibraryNotice::ok(message));
                self.media_check.fingerprint = None;
            }
            Ok(None) => {}
            Err(error) => {
                self.library_message = Some(super::LibraryNotice::error(format!(
                    "Could not relink media: {error:#}"
                )));
            }
        }
    }

    fn relink_one_media_file(&mut self, missing_path: &str) -> anyhow::Result<Option<String>> {
        let picked = library_import::pick_import_paths(false)?;
        let Some(replacement) = picked.into_iter().next() else {
            return Ok(None);
        };
        anyhow::ensure!(
            replacement.is_file(),
            "{} is not a file",
            replacement.display()
        );
        let mut replacements = HashMap::new();
        replacements.insert(
            missing_path.to_string(),
            replacement.to_string_lossy().into_owned(),
        );
        self.persist_media_relinks(&replacements)?;
        Ok(Some(format!("Relinked {}.", filename_of(missing_path))))
    }

    fn relink_missing_media_from_folder(&mut self) -> anyhow::Result<Option<String>> {
        let picked = library_import::pick_import_paths(true)?;
        let Some(folder) = picked.into_iter().next() else {
            return Ok(None);
        };
        anyhow::ensure!(folder.is_dir(), "{} is not a folder", folder.display());
        let replacements = relink_from_folder(&self.media_check.missing, &folder);
        anyhow::ensure!(
            !replacements.is_empty(),
            "no missing files were found in that folder"
        );
        let count = replacements.len();
        self.persist_media_relinks(&replacements)?;
        Ok(Some(if count == 1 {
            "Relinked 1 missing file.".into()
        } else {
            format!("Relinked {count} missing files.")
        }))
    }

    fn persist_media_relinks(
        &mut self,
        replacements: &HashMap<String, String>,
    ) -> anyhow::Result<()> {
        let paths = self
            .paths
            .as_ref()
            .map_err(|error| anyhow::anyhow!(error.to_string()))?
            .clone();
        let plan_id = self
            .selected_plan
            .clone()
            .ok_or_else(|| anyhow::anyhow!("no plan is open"))?;
        let plan = self
            .projects
            .as_ref()
            .and_then(|file| file.projects.get(&plan_id))
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("plan not found"))?;
        let listings = self
            .listings
            .iter()
            .map(|listing| (listing.id.clone(), listing.name.clone()))
            .collect::<Vec<_>>();
        let mut overlays = self.overlays.clone().unwrap_or_default();
        let mut templates = self.templates.clone().unwrap_or_default();
        let mut visuals = self.visuals_deck.clone();
        let mut audio_paths: Vec<String> = self
            .rp
            .data
            .audio
            .iter()
            .map(|item| item.path.clone())
            .collect();

        persist_relinks(
            RelinkStore {
                paths: &paths,
                plan: &plan,
                listings: &listings,
                overlays: &mut overlays,
                templates: &mut templates,
                visuals: &mut visuals,
                audio_paths: &mut audio_paths,
            },
            replacements,
        )?;

        self.overlays = Some(overlays);
        self.templates = Some(templates);
        self.visuals_deck = visuals;
        for (item, path) in self.rp.data.audio.iter_mut().zip(audio_paths) {
            item.path = path;
        }
        self.rp.save_if_changed(Some(paths.config_dir.as_path()));
        self.plan_show_cache.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library_actions;
    use canticle_model::{Media, MediaType};

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "canticle-media-check-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn paths(&self) -> DataPaths {
            DataPaths {
                config_dir: self.0.clone(),
                data_dir: self.0.clone(),
            }
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write_file(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, b"Amazing grace public-domain still").unwrap();
        path
    }

    fn show_with_background(name: &str, media_path: &str) -> Show {
        let mut show: Show = serde_json::from_value(serde_json::json!({
            "name": name,
            "settings": { "activeLayout": "layout" },
            "timestamps": { "created": 0 },
            "slides": {
                "slide": {
                    "group": "Verse",
                    "color": null,
                    "notes": "",
                    "settings": {},
                    "items": [{
                        "type": "text",
                        "style": "",
                        "lines": [{ "align": "", "text": [{ "value": "Amazing grace, how sweet the sound", "style": "" }] }]
                    }]
                }
            },
            "layouts": {
                "layout": {
                    "name": "Default",
                    "notes": "",
                    "slides": [{ "id": "slide", "background": "bg" }]
                }
            },
            "media": {}
        }))
        .unwrap();
        show.media.insert(
            "bg".into(),
            Media {
                id: Some("bg".into()),
                name: Some("amazing-grace-still.png".into()),
                path: Some(media_path.into()),
                camera_group: None,
                media_type: Some(MediaType::Image),
                video_type: Some("background".into()),
                muted: None,
                media_loop: None,
                filters: None,
                base64: None,
                cloud: None,
                extra: Default::default(),
            },
        );
        show
    }

    #[test]
    fn collects_background_item_and_font_paths_from_a_show() {
        let mut show = show_with_background("Amazing Grace", "/media/amazing-grace-still.png");
        show.settings.custom_fonts = Some(vec![canticle_model::CustomFont {
            font_type: Some("local".into()),
            name: "Parish".into(),
            path: Some("/fonts/parish.ttf".into()),
        }]);
        show.slides.get_mut("slide").unwrap().items.push(Item {
            src: Some("/media/cross.png".into()),
            item_type: Some(canticle_model::ItemType::Media),
            style: String::new(),
            ..Default::default()
        });
        show.slides
            .get_mut("slide")
            .unwrap()
            .settings
            .background_image = Some("/media/legacy-bg.jpg".into());

        let uses = collect_show_uses(&show);
        let paths: Vec<_> = uses.iter().map(|item| item.path.as_str()).collect();
        assert!(paths.contains(&"/media/amazing-grace-still.png"));
        assert!(paths.contains(&"/fonts/parish.ttf"));
        assert!(paths.contains(&"/media/cross.png"));
        assert!(paths.contains(&"/media/legacy-bg.jpg"));
        assert!(uses
            .iter()
            .any(|item| item.used_by.contains("Amazing Grace")));
    }

    #[test]
    fn skips_web_and_empty_paths() {
        assert!(!looks_like_file_path(""));
        assert!(!looks_like_file_path("https://example.test/loop.mp4"));
        assert!(looks_like_file_path("/media/amazing-grace-still.png"));
        assert_eq!(
            filesystem_path("file:///media/amazing-grace-still.png").unwrap(),
            PathBuf::from("/media/amazing-grace-still.png")
        );
    }

    #[test]
    fn reports_missing_files_and_where_they_are_used() {
        let scratch = Scratch::new();
        let present = write_file(&scratch.0, "present.png");
        let missing_path = scratch.0.join("gone.png");
        let uses = vec![
            MediaUse {
                path: present.to_string_lossy().into_owned(),
                used_by: "Amazing Grace · present".into(),
            },
            MediaUse {
                path: missing_path.to_string_lossy().into_owned(),
                used_by: "Amazing Grace · background".into(),
            },
            MediaUse {
                path: missing_path.to_string_lossy().into_owned(),
                used_by: "Visuals · verse loop".into(),
            },
        ];
        let missing = missing_from_uses(&uses);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].filename, "gone.png");
        assert_eq!(
            missing[0].uses,
            vec![
                "Amazing Grace · background".to_string(),
                "Visuals · verse loop".to_string()
            ]
        );
        assert_eq!(
            warning_text(&missing),
            "1 media file this plan needs is missing."
        );
    }

    #[test]
    fn folder_relink_matches_missing_files_by_filename() {
        let scratch = Scratch::new();
        let folder = scratch.0.join("Church Media");
        std::fs::create_dir_all(folder.join("stills")).unwrap();
        let found = write_file(&folder.join("stills"), "Amazing-Grace-Still.PNG");
        write_file(&folder, "unrelated.png");

        let missing = vec![MissingFile {
            path: "/old/mac/amazing-grace-still.png".into(),
            filename: "amazing-grace-still.png".into(),
            uses: vec!["Amazing Grace · background".into()],
        }];
        let replacements = relink_from_folder(&missing, &folder);
        assert_eq!(
            replacements
                .get("/old/mac/amazing-grace-still.png")
                .map(String::as_str),
            Some(found.to_string_lossy().as_ref())
        );
    }

    #[test]
    fn scan_and_persist_relink_update_the_plan_show() {
        let scratch = Scratch::new();
        let paths = scratch.paths();
        library_actions::initialize(&paths).unwrap();
        let (id, name) = library_actions::create_show_with_lyrics(
            &paths,
            "Amazing Grace",
            "Amazing grace, how sweet the sound",
            canticle_model::resplit::LyricSplit::WholeSection,
        )
        .unwrap();
        let missing = scratch.0.join("missing-amazing-grace-still.png");
        let replacement = write_file(&scratch.0, "found-amazing-grace-still.png");
        let (_, mut show) = canticle_store::load_show(&paths.shows_dir(), &name).unwrap();
        show.media.insert(
            "bg".into(),
            Media {
                id: Some("bg".into()),
                name: Some("missing-amazing-grace-still.png".into()),
                path: Some(missing.to_string_lossy().into_owned()),
                camera_group: None,
                media_type: Some(MediaType::Image),
                video_type: Some("background".into()),
                muted: None,
                media_loop: None,
                filters: None,
                base64: None,
                cloud: None,
                extra: Default::default(),
            },
        );
        canticle_store::save_show(&paths.shows_dir(), &id, &name, &show).unwrap();

        let plan_id = library_actions::create_plan(&paths, "Sunday").unwrap();
        library_actions::add_show_to_plan(&paths, &plan_id, &id).unwrap();
        let plan = canticle_store::load_projects(&paths)
            .unwrap()
            .projects
            .remove(&plan_id)
            .unwrap();

        let input = ScanInput {
            paths: paths.clone(),
            plan: plan.clone(),
            listings: vec![(id.clone(), name.clone())],
            overlays: HashMap::new(),
            templates: HashMap::new(),
            visuals: VisualsDeck::default(),
            audio_paths: Vec::new(),
        };
        let missing_files = scan_plan(&input);
        assert_eq!(missing_files.len(), 1);
        assert!(missing_files[0]
            .uses
            .iter()
            .any(|used| used.contains("Amazing Grace")));

        let mut replacements = HashMap::new();
        replacements.insert(
            missing.to_string_lossy().into_owned(),
            replacement.to_string_lossy().into_owned(),
        );
        let mut overlays = HashMap::new();
        let mut templates = HashMap::new();
        let mut visuals = VisualsDeck::default();
        persist_relinks(
            RelinkStore {
                paths: &paths,
                plan: &plan,
                listings: &[(id.clone(), name.clone())],
                overlays: &mut overlays,
                templates: &mut templates,
                visuals: &mut visuals,
                audio_paths: &mut [],
            },
            &replacements,
        )
        .unwrap();

        let (_, saved) = canticle_store::load_show(&paths.shows_dir(), &name).unwrap();
        assert_eq!(
            saved.media["bg"].path.as_deref(),
            Some(replacement.to_string_lossy().as_ref())
        );
        assert!(scan_plan(&ScanInput {
            paths,
            plan,
            listings: vec![(id, name)],
            overlays: HashMap::new(),
            templates: HashMap::new(),
            visuals: VisualsDeck::default(),
            audio_paths: Vec::new(),
        })
        .is_empty());
    }

    #[test]
    fn rewrite_show_updates_item_src_and_media_json() {
        let mut show = show_with_background("Amazing Grace", "/old/amazing-grace-still.png");
        show.slides.get_mut("slide").unwrap().items.push(Item {
            src: Some("/old/cross.png".into()),
            media: Some(serde_json::json!({ "path": "/old/cross.png", "type": "image" })),
            style: String::new(),
            ..Default::default()
        });
        let mut replacements = HashMap::new();
        replacements.insert(
            "/old/amazing-grace-still.png".into(),
            "/new/amazing-grace-still.png".into(),
        );
        replacements.insert("/old/cross.png".into(), "/new/cross.png".into());
        assert!(rewrite_show(&mut show, &replacements));
        assert_eq!(
            show.media["bg"].path.as_deref(),
            Some("/new/amazing-grace-still.png")
        );
        let item = &show.slides["slide"].items[1];
        assert_eq!(item.src.as_deref(), Some("/new/cross.png"));
        assert_eq!(
            item.media.as_ref().unwrap()["path"].as_str(),
            Some("/new/cross.png")
        );
    }
}

//! Pre-service check: scan the current plan and its shows off the UI thread, warn in
//! the plan panel, and relink files that moved or were renamed. Also reports lyric
//! overflow, text contrast, missing or disconnected screens, and backup age.

#[path = "pre_service.rs"]
mod pre_service;

use super::{library_import, theme, CanticleApp};
use canticle_compositor::background_paint::is_video_path;
use canticle_compositor::video_health::{
    check_video_clip, live_failure_warning, live_video_failures, live_video_starting,
    video_tools_ready,
};
use canticle_model::{Item, Overlay, Overlays, Project, Show, Template, Templates, VisualsDeck};
use canticle_store::DataPaths;
use eframe::egui;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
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

/// A present video clip the plan needs that will not play.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct VideoIssue {
    pub path: String,
    pub filename: String,
    pub uses: Vec<String>,
    pub missing_tools: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct ScanReport {
    pub missing: Vec<MissingFile>,
    pub video_issues: Vec<VideoIssue>,
    pub ffmpeg_missing: bool,
    pub(super) overflow: Vec<pre_service::OverflowIssue>,
    pub(super) contrast: Vec<pre_service::ContrastIssue>,
    pub(super) backup: pre_service::BackupAge,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BannerAction {
    RelinkFile(String),
    RelinkFolder,
}

/// Background scan of the open plan.
#[derive(Default)]
pub(super) struct MediaCheck {
    generation: u64,
    fingerprint: Option<String>,
    started: Option<Instant>,
    completed_at: Option<Instant>,
    pub(super) completed: bool,
    cancel: Option<Arc<AtomicBool>>,
    receiver: Option<mpsc::Receiver<ScanEvent>>,
    relink_receiver: Option<mpsc::Receiver<RelinkDone>>,
    pub scanning: bool,
    pub relinking: bool,
    pub missing: Vec<MissingFile>,
    pub video_issues: Vec<VideoIssue>,
    pub ffmpeg_missing: bool,
    pub(super) overflow: Vec<pre_service::OverflowIssue>,
    pub(super) contrast: Vec<pre_service::ContrastIssue>,
    pub(super) screens: Vec<pre_service::ScreenIssue>,
    pub(super) backup: pre_service::BackupAge,
    pub error: Option<String>,
    /// The plan the banner was last drawn for, and how many times that changed.
    /// The count keys the banner's scroll areas, so a new plan starts at the top.
    scroll_plan: Option<String>,
    scroll_epoch: u64,
}

impl MediaCheck {
    fn follow_plan(&mut self, plan_id: Option<&str>) {
        if self.scroll_plan.as_deref() != plan_id {
            self.scroll_plan = plan_id.map(str::to_owned);
            self.scroll_epoch = self.scroll_epoch.wrapping_add(1);
        }
    }
}

enum ScanEvent {
    Missing {
        generation: u64,
        missing: Vec<MissingFile>,
    },
    Done {
        generation: u64,
        result: Result<ScanReport, String>,
    },
    Cancelled,
}

struct RelinkDone {
    result: Result<Option<RelinkPicked>, String>,
}

/// Path replacements chosen by the picker or folder walk. Persist happens later
/// on the UI thread against whatever the library looks like then.
struct RelinkPicked {
    replacements: HashMap<String, String>,
    message: String,
}

struct RelinkJob {
    action: BannerAction,
    missing: Vec<MissingFile>,
}

/// Result of matching missing files to names found under a folder.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct FolderRelink {
    pub replacements: HashMap<String, String>,
    pub ambiguous: Vec<String>,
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
    outputs: pre_service::OutputSetup,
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

#[cfg(test)]
pub(super) fn scan_plan(input: &ScanInput) -> ScanReport {
    scan_plan_with_progress(input, &AtomicBool::new(false), |_| {}).unwrap_or_default()
}

fn video_uses_without_audio_entries(uses: &[MediaUse]) -> Vec<MediaUse> {
    uses.iter()
        .filter(|item| !item.used_by.starts_with("Audio · "))
        .cloned()
        .collect()
}

fn scan_plan_with_progress(
    input: &ScanInput,
    cancel: &AtomicBool,
    mut on_missing: impl FnMut(Vec<MissingFile>),
) -> Option<ScanReport> {
    let shows = load_plan_shows(input);
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    let uses = collect_plan_uses(
        &input.plan,
        &shows,
        &input.overlays,
        &input.templates,
        &input.visuals,
        &input.audio_paths,
    );
    let missing = missing_from_uses(&uses);
    on_missing(missing.clone());
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    let tools_ready = video_tools_ready();
    let video_uses = video_uses_without_audio_entries(&uses);
    let (ffmpeg_missing, video_issues) = video_issues_from_uses(&video_uses, tools_ready, |path| {
        if cancel.load(Ordering::Relaxed) {
            return true;
        }
        check_video_clip(path).is_ok()
    });
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    let (overflow, contrast) =
        pre_service::overflow_and_contrast(&input.plan, &shows, &input.templates, &input.outputs);
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    Some(ScanReport {
        missing,
        video_issues,
        ffmpeg_missing,
        overflow,
        contrast,
        backup: pre_service::backup_age(&input.paths),
    })
}

/// Present video clips that cannot play. Missing files stay in the missing-file list.
pub(super) fn video_issues_from_uses(
    uses: &[MediaUse],
    tools_ready: bool,
    mut decodes: impl FnMut(&str) -> bool,
) -> (bool, Vec<VideoIssue>) {
    let mut grouped: BTreeMap<String, VideoIssue> = BTreeMap::new();
    let mut decoded_ok: HashSet<String> = HashSet::new();
    let mut any_present_video = false;
    for item in uses {
        if !is_video_path(&item.path) || !file_is_present(&item.path) {
            continue;
        }
        any_present_video = true;
        if tools_ready {
            if decoded_ok.contains(&item.path) {
                continue;
            }
            if let Some(entry) = grouped.get_mut(&item.path) {
                if !entry.uses.iter().any(|used| used == &item.used_by) {
                    entry.uses.push(item.used_by.clone());
                }
                continue;
            }
            let probe_path = filesystem_path(&item.path)
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_else(|| item.path.clone());
            if decodes(&probe_path) {
                decoded_ok.insert(item.path.clone());
                continue;
            }
        }
        let entry = grouped
            .entry(item.path.clone())
            .or_insert_with(|| VideoIssue {
                path: item.path.clone(),
                filename: filename_of(&item.path),
                uses: Vec::new(),
                missing_tools: !tools_ready,
            });
        if !entry.uses.iter().any(|used| used == &item.used_by) {
            entry.uses.push(item.used_by.clone());
        }
    }
    (
        !tools_ready && any_present_video,
        grouped.into_values().collect(),
    )
}

fn walk_folder(dir: &Path, depth: u32, found: &mut HashMap<String, Vec<PathBuf>>) {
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
        found
            .entry(name.to_ascii_lowercase())
            .or_default()
            .push(path);
    }
}

/// Map each missing path to a unique file of the same name under `folder`.
/// Names that match more than one file, or that more than one missing path
/// shares, are left unmatched and listed in `ambiguous`.
pub(super) fn relink_from_folder(missing: &[MissingFile], folder: &Path) -> FolderRelink {
    let mut files = HashMap::new();
    walk_folder(folder, 0, &mut files);
    let mut missing_names: HashMap<String, usize> = HashMap::new();
    for item in missing {
        *missing_names
            .entry(item.filename.to_ascii_lowercase())
            .or_default() += 1;
    }
    let mut replacements = HashMap::new();
    let mut ambiguous = Vec::new();
    for item in missing {
        let key = item.filename.to_ascii_lowercase();
        let shared_missing = missing_names.get(&key).copied().unwrap_or(0) > 1;
        match files.get(&key).map(Vec::as_slice) {
            Some([found]) if !shared_missing => {
                replacements.insert(item.path.clone(), found.to_string_lossy().into_owned());
            }
            Some(found)
                if (found.len() > 1 || shared_missing)
                    && !ambiguous.iter().any(|name| name == &item.filename) =>
            {
                ambiguous.push(item.filename.clone());
            }
            _ => {}
        }
    }
    FolderRelink {
        replacements,
        ambiguous,
    }
}

fn folder_relink_message(count: usize, ambiguous: &[String]) -> String {
    let mut message = if count == 1 {
        "Relinked 1 missing file.".into()
    } else {
        format!("Relinked {count} missing files.")
    };
    if !ambiguous.is_empty() {
        message.push_str(" Skipped ambiguous names: ");
        message.push_str(&ambiguous.join(", "));
        message.push('.');
    }
    message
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
    /// `None` when overlays failed to load. Relink must not write an empty file.
    pub overlays: Option<&'a mut Overlays>,
    /// `None` when templates failed to load. Relink must not write an empty file.
    pub templates: Option<&'a mut Templates>,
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
        // A plan can still name a song that was deleted. Skip it so later shows
        // that were already rewritten stay consistent with the rest of the library.
        let Ok((show_id, mut show)) = canticle_store::load_show(&paths.shows_dir(), name) else {
            continue;
        };
        if rewrite_show(&mut show, replacements) {
            canticle_store::save_show(&paths.shows_dir(), &show_id, name, &show)?;
            rewritten += 1;
        }
    }

    if let Some(overlays) = overlays {
        let mut overlays_changed = false;
        for overlay in overlays.values_mut() {
            overlays_changed |= rewrite_drawer_entry(overlay, replacements);
        }
        if overlays_changed {
            canticle_store::drawer::save_overlays(paths, overlays)?;
            rewritten += 1;
        }
    }

    if let Some(templates) = templates {
        let mut templates_changed = false;
        for template in templates.values_mut() {
            templates_changed |= rewrite_drawer_entry(template, replacements);
        }
        if templates_changed {
            canticle_store::save_templates(paths, templates)?;
            rewritten += 1;
        }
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

pub(super) fn video_warning_text(ffmpeg_missing: bool, issues: &[VideoIssue]) -> String {
    if ffmpeg_missing {
        return "FFmpeg is missing, so this plan's video clips will not play.".into();
    }
    match issues.len() {
        0 => String::new(),
        1 => "1 video clip this plan needs will not decode.".into(),
        n => format!("{n} video clips this plan needs will not decode."),
    }
}

fn media_check_has_warnings(state: &MediaCheck) -> bool {
    !state.missing.is_empty()
        || state.error.is_some()
        || state.ffmpeg_missing
        || !state.video_issues.is_empty()
        || !state.overflow.is_empty()
        || !state.contrast.is_empty()
        || !state.screens.is_empty()
        || (state.completed && state.backup.is_stale())
}

fn paint_check_icon(ui: &mut egui::Ui, kind: CheckIcon) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
    let painter = ui.painter();
    let stroke = egui::Stroke::new(1.2, theme::ACCENT);
    match kind {
        CheckIcon::Media => {
            painter.rect_stroke(rect.shrink(1.5), 2.0, stroke, egui::StrokeKind::Inside);
            painter.circle_filled(rect.center() + egui::vec2(-2.0, 1.5), 1.6, theme::ACCENT);
        }
        CheckIcon::Overflow => {
            painter.line_segment(
                [
                    rect.left_center() + egui::vec2(2.0, -3.0),
                    rect.right_center() + egui::vec2(-2.0, -3.0),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    rect.left_center() + egui::vec2(2.0, 0.0),
                    rect.right_center() + egui::vec2(-4.0, 0.0),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    rect.left_center() + egui::vec2(2.0, 3.0),
                    rect.right_center() + egui::vec2(-1.0, 3.0),
                ],
                stroke,
            );
        }
        CheckIcon::Contrast => {
            painter.circle_stroke(rect.center(), 5.0, stroke);
            painter.circle_filled(rect.center(), 2.2, theme::ACCENT);
        }
        CheckIcon::Screens => {
            painter.rect_stroke(
                egui::Rect::from_center_size(
                    rect.center() - egui::vec2(0.0, 1.0),
                    egui::vec2(11.0, 8.0),
                ),
                1.5,
                stroke,
                egui::StrokeKind::Inside,
            );
            painter.line_segment(
                [
                    rect.center() + egui::vec2(-3.0, 5.0),
                    rect.center() + egui::vec2(3.0, 5.0),
                ],
                stroke,
            );
        }
        CheckIcon::Backup => {
            painter.circle_stroke(rect.center(), 5.0, stroke);
            painter.line_segment(
                [rect.center(), rect.center() + egui::vec2(0.0, -3.0)],
                stroke,
            );
            painter.line_segment(
                [rect.center(), rect.center() + egui::vec2(2.5, 1.0)],
                stroke,
            );
        }
    }
}

#[derive(Clone, Copy)]
enum CheckIcon {
    Media,
    Overflow,
    Contrast,
    Screens,
    Backup,
}

fn section_title(ui: &mut egui::Ui, icon: CheckIcon, title: &str, advisory: bool) {
    ui.horizontal(|ui| {
        paint_check_icon(ui, icon);
        ui.label(egui::RichText::new(title).size(12.0).color(if advisory {
            theme::ACCENT
        } else {
            theme::SYS_YELLOW
        }));
    });
}

/// Missing files from the early scan stay visible, with Relink, while probes run.
pub(super) fn banner_lists_missing_files(state: &MediaCheck) -> bool {
    !state.missing.is_empty() && !state.relinking
}

/// Height the sidebar keeps for the service order when warnings are long.
const SERVICE_ORDER_MIN_H: f32 = 160.0;
/// Enough to show the first warning's title and that there is more below.
const BANNER_MIN_H: f32 = 48.0;

/// Names every kind of warning the banner lists, so one that is scrolled out of
/// sight is still known about. `None` when the banner lists none.
fn warning_summary(state: &MediaCheck) -> Option<String> {
    if state.relinking {
        return None;
    }
    let categories: Vec<&str> = [
        (state.error.is_some(), "Check failed"),
        (
            state.ffmpeg_missing || !state.video_issues.is_empty(),
            "Video",
        ),
        (!state.missing.is_empty(), "Media"),
        (!state.overflow.is_empty(), "Text fit"),
        (!state.contrast.is_empty(), "Contrast"),
        (!state.screens.is_empty(), "Screens"),
        (state.completed && state.backup.is_stale(), "Backup"),
    ]
    .into_iter()
    .filter_map(|(active, name)| active.then_some(name))
    .collect();
    let noun = match categories.len() {
        0 => return None,
        1 => "warning",
        _ => "warnings",
    };
    Some(format!(
        "{} {noun}: {}",
        categories.len(),
        categories.join(", ")
    ))
}

/// The banner above the service order: a summary that never scrolls, then the
/// details. Together they keep to their share of `list_h`, the height the
/// warnings and the order split, so they never crowd the order out.
pub(super) fn sidebar_banner(
    ui: &mut egui::Ui,
    state: &MediaCheck,
    allow_relink: bool,
    list_h: f32,
) -> Option<BannerAction> {
    let top = ui.cursor().top();
    if let Some(summary) = warning_summary(state) {
        // Wraps rather than truncates: a cut-off name would hide a warning again.
        ui.add(
            egui::Label::new(
                egui::RichText::new(summary)
                    .size(11.0)
                    .strong()
                    .color(theme::TEXT_PRIMARY),
            )
            .wrap(),
        );
    }
    let used = ui.cursor().top() - top;
    let rest = list_h - used;
    let max_h = (list_h * 0.4 - used)
        .min(rest - SERVICE_ORDER_MIN_H - ui.spacing().item_spacing.y)
        .max(BANNER_MIN_H.min(list_h * 0.5) - used);
    ui.push_id(state.scroll_epoch, |ui| {
        egui::ScrollArea::vertical()
            .id_salt("sidebar_pre_service")
            .max_height(max_h)
            .min_scrolled_height(0.0)
            .show(ui, |ui| banner(ui, state, allow_relink))
            .inner
    })
    .inner
}

pub(super) fn banner(
    ui: &mut egui::Ui,
    state: &MediaCheck,
    allow_relink: bool,
) -> Option<BannerAction> {
    let checking = (state.scanning && !state.completed) || state.relinking;
    if checking {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(
                egui::RichText::new(if state.relinking {
                    "Relinking media files…"
                } else {
                    "Checking the service…"
                })
                .size(12.0)
                .color(theme::TEXT_SECONDARY),
            );
        });
        ui.add_space(4.0);
        if state.relinking {
            return None;
        }
        if !banner_lists_missing_files(state) && state.screens.is_empty() {
            return None;
        }
    }
    if !media_check_has_warnings(state) {
        if state.completed && !checking {
            ui.label(
                egui::RichText::new("Pre-service check: ready.")
                    .size(12.0)
                    .color(theme::TEXT_SECONDARY),
            );
            ui.add_space(6.0);
        }
        return None;
    }

    let mut action = None;
    let advisory_only = state.missing.is_empty()
        && state.video_issues.is_empty()
        && !state.ffmpeg_missing
        && state.error.is_none()
        && state.overflow.is_empty()
        && state.screens.is_empty()
        && !state.backup.is_stale()
        && state.contrast.iter().all(|issue| issue.over_video);
    let accent = if advisory_only {
        theme::ACCENT
    } else {
        theme::SYS_YELLOW
    };
    let frame = egui::Frame::new()
        .fill(accent.gamma_multiply(0.12))
        .stroke(egui::Stroke::new(1.0, accent.gamma_multiply(0.55)))
        .inner_margin(egui::Margin::symmetric(8, 6))
        .corner_radius(4);
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        if let Some(error) = &state.error {
            ui.colored_label(theme::SYS_YELLOW, error);
        }
        if state.ffmpeg_missing || !state.video_issues.is_empty() {
            section_title(
                ui,
                CheckIcon::Media,
                &video_warning_text(state.ffmpeg_missing, &state.video_issues),
                false,
            );
            ui.label(
                egui::RichText::new(if state.ffmpeg_missing {
                    "Install FFmpeg before the service, or these clips will stay blank."
                } else {
                    "These clips will not appear when the slide goes live."
                })
                .size(11.0)
                .color(theme::TEXT_SECONDARY),
            );
            egui::ScrollArea::vertical()
                .id_salt("media_check_video_issues")
                .max_height(120.0)
                .show(ui, |ui| {
                    for item in &state.video_issues {
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(&item.filename)
                                .size(12.0)
                                .color(theme::TEXT_PRIMARY),
                        );
                        let used = item.uses.join("; ");
                        ui.label(
                            egui::RichText::new(used)
                                .size(11.0)
                                .color(theme::TEXT_SECONDARY),
                        );
                    }
                });
            if !state.missing.is_empty() {
                ui.add_space(6.0);
            }
        }
        if !state.missing.is_empty() {
            section_title(ui, CheckIcon::Media, &warning_text(&state.missing), false);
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
                            if allow_relink
                                && ui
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
            if allow_relink {
                ui.add_space(4.0);
                if ui
                    .small_button("Relink from folder…")
                    .on_hover_text("Find every missing file in a folder by filename")
                    .clicked()
                {
                    action = Some(BannerAction::RelinkFolder);
                }
            }
        }
        if !state.overflow.is_empty() {
            ui.add_space(6.0);
            section_title(
                ui,
                CheckIcon::Overflow,
                &pre_service::overflow_text(&state.overflow),
                false,
            );
            ui.label(
                egui::RichText::new("Shorten the slide or pick a smaller theme.")
                    .size(11.0)
                    .color(theme::TEXT_SECONDARY),
            );
            egui::ScrollArea::vertical()
                .id_salt("pre_service_overflow")
                .max_height(120.0)
                .show(ui, |ui| {
                    for item in &state.overflow {
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(format!("{} · {}", item.show, item.slide))
                                .size(12.0)
                                .color(theme::TEXT_PRIMARY),
                        );
                        ui.label(
                            egui::RichText::new(&item.detail)
                                .size(11.0)
                                .color(theme::TEXT_SECONDARY),
                        );
                    }
                });
        }
        if !state.contrast.is_empty() {
            ui.add_space(6.0);
            let advisory = state.contrast.iter().all(|issue| issue.over_video);
            section_title(
                ui,
                CheckIcon::Contrast,
                &pre_service::contrast_text(&state.contrast),
                advisory,
            );
            ui.label(
                egui::RichText::new(if advisory {
                    "Video frames change, so this is a reminder to look at the words on the clip."
                } else {
                    "Pick a lighter or darker text colour, or a plainer background."
                })
                .size(11.0)
                .color(theme::TEXT_SECONDARY),
            );
            egui::ScrollArea::vertical()
                .id_salt("pre_service_contrast")
                .max_height(120.0)
                .show(ui, |ui| {
                    for item in &state.contrast {
                        ui.add_space(4.0);
                        let label = if item.over_video {
                            format!("{} · {} · over video", item.show, item.slide)
                        } else if item.ratio > 0.0 {
                            format!("{} · {} · {:.1}:1", item.show, item.slide, item.ratio)
                        } else {
                            format!("{} · {}", item.show, item.slide)
                        };
                        ui.label(
                            egui::RichText::new(label)
                                .size(12.0)
                                .color(theme::TEXT_PRIMARY),
                        );
                    }
                });
        }
        if !state.screens.is_empty() {
            ui.add_space(6.0);
            section_title(
                ui,
                CheckIcon::Screens,
                &pre_service::screen_text(&state.screens),
                false,
            );
            ui.label(
                egui::RichText::new(
                    "Connect the display, or set the screen to Window or Virtual in Configure Screens.",
                )
                .size(11.0)
                .color(theme::TEXT_SECONDARY),
            );
            ui.label(
                egui::RichText::new(
                    "Test pattern in Configure Screens still works once the display is back.",
                )
                .size(11.0)
                .color(theme::TEXT_SECONDARY),
            );
        }
        if state.backup.is_stale() && state.completed {
            ui.add_space(6.0);
            section_title(
                ui,
                CheckIcon::Backup,
                &pre_service::backup_text(&state.backup),
                false,
            );
            ui.label(
                egui::RichText::new("File › Back Up Library Now, or Settings › Backups.")
                    .size(11.0)
                    .color(theme::TEXT_SECONDARY),
            );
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
    fn media_check_mark(&self) -> Option<String> {
        self.paths.as_ref().ok()?;
        let plan_id = self.selected_plan.as_ref()?;
        let plan = self.projects.as_ref()?.projects.get(plan_id)?;
        let audio_paths = self
            .rp
            .data
            .audio
            .iter()
            .map(|item| item.path.clone())
            .collect::<Vec<_>>();
        Some(fingerprint(plan_id, plan, &self.visuals_deck, &audio_paths))
    }

    fn media_check_input(&self) -> Option<ScanInput> {
        let paths = self.paths.as_ref().ok()?.clone();
        let plan_id = self.selected_plan.clone()?;
        let plan = self.projects.as_ref()?.projects.get(&plan_id)?.clone();
        let listings = self
            .listings
            .iter()
            .map(|listing| (listing.id.clone(), listing.name.clone()))
            .collect::<Vec<_>>();
        Some(ScanInput {
            paths,
            plan,
            listings,
            overlays: self.overlays.clone().unwrap_or_default(),
            templates: self.templates.clone().unwrap_or_default(),
            visuals: self.visuals_deck.clone(),
            audio_paths: self
                .rp
                .data
                .audio
                .iter()
                .map(|item| item.path.clone())
                .collect(),
            outputs: self.pre_service_outputs(),
        })
    }

    fn pre_service_outputs(&self) -> pre_service::OutputSetup {
        pre_service::OutputSetup {
            screens: self.screens.screens.clone(),
            looks: self.screens.looks.clone(),
            stage: self.stage.remembered.clone(),
        }
    }

    pub(super) fn request_media_rescan(&mut self) {
        self.media_check.fingerprint = None;
    }

    pub(super) fn refresh_screen_issues(&mut self) {
        let displays = self.display_cache();
        self.media_check.screens =
            pre_service::screen_issues(&self.pre_service_outputs(), &displays);
    }

    fn clear_pre_service_findings(&mut self) {
        self.media_check.missing.clear();
        self.media_check.video_issues.clear();
        self.media_check.ffmpeg_missing = false;
        self.media_check.overflow.clear();
        self.media_check.contrast.clear();
        self.media_check.screens.clear();
        self.media_check.backup = pre_service::BackupAge::default();
    }

    fn poll_media_scan(&mut self) {
        loop {
            let event = {
                let Some(receiver) = &self.media_check.receiver else {
                    return;
                };
                receiver.try_recv()
            };
            match event {
                Ok(ScanEvent::Missing {
                    generation,
                    missing,
                }) => {
                    if generation == self.media_check.generation {
                        self.media_check.missing = missing;
                    }
                }
                Ok(ScanEvent::Done { generation, result }) => {
                    self.media_check.receiver = None;
                    self.media_check.scanning = false;
                    self.media_check.completed = true;
                    self.media_check.completed_at = Some(Instant::now());
                    self.media_check.cancel = None;
                    if generation == self.media_check.generation {
                        match result {
                            Ok(report) => {
                                self.media_check.missing = report.missing;
                                self.media_check.video_issues = report.video_issues;
                                self.media_check.ffmpeg_missing = report.ffmpeg_missing;
                                self.media_check.overflow = report.overflow;
                                self.media_check.contrast = report.contrast;
                                self.media_check.backup = report.backup;
                                self.media_check.error = None;
                            }
                            Err(error) => {
                                self.media_check.error = Some(error);
                            }
                        }
                    }
                    return;
                }
                Ok(ScanEvent::Cancelled) => {
                    self.media_check.receiver = None;
                    self.media_check.scanning = false;
                    self.media_check.cancel = None;
                    return;
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.media_check.receiver = None;
                    self.media_check.scanning = false;
                    self.media_check.cancel = None;
                    self.media_check.error =
                        Some("The media check stopped before it finished.".into());
                    return;
                }
            }
        }
    }

    fn poll_media_relink(&mut self) {
        let Some(receiver) = &self.media_check.relink_receiver else {
            return;
        };
        let done = match receiver.try_recv() {
            Ok(done) => done,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => RelinkDone {
                result: Err("The media relink stopped before it finished.".into()),
            },
        };
        self.media_check.relink_receiver = None;
        self.media_check.relinking = false;
        match done.result {
            Ok(Some(picked)) => self.finish_media_relink(picked),
            Ok(None) => {}
            Err(error) => {
                self.library_message = Some(super::LibraryNotice::error(format!(
                    "Could not relink media: {error}"
                )));
            }
        }
    }

    fn finish_media_relink(&mut self, picked: RelinkPicked) {
        if !self.flush_editor() {
            self.library_message = Some(super::LibraryNotice::error(
                "Save the current edits before relinking media.",
            ));
            return;
        }
        if let Err(error) = self.persist_current_relinks(&picked.replacements) {
            self.library_message = Some(super::LibraryNotice::error(format!(
                "Could not relink media: {error:#}"
            )));
            return;
        }
        let config_dir = self
            .paths
            .as_ref()
            .ok()
            .map(|paths| paths.config_dir.clone());
        for item in &mut self.rp.data.audio {
            rewrite_stored_path(&mut item.path, &picked.replacements);
        }
        self.rp.save_if_changed(config_dir.as_deref());
        self.plan_show_cache.clear();
        self.reload_open_editor_after_relink();
        for output in &mut self.outputs {
            output.needs_restore = true;
        }
        self.library_message = Some(super::LibraryNotice::ok(picked.message));
        self.media_check.fingerprint = None;
    }

    fn persist_current_relinks(
        &mut self,
        replacements: &HashMap<String, String>,
    ) -> anyhow::Result<usize> {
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
        let mut audio_paths = self
            .rp
            .data
            .audio
            .iter()
            .map(|item| item.path.clone())
            .collect::<Vec<_>>();
        persist_relinks(
            RelinkStore {
                paths: &paths,
                plan: &plan,
                listings: &listings,
                overlays: self.overlays.as_mut(),
                templates: self.templates.as_mut(),
                visuals: &mut self.visuals_deck,
                audio_paths: &mut audio_paths,
            },
            replacements,
        )
    }

    fn reload_open_editor_after_relink(&mut self) {
        let Some(index) = self.selected else {
            return;
        };
        let Ok(paths) = &self.paths else {
            return;
        };
        let Some(listing) = self.listings.get(index) else {
            return;
        };
        let Ok((_, show)) = canticle_store::load_show(&paths.shows_dir(), &listing.name) else {
            return;
        };
        let editing = self
            .current_cursor
            .as_ref()
            .and_then(|cursor| cursor.current(&show));
        self.editor_background = editing
            .as_ref()
            .and_then(|resolved| resolved.background)
            .and_then(|id| show.media.get(id))
            .and_then(|media| media.path.clone());
        if self.editbox.is_some() {
            self.editbox = editing.map(|resolved| self.new_slide_editor(&resolved.slide.items));
        }
    }

    pub(super) fn media_check_tick(&mut self, ctx: &egui::Context) {
        self.poll_media_scan();
        self.poll_media_relink();
        self.media_check.follow_plan(self.selected_plan.as_deref());

        if self.library_tab != super::LibraryTab::Plans && !self.help.open {
            return;
        }
        let Some(mark) = self.media_check_mark() else {
            self.clear_pre_service_findings();
            self.media_check.fingerprint = None;
            self.media_check.completed = false;
            self.media_check.completed_at = None;
            return;
        };
        self.refresh_screen_issues();
        ctx.request_repaint_after(Duration::from_secs(2));
        let plan_changed = self.media_check.fingerprint.as_deref() != Some(mark.as_str());
        if plan_changed {
            self.clear_pre_service_findings();
            self.media_check.error = None;
            self.media_check.completed = false;
            self.media_check.completed_at = None;
            if let Some(cancel) = &self.media_check.cancel {
                cancel.store(true, Ordering::Relaxed);
            }
            self.refresh_screen_issues();
        }
        if live_video_starting() {
            ctx.request_repaint();
        }
        if self.media_check.relinking || self.media_check.scanning {
            return;
        }
        if !plan_changed {
            let age = self.media_check.completed_at.map(|at| at.elapsed());
            if let Some(wait) = age.and_then(|age| RESCAN_EVERY.checked_sub(age)) {
                ctx.request_repaint_after(wait);
                return;
            }
        }

        let Some(input) = self.media_check_input() else {
            self.clear_pre_service_findings();
            self.media_check.fingerprint = None;
            return;
        };

        self.media_check.generation = self.media_check.generation.wrapping_add(1);
        let generation = self.media_check.generation;
        self.media_check.fingerprint = Some(mark);
        self.media_check.started = Some(Instant::now());
        self.media_check.scanning = true;
        let cancel = Arc::new(AtomicBool::new(false));
        self.media_check.cancel = Some(Arc::clone(&cancel));
        let (tx, rx) = mpsc::channel();
        self.media_check.receiver = Some(rx);
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("media-check".into())
            .spawn(move || {
                let progress = tx.clone();
                let report = scan_plan_with_progress(&input, &cancel, |missing| {
                    let _ = progress.send(ScanEvent::Missing {
                        generation,
                        missing,
                    });
                    ctx.request_repaint();
                });
                match report {
                    Some(report) if !cancel.load(Ordering::Relaxed) => {
                        let _ = tx.send(ScanEvent::Done {
                            generation,
                            result: Ok(report),
                        });
                    }
                    _ => {
                        let _ = tx.send(ScanEvent::Cancelled);
                    }
                }
                ctx.request_repaint();
            });
        if spawned.is_err() {
            self.media_check.receiver = None;
            self.media_check.scanning = false;
            self.media_check.cancel = None;
            self.media_check.fingerprint = None;
            self.media_check.error = Some("Could not start the media check.".into());
        }
    }

    pub(crate) fn apply_media_banner_action(&mut self, ctx: &egui::Context, action: BannerAction) {
        if !self.shows(super::app_mode::Panel::LibraryEditing) {
            self.library_message = Some(super::LibraryNotice::warn(
                "This mode does not relink library files. Turn on library editing to fix missing media.",
            ));
            return;
        }
        if self.media_check.relinking {
            return;
        }
        if !self.flush_editor() {
            self.library_message = Some(super::LibraryNotice::error(
                "Save the current edits before relinking media.",
            ));
            return;
        }
        let job = match self.relink_job(action) {
            Ok(job) => job,
            Err(error) => {
                self.library_message = Some(super::LibraryNotice::error(format!(
                    "Could not relink media: {error:#}"
                )));
                return;
            }
        };
        let (tx, rx) = mpsc::channel();
        self.media_check.relink_receiver = Some(rx);
        self.media_check.relinking = true;
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("media-relink".into())
            .spawn(move || {
                let result = run_relink_job(job).map_err(|error| format!("{error:#}"));
                let _ = tx.send(RelinkDone { result });
                ctx.request_repaint();
            });
        if spawned.is_err() {
            self.media_check.relink_receiver = None;
            self.media_check.relinking = false;
            self.library_message = Some(super::LibraryNotice::error(
                "Could not start the media relink.",
            ));
        }
    }

    fn relink_job(&self, action: BannerAction) -> anyhow::Result<RelinkJob> {
        self.paths
            .as_ref()
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let plan_id = self
            .selected_plan
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("no plan is open"))?;
        anyhow::ensure!(
            self.projects
                .as_ref()
                .is_some_and(|file| file.projects.contains_key(plan_id)),
            "plan not found"
        );
        Ok(RelinkJob {
            action,
            missing: self.media_check.missing.clone(),
        })
    }
}

fn run_relink_job(job: RelinkJob) -> anyhow::Result<Option<RelinkPicked>> {
    match &job.action {
        BannerAction::RelinkFile(missing_path) => {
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
                missing_path.clone(),
                replacement.to_string_lossy().into_owned(),
            );
            Ok(Some(RelinkPicked {
                message: format!("Relinked {}.", filename_of(missing_path)),
                replacements,
            }))
        }
        BannerAction::RelinkFolder => {
            let picked = library_import::pick_import_paths(true)?;
            let Some(folder) = picked.into_iter().next() else {
                return Ok(None);
            };
            anyhow::ensure!(folder.is_dir(), "{} is not a folder", folder.display());
            let matched = relink_from_folder(&job.missing, &folder);
            if matched.replacements.is_empty() {
                if matched.ambiguous.is_empty() {
                    anyhow::bail!("no missing files were found in that folder");
                }
                anyhow::bail!(
                    "those names match more than one file: {}",
                    matched.ambiguous.join(", ")
                );
            }
            Ok(Some(RelinkPicked {
                message: folder_relink_message(matched.replacements.len(), &matched.ambiguous),
                replacements: matched.replacements,
            }))
        }
    }
}

fn log_video_failure_once(path: &str, reason: &str) {
    use std::sync::{Mutex, OnceLock};
    static SEEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let mut seen = SEEN
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if seen.insert(path.to_owned()) {
        eprintln!("Canticle: video failed: {path}: {reason}");
    }
}

impl CanticleApp {
    /// Control-window banner for a decoder that died while live. Output windows
    /// never call this.
    pub(super) fn live_video_failure_banner(&mut self, ui: &mut egui::Ui) {
        if live_video_starting() {
            ui.ctx().request_repaint();
        }
        let mut failures = live_video_failures();
        // The output process decodes for the screens itself.
        for hosted in self.output_process.video_failures() {
            if !failures.iter().any(|f| f.path == hosted.path) {
                failures.push(hosted.clone());
            }
        }
        if failures.is_empty() {
            return;
        }
        for failure in &failures {
            log_video_failure_once(&failure.path, &failure.reason);
        }
        egui::Panel::top("live_video_failure_banner")
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(theme::HEADER_BG)
                    .inner_margin(egui::Margin::symmetric(12, 6)),
            )
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new(live_failure_warning(&failures)).color(theme::SYS_YELLOW),
                );
                for failure in &failures {
                    if !failure.reason.is_empty() {
                        ui.label(
                            egui::RichText::new(format!(
                                "{}: {}",
                                failure.filename, failure.reason
                            ))
                            .size(11.0)
                            .color(theme::TEXT_SECONDARY),
                        );
                    }
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library_actions;
    use canticle_model::{Media, MediaType, Overlay};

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
        let matched = relink_from_folder(&missing, &folder);
        assert_eq!(
            matched
                .replacements
                .get("/old/mac/amazing-grace-still.png")
                .map(String::as_str),
            Some(found.to_string_lossy().as_ref())
        );
        assert!(matched.ambiguous.is_empty());
    }

    #[test]
    fn folder_relink_skips_ambiguous_filename_matches() {
        let scratch = Scratch::new();
        let folder = scratch.0.join("Church Media");
        std::fs::create_dir_all(folder.join("stills")).unwrap();
        std::fs::create_dir_all(folder.join("backup")).unwrap();
        write_file(&folder.join("stills"), "loop.mp4");
        write_file(&folder.join("backup"), "loop.mp4");
        let unique = write_file(&folder, "amazing-grace-still.png");

        let missing = vec![
            MissingFile {
                path: "/old/mac/loop.mp4".into(),
                filename: "loop.mp4".into(),
                uses: vec!["Amazing Grace · background".into()],
            },
            MissingFile {
                path: "/old/mac/amazing-grace-still.png".into(),
                filename: "amazing-grace-still.png".into(),
                uses: vec!["Amazing Grace · still".into()],
            },
        ];
        let matched = relink_from_folder(&missing, &folder);
        assert!(!matched.replacements.contains_key("/old/mac/loop.mp4"));
        assert_eq!(
            matched
                .replacements
                .get("/old/mac/amazing-grace-still.png")
                .map(String::as_str),
            Some(unique.to_string_lossy().as_ref())
        );
        assert_eq!(matched.ambiguous, vec!["loop.mp4".to_string()]);
        assert!(folder_relink_message(1, &matched.ambiguous)
            .contains("Skipped ambiguous names: loop.mp4"));
    }

    #[test]
    fn folder_relink_skips_same_named_missing_files() {
        let scratch = Scratch::new();
        let folder = scratch.0.join("Church Media");
        std::fs::create_dir_all(&folder).unwrap();
        write_file(&folder, "loop.mp4");

        let missing = vec![
            MissingFile {
                path: "/old/a/loop.mp4".into(),
                filename: "loop.mp4".into(),
                uses: vec!["Amazing Grace · background".into()],
            },
            MissingFile {
                path: "/old/b/loop.mp4".into(),
                filename: "loop.mp4".into(),
                uses: vec!["How Great Thou Art · background".into()],
            },
        ];
        let matched = relink_from_folder(&missing, &folder);
        assert!(matched.replacements.is_empty());
        assert_eq!(matched.ambiguous, vec!["loop.mp4".to_string()]);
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
            outputs: pre_service::OutputSetup::default(),
        };
        let missing_files = scan_plan(&input).missing;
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
                overlays: Some(&mut overlays),
                templates: Some(&mut templates),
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
            outputs: pre_service::OutputSetup::default(),
        })
        .missing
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

    fn attach_missing_background(paths: &DataPaths, name: &str, media_path: &Path) {
        let (id, mut show) = canticle_store::load_show(&paths.shows_dir(), name).unwrap();
        show.media.insert(
            "bg".into(),
            Media {
                id: Some("bg".into()),
                name: Some(filename_of(&media_path.to_string_lossy())),
                path: Some(media_path.to_string_lossy().into_owned()),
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
        canticle_store::save_show(&paths.shows_dir(), &id, name, &show).unwrap();
    }

    #[test]
    fn persist_relink_skips_a_deleted_plan_song_and_rewrites_the_rest() {
        let scratch = Scratch::new();
        let paths = scratch.paths();
        library_actions::initialize(&paths).unwrap();
        let (first_id, first_name) = library_actions::create_show_with_lyrics(
            &paths,
            "Amazing Grace",
            "Amazing grace, how sweet the sound",
            canticle_model::resplit::LyricSplit::WholeSection,
        )
        .unwrap();
        let (second_id, second_name) = library_actions::create_show_with_lyrics(
            &paths,
            "How Great Thou Art",
            "O Lord my God, when I in awesome wonder",
            canticle_model::resplit::LyricSplit::WholeSection,
        )
        .unwrap();
        let first_missing = scratch.0.join("missing-amazing-grace-still.png");
        let second_missing = scratch.0.join("missing-how-great-still.png");
        let replacement = write_file(&scratch.0, "found-amazing-grace-still.png");
        attach_missing_background(&paths, &first_name, &first_missing);
        attach_missing_background(&paths, &second_name, &second_missing);

        let plan_id = library_actions::create_plan(&paths, "Sunday").unwrap();
        library_actions::add_show_to_plan(&paths, &plan_id, &first_id).unwrap();
        library_actions::add_show_to_plan(&paths, &plan_id, &second_id).unwrap();
        let plan = canticle_store::load_projects(&paths)
            .unwrap()
            .projects
            .remove(&plan_id)
            .unwrap();
        std::fs::remove_file(paths.shows_dir().join(format!("{second_name}.show"))).unwrap();

        let mut replacements = HashMap::new();
        replacements.insert(
            first_missing.to_string_lossy().into_owned(),
            replacement.to_string_lossy().into_owned(),
        );
        replacements.insert(
            second_missing.to_string_lossy().into_owned(),
            replacement.to_string_lossy().into_owned(),
        );
        persist_relinks(
            RelinkStore {
                paths: &paths,
                plan: &plan,
                listings: &[(first_id, first_name.clone()), (second_id, second_name)],
                overlays: Some(&mut HashMap::new()),
                templates: Some(&mut HashMap::new()),
                visuals: &mut VisualsDeck::default(),
                audio_paths: &mut [],
            },
            &replacements,
        )
        .unwrap();

        let (_, saved) = canticle_store::load_show(&paths.shows_dir(), &first_name).unwrap();
        assert_eq!(
            saved.media["bg"].path.as_deref(),
            Some(replacement.to_string_lossy().as_ref())
        );
    }

    fn overlay_with_src(name: &str, path: &str) -> Overlay {
        Overlay {
            name: name.into(),
            color: None,
            category: None,
            items: vec![Item {
                src: Some(path.into()),
                item_type: Some(canticle_model::ItemType::Media),
                style: String::new(),
                ..Default::default()
            }],
            extra: Default::default(),
        }
    }

    #[test]
    fn persist_relink_keeps_show_edits_saved_after_the_scan() {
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
        attach_missing_background(&paths, &name, &missing);

        let plan_id = library_actions::create_plan(&paths, "Sunday").unwrap();
        library_actions::add_show_to_plan(&paths, &plan_id, &id).unwrap();
        let plan = canticle_store::load_projects(&paths)
            .unwrap()
            .projects
            .remove(&plan_id)
            .unwrap();

        let (_, mut show) = canticle_store::load_show(&paths.shows_dir(), &name).unwrap();
        let slide_id = show.slides.keys().next().cloned().unwrap();
        show.slides.get_mut(&slide_id).unwrap().notes = "Keep this autosave".into();
        canticle_store::save_show(&paths.shows_dir(), &id, &name, &show).unwrap();

        let mut replacements = HashMap::new();
        replacements.insert(
            missing.to_string_lossy().into_owned(),
            replacement.to_string_lossy().into_owned(),
        );
        persist_relinks(
            RelinkStore {
                paths: &paths,
                plan: &plan,
                listings: &[(id, name.clone())],
                overlays: Some(&mut HashMap::new()),
                templates: Some(&mut HashMap::new()),
                visuals: &mut VisualsDeck::default(),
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
        assert!(
            saved
                .slides
                .values()
                .any(|slide| slide.notes == "Keep this autosave"),
            "relink must load the show as it is on disk, including a later save"
        );
    }

    #[test]
    fn persist_relink_skips_unloaded_overlays_and_templates() {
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
        attach_missing_background(&paths, &name, &missing);

        let mut overlays = HashMap::new();
        overlays.insert(
            "watermark".into(),
            overlay_with_src("Watermark", &missing.to_string_lossy()),
        );
        canticle_store::drawer::save_overlays(&paths, &overlays).unwrap();
        let mut templates = HashMap::new();
        templates.insert(
            "theme".into(),
            overlay_with_src("Parish", &missing.to_string_lossy()),
        );
        canticle_store::save_templates(&paths, &templates).unwrap();
        let overlays_before = std::fs::read(paths.config_dir.join("overlays.json")).unwrap();
        let templates_before = std::fs::read(paths.config_dir.join("templates.json")).unwrap();

        let plan_id = library_actions::create_plan(&paths, "Sunday").unwrap();
        library_actions::add_show_to_plan(&paths, &plan_id, &id).unwrap();
        let plan = canticle_store::load_projects(&paths)
            .unwrap()
            .projects
            .remove(&plan_id)
            .unwrap();
        let mut replacements = HashMap::new();
        replacements.insert(
            missing.to_string_lossy().into_owned(),
            replacement.to_string_lossy().into_owned(),
        );
        persist_relinks(
            RelinkStore {
                paths: &paths,
                plan: &plan,
                listings: &[(id, name.clone())],
                overlays: None,
                templates: None,
                visuals: &mut VisualsDeck::default(),
                audio_paths: &mut [],
            },
            &replacements,
        )
        .unwrap();

        assert_eq!(
            std::fs::read(paths.config_dir.join("overlays.json")).unwrap(),
            overlays_before
        );
        assert_eq!(
            std::fs::read(paths.config_dir.join("templates.json")).unwrap(),
            templates_before
        );
        let (_, saved) = canticle_store::load_show(&paths.shows_dir(), &name).unwrap();
        assert_eq!(
            saved.media["bg"].path.as_deref(),
            Some(replacement.to_string_lossy().as_ref())
        );
    }

    #[test]
    fn persist_relink_rewrites_current_overlays_and_keeps_new_entries() {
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
        attach_missing_background(&paths, &name, &missing);

        let plan_id = library_actions::create_plan(&paths, "Sunday").unwrap();
        library_actions::add_show_to_plan(&paths, &plan_id, &id).unwrap();
        let plan = canticle_store::load_projects(&paths)
            .unwrap()
            .projects
            .remove(&plan_id)
            .unwrap();

        let mut overlays = HashMap::new();
        overlays.insert(
            "watermark".into(),
            overlay_with_src("Watermark", &missing.to_string_lossy()),
        );
        overlays.insert(
            "later".into(),
            overlay_with_src("Added while the picker was open", "/media/cross.png"),
        );
        let mut replacements = HashMap::new();
        replacements.insert(
            missing.to_string_lossy().into_owned(),
            replacement.to_string_lossy().into_owned(),
        );
        persist_relinks(
            RelinkStore {
                paths: &paths,
                plan: &plan,
                listings: &[(id, name)],
                overlays: Some(&mut overlays),
                templates: Some(&mut HashMap::new()),
                visuals: &mut VisualsDeck::default(),
                audio_paths: &mut [],
            },
            &replacements,
        )
        .unwrap();

        assert_eq!(
            overlays["watermark"].items[0].src.as_deref(),
            Some(replacement.to_string_lossy().as_ref())
        );
        assert!(overlays.contains_key("later"));
        let saved = canticle_store::load_overlays(&paths).unwrap();
        assert!(saved.contains_key("later"));
        assert_eq!(
            saved["watermark"].items[0].src.as_deref(),
            Some(replacement.to_string_lossy().as_ref())
        );
    }

    #[test]
    fn rewrite_audio_paths_matches_old_path_values() {
        let mut replacements = HashMap::new();
        replacements.insert("/old/prelude.mp3".into(), "/new/prelude.mp3".into());

        let mut snapshot = vec!["/old/prelude.mp3".into(), "/old/sermon.mp3".into()];
        assert!(rewrite_audio_paths(&mut snapshot, &replacements));
        assert_eq!(snapshot, vec!["/new/prelude.mp3", "/old/sermon.mp3"]);

        let mut remaining_after_remove = vec!["/old/sermon.mp3".into()];
        assert!(!rewrite_audio_paths(
            &mut remaining_after_remove,
            &replacements
        ));
        assert_eq!(remaining_after_remove, vec!["/old/sermon.mp3"]);
    }

    #[test]
    fn persist_relink_rewrites_current_visuals_and_audio_paths() {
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
        let missing = scratch.0.join("missing-loop.mp4");
        let replacement = write_file(&scratch.0, "found-loop.mp4");
        attach_missing_background(&paths, &name, &missing);

        let plan_id = library_actions::create_plan(&paths, "Sunday").unwrap();
        library_actions::add_show_to_plan(&paths, &plan_id, &id).unwrap();
        let plan = canticle_store::load_projects(&paths)
            .unwrap()
            .projects
            .remove(&plan_id)
            .unwrap();

        let mut visuals = VisualsDeck::default();
        visuals.clips.push(canticle_model::VisualClip {
            id: "verse".into(),
            layer_id: String::new(),
            column_id: String::new(),
            path: missing.to_string_lossy().into_owned(),
            name: "Verse loop".into(),
            arena: None,
            effects: Vec::new(),
        });
        visuals.clips.push(canticle_model::VisualClip {
            id: "kept".into(),
            layer_id: String::new(),
            column_id: String::new(),
            path: "/media/kept-loop.mp4".into(),
            name: "Added while the picker was open".into(),
            arena: None,
            effects: Vec::new(),
        });
        let mut audio_paths = vec![
            "/audio/sermon.mp3".into(),
            missing.to_string_lossy().into_owned(),
        ];
        let mut replacements = HashMap::new();
        replacements.insert(
            missing.to_string_lossy().into_owned(),
            replacement.to_string_lossy().into_owned(),
        );
        persist_relinks(
            RelinkStore {
                paths: &paths,
                plan: &plan,
                listings: &[(id, name)],
                overlays: Some(&mut HashMap::new()),
                templates: Some(&mut HashMap::new()),
                visuals: &mut visuals,
                audio_paths: &mut audio_paths,
            },
            &replacements,
        )
        .unwrap();

        assert_eq!(visuals.clips[0].path, replacement.to_string_lossy());
        assert_eq!(visuals.clips[1].path, "/media/kept-loop.mp4");
        assert_eq!(audio_paths[0], "/audio/sermon.mp3");
        assert_eq!(audio_paths[1], replacement.to_string_lossy());
        let saved = canticle_store::load_visuals(&paths.config_dir).unwrap();
        assert_eq!(saved.clips[0].path, replacement.to_string_lossy());
        assert_eq!(saved.clips[1].path, "/media/kept-loop.mp4");
    }

    #[test]
    fn missing_ffmpeg_warns_for_present_plan_videos_without_probing() {
        let scratch = Scratch::new();
        let clip = write_file(&scratch.0, "amazing-grace-loop.mp4");
        let uses = vec![MediaUse {
            path: clip.to_string_lossy().into_owned(),
            used_by: "Amazing Grace · background".into(),
        }];
        let (ffmpeg_missing, issues) = video_issues_from_uses(&uses, false, |_| {
            panic!("must not probe clips when FFmpeg is missing")
        });
        assert!(ffmpeg_missing);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].filename, "amazing-grace-loop.mp4");
        assert!(issues[0].missing_tools);
        assert_eq!(
            video_warning_text(true, &issues),
            "FFmpeg is missing, so this plan's video clips will not play."
        );
    }

    #[test]
    fn an_undecodable_present_clip_is_listed_when_tools_are_ready() {
        let scratch = Scratch::new();
        let clip = write_file(&scratch.0, "holy-holy-holy.mp4");
        let still = write_file(&scratch.0, "amazing-grace-still.png");
        let uses = vec![
            MediaUse {
                path: clip.to_string_lossy().into_owned(),
                used_by: "Holy, Holy, Holy · background".into(),
            },
            MediaUse {
                path: still.to_string_lossy().into_owned(),
                used_by: "Amazing Grace · still".into(),
            },
        ];
        let (ffmpeg_missing, issues) = video_issues_from_uses(&uses, true, |_| false);
        assert!(!ffmpeg_missing);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].filename, "holy-holy-holy.mp4");
        assert_eq!(
            video_warning_text(false, &issues),
            "1 video clip this plan needs will not decode."
        );
    }

    #[test]
    fn a_decodable_clip_and_a_missing_clip_are_not_video_issues() {
        let scratch = Scratch::new();
        let clip = write_file(&scratch.0, "amazing-grace-loop.mp4");
        let uses = vec![
            MediaUse {
                path: clip.to_string_lossy().into_owned(),
                used_by: "Amazing Grace · background".into(),
            },
            MediaUse {
                path: scratch
                    .0
                    .join("gone-loop.mp4")
                    .to_string_lossy()
                    .into_owned(),
                used_by: "Amazing Grace · missing".into(),
            },
        ];
        let (ffmpeg_missing, issues) = video_issues_from_uses(&uses, true, |_| true);
        assert!(!ffmpeg_missing);
        assert!(issues.is_empty());
        assert_eq!(missing_from_uses(&uses).len(), 1);
    }

    #[test]
    fn live_failure_warning_stays_off_the_audience_copy() {
        let held = live_failure_warning(&[canticle_compositor::video_health::LiveVideoFailure {
            path: "/media/amazing-grace-loop.mp4".into(),
            filename: "amazing-grace-loop.mp4".into(),
            had_frame: true,
            reason: "decoder ended".into(),
        }]);
        assert!(held.contains("last frame is held"));
        assert!(!held.to_lowercase().contains("audience"));
        let blank = live_failure_warning(&[canticle_compositor::video_health::LiveVideoFailure {
            path: "/media/holy-holy-holy.mp4".into(),
            filename: "holy-holy-holy.mp4".into(),
            had_frame: false,
            reason: "FFmpeg is missing".into(),
        }]);
        assert!(blank.contains("background colour stays visible"));
    }

    #[test]
    fn the_same_video_file_is_probed_and_reported_once() {
        let scratch = Scratch::new();
        let clip = write_file(&scratch.0, "amazing-grace-loop.mp4");
        let path = clip.to_string_lossy().into_owned();
        let uses = vec![
            MediaUse {
                path: path.clone(),
                used_by: "Amazing Grace · background".into(),
            },
            MediaUse {
                path: path.clone(),
                used_by: "Visuals · verse loop".into(),
            },
        ];
        let mut probes = 0usize;
        let (_, issues) = video_issues_from_uses(&uses, true, |_| {
            probes += 1;
            false
        });
        assert_eq!(probes, 1, "each file is probed once");
        assert_eq!(issues.len(), 1);
        assert_eq!(
            issues[0].uses,
            vec![
                "Amazing Grace · background".to_string(),
                "Visuals · verse loop".to_string()
            ]
        );
    }

    #[test]
    fn audio_list_files_are_not_video_checked() {
        let scratch = Scratch::new();
        let clip = write_file(&scratch.0, "prelude-bed.mp4");
        let path = clip.to_string_lossy().into_owned();
        let uses = vec![
            MediaUse {
                path: path.clone(),
                used_by: "Audio · prelude-bed.mp4".into(),
            },
            MediaUse {
                path: path.clone(),
                used_by: "Amazing Grace · background".into(),
            },
        ];
        let filtered = video_uses_without_audio_entries(&uses);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].used_by, "Amazing Grace · background");
        let (_, issues) = video_issues_from_uses(&filtered, true, |_| false);
        assert_eq!(issues.len(), 1);
        assert_eq!(
            issues[0].uses,
            vec!["Amazing Grace · background".to_string()]
        );
    }

    #[test]
    fn missing_files_stay_listed_while_video_probes_are_still_running() {
        let state = MediaCheck {
            scanning: true,
            completed: false,
            missing: vec![MissingFile {
                path: "/media/gone.png".into(),
                filename: "gone.png".into(),
                uses: vec!["Amazing Grace · background".into()],
            }],
            ..Default::default()
        };
        assert!(
            banner_lists_missing_files(&state),
            "the early missing-file list and Relink must show before probes finish"
        );
        let still_checking = MediaCheck {
            scanning: true,
            completed: false,
            ..Default::default()
        };
        assert!(!banner_lists_missing_files(&still_checking));
    }

    fn sidebar_banner_height(state: &MediaCheck, list_h: f32) -> f32 {
        let ctx = egui::Context::default();
        let mut height = 0.0;
        // Twice: a scroll area only knows its content size after one pass.
        for _ in 0..2 {
            ctx.run_ui(Default::default(), |ui| {
                ui.set_width(226.0);
                let top = ui.cursor().top();
                sidebar_banner(ui, state, true, list_h);
                height = ui.cursor().top() - top;
            })
            .drop_without_applying_deltas();
        }
        height
    }

    #[test]
    fn long_warnings_leave_room_for_the_service_order() {
        let state = MediaCheck {
            completed: true,
            missing: (0..6)
                .map(|n| MissingFile {
                    path: format!("/media/gone-{n}.png"),
                    filename: format!("gone-{n}.png"),
                    uses: vec!["Amazing Grace · background".into()],
                })
                .collect(),
            ..Default::default()
        };
        // 250 is about what a 1440x900 window leaves under Categories and Collections.
        for list_h in [250.0, 400.0] {
            let height = sidebar_banner_height(&state, list_h);
            assert!(
                list_h - height >= SERVICE_ORDER_MIN_H,
                "banner took {height} of {list_h}"
            );
            assert!(height >= 48.0, "the warning must stay visible: {height}");
        }
        // A very short sidebar is split, and neither side disappears.
        let height = sidebar_banner_height(&state, 100.0);
        assert!((30.0..=60.0).contains(&height), "{height}");
    }

    fn many_warnings() -> MediaCheck {
        MediaCheck {
            completed: true,
            missing: (0..8)
                .map(|n| MissingFile {
                    path: format!("/media/gone-{n}.png"),
                    filename: format!("gone-{n}.png"),
                    uses: vec!["Amazing Grace · background".into()],
                })
                .collect(),
            screens: vec![pre_service::ScreenIssue {
                name: "Audience".into(),
                detail: "Audience is assigned to a display that is not connected.".into(),
            }],
            ..Default::default()
        }
    }

    /// Draws the sidebar banner and returns the text actually on screen.
    fn visible_banner_text(ctx: &egui::Context, state: &MediaCheck, wheel: f32) -> Vec<String> {
        fn collect(shape: &egui::Shape, clip: egui::Rect, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, clip, out);
                    }
                }
                egui::Shape::Text(text) if clip.intersects(text.visual_bounding_rect()) => {
                    out.push(text.galley.text().to_owned());
                }
                _ => {}
            }
        }
        let pointer = egui::pos2(60.0, 60.0);
        let mut input = egui::RawInput::default();
        input.events.push(egui::Event::PointerMoved(pointer));
        if wheel != 0.0 {
            input.events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, wheel),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Default::default(),
            });
        }
        let mut texts = Vec::new();
        let mut output = ctx.run_ui(input, |ui| {
            ui.set_width(226.0);
            sidebar_banner(ui, state, true, 300.0);
        });
        for clipped in &output.shapes {
            collect(&clipped.shape, clipped.clip_rect, &mut texts);
        }
        output.textures_delta.clear();
        texts
    }

    #[test]
    fn summary_names_warnings_scrolled_out_of_sight() {
        let state = many_warnings();
        let ctx = egui::Context::default();
        visible_banner_text(&ctx, &state, 0.0);
        let texts = visible_banner_text(&ctx, &state, 0.0);
        assert!(
            texts
                .iter()
                .any(|text| text == "3 warnings: Media, Screens, Backup"),
            "{texts:?}"
        );
        assert!(
            !texts.iter().any(|text| text.contains("backup yet")),
            "the backup section is meant to be out of sight here: {texts:?}"
        );
        assert_eq!(warning_summary(&MediaCheck::default()), None);
    }

    #[test]
    fn a_new_plan_starts_the_warnings_at_the_top() {
        let mut state = many_warnings();
        state.follow_plan(Some("sunday"));
        let ctx = egui::Context::default();
        let title = warning_text(&state.missing);
        let shows_title = |texts: Vec<String>| texts.contains(&title);
        visible_banner_text(&ctx, &state, 0.0);
        assert!(shows_title(visible_banner_text(&ctx, &state, 0.0)));
        for _ in 0..30 {
            visible_banner_text(&ctx, &state, -200.0);
        }
        // Let the smoothed wheel movement finish before changing plan.
        for _ in 0..60 {
            visible_banner_text(&ctx, &state, 0.0);
        }
        assert!(!shows_title(visible_banner_text(&ctx, &state, 0.0)));
        // The same plan keeps its place.
        state.follow_plan(Some("sunday"));
        assert!(!shows_title(visible_banner_text(&ctx, &state, 0.0)));
        state.follow_plan(Some("midweek"));
        visible_banner_text(&ctx, &state, 0.0);
        assert!(shows_title(visible_banner_text(&ctx, &state, 0.0)));
    }
}

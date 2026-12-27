//! First-run setup and persistent library actions. Project edits are serialized in
//! this process; callers must exclude external writers, as with the store APIs.

use anyhow::Context;
use canticle_model::{Project, ProjectShowRef, ProjectsFile, Show};
use canticle_store::DataPaths;
use serde_json::json;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);
static ACTIONS: Mutex<()> = Mutex::new(());
const STORES: [&str; 5] = [
    "shows.json",
    "projects.json",
    "settings.json",
    "overlays.json",
    "templates.json",
];

pub(super) fn new_plan_entry_id() -> anyhow::Result<String> {
    new_id()
}

/// Persist a stable id on one plan row. Used when an older plan has none yet.
pub(super) fn set_plan_entry_id(
    paths: &DataPaths,
    plan_id: &str,
    entry: usize,
    id: &str,
) -> anyhow::Result<()> {
    edit_plan(paths, plan_id, |plan| {
        let row = plan
            .shows
            .get_mut(entry)
            .ok_or_else(|| anyhow::anyhow!("plan item index out of bounds"))?;
        if row.plan_entry_id().is_none() {
            row.set_plan_entry_id(id);
        }
        Ok(())
    })
}

fn assign_missing_entry_ids(plan: &mut Project) -> anyhow::Result<()> {
    for row in &mut plan.shows {
        if row.plan_entry_id().is_none() {
            row.set_plan_entry_id(new_id()?);
        }
    }
    Ok(())
}

fn same_plan_content(live: Option<&Project>, expected: Option<&Project>) -> bool {
    match (live, expected) {
        (None, None) => true,
        (Some(live), Some(expected)) => {
            let mut live = live.clone();
            let mut expected = expected.clone();
            live.extra.remove("canticlePlanVersion");
            expected.extra.remove("canticlePlanVersion");
            live == expected
        }
        _ => false,
    }
}

/// After a backup restore, raise every plan version above the live library so a
/// phone cannot reuse a version it saw before the restore.
pub(super) fn raise_versions_after_restore(
    paths: &DataPaths,
    previous: &ProjectsFile,
) -> anyhow::Result<ProjectsFile> {
    let _guard = ACTIONS
        .lock()
        .map_err(|_| anyhow::anyhow!("library action lock poisoned"))?;
    let mut file = canticle_store::load_projects(paths)?;
    for (id, plan) in file.projects.iter_mut() {
        let live = previous
            .projects
            .get(id)
            .map(Project::plan_version)
            .unwrap_or(0);
        assign_missing_entry_ids(plan)?;
        plan.raise_plan_version_above(live);
    }
    canticle_store::save_projects(&paths.config_dir, &file)?;
    Ok(file)
}

/// Give every loaded plan a stable row id. Called at import and load, never from
/// the planner sync path.
pub(super) fn ensure_loaded_plan_entry_ids(paths: &DataPaths) -> anyhow::Result<ProjectsFile> {
    let _guard = ACTIONS
        .lock()
        .map_err(|_| anyhow::anyhow!("library action lock poisoned"))?;
    let mut file = canticle_store::load_projects(paths)?;
    let mut changed = false;
    for plan in file.projects.values_mut() {
        if plan.shows.iter().any(|row| row.plan_entry_id().is_none()) {
            assign_missing_entry_ids(plan)?;
            plan.bump_plan_version();
            changed = true;
        }
    }
    if changed {
        canticle_store::save_projects(&paths.config_dir, &file)?;
    }
    Ok(file)
}

fn new_id() -> anyhow::Result<String> {
    Ok(format!(
        "{:x}-{:x}-{:x}",
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos(),
        std::process::id(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    ))
}

fn now_ms() -> anyhow::Result<i64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_millis()
        .try_into()?)
}

fn is_existing_file(path: &Path) -> anyhow::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            anyhow::ensure!(
                metadata.is_file(),
                "refusing non-regular file {}",
                path.display()
            );
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn validate_store(paths: &DataPaths, name: &str) -> anyhow::Result<()> {
    match name {
        "shows.json" => {
            canticle_store::list_shows(paths)?;
        }
        "projects.json" => {
            canticle_store::load_projects(paths)?;
        }
        "settings.json" => {
            canticle_store::load_settings(&paths.config_dir)?;
        }
        "overlays.json" => {
            canticle_store::load_overlays(paths)?;
        }
        "templates.json" => {
            canticle_store::load_templates(paths)?;
        }
        _ => unreachable!("only known stores are initialized"),
    }
    Ok(())
}

/// Create only absent stores. Existing files are validated and left byte-for-byte
/// intact, including unknown fields. Corruption is an error, never an empty library.
pub(super) fn initialize(paths: &DataPaths) -> anyhow::Result<()> {
    let _guard = ACTIONS
        .lock()
        .map_err(|_| anyhow::anyhow!("library action lock poisoned"))?;
    // Check every existing store before creating anything on a partially set-up install.
    let mut missing = Vec::new();
    for name in STORES {
        if is_existing_file(&paths.config_dir.join(name))? {
            validate_store(paths, name)
                .with_context(|| format!("invalid {name}; refusing to reset it"))?;
        } else {
            missing.push(name);
        }
    }
    fs::create_dir_all(&paths.config_dir)?;
    fs::create_dir_all(paths.shows_dir())?;
    for name in missing {
        let value = match name {
            "projects.json" => json!({"projects": {}, "folders": {}, "projectTemplates": {}}),
            "settings.json" => serde_json::to_value(serde_json::from_value::<
                canticle_store::Settings,
            >(json!({}))?)?,
            _ => json!({}),
        };
        let bytes = serde_json::to_vec(&value)?;
        let path = paths.config_dir.join(name);
        // The generic atomic helper is private. create_new prevents replacement,
        // including if another process creates a store after our initial check.
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                file.write_all(&bytes)
                    .with_context(|| format!("initialize {}", path.display()))?;
                file.sync_all()?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                is_existing_file(&path)?;
                validate_store(paths, name)
                    .with_context(|| format!("invalid {name}; refusing to reset it"))?;
            }
            Err(error) => {
                return Err(error).with_context(|| format!("initialize {}", path.display()))
            }
        }
    }
    Ok(())
}

/// Return the stable catalog ID and the name selected by safe show registration.
pub(super) fn create_show(paths: &DataPaths, name: &str) -> anyhow::Result<(String, String)> {
    create_show_with_lyrics(
        paths,
        name,
        "",
        canticle_model::resplit::LyricSplit::WholeSection,
    )
}

pub(super) fn create_show_with_lyrics(
    paths: &DataPaths,
    name: &str,
    lyrics: &str,
    split: canticle_model::resplit::LyricSplit,
) -> anyhow::Result<(String, String)> {
    create_show_with_lyrics_in_category(paths, name, lyrics, split, None)
}

pub(super) fn create_show_with_lyrics_in_category(
    paths: &DataPaths,
    name: &str,
    lyrics: &str,
    split: canticle_model::resplit::LyricSplit,
    category: Option<&str>,
) -> anyhow::Result<(String, String)> {
    let id = new_id()?;
    let slide_id = new_id()?;
    let layout_id = new_id()?;
    // Match the native text box geometry in the real 1920x1080 show fixtures.
    let mut show: Show = serde_json::from_value(json!({
        "name": name.trim(), "id": id,
        "settings": {"activeLayout": layout_id, "template": canticle_model::lyric_style::LYRIC_THEME_ID},
        "timestamps": {"created": now_ms()?},
        "slides": {(slide_id.clone()): {
            "group": null, "color": null, "notes": "",
            "settings": {"resolution": {"width": 1920, "height": 1080}},
            "items": [{
                "type": "text", "style": canticle_model::lyric_style::LYRIC_ITEM_STYLE, "align": "",
                "lines": [{"align": canticle_model::lyric_style::LYRIC_LINE_ALIGN, "text": [{"value": "Add your text", "style": canticle_model::lyric_style::LYRIC_RUN_STYLE}]}]
            }]
        }},
        "layouts": {(layout_id.clone()): {"name": "Default", "notes": "", "slides": [{"id": slide_id.clone()}]}}
    }))?;
    if !lyrics.trim().is_empty() {
        let model = show.slides.remove(&slide_id).unwrap();
        let layout = show.layouts.get_mut(&layout_id).unwrap();
        let placement = layout.slides.pop().unwrap();
        let lines: Vec<_> = lyrics.lines().collect();
        for (index, stanza) in lines
            .split(|line| line.trim().is_empty())
            .filter(|lines| !lines.is_empty())
            .enumerate()
        {
            let section_id = new_id()?;
            let mut slide = model.clone();
            slide.group = Some(format!("Verse {}", index + 1));
            slide.global_group = Some("verse".into());
            let item = &mut slide.items[0];
            let line_style = item.lines.as_ref().unwrap()[0].clone();
            item.lines = Some(
                stanza
                    .iter()
                    .map(|text| {
                        let mut line = line_style.clone();
                        line.text[0].value = (*text).to_owned();
                        line
                    })
                    .collect(),
            );
            show.slides.insert(section_id.clone(), slide);
            let mut entry = placement.clone();
            entry.id = section_id;
            layout.slides.push(entry);
        }
        canticle_model::chords::extract_show_inline_chords(&mut show); // CHORDS
        show = canticle_model::resplit::resplit_song(&show, split).show;
    }
    let chosen_name = canticle_store::register_new_show(paths, &id, &show, category)?;
    Ok((id, chosen_name))
}

pub(super) fn create_plan(paths: &DataPaths, name: &str) -> anyhow::Result<String> {
    let name = name.trim();
    anyhow::ensure!(
        !name.is_empty() && !name.chars().any(char::is_control),
        "plan name must contain text and no control characters"
    );
    let _guard = ACTIONS
        .lock()
        .map_err(|_| anyhow::anyhow!("library action lock poisoned"))?;
    let mut projects = canticle_store::load_projects(paths)?;
    let id = loop {
        let candidate = new_id()?;
        if !projects.projects.contains_key(&candidate)
            && !projects.folders.contains_key(&candidate)
            && !projects.project_templates.contains_key(&candidate)
        {
            break candidate;
        }
    };
    let mut project: Project = serde_json::from_value(json!({
        "name": name, "created": now_ms()?, "parent": "/", "shows": []
    }))?;
    project.bump_plan_version();
    projects.projects.insert(id.clone(), project);
    canticle_store::save_projects(&paths.config_dir, &projects)?;
    Ok(id)
}

pub(super) fn delete_plan(paths: &DataPaths, plan_id: &str) -> anyhow::Result<()> {
    let _guard = ACTIONS
        .lock()
        .map_err(|_| anyhow::anyhow!("library action lock poisoned"))?;
    let mut projects = canticle_store::load_projects(paths)?;
    anyhow::ensure!(
        projects.projects.remove(plan_id).is_some(),
        "collection is no longer available"
    );
    canticle_store::save_projects(&paths.config_dir, &projects)
}

fn editable_plan<'a>(
    projects: &'a mut ProjectsFile,
    plan_id: &str,
) -> anyhow::Result<&'a mut Project> {
    let plan = projects
        .projects
        .get_mut(plan_id)
        .with_context(|| format!("plan {plan_id:?} does not exist"))?;
    anyhow::ensure!(plan.deleted != Some(true), "plan {plan_id:?} is deleted");
    Ok(plan)
}

#[cfg(test)]
pub(super) fn add_show_to_plan(
    paths: &DataPaths,
    plan_id: &str,
    show_id: &str,
) -> anyhow::Result<()> {
    add_show_to_plan_at(paths, plan_id, show_id, None).map(|_| ())
}

/// Insert after the specified row, or append when no row is specified.
pub(super) fn add_show_to_plan_after(
    paths: &DataPaths,
    plan_id: &str,
    show_id: &str,
    after: Option<usize>,
) -> anyhow::Result<usize> {
    add_show_to_plan_at(
        paths,
        plan_id,
        show_id,
        after.map(|index| index.saturating_add(1)),
    )
}

/// Insert a library show at `at` (end when `None`), e.g. inside the selected section.
pub(super) fn add_show_to_plan_at(
    paths: &DataPaths,
    plan_id: &str,
    show_id: &str,
    at: Option<usize>,
) -> anyhow::Result<usize> {
    let _guard = ACTIONS
        .lock()
        .map_err(|_| anyhow::anyhow!("library action lock poisoned"))?;
    let catalog = canticle_store::list_shows(paths)?;
    let listing = catalog
        .get(show_id)
        .with_context(|| format!("show {show_id:?} does not exist in the library"))?;
    let (stored_id, _) = canticle_store::load_show(&paths.shows_dir(), &listing.name)?;
    anyhow::ensure!(
        stored_id == show_id,
        "show file ID differs from library ID for {:?}",
        listing.name
    );
    let mut projects = canticle_store::load_projects(paths)?;
    let plan = editable_plan(&mut projects, plan_id)?;
    let mut show_ref: ProjectShowRef =
        serde_json::from_value(json!({"id": show_id, "name": listing.name, "type": "show"}))?;
    show_ref.set_plan_entry_id(new_id()?);
    let index = at.unwrap_or(plan.shows.len()).min(plan.shows.len());
    plan.shows.insert(index, show_ref);
    assign_missing_entry_ids(plan)?;
    plan.bump_plan_version();
    plan.modified = Some(now_ms()?);
    canticle_store::save_projects(&paths.config_dir, &projects)?;
    Ok(index)
}

/// Apply just the affected project or template on top of the latest library contents.
pub(super) fn restore_plan_edit(
    paths: &DataPaths,
    edit: &super::plan_undo::PlanEdit,
    redo: bool,
) -> anyhow::Result<ProjectsFile> {
    let _guard = ACTIONS
        .lock()
        .map_err(|_| anyhow::anyhow!("library action lock poisoned"))?;
    let mut file = canticle_store::load_projects(paths)?;
    let (id, projects) = edit.target.map_mut(&mut file);
    let (expected, replacement) = if redo {
        (&edit.before, &edit.after)
    } else {
        (&edit.after, &edit.before)
    };
    anyhow::ensure!(
        same_plan_content(projects.get(id), expected.as_ref()),
        "Service order history conflicts with a newer edit"
    );
    if let Some(project) = replacement {
        let mut restored = project.clone();
        let live = projects.get(id).map(Project::plan_version).unwrap_or(0);
        assign_missing_entry_ids(&mut restored)?;
        restored.raise_plan_version_above(live);
        projects.insert(id.to_owned(), restored);
    } else {
        projects.remove(id);
    }
    canticle_store::save_projects(&paths.config_dir, &file)?;
    Ok(file)
}

/// Merge a downloaded service into the latest copy of the library.
pub(super) fn save_pco_plan(
    paths: &DataPaths,
    id: &str,
    mut project: Project,
) -> anyhow::Result<(ProjectsFile, Option<Project>)> {
    let _guard = ACTIONS
        .lock()
        .map_err(|_| anyhow::anyhow!("library action lock poisoned"))?;
    let mut file = match canticle_store::load_projects(paths) {
        Ok(file) => file,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            ProjectsFile {
                projects: Default::default(),
                folders: Default::default(),
                project_templates: Default::default(),
                extra: Default::default(),
            }
        }
        Err(error) => return Err(error.context("could not load projects.json")),
    };
    if let Some(previous) = file.projects.get(id) {
        canticle_cloud::pco::merge_reimport(previous, &mut project);
    }
    assign_missing_entry_ids(&mut project)?;
    let live = file
        .projects
        .get(id)
        .map(Project::plan_version)
        .unwrap_or(0);
    project.raise_plan_version_above(live);
    let previous = file.projects.insert(id.to_owned(), project);
    canticle_store::save_projects(&paths.config_dir, &file)?;
    Ok((file, previous))
}

/// Move an item to its final zero-based index (both indices must already exist).
pub(super) fn move_plan_item(
    paths: &DataPaths,
    plan_id: &str,
    from: usize,
    to: usize,
) -> anyhow::Result<()> {
    let _guard = ACTIONS
        .lock()
        .map_err(|_| anyhow::anyhow!("library action lock poisoned"))?;
    let mut projects = canticle_store::load_projects(paths)?;
    let plan = editable_plan(&mut projects, plan_id)?;
    anyhow::ensure!(
        from < plan.shows.len() && to < plan.shows.len(),
        "plan item index out of bounds"
    );
    if from == to {
        return Ok(());
    }
    let item = plan.shows.remove(from);
    plan.shows.insert(to, item);
    assign_missing_entry_ids(plan)?;
    plan.bump_plan_version();
    plan.modified = Some(now_ms()?);
    canticle_store::save_projects(&paths.config_dir, &projects)
}

fn edit_plan(
    paths: &DataPaths,
    plan_id: &str,
    change: impl FnOnce(&mut Project) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let _guard = ACTIONS
        .lock()
        .map_err(|_| anyhow::anyhow!("library action lock poisoned"))?;
    let mut projects = canticle_store::load_projects(paths)?;
    let plan = editable_plan(&mut projects, plan_id)?;
    let before = plan.shows.clone();
    change(plan)?;
    canticle_cloud::pco::note_removed_items(&before, plan);
    assign_missing_entry_ids(plan)?;
    plan.bump_plan_version();
    plan.modified = Some(now_ms()?);
    canticle_store::save_projects(&paths.config_dir, &projects)
}

fn checked_name(name: &str, what: &str) -> anyhow::Result<String> {
    let name = name.trim();
    anyhow::ensure!(
        !name.is_empty() && !name.chars().any(char::is_control),
        "{what} name must contain text and no control characters"
    );
    Ok(name.to_string())
}

/// What the plan "+" menu adds (ProPresenter: header / placeholder / presentation).
pub(super) enum NewPlanEntry<'a> {
    Header(&'a str),
    Placeholder(&'a str),
}

/// Insert a header or placeholder at `at` (end of the plan when `None`); returns its index.
pub(super) fn add_plan_entry(
    paths: &DataPaths,
    plan_id: &str,
    entry: NewPlanEntry<'_>,
    at: Option<usize>,
) -> anyhow::Result<usize> {
    let mut entry = match entry {
        NewPlanEntry::Header(name) => {
            ProjectShowRef::header(new_id()?, &checked_name(name, "header")?)
        }
        NewPlanEntry::Placeholder(name) => {
            ProjectShowRef::placeholder(new_id()?, &checked_name(name, "item")?)
        }
    };
    entry.set_plan_entry_id(new_id()?);
    let mut index = 0;
    edit_plan(paths, plan_id, |plan| {
        index = at.unwrap_or(plan.shows.len()).min(plan.shows.len());
        plan.shows.insert(index, entry);
        Ok(())
    })?;
    Ok(index)
}

pub(super) fn remove_plan_item(
    paths: &DataPaths,
    plan_id: &str,
    index: usize,
) -> anyhow::Result<()> {
    edit_plan(paths, plan_id, |plan| {
        anyhow::ensure!(index < plan.shows.len(), "plan item index out of bounds");
        plan.shows.remove(index);
        Ok(())
    })
}

/// Move a header together with all of its items past the neighbouring section.
/// Returns the header's new index.
pub(super) fn move_plan_section(
    paths: &DataPaths,
    plan_id: &str,
    header: usize,
    up: bool,
) -> anyhow::Result<usize> {
    let mut moved = header;
    edit_plan(paths, plan_id, |plan| {
        moved = canticle_model::move_section(&mut plan.shows, header, up)
            .context("this section cannot move further")?;
        Ok(())
    })?;
    Ok(moved)
}

/// Remove a header and either keep its items (they join the previous section) or
/// delete them with it.
pub(super) fn remove_plan_header(
    paths: &DataPaths,
    plan_id: &str,
    header: usize,
    keep_items: bool,
) -> anyhow::Result<()> {
    edit_plan(paths, plan_id, |plan| {
        canticle_model::remove_section(&mut plan.shows, header, keep_items)
            .context("not a header")?;
        Ok(())
    })
}

/// Rename an entry and set its notes and length. A linked show keeps its library name
/// in the catalog; the plan entry's display name is what changes.
pub(super) fn update_plan_item(
    paths: &DataPaths,
    plan_id: &str,
    index: usize,
    name: &str,
    notes: &str,
    duration_secs: Option<u32>,
) -> anyhow::Result<()> {
    let name = checked_name(name, "item")?;
    edit_plan(paths, plan_id, |plan| {
        let entry = plan
            .shows
            .get_mut(index)
            .context("plan item index out of bounds")?;
        entry.show_ref.name = Some(name);
        entry.set_notes(Some(notes));
        entry.set_duration_secs(if entry.is_header() {
            None
        } else {
            duration_secs
        });
        Ok(())
    })
}

/// Point a placeholder (or a previously linked item) at a library show, keeping its
/// notes, length, and Planning Center item id.
pub(super) fn link_plan_item(
    paths: &DataPaths,
    plan_id: &str,
    index: usize,
    show_id: &str,
) -> anyhow::Result<()> {
    let catalog = canticle_store::list_shows(paths)?;
    let listing = catalog
        .get(show_id)
        .with_context(|| format!("show {show_id:?} does not exist in the library"))?;
    let show_name = listing.name.clone();
    edit_plan(paths, plan_id, |plan| {
        let entry = plan
            .shows
            .get_mut(index)
            .context("plan item index out of bounds")?;
        anyhow::ensure!(!entry.is_header(), "headers cannot be linked to a show");
        entry.show_ref.id = show_id.to_string();
        entry.show_ref.name = Some(show_name);
        entry.show_ref.show_type = Some(canticle_model::ShowType::Show);
        Ok(())
    })
}

/// Header/item color (`#rrggbb`, FreeShow's project-entry `color`); `None` clears it.
pub(super) fn set_plan_item_color(
    paths: &DataPaths,
    plan_id: &str,
    index: usize,
    color: Option<&str>,
) -> anyhow::Result<()> {
    if let Some(c) = color {
        anyhow::ensure!(
            c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|ch| ch.is_ascii_hexdigit()),
            "color must look like #rrggbb"
        );
    }
    edit_plan(paths, plan_id, |plan| {
        plan.shows
            .get_mut(index)
            .context("plan item index out of bounds")?
            .color = color.map(str::to_string);
        Ok(())
    })
}

/// The show layout (arrangement) this item presents; `None` = the show's active layout.
pub(super) fn set_plan_item_layout(
    paths: &DataPaths,
    plan_id: &str,
    index: usize,
    layout: Option<&str>,
) -> anyhow::Result<()> {
    edit_plan(paths, plan_id, |plan| {
        let entry = plan
            .shows
            .get_mut(index)
            .context("plan item index out of bounds")?;
        anyhow::ensure!(
            !entry.is_header() && !entry.is_placeholder(),
            "only items linked to a show have arrangements"
        );
        entry.layout = layout.map(str::to_string);
        Ok(())
    })
}

/// Make `layout_id` the show's active layout, as FreeShow does when a project item with
/// a layout is opened, so outputs, remote and editor all follow the same arrangement.
/// Returns whether the file changed.
pub(super) fn activate_show_layout(
    paths: &DataPaths,
    show_name: &str,
    layout_id: &str,
) -> anyhow::Result<bool> {
    let (id, mut show) = canticle_store::load_show(&paths.shows_dir(), show_name)?;
    anyhow::ensure!(
        show.layouts.contains_key(layout_id),
        "show {show_name:?} has no layout {layout_id:?}"
    );
    if show.settings.active_layout == layout_id {
        return Ok(false);
    }
    show.settings.active_layout = layout_id.to_string();
    canticle_store::save_show(&paths.shows_dir(), &id, show_name, &show)?;
    Ok(true)
}

/// ProPresenter's placeholder "New Presentation": a new show named after the item,
/// linked in its place. Returns the new show id.
pub(super) fn create_show_for_placeholder(
    paths: &DataPaths,
    plan_id: &str,
    index: usize,
) -> anyhow::Result<String> {
    let projects = canticle_store::load_projects(paths)?;
    let entry = projects
        .projects
        .get(plan_id)
        .and_then(|p| p.shows.get(index))
        .context("plan item not found")?;
    anyhow::ensure!(entry.is_placeholder(), "only placeholders get a new show");
    let name = entry
        .show_ref
        .name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "New Show".into());
    let (show_id, _) = create_show(paths, &name)?;
    link_plan_item(paths, plan_id, index, &show_id)?;
    Ok(show_id)
}

/// Id of the template with this name (case-insensitive), for the overwrite prompt.
pub(super) fn template_named(
    projects: &canticle_model::ProjectsFile,
    name: &str,
) -> Option<String> {
    let wanted = name.trim().to_lowercase();
    projects
        .project_templates
        .iter()
        .find(|(_, t)| t.name.trim().to_lowercase() == wanted)
        .map(|(id, _)| id.clone())
}

/// "Name 2", "Name 3", ... : the first name no template uses (ProPresenter's "new version").
pub(super) fn next_template_version(projects: &canticle_model::ProjectsFile, name: &str) -> String {
    (2..)
        .map(|n| format!("{} {n}", name.trim()))
        .find(|candidate| template_named(projects, candidate).is_none())
        .unwrap_or_default()
}

pub(super) fn rename_template(
    paths: &DataPaths,
    template_id: &str,
    name: &str,
) -> anyhow::Result<()> {
    let name = checked_name(name, "template")?;
    let _guard = ACTIONS
        .lock()
        .map_err(|_| anyhow::anyhow!("library action lock poisoned"))?;
    let mut projects = canticle_store::load_projects(paths)?;
    anyhow::ensure!(
        template_named(&projects, &name).is_none_or(|id| id == template_id),
        "a template named {name:?} already exists"
    );
    projects
        .project_templates
        .get_mut(template_id)
        .context("template not found")?
        .name = name;
    canticle_store::save_projects(&paths.config_dir, &projects)
}

pub(super) fn delete_template(paths: &DataPaths, template_id: &str) -> anyhow::Result<()> {
    let _guard = ACTIONS
        .lock()
        .map_err(|_| anyhow::anyhow!("library action lock poisoned"))?;
    let mut projects = canticle_store::load_projects(paths)?;
    projects
        .project_templates
        .remove(template_id)
        .context("template not found")?;
    canticle_store::save_projects(&paths.config_dir, &projects)
}

/// ProPresenter's "Hide Item": stays in the plan, skipped when presenting.
pub(super) fn set_plan_item_hidden(
    paths: &DataPaths,
    plan_id: &str,
    index: usize,
    hidden: bool,
) -> anyhow::Result<()> {
    edit_plan(paths, plan_id, |plan| {
        let entry = plan
            .shows
            .get_mut(index)
            .context("plan item index out of bounds")?;
        anyhow::ensure!(!entry.is_header(), "headers cannot be hidden");
        entry.set_hidden(hidden);
        Ok(())
    })
}

/// ProPresenter's "Save as Playlist Template": stored in FreeShow's `projectTemplates`.
pub(super) fn save_plan_as_template(
    paths: &DataPaths,
    plan_id: &str,
    name: &str,
) -> anyhow::Result<String> {
    save_plan_as_template_replacing(paths, plan_id, name, None)
}

/// Save as a template; `replace` overwrites that existing template (ProPresenter's
/// "overwrite" answer to a name conflict) instead of adding a new one.
pub(super) fn save_plan_as_template_replacing(
    paths: &DataPaths,
    plan_id: &str,
    name: &str,
    replace: Option<&str>,
) -> anyhow::Result<String> {
    let name = checked_name(name, "template")?;
    let _guard = ACTIONS
        .lock()
        .map_err(|_| anyhow::anyhow!("library action lock poisoned"))?;
    let mut projects = canticle_store::load_projects(paths)?;
    let mut template = editable_plan(&mut projects, plan_id)?.clone();
    template.name = name;
    template.created = now_ms()?;
    template.modified = None;
    template.used = None;
    template.origin = None;
    for entry in &mut template.shows {
        entry.played = None;
        entry.provider_item_id = None;
        entry.provider_hash = None;
    }
    let id = match replace {
        Some(existing) => {
            anyhow::ensure!(
                projects.project_templates.contains_key(existing),
                "template {existing:?} no longer exists"
            );
            existing.to_string()
        }
        None => new_id()?,
    };
    projects.project_templates.insert(id.clone(), template);
    canticle_store::save_projects(&paths.config_dir, &projects)?;
    Ok(id)
}

/// ProPresenter's "New Playlist from Template". Entries get fresh ids for headers and
/// placeholders so two plans from one template never share entry identity.
pub(super) fn create_plan_from_template(
    paths: &DataPaths,
    template_id: &str,
    name: &str,
) -> anyhow::Result<String> {
    let name = checked_name(name, "plan")?;
    let _guard = ACTIONS
        .lock()
        .map_err(|_| anyhow::anyhow!("library action lock poisoned"))?;
    let mut projects = canticle_store::load_projects(paths)?;
    let mut plan = projects
        .project_templates
        .get(template_id)
        .with_context(|| format!("template {template_id:?} does not exist"))?
        .clone();
    plan.name = name;
    plan.created = now_ms()?;
    plan.modified = None;
    plan.parent = "/".into();
    for entry in &mut plan.shows {
        if entry.is_header() || entry.is_placeholder() {
            entry.show_ref.id = new_id()?;
        }
        entry.set_plan_entry_id(new_id()?);
    }
    assign_missing_entry_ids(&mut plan)?;
    plan.bump_plan_version();
    let id = new_id()?;
    projects.projects.insert(id.clone(), plan);
    canticle_store::save_projects(&paths.config_dir, &projects)?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use canticle_model::{LayoutCursor, ShowType};
    use std::path::PathBuf;

    struct TempLibrary {
        root: PathBuf,
        paths: DataPaths,
    }

    impl TempLibrary {
        fn new() -> Self {
            let root = std::env::temp_dir()
                .join(format!("freeshow-library-actions-{}", new_id().unwrap()));
            let paths = DataPaths {
                config_dir: root.join("config"),
                data_dir: root.join("data"),
            };
            Self { root, paths }
        }
    }

    impl Drop for TempLibrary {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn first_run_and_reopen_preserve_existing_bytes() {
        let temp = TempLibrary::new();
        let paths = &temp.paths;
        initialize(paths).unwrap();
        assert!(paths.shows_dir().is_dir());
        for name in STORES {
            validate_store(paths, name).unwrap();
        }
        assert_eq!(
            canticle_store::load_settings(&paths.config_dir)
                .unwrap()
                .language,
            "en"
        );
        let settings = b"{\n  \"language\": \"nb\", \"future\": {\"nested\": [1, true]}\n}\n";
        fs::write(paths.config_dir.join("settings.json"), settings).unwrap();
        let before: Vec<_> = STORES
            .iter()
            .map(|name| fs::read(paths.config_dir.join(name)).unwrap())
            .collect();
        initialize(paths).unwrap();
        for (name, bytes) in STORES.iter().zip(before) {
            assert_eq!(fs::read(paths.config_dir.join(name)).unwrap(), bytes);
        }
    }

    #[test]
    fn corrupt_stores_are_never_reset_or_partially_initialized() {
        for (name, invalid) in [
            ("shows.json", "{broken"),
            ("shows.json", r#"{"bad":{"name":"Missing timestamps"}}"#),
            ("projects.json", r#"{"projects":{"bad":{}}}"#),
            ("settings.json", r#"{"outputs":false}"#),
            ("overlays.json", "null"),
            ("templates.json", "[1]"),
        ] {
            let temp = TempLibrary::new();
            fs::create_dir_all(&temp.paths.config_dir).unwrap();
            let path = temp.paths.config_dir.join(name);
            fs::write(&path, invalid).unwrap();
            assert!(
                initialize(&temp.paths).is_err(),
                "accepted {name}: {invalid}"
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
            assert_eq!(fs::read_dir(&temp.paths.config_dir).unwrap().count(), 1);
            assert!(!temp.paths.shows_dir().exists());
        }
    }

    #[test]
    fn create_shows_and_plan_add_and_reorder_preserve_unknown_fields() {
        let temp = TempLibrary::new();
        let paths = &temp.paths;
        initialize(paths).unwrap();
        let (first, first_name) = create_show(paths, "Sunday").unwrap();
        let (second, second_name) = create_show(paths, "Sunday").unwrap();
        assert_ne!(first, second);
        assert_eq!(first_name, "Sunday");
        assert_eq!(second_name, "Sunday (2)");
        let (stored_id, mut show) =
            canticle_store::load_show(&paths.shows_dir(), &first_name).unwrap();
        assert_eq!(stored_id, first);
        let cursor = LayoutCursor::new(&show).unwrap();
        assert_eq!(cursor.len(&show), 1);
        let slide = cursor.current(&show).unwrap().slide;
        assert_eq!(
            slide.settings.resolution.unwrap().width / slide.settings.resolution.unwrap().height,
            16.0 / 9.0
        );
        assert_eq!(
            slide.items[0].lines.as_ref().unwrap()[0].text[0].value,
            "Add your text"
        );
        // The persisted starter content supports the same edit/save path as any show.
        let slide_id = show.layouts[&show.settings.active_layout].slides[0]
            .id
            .clone();
        show.slides.get_mut(&slide_id).unwrap().items[0]
            .lines
            .as_mut()
            .unwrap()[0]
            .text[0]
            .value = "Edited".into();
        canticle_store::save_show(&paths.shows_dir(), &first, &first_name, &show).unwrap();
        assert_eq!(
            canticle_store::load_show(&paths.shows_dir(), &first_name)
                .unwrap()
                .1,
            show
        );

        let plan_id = create_plan(paths, "Service").unwrap();
        let mut projects = canticle_store::load_projects(paths).unwrap();
        projects
            .extra
            .insert("futureRoot".into(), json!({"keep": [1, 2]}));
        projects
            .projects
            .get_mut(&plan_id)
            .unwrap()
            .extra
            .insert("futurePlan".into(), json!(true));
        canticle_store::save_projects(&paths.config_dir, &projects).unwrap();
        add_show_to_plan(paths, &plan_id, &first).unwrap();
        add_show_to_plan(paths, &plan_id, &second).unwrap();
        add_show_to_plan(paths, &plan_id, &first).unwrap();
        let mut projects = canticle_store::load_projects(paths).unwrap();
        projects.projects.get_mut(&plan_id).unwrap().shows[0]
            .extra
            .insert("futureItem".into(), json!({"notes": "keep"}));
        canticle_store::save_projects(&paths.config_dir, &projects).unwrap();
        move_plan_item(paths, &plan_id, 0, 2).unwrap();
        let projects = canticle_store::load_projects(paths).unwrap();
        let plan = &projects.projects[&plan_id];
        assert_eq!(
            plan.shows
                .iter()
                .map(|item| item.show_ref.id.as_str())
                .collect::<Vec<_>>(),
            vec![second.as_str(), first.as_str(), first.as_str()]
        );
        assert_eq!(plan.shows[0].show_ref.name.as_deref(), Some("Sunday (2)"));
        assert_eq!(plan.shows[0].show_ref.show_type, Some(ShowType::Show));
        assert_eq!(plan.shows[2].extra["futureItem"], json!({"notes": "keep"}));
        assert_eq!(plan.extra["futurePlan"], json!(true));
        assert_eq!(projects.extra["futureRoot"], json!({"keep": [1, 2]}));
        move_plan_item(paths, &plan_id, 2, 0).unwrap();
        assert_eq!(
            canticle_store::load_projects(paths).unwrap().projects[&plan_id].shows[0].extra
                ["futureItem"],
            json!({"notes": "keep"})
        );
        initialize(paths).unwrap();
        assert_eq!(canticle_store::list_shows(paths).unwrap().len(), 2);
    }

    #[test]
    fn invalid_actions_leave_stores_unchanged() {
        let temp = TempLibrary::new();
        let paths = &temp.paths;
        initialize(paths).unwrap();
        let (show_id, show_name) = create_show(paths, "Valid").unwrap();
        let plan_id = create_plan(paths, "Valid").unwrap();
        let before = fs::read(paths.config_dir.join("projects.json")).unwrap();
        assert!(create_show(paths, "../escape").is_err());
        assert!(create_show(paths, " ").is_err());
        assert!(create_plan(paths, " ").is_err());
        assert!(add_show_to_plan(paths, &plan_id, "unknown").is_err());
        assert!(add_show_to_plan(paths, "unknown", &show_id).is_err());
        assert!(move_plan_item(paths, &plan_id, 0, 0).is_err());
        // A catalog/file identity mismatch must not become a dangling plan entry.
        let file = paths.shows_dir().join(format!("{show_name}.show"));
        let mut tuple: serde_json::Value =
            serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        tuple[0] = json!("different-id");
        fs::write(&file, serde_json::to_vec(&tuple).unwrap()).unwrap();
        assert!(add_show_to_plan(paths, &plan_id, &show_id).is_err());
        assert_eq!(
            fs::read(paths.config_dir.join("projects.json")).unwrap(),
            before
        );
        fs::write(paths.config_dir.join("projects.json"), b"broken").unwrap();
        assert!(create_plan(paths, "New").is_err());
        assert!(move_plan_item(paths, &plan_id, 0, 1).is_err());
        assert_eq!(
            fs::read(paths.config_dir.join("projects.json")).unwrap(),
            b"broken"
        );
        let catalog = paths.config_dir.join("shows.json");
        fs::write(&catalog, b"broken").unwrap();
        assert!(create_show(paths, "New").is_err());
        assert_eq!(fs::read(&catalog).unwrap(), b"broken");
        assert!(!paths.shows_dir().join("New.show").exists());
    }

    #[test]
    fn manual_plan_headers_placeholders_links_and_templates() {
        let temp = TempLibrary::new();
        let paths = &temp.paths;
        initialize(paths).unwrap();
        let (song, _) = create_show(paths, "Amazing Grace").unwrap();
        let plan = create_plan(paths, "Sunday").unwrap();
        add_plan_entry(paths, &plan, NewPlanEntry::Placeholder("Countdown"), None).unwrap();
        add_plan_entry(paths, &plan, NewPlanEntry::Header("Worship"), None).unwrap();
        add_plan_entry(paths, &plan, NewPlanEntry::Placeholder("Song 1"), None).unwrap();
        assert_eq!(
            add_plan_entry(paths, &plan, NewPlanEntry::Header("Opening"), Some(1)).unwrap(),
            1
        );
        assert!(add_plan_entry(paths, &plan, NewPlanEntry::Header(" "), None).is_err());
        update_plan_item(paths, &plan, 0, "Countdown", "Countdown Video", Some(300)).unwrap();
        update_plan_item(paths, &plan, 1, "Call to Worship", "", Some(99)).unwrap();
        link_plan_item(paths, &plan, 3, &song).unwrap();
        assert!(link_plan_item(paths, &plan, 1, &song).is_err());
        assert!(link_plan_item(paths, &plan, 3, "missing").is_err());

        let projects = canticle_store::load_projects(paths).unwrap();
        let entries = &projects.projects[&plan].shows;
        let names: Vec<_> = entries
            .iter()
            .map(|e| e.show_ref.name.clone().unwrap())
            .collect();
        assert_eq!(
            names,
            ["Countdown", "Call to Worship", "Worship", "Amazing Grace"]
        );
        assert_eq!(
            (entries[0].notes(), entries[0].duration_secs()),
            (Some("Countdown Video"), Some(300))
        );
        assert_eq!(
            entries[1].duration_secs(),
            None,
            "headers have no length of their own"
        );
        assert_eq!(
            (
                entries[3].show_ref.id.as_str(),
                entries[3].show_ref.show_type.clone()
            ),
            (song.as_str(), Some(ShowType::Show))
        );

        let template = save_plan_as_template(paths, &plan, "Sunday template").unwrap();
        let next = create_plan_from_template(paths, &template, "December 13").unwrap();
        remove_plan_item(paths, &next, 0).unwrap();
        let projects = canticle_store::load_projects(paths).unwrap();
        assert_eq!(
            projects.projects[&plan].shows.len(),
            4,
            "template use never edits the source plan"
        );
        let copy = &projects.projects[&next];
        assert_eq!(copy.name, "December 13");
        assert_eq!(copy.shows.len(), 3);
        assert_ne!(copy.shows[0].show_ref.id, entries[1].show_ref.id);
        assert_eq!(copy.shows[2].show_ref.id, song, "linked shows stay linked");
        assert!(remove_plan_item(paths, &next, 9).is_err());
        assert!(create_plan_from_template(paths, "missing", "X").is_err());
    }

    #[test]
    fn sections_move_and_headers_remove_on_disk() {
        let temp = TempLibrary::new();
        let paths = &temp.paths;
        initialize(paths).unwrap();
        let plan = create_plan(paths, "Sunday").unwrap();
        for entry in [
            NewPlanEntry::Header("Worship"),
            NewPlanEntry::Placeholder("Amazing Grace"),
            NewPlanEntry::Header("Sermon"),
            NewPlanEntry::Placeholder("Message"),
        ] {
            add_plan_entry(paths, &plan, entry, None).unwrap();
        }
        let names = || {
            canticle_store::load_projects(paths).unwrap().projects[&plan]
                .shows
                .iter()
                .map(|e| e.show_ref.name.clone().unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(move_plan_section(paths, &plan, 0, false).unwrap(), 2);
        assert_eq!(names(), ["Sermon", "Message", "Worship", "Amazing Grace"]);
        assert!(move_plan_section(paths, &plan, 0, true).is_err());
        assert!(
            move_plan_section(paths, &plan, 1, true).is_err(),
            "items are not sections"
        );
        remove_plan_header(paths, &plan, 2, true).unwrap();
        assert_eq!(names(), ["Sermon", "Message", "Amazing Grace"]);
        remove_plan_header(paths, &plan, 0, false).unwrap();
        assert!(names().is_empty());
    }

    #[test]
    fn placeholders_get_new_shows_and_items_keep_color_and_arrangement() {
        let temp = TempLibrary::new();
        let paths = &temp.paths;
        initialize(paths).unwrap();
        let plan = create_plan(paths, "Sunday").unwrap();
        add_plan_entry(paths, &plan, NewPlanEntry::Header("Worship"), None).unwrap();
        add_plan_entry(
            paths,
            &plan,
            NewPlanEntry::Placeholder("Amazing Grace"),
            None,
        )
        .unwrap();
        let entry = |i: usize| {
            canticle_store::load_projects(paths).unwrap().projects[&plan].shows[i].clone()
        };

        set_plan_item_color(paths, &plan, 0, Some("#2e86de")).unwrap();
        assert_eq!(entry(0).color.as_deref(), Some("#2e86de"));
        assert!(set_plan_item_color(paths, &plan, 0, Some("blue")).is_err());
        set_plan_item_color(paths, &plan, 0, None).unwrap();
        assert_eq!(entry(0).color, None);

        assert!(
            set_plan_item_layout(paths, &plan, 1, Some("x")).is_err(),
            "placeholders have no arrangement yet"
        );
        let show_id = create_show_for_placeholder(paths, &plan, 1).unwrap();
        let linked = entry(1);
        assert_eq!(
            (linked.show_ref.id.as_str(), linked.show_ref.name.as_deref()),
            (show_id.as_str(), Some("Amazing Grace"))
        );
        assert!(!linked.is_placeholder());
        assert!(create_show_for_placeholder(paths, &plan, 1).is_err());

        let (_, mut show) = canticle_store::load_show(&paths.shows_dir(), "Amazing Grace").unwrap();
        let mut acoustic = show.layouts.values().next().unwrap().clone();
        acoustic.name = "Acoustic".into();
        show.layouts.insert("acoustic".into(), acoustic);
        canticle_store::save_show(&paths.shows_dir(), &show_id, "Amazing Grace", &show).unwrap();
        set_plan_item_layout(paths, &plan, 1, Some("acoustic")).unwrap();
        assert_eq!(entry(1).layout.as_deref(), Some("acoustic"));
        assert!(activate_show_layout(paths, "Amazing Grace", "acoustic").unwrap());
        assert!(
            !activate_show_layout(paths, "Amazing Grace", "acoustic").unwrap(),
            "no rewrite when already active"
        );
        assert_eq!(
            canticle_store::load_show(&paths.shows_dir(), "Amazing Grace")
                .unwrap()
                .1
                .settings
                .active_layout,
            "acoustic"
        );
        assert!(activate_show_layout(paths, "Amazing Grace", "missing").is_err());
    }

    #[test]
    fn templates_replace_version_rename_delete_and_items_hide() {
        let temp = TempLibrary::new();
        let paths = &temp.paths;
        initialize(paths).unwrap();
        let plan = create_plan(paths, "Sunday").unwrap();
        add_plan_entry(paths, &plan, NewPlanEntry::Header("Worship"), None).unwrap();
        add_plan_entry(paths, &plan, NewPlanEntry::Placeholder("Song"), None).unwrap();
        let projects = || canticle_store::load_projects(paths).unwrap();

        let first = save_plan_as_template(paths, &plan, "Sunday template").unwrap();
        assert_eq!(
            template_named(&projects(), " sunday TEMPLATE"),
            Some(first.clone())
        );
        assert_eq!(
            next_template_version(&projects(), "Sunday template"),
            "Sunday template 2"
        );
        add_plan_entry(paths, &plan, NewPlanEntry::Placeholder("Offering"), None).unwrap();
        assert_eq!(
            save_plan_as_template_replacing(paths, &plan, "Sunday template", Some(&first)).unwrap(),
            first
        );
        assert_eq!(projects().project_templates.len(), 1, "replaced, not added");
        assert_eq!(projects().project_templates[&first].shows.len(), 3);

        let second = save_plan_as_template(paths, &plan, "Sunday template 2").unwrap();
        assert!(
            rename_template(paths, &second, "sunday template").is_err(),
            "names stay unique"
        );
        rename_template(paths, &second, "Youth").unwrap();
        assert_eq!(projects().project_templates[&second].name, "Youth");
        delete_template(paths, &first).unwrap();
        assert_eq!(
            projects().project_templates.keys().collect::<Vec<_>>(),
            [&second]
        );

        set_plan_item_hidden(paths, &plan, 1, true).unwrap();
        assert!(projects().projects[&plan].shows[1].is_hidden());
        assert!(set_plan_item_hidden(paths, &plan, 0, true).is_err());
        set_plan_item_hidden(paths, &plan, 1, false).unwrap();
        assert!(!projects().projects[&plan].shows[1].is_hidden());
    }

    #[test]
    fn show_drop_inserts_after_the_target_row_and_appends_without_one() {
        let temp = TempLibrary::new();
        let paths = &temp.paths;
        initialize(paths).unwrap();
        let plan = create_plan(paths, "Sunday").unwrap();
        let (show, _) = create_show(paths, "Amazing Grace").unwrap();
        add_plan_entry(paths, &plan, NewPlanEntry::Header("Worship"), None).unwrap();
        add_plan_entry(paths, &plan, NewPlanEntry::Placeholder("Welcome"), None).unwrap();

        assert_eq!(
            add_show_to_plan_after(paths, &plan, &show, Some(0)).unwrap(),
            1
        );
        assert_eq!(
            add_show_to_plan_after(paths, &plan, &show, None).unwrap(),
            3
        );
        let file = canticle_store::load_projects(paths).unwrap();
        let rows = &file.projects[&plan].shows;
        assert!(rows[0].is_header());
        assert_eq!(rows[1].show_ref.id, show);
        assert!(rows[2].is_placeholder());
        assert_eq!(rows[3].show_ref.id, show);
    }

    #[test]
    fn undo_and_redo_only_restore_the_edited_plan() {
        use crate::plan_undo::{PlanEdit, Target};
        let temp = TempLibrary::new();
        let paths = &temp.paths;
        initialize(paths).unwrap();
        let plan = create_plan(paths, "Sunday").unwrap();
        let before = canticle_store::load_projects(paths)
            .unwrap()
            .projects
            .remove(&plan);
        add_plan_entry(paths, &plan, NewPlanEntry::Placeholder("Welcome"), None).unwrap();
        let after = canticle_store::load_projects(paths)
            .unwrap()
            .projects
            .remove(&plan);
        let edit = PlanEdit {
            label: "Add item",
            target: Target::Plan(plan.clone()),
            before,
            after,
            before_selection: None,
            after_selection: Some(0),
        };
        let other = create_plan(paths, "Christmas").unwrap();

        let undone = restore_plan_edit(paths, &edit, false).unwrap();
        assert!(undone.projects[&plan].shows.is_empty());
        assert!(undone.projects.contains_key(&other));
        assert_eq!(canticle_store::load_projects(paths).unwrap(), undone);

        let redone = restore_plan_edit(paths, &edit, true).unwrap();
        assert_eq!(redone.projects[&plan].shows.len(), 1);
        assert!(redone.projects.contains_key(&other));
        assert_eq!(canticle_store::load_projects(paths).unwrap(), redone);
        assert!(restore_plan_edit(paths, &edit, true).is_err());
    }

    #[test]
    fn saving_a_fetched_pco_plan_preserves_existing_folder_and_reports_previous_plan() {
        let temp = TempLibrary::new();
        let paths = &temp.paths;
        let mut original: Project = serde_json::from_value(json!({
            "name": "Sunday", "created": 0, "parent": "services", "shows": [], "origin": "pco"
        }))
        .unwrap();
        let (first, previous) = save_pco_plan(paths, "pco-plan-1", original.clone()).unwrap();
        assert!(previous.is_none());
        assert_eq!(first.projects["pco-plan-1"].name, original.name);
        assert_eq!(first.projects["pco-plan-1"].parent, original.parent);
        assert_eq!(first.projects["pco-plan-1"].plan_version(), 1);

        let before = first.projects["pco-plan-1"].clone();
        original.name = "Christmas".into();
        original.parent = "/".into();
        let (updated, previous) = save_pco_plan(paths, "pco-plan-1", original).unwrap();
        assert_eq!(previous, Some(before));
        assert_eq!(updated.projects["pco-plan-1"].parent, "services");
        assert_eq!(updated.projects["pco-plan-1"].name, "Christmas");
        assert_eq!(canticle_store::load_projects(paths).unwrap(), updated);
    }

    /// Seed `PROWORSHIP_DEMO_LIB` for README screenshots.
    /// `PROWORSHIP_DEMO_LIB=/tmp/demo cargo test -p canticle-app seed_readme_demo_library -- --ignored --nocapture`
    #[test]
    #[ignore = "writes a demo library for screenshots"]
    fn seed_readme_demo_library() {
        let root = std::env::var("PROWORSHIP_DEMO_LIB")
            .expect("set PROWORSHIP_DEMO_LIB to the demo library folder");
        let root = std::path::PathBuf::from(root);
        let _ = std::fs::remove_dir_all(&root);
        let paths = DataPaths {
            config_dir: root.clone(),
            data_dir: root.clone(),
        };
        initialize(&paths).unwrap();

        let grace = "Amazing grace, how sweet the sound\nThat saved a wretch like me\n\nI once was lost, but now am found\nWas blind, but now I see\n\nThe Lord has promised good to me\nHis word my hope secures\n\nWhen we've been there ten thousand years\nBright shining as the sun";
        let holy = "Holy, holy, holy! Lord God Almighty\nEarly in the morning our song shall rise to Thee\n\nHoly, holy, holy! All the saints adore Thee\nCasting down their golden crowns around the glassy sea\n\nHoly, holy, holy! Though the darkness hide Thee\nThough the eye of sinful man Thy glory may not see";
        let vision = "Be Thou my vision, O Lord of my heart\nNaught be all else to me, save that Thou art\n\nBe Thou my wisdom, and Thou my true word\nI ever with Thee and Thou with me, Lord\n\nHigh King of heaven, my victory won\nMay I reach heaven's joys, O bright heaven's sun";

        let (grace_id, _) = create_show_with_lyrics(
            &paths,
            "Amazing Grace",
            grace,
            canticle_model::resplit::LyricSplit::WholeSection,
        )
        .unwrap();
        let (holy_id, _) = create_show_with_lyrics(
            &paths,
            "Holy Holy Holy",
            holy,
            canticle_model::resplit::LyricSplit::WholeSection,
        )
        .unwrap();
        let (vision_id, _) = create_show_with_lyrics(
            &paths,
            "Be Thou My Vision",
            vision,
            canticle_model::resplit::LyricSplit::WholeSection,
        )
        .unwrap();
        let (welcome_id, _) = create_show_with_lyrics(
            &paths,
            "01 - Welcome & Worship",
            "Welcome to worship\nWe're glad you're here",
            canticle_model::resplit::LyricSplit::WholeSection,
        )
        .unwrap();

        let plan = create_plan(&paths, "Sunday Morning Service").unwrap();
        add_plan_entry(&paths, &plan, NewPlanEntry::Placeholder("Countdown"), None).unwrap();
        add_show_to_plan(&paths, &plan, &welcome_id).unwrap();
        add_plan_entry(&paths, &plan, NewPlanEntry::Header("Worship"), None).unwrap();
        add_show_to_plan(&paths, &plan, &grace_id).unwrap();
        add_show_to_plan(&paths, &plan, &holy_id).unwrap();
        add_show_to_plan(&paths, &plan, &vision_id).unwrap();
        add_plan_entry(&paths, &plan, NewPlanEntry::Header("Scripture"), None).unwrap();
        add_plan_entry(
            &paths,
            &plan,
            NewPlanEntry::Placeholder("Scripture Reading"),
            None,
        )
        .unwrap();

        println!("seeded {} (plan {plan})", paths.config_dir.display());
    }
}

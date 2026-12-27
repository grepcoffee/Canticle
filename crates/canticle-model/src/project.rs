use crate::common::{Extra, Id, ShowType};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

// `extra` deliberately lives only on `ProjectShowRef`, not here: `ShowRef` is never
// deserialized/serialized standalone (only ever flattened into `ProjectShowRef`), and two
// sibling `#[serde(flatten)]` catch-all maps on nested structs is a real serde_json bug
// trigger - it serializes every field twice into one object, e.g.
// `{"id":"x","name":"y","id":"x","name":"y"}`. Caught via a real `projects.json` round
// trip (a `{id,type,name,notes}` show-ref entry) before this ever hit a real user's file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ShowRef {
    pub id: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "type")]
    pub show_type: Option<ShowType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectShowRef {
    #[serde(flatten)]
    pub show_ref: ShowRef,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub muted: Option<bool>,
    #[serde(rename = "loop", skip_serializing_if = "Option::is_none")]
    pub show_loop: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_item_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub played: Option<bool>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deleted: Option<bool>,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    pub created: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used: Option<i64>,
    pub parent: Id,
    pub shows: Vec<ProjectShowRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeline: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sections_collapsed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sections_locked: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// Plan-entry fields shared by manual plan building and Planning Center import.
/// `notes` is the real FreeShow project-entry key (see the sample section entry in the
/// tests below); `duration` (whole seconds) is an additive key real FreeShow ignores.
impl ProjectShowRef {
    pub fn is_header(&self) -> bool {
        matches!(
            self.show_ref.show_type,
            Some(ShowType::Section) | Some(ShowType::Divider)
        )
    }

    pub fn is_placeholder(&self) -> bool {
        self.show_ref.show_type == Some(ShowType::ShowPlaceholder)
    }

    /// Stable id for this plan row. Survives reorder; a removed row is gone.
    /// Distinct from `show_ref.id`, which is the library show and can repeat.
    pub fn plan_entry_id(&self) -> Option<&str> {
        self.extra
            .get("canticleEntryId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
    }

    pub fn set_plan_entry_id(&mut self, id: impl Into<String>) {
        self.extra
            .insert("canticleEntryId".into(), Value::String(id.into()));
    }

    pub fn notes(&self) -> Option<&str> {
        self.extra
            .get("notes")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
    }

    pub fn set_notes(&mut self, notes: Option<&str>) {
        match notes.map(str::trim).filter(|s| !s.is_empty()) {
            Some(n) => {
                self.extra
                    .insert("notes".into(), Value::String(n.to_string()));
            }
            None => {
                self.extra.remove("notes");
            }
        }
    }

    pub fn duration_secs(&self) -> Option<u32> {
        self.extra
            .get("duration")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
    }

    pub fn set_duration_secs(&mut self, secs: Option<u32>) {
        match secs {
            Some(v) => {
                self.extra.insert("duration".into(), Value::from(v));
            }
            None => {
                self.extra.remove("duration");
            }
        }
    }

    /// Planning Center's `service_position`: "pre" / "post" items (a countdown before
    /// the service starts) are listed but not counted in the service length.
    pub fn is_outside_service(&self) -> bool {
        self.service_position().is_some()
    }

    /// "pre" or "post" when the item sits outside the service.
    pub fn service_position(&self) -> Option<&str> {
        self.extra
            .get("servicePosition")
            .and_then(Value::as_str)
            .filter(|p| matches!(*p, "pre" | "post"))
    }

    pub fn set_service_position(&mut self, position: Option<&str>) {
        match position.filter(|p| matches!(*p, "pre" | "post")) {
            Some(p) => {
                self.extra
                    .insert("servicePosition".into(), Value::String(p.into()));
            }
            None => {
                self.extra.remove("servicePosition");
            }
        }
    }

    /// ProPresenter's "Hide Item": kept in the plan but skipped when presenting and not
    /// counted in the service length. Additive key (`hidden`), ignored by real FreeShow.
    pub fn is_hidden(&self) -> bool {
        !self.is_header()
            && self
                .extra
                .get("hidden")
                .and_then(Value::as_bool)
                .unwrap_or(false)
    }

    pub fn set_hidden(&mut self, hidden: bool) {
        if hidden && !self.is_header() {
            self.extra.insert("hidden".into(), Value::Bool(true));
        } else {
            self.extra.remove("hidden");
        }
    }

    /// The Planning Center arrangement named for this item ("Bethel Arrangement"), kept
    /// so a show layout with the same name is picked automatically.
    pub fn pco_arrangement(&self) -> Option<&str> {
        self.extra
            .get("pcoArrangement")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
    }

    pub fn set_pco_arrangement(&mut self, name: Option<&str>) {
        match name.map(str::trim).filter(|s| !s.is_empty()) {
            Some(n) => {
                self.extra
                    .insert("pcoArrangement".into(), Value::String(n.to_string()));
            }
            None => {
                self.extra.remove("pcoArrangement");
            }
        }
    }

    /// Layout (ProPresenter "arrangement") of `show` to present for this entry: the one
    /// chosen on the entry (FreeShow's own `layout` key), else a layout named like the
    /// Planning Center arrangement, else `None` (the show's active layout).
    pub fn layout_in<'a>(&self, show: &'a crate::Show) -> Option<&'a str> {
        if let Some((id, _)) = self
            .layout
            .as_ref()
            .and_then(|id| show.layouts.get_key_value(id))
        {
            return Some(id.as_str());
        }
        let wanted = self.pco_arrangement()?.trim().to_lowercase();
        show.layouts
            .iter()
            .find(|(_, layout)| layout.name.trim().to_lowercase() == wanted)
            .map(|(id, _)| id.as_str())
    }

    /// A header (section divider) entry.
    pub fn header(id: impl Into<Id>, name: &str) -> Self {
        Self::entry(id.into(), name, ShowType::Section)
    }

    /// A named stand-in for content not linked to a library show yet (ProPresenter's
    /// "placeholder" item); it can be linked to a real show later.
    pub fn placeholder(id: impl Into<Id>, name: &str) -> Self {
        Self::entry(id.into(), name, ShowType::ShowPlaceholder)
    }

    pub fn show(show_id: impl Into<Id>, name: &str) -> Self {
        Self::entry(show_id.into(), name, ShowType::Show)
    }

    fn entry(id: Id, name: &str, show_type: ShowType) -> Self {
        Self {
            show_ref: ShowRef {
                id,
                index: None,
                name: Some(name.trim().to_string()),
                show_type: Some(show_type),
                data: None,
            },
            layout: None,
            muted: None,
            show_loop: None,
            color: None,
            icon: None,
            provider_item_id: None,
            provider_hash: None,
            played: None,
            extra: Default::default(),
        }
    }
}

impl Project {
    /// Monotonic plan version. Phone edits send the version they last saw; a mismatch
    /// means the booth (or another editor) already changed the plan.
    pub fn plan_version(&self) -> u64 {
        self.extra
            .get("canticlePlanVersion")
            .and_then(Value::as_u64)
            .unwrap_or(0)
    }

    pub fn bump_plan_version(&mut self) {
        let next = self.plan_version().saturating_add(1);
        self.set_plan_version(next);
    }

    pub fn set_plan_version(&mut self, version: u64) {
        self.extra
            .insert("canticlePlanVersion".into(), Value::from(version));
    }

    /// Raise the version above both the live plan and this snapshot, so undo,
    /// redo and restore never reuse an earlier number.
    pub fn raise_plan_version_above(&mut self, live: u64) {
        let next = self.plan_version().max(live).saturating_add(1);
        self.set_plan_version(next);
    }
}

/// `m:ss` with unbounded minutes ("97:45"), matching Planning Center's "Length" column.
pub fn format_duration(secs: u32) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// Parses `m:ss`, `h:mm:ss`, or a bare number of minutes. Empty input means "no length".
pub fn parse_duration(input: &str) -> Option<Option<u32>> {
    let input = input.trim();
    if input.is_empty() {
        return Some(None);
    }
    let parts: Vec<&str> = input.split(':').collect();
    let nums: Option<Vec<u32>> = parts.iter().map(|p| p.trim().parse::<u32>().ok()).collect();
    let nums = nums?;
    let secs = match nums.as_slice() {
        [m] => m.checked_mul(60)?,
        [m, s] if *s < 60 => m.checked_mul(60)?.checked_add(*s)?,
        [h, m, s] if *m < 60 && *s < 60 => h.checked_mul(3600)?.checked_add(m * 60 + s)?,
        _ => return None,
    };
    Some(Some(secs))
}

/// Total length of each header's items (entries before the first header have no
/// header) and of the service, excluding pre/post-service items as Planning Center does.
pub fn plan_timing(entries: &[ProjectShowRef]) -> (HashMap<usize, u32>, u32) {
    let mut per_header = HashMap::new();
    let mut current: Option<usize> = None;
    let mut total = 0u32;
    for (i, entry) in entries.iter().enumerate() {
        if entry.is_header() {
            current = Some(i);
            per_header.insert(i, 0);
            continue;
        }
        if entry.is_hidden() {
            continue;
        }
        let d = entry.duration_secs().unwrap_or(0);
        if !entry.is_outside_service() {
            total = total.saturating_add(d);
        }
        if let Some(h) = current {
            *per_header.get_mut(&h).unwrap() += d;
        }
    }
    (per_header, total)
}

/// Where the service stands for stage/remote text (ProPresenter's Current/Next Header
/// and Current/Next Item links), relative to the live entry.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PlanContext {
    pub plan: String,
    pub current_header: Option<String>,
    pub current_item: Option<String>,
    pub next_header: Option<String>,
    pub next_item: Option<String>,
}

/// Plan context for the live entry `live` (`None` = nothing live yet: "next" is the
/// first item). Hidden entries are skipped; headers are never "items".
pub fn plan_context(plan: &Project, live: Option<usize>) -> PlanContext {
    let entries = &plan.shows;
    let name = |i: usize| {
        entries[i]
            .show_ref
            .name
            .clone()
            .filter(|n| !n.trim().is_empty())
    };
    let is_item = |i: &usize| !entries[*i].is_header() && !entries[*i].is_hidden();
    let live = live.filter(|i| *i < entries.len());
    let after = live.map_or(0, |i| i + 1);
    PlanContext {
        plan: plan.name.clone(),
        current_header: live.and_then(|i| owning_header(entries, i)).and_then(name),
        current_item: live.filter(is_item).and_then(name),
        next_header: (after..entries.len())
            .find(|i| entries[*i].is_header())
            .and_then(name),
        next_item: (after..entries.len()).find(is_item).and_then(name),
    }
}

/// A header owns every entry after it up to the next header (the plan is stored flat,
/// as in FreeShow and Planning Center). Returns the header's section as `start..end`,
/// header included, or `None` when `header` is not a header.
pub fn section_range(entries: &[ProjectShowRef], header: usize) -> Option<std::ops::Range<usize>> {
    if !entries.get(header)?.is_header() {
        return None;
    }
    let end = entries[header + 1..]
        .iter()
        .position(ProjectShowRef::is_header)
        .map_or(entries.len(), |p| header + 1 + p);
    Some(header..end)
}

/// Items a header's section will present: hidden items are left out, as in the
/// service length.
pub fn section_item_count(entries: &[ProjectShowRef], header: usize) -> usize {
    section_range(entries, header).map_or(0, |r| {
        entries[r.start + 1..r.end]
            .iter()
            .filter(|e| !e.is_hidden())
            .count()
    })
}

/// Index of the header an entry belongs to (`None` before the first header).
pub fn owning_header(entries: &[ProjectShowRef], index: usize) -> Option<usize> {
    (0..=index.min(entries.len().checked_sub(1)?))
        .rev()
        .find(|i| entries[*i].is_header())
}

/// Swap a whole section (header + its items) with the neighbouring section. Moving up
/// needs a previous header (items before the first header stay at the top); moving
/// down needs a following section. Returns the header's new index.
pub fn move_section(entries: &mut Vec<ProjectShowRef>, header: usize, up: bool) -> Option<usize> {
    let this = section_range(entries, header)?;
    if up {
        let prev = owning_header(entries, header.checked_sub(1)?)?;
        let block: Vec<_> = entries.drain(this).collect();
        entries.splice(prev..prev, block);
        Some(prev)
    } else {
        let next = section_range(entries, this.end)?;
        let next_len = next.len();
        let block: Vec<_> = entries.drain(this.clone()).collect();
        let at = this.start + next_len;
        entries.splice(at..at, block);
        Some(at)
    }
}

/// Remove a header; its items either stay (joining the previous section) or go with it.
pub fn remove_section(
    entries: &mut Vec<ProjectShowRef>,
    header: usize,
    keep_items: bool,
) -> Option<()> {
    let range = section_range(entries, header)?;
    if keep_items {
        entries.remove(header);
    } else {
        entries.drain(range);
    }
    Some(())
}

#[cfg(test)]
mod plan_entry_tests {
    use super::*;

    #[test]
    fn durations_format_and_parse_like_planning_center() {
        assert_eq!(format_duration(380), "6:20");
        assert_eq!(format_duration(5865), "97:45");
        assert_eq!(parse_duration("6:20"), Some(Some(380)));
        assert_eq!(parse_duration("5"), Some(Some(300)));
        assert_eq!(parse_duration("1:37:45"), Some(Some(5865)));
        assert_eq!(parse_duration(""), Some(None));
        assert_eq!(parse_duration("5:75"), None);
        assert_eq!(parse_duration("abc"), None);
    }

    #[test]
    fn notes_duration_and_timing_round_trip_through_json() {
        let mut countdown = ProjectShowRef::placeholder("a", "Countdown");
        countdown.set_notes(Some("Countdown Video"));
        countdown.set_duration_secs(Some(300));
        countdown.set_service_position(Some("pre"));
        let header = ProjectShowRef::header("b", "Call to Worship");
        let mut welcome = ProjectShowRef::placeholder("c", "Welcome");
        welcome.set_duration_secs(Some(60));
        let mut prayer = ProjectShowRef::placeholder("d", "Prayer");
        prayer.set_duration_secs(Some(60));
        let entries = vec![countdown, header, welcome, prayer];
        let json = serde_json::to_value(&entries).unwrap();
        assert_eq!(json[0]["notes"], "Countdown Video");
        assert_eq!(json[0]["duration"], 300);
        assert_eq!(json[1]["type"], "section");
        assert_eq!(json[0]["type"], "show_placeholder");
        let back: Vec<ProjectShowRef> = serde_json::from_value(json).unwrap();
        assert_eq!(back, entries);
        let (per_header, total) = plan_timing(&back);
        assert_eq!(per_header[&1], 120);
        assert_eq!(
            total, 120,
            "pre-service countdown is not part of the service length"
        );
        let mut cleared = back[0].clone();
        cleared.set_notes(Some("  "));
        cleared.set_duration_secs(None);
        assert!(cleared.notes().is_none() && cleared.duration_secs().is_none());
    }
}

pub type Projects = HashMap<Id, Project>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deleted: Option<bool>,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified: Option<i64>,
    pub parent: Id,
    #[serde(flatten)]
    pub extra: Extra,
}

pub type Folders = HashMap<Id, Folder>;

/// The real `projects.json`'s actual top-level shape, confirmed against a real sample on
/// this machine - not a flat `{ id: Project }` map (that's the `projects` field), but a
/// wrapper also holding `folders` and `projectTemplates`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectsFile {
    #[serde(default)]
    pub projects: Projects,
    #[serde(default)]
    pub folders: Folders,
    #[serde(default)]
    pub project_templates: HashMap<Id, Project>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[cfg(test)]
mod projects_file_tests {
    use super::*;

    #[test]
    fn parses_a_real_projects_json_shape() {
        let raw = serde_json::json!({
            "projects": {
                "default": {
                    "name": "Example",
                    "created": 1640995200000i64,
                    "parent": "default",
                    "shows": [
                        { "id": "default" },
                        { "id": "section", "type": "section", "name": "Example", "notes": "Write notes here" }
                    ]
                }
            },
            "folders": { "default": { "name": "Meetings", "parent": "/" } },
            "projectTemplates": {}
        });

        let file: ProjectsFile = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(file.projects.get("default").unwrap().name, "Example");
        assert_eq!(file.folders.get("default").unwrap().name, "Meetings");
        assert_eq!(serde_json::to_value(&file).unwrap(), raw);
    }

    fn names(entries: &[ProjectShowRef]) -> Vec<String> {
        entries
            .iter()
            .map(|e| e.show_ref.name.clone().unwrap())
            .collect()
    }

    fn sample() -> Vec<ProjectShowRef> {
        vec![
            ProjectShowRef::placeholder("0", "Countdown"),
            ProjectShowRef::header("1", "Worship"),
            ProjectShowRef::placeholder("2", "Amazing Grace"),
            ProjectShowRef::placeholder("3", "Blessed Be Your Name"),
            ProjectShowRef::header("4", "Sermon"),
            ProjectShowRef::placeholder("5", "Message"),
            ProjectShowRef::header("6", "Dismissal"),
        ]
    }

    #[test]
    fn headers_own_the_items_that_follow_them() {
        let e = sample();
        assert_eq!(section_range(&e, 1), Some(1..4));
        assert_eq!(section_range(&e, 6), Some(6..7));
        assert_eq!(section_range(&e, 2), None);
        assert_eq!(owning_header(&e, 3), Some(1));
        assert_eq!(owning_header(&e, 0), None);
        assert_eq!(owning_header(&e, 5), Some(4));
    }

    #[test]
    fn hidden_items_and_plan_context_for_stage_text() {
        let mut entries = sample();
        entries[2].set_duration_secs(Some(60));
        entries[3].set_duration_secs(Some(120));
        entries[3].set_hidden(true);
        assert!(entries[3].is_hidden());
        let (per_header, total) = plan_timing(&entries);
        assert_eq!(
            (per_header[&1], total),
            (60, 60),
            "hidden items do not count"
        );
        assert_eq!(section_item_count(&entries, 1), 1);
        assert_eq!(section_item_count(&entries, 0), 0, "not a header");
        let mut header = entries[1].clone();
        header.set_hidden(true);
        assert!(!header.is_hidden(), "headers cannot be hidden");

        let plan = Project {
            id: None,
            deleted: None,
            name: "Sunday".into(),
            notes: None,
            created: 0,
            modified: None,
            used: None,
            parent: "/".into(),
            shows: entries,
            timeline: None,
            archived: None,
            sections_collapsed: None,
            sections_locked: None,
            source_path: None,
            origin: None,
            extra: Default::default(),
        };
        let ctx = plan_context(&plan, Some(2));
        assert_eq!(ctx.plan, "Sunday");
        assert_eq!(ctx.current_header.as_deref(), Some("Worship"));
        assert_eq!(ctx.current_item.as_deref(), Some("Amazing Grace"));
        assert_eq!(
            ctx.next_item.as_deref(),
            Some("Message"),
            "skips the hidden item and the header"
        );
        assert_eq!(ctx.next_header.as_deref(), Some("Sermon"));
        let start = plan_context(&plan, None);
        assert_eq!(
            (start.current_item, start.next_item.as_deref()),
            (None, Some("Countdown"))
        );
    }

    #[test]
    fn sections_move_and_remove_as_a_unit() {
        let mut e = sample();
        assert_eq!(move_section(&mut e, 1, false), Some(3));
        assert_eq!(
            names(&e),
            [
                "Countdown",
                "Sermon",
                "Message",
                "Worship",
                "Amazing Grace",
                "Blessed Be Your Name",
                "Dismissal"
            ]
        );
        assert_eq!(move_section(&mut e, 3, true), Some(1));
        assert_eq!(names(&e), names(&sample()));
        assert_eq!(
            move_section(&mut e, 1, true),
            None,
            "items before the first header stay on top"
        );
        assert_eq!(move_section(&mut e, 6, false), None);
        assert_eq!(
            move_section(&mut e, 2, false),
            None,
            "only headers move as sections"
        );

        let mut keep = sample();
        remove_section(&mut keep, 4, true).unwrap();
        assert_eq!(
            names(&keep),
            [
                "Countdown",
                "Worship",
                "Amazing Grace",
                "Blessed Be Your Name",
                "Message",
                "Dismissal"
            ]
        );
        let mut drop = sample();
        remove_section(&mut drop, 1, false).unwrap();
        assert_eq!(
            names(&drop),
            ["Countdown", "Sermon", "Message", "Dismissal"]
        );
    }
}

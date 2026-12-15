use std::{
    fmt::Write as _,
    io::Write as _,
    time::{SystemTime, UNIX_EPOCH},
};

use canticle_model::{format_duration, plan_timing, Project, ProjectShowRef};
use eframe::egui;

use super::{ms_to_ymd, plan_panel, sidebar_rows::source_row_response, CanticleApp, LibraryTab};

type Date = (i64, i64, i64);

fn valid_date(year: i64, month: i64, day: i64) -> Option<Date> {
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => return None,
    };
    ((1900..=9999).contains(&year) && (1..=days).contains(&day)).then_some((year, month, day))
}

fn numeric_date(word: &str) -> Option<Date> {
    let parts: Vec<_> = word.split(['-', '/', '.']).collect();
    let [first, second, third] = parts.as_slice() else {
        return None;
    };
    if first.len() == 4 {
        valid_date(
            first.parse().ok()?,
            second.parse().ok()?,
            third.parse().ok()?,
        )
    } else {
        valid_date(
            third.parse().ok()?,
            first.parse().ok()?,
            second.parse().ok()?,
        )
    }
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn named_month(word: &str) -> Option<i64> {
    MONTHS
        .iter()
        .position(|name| word.eq_ignore_ascii_case(name) || word.eq_ignore_ascii_case(&name[..3]))
        .map(|index| index as i64 + 1)
}

fn date_in_text(value: &str) -> Option<Date> {
    if let Some(date) = value
        .split(|c: char| !(c.is_ascii_digit() || matches!(c, '-' | '/' | '.')))
        .find_map(|word| numeric_date(word.trim_matches(['-', '.'])))
    {
        return Some(date);
    }
    let words: Vec<_> = value
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    for words in words.windows(3) {
        let year = words[2].parse().unwrap_or_default();
        let month_first =
            named_month(words[0]).and_then(|month| valid_date(year, month, words[1].parse().ok()?));
        let day_first =
            named_month(words[1]).and_then(|month| valid_date(year, month, words[0].parse().ok()?));
        if let Some(date) = month_first.or(day_first) {
            return Some(date);
        }
    }
    None
}

fn local_date(timestamp_ms: i64) -> Date {
    #[cfg(unix)]
    {
        let timestamp = timestamp_ms.div_euclid(1000) as libc::time_t;
        // SAFETY: localtime_r writes to the caller-owned tm.
        let mut local: libc::tm = unsafe { std::mem::zeroed() };
        if unsafe { !libc::localtime_r(&timestamp, &mut local).is_null() } {
            return (
                i64::from(local.tm_year) + 1900,
                i64::from(local.tm_mon) + 1,
                i64::from(local.tm_mday),
            );
        }
    }
    ms_to_ymd(timestamp_ms)
}

fn service_date(project: &Project) -> Option<Date> {
    let pco = project.extra.get("pcoPlan");
    project
        .extra
        .get("sort_date")
        .or_else(|| project.extra.get("sortDate"))
        .or_else(|| pco.and_then(|plan| plan.get("sort_date")))
        .and_then(serde_json::Value::as_str)
        .and_then(date_in_text)
        .or_else(|| {
            pco.and_then(|plan| plan.get("dates"))
                .and_then(serde_json::Value::as_str)
                .and_then(date_in_text)
        })
        .or_else(|| date_in_text(&project.name))
        .or_else(|| (project.created > 0).then(|| local_date(project.created)))
}

type PlanRow<'a> = (&'a str, &'a Project, Option<Date>);

fn grouped_plans<'a>(
    projects: impl Iterator<Item = (&'a String, &'a Project)>,
    today: Date,
) -> (Vec<PlanRow<'a>>, Vec<PlanRow<'a>>) {
    let (mut upcoming, mut past): (Vec<_>, Vec<_>) = projects
        .filter(|(_, plan)| plan.deleted != Some(true))
        .map(|(id, plan)| (id.as_str(), plan, service_date(plan)))
        .partition(|(_, _, date)| date.is_none_or(|date| date >= today));
    upcoming.sort_by_key(|(id, plan, date)| (date.is_none(), *date, plan.name.as_str(), *id));
    past.sort_by_key(|(id, plan, date)| (std::cmp::Reverse(*date), plan.name.as_str(), *id));
    (upcoming, past)
}

impl CanticleApp {
    pub(super) fn show_plan_groups(
        &mut self,
        ui: &mut egui::Ui,
    ) -> Option<(String, plan_panel::PlanAction)> {
        let projects = self.projects.as_ref()?.clone();
        let mut action = None;
        let plan_editing = self.shows(super::app_mode::Panel::PlanEditing);
        let mut delete_collection: Option<(String, String)> = None;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let (upcoming, past) =
            grouped_plans(projects.projects.iter(), local_date(now.as_millis() as i64));
        for (label, plans, open) in [("Upcoming", upcoming, true), ("Past", past, false)] {
            egui::CollapsingHeader::new(label)
                .default_open(open)
                .show(ui, |ui| {
                    if plans.is_empty() {
                        ui.weak("No services");
                    }
                    for (id, plan, _) in plans {
                        let selected = self.library_tab == LibraryTab::Plans
                            && self.selected_plan.as_deref() == Some(id);
                        let label = if plan.origin.as_deref() == Some("pco") {
                            format!("{}  ⟳", plan.name)
                        } else {
                            plan.name.clone()
                        };
                        let row = ui.scope(|ui| {
                            let response = source_row_response(
                                ui,
                                selected,
                                egui::include_image!("../assets/icons/fs_calendar.svg"),
                                &label,
                                None,
                            );
                            if plan_editing {
                                let plan_id = id.to_owned();
                                let plan_name = plan.name.clone();
                                response.context_menu(|ui| {
                                    if ui.button("Delete collection…").clicked() {
                                        delete_collection = Some((plan_id, plan_name));
                                        ui.close();
                                    }
                                });
                            }
                            response
                        });
                        if row.inner.clicked() {
                            self.library_tab = LibraryTab::Plans;
                            if !selected {
                                self.selected_plan_entry = None;
                            }
                            self.selected_plan = Some(id.to_owned());
                        }
                        // Presenter cannot add shows to a plan, so it offers no drop.
                        if plan_editing
                            && row
                                .response
                                .dnd_hover_payload::<plan_panel::ShowDrag>()
                                .is_some()
                        {
                            plan_panel::paint_show_drop_target(
                                ui.painter(),
                                row.response.rect.shrink2(egui::vec2(3.0, 1.0)),
                            );
                        }
                        if let Some(show) = row
                            .response
                            .dnd_release_payload::<plan_panel::ShowDrag>()
                            .filter(|_| plan_editing)
                        {
                            action = Some((
                                id.to_owned(),
                                plan_panel::PlanAction::InsertShow {
                                    show: show.0,
                                    at: None,
                                },
                            ));
                        }
                    }
                });
        }
        if let Some((id, name)) = delete_collection {
            self.request_delete_collection(&id, &name);
        }
        action
    }

    pub(super) fn print_service(&mut self, plan_id: &str) -> anyhow::Result<()> {
        let Some(plan) = self
            .projects
            .as_ref()
            .and_then(|projects| projects.projects.get(plan_id))
            .cloned()
        else {
            anyhow::bail!("Service is no longer in the plans list");
        };
        let html = service_html(&plan, |entry| {
            self.listing_index_for_show_id(&entry.show_ref.id)
                .and_then(|index| self.plan_show(index))
                .and_then(|show| show.meta.key)
        });
        let path = std::env::temp_dir().join(format!("canticle-service-{}.html", super::uid()));
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path)?;
        file.write_all(html.as_bytes())?;
        drop(file);

        #[cfg(target_os = "macos")]
        let status = std::process::Command::new("open").arg(&path).status()?;
        #[cfg(target_os = "windows")]
        let status = std::process::Command::new("explorer").arg(&path).status()?;
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let status = std::process::Command::new("xdg-open").arg(&path).status()?;
        anyhow::ensure!(status.success(), "Could not open {}", path.display());
        Ok(())
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn service_html(
    plan: &Project,
    mut song_key: impl FnMut(&ProjectShowRef) -> Option<String>,
) -> String {
    let name = escape(&plan.name);
    let (_, total) = plan_timing(&plan.shows);
    let date = service_date(plan).map_or_else(
        || "Date unspecified".to_owned(),
        |(y, m, d)| format!("{} {d}, {y}", MONTHS[(m - 1) as usize]),
    );
    let mut html = format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>{name}</title><style>
@page {{ margin: 16mm; }}
body {{ font: 11pt system-ui, sans-serif; color: #192333; max-width: 54rem; margin: 2rem auto; padding: 0 1rem; }}
h1 {{ margin-bottom: .25rem; }} p {{ white-space: pre-wrap; }}
table {{ width: 100%; border-collapse: collapse; table-layout: fixed; }}
th, td {{ text-align: left; vertical-align: top; padding: .45rem .3rem; overflow-wrap: anywhere; }}
thead {{ display: table-header-group; }} thead th, td {{ border-bottom: 1px solid #cbd1d9; }}
tr {{ break-inside: avoid; }} .section {{ border-top: 2px solid #748298; }} .notes {{ white-space: pre-wrap; }}
@media print {{ body {{ margin: 0; padding: 0; }} }}
</style></head><body><h1>{name}</h1><p>{date} · {} service length</p>"#,
        format_duration(total)
    );
    if let Some(notes) = &plan.notes {
        let _ = write!(html, "<p>{}</p>", escape(notes));
    }
    html.push_str(r#"<table><colgroup><col style="width:12%"><col style="width:12%"><col style="width:33%"><col style="width:9%"><col></colgroup>
<thead><tr><th>Elapsed</th><th>Length</th><th>Item</th><th>Key</th><th>Notes</th></tr></thead><tbody>"#);

    let mut elapsed = Some(0u32);
    for entry in plan.shows.iter().filter(|entry| !entry.is_hidden()) {
        let title = escape(entry.show_ref.name.as_deref().unwrap_or(&entry.show_ref.id));
        if entry.is_header() {
            let _ = write!(
                html,
                r#"<tr><th class="section" colspan="5">{title}</th></tr>"#
            );
            continue;
        }
        let notes = entry.notes().unwrap_or_default();
        let pco_key = entry
            .extra
            .get("key")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let legacy_key = || {
            let subtitle = notes.split(" - ").next()?;
            subtitle
                .strip_prefix("Key of ")
                .or_else(|| {
                    subtitle
                        .strip_prefix(entry.pco_arrangement()?)?
                        .strip_prefix(" in ")
                })
                .map(str::to_owned)
        };
        let key = pco_key
            .or_else(|| song_key(entry).filter(|key| !key.trim().is_empty()))
            .or_else(legacy_key)
            .unwrap_or_default();
        let length = entry.duration_secs();
        let duration = length.map(format_duration).unwrap_or_default();
        let start = match entry.service_position() {
            Some("pre") => "Pre-service".to_owned(),
            Some("post") => "Post-service".to_owned(),
            _ => elapsed.map(format_duration).unwrap_or_default(),
        };
        let _ = write!(
            html,
            r#"<tr><td>{start}</td><td>{duration}</td><td>{title}</td><td>{}</td><td class="notes">{}</td></tr>"#,
            escape(key.trim()),
            escape(notes)
        );
        if !entry.is_outside_service() {
            elapsed = elapsed
                .zip(length)
                .map(|(sum, seconds)| sum.saturating_add(seconds));
        }
    }
    html.push_str("</tbody></table></body></html>");
    html
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(name: &str, created: i64) -> Project {
        serde_json::from_value(
            serde_json::json!({ "name": name, "created": created, "parent": "/", "shows": [] }),
        )
        .unwrap()
    }

    #[test]
    fn groups_today_and_later_under_upcoming_and_prefers_provider_date() {
        let mut imported = plan("A 2026-12-23 service", 0);
        imported.extra.insert(
            "pcoPlan".into(),
            serde_json::json!({"sort_date": "2026-12-05T10:30:00Z"}),
        );
        let plans = [
            ("a".into(), plan("December 9, 2026 - Evening", 0)),
            ("b".into(), plan("2026-12-07 Morning", 0)),
            ("c".into(), plan("12/06/2026 Morning", 0)),
            ("d".into(), imported),
            ("e".into(), plan("Undated", 86_400_000)),
            ("f".into(), plan("Undated draft", 0)),
        ];
        let (upcoming, past) =
            grouped_plans(plans.iter().map(|(id, plan)| (id, plan)), (2026, 12, 7));
        assert_eq!(
            upcoming.iter().map(|row| row.0).collect::<Vec<_>>(),
            ["b", "a", "f"]
        );
        assert_eq!(
            past.iter().map(|row| row.0).collect::<Vec<_>>(),
            ["c", "d", "e"]
        );
        assert_eq!(date_in_text("2026-02-29"), None);
    }

    #[test]
    fn print_escapes_content_and_includes_keys_notes_and_lengths() {
        let mut plan = plan("2026-12-10 <Service>", 0);
        plan.shows
            .push(ProjectShowRef::header("heading", "Worship"));
        let mut first = ProjectShowRef::show("song", "Amazing Grace");
        first.set_notes(Some("Band & vocals\nStart quietly"));
        first.set_duration_secs(Some(90));
        plan.shows.push(first);
        plan.shows
            .push(ProjectShowRef::placeholder("second", "Welcome"));
        let html = service_html(&plan, |entry| {
            (entry.show_ref.id == "song").then(|| "D♭".to_owned())
        });
        for text in [
            "December 10, 2026",
            "&lt;Service&gt;",
            "Band &amp; vocals\nStart quietly",
            "D♭",
            "<td>1:30</td>",
            "Welcome",
        ] {
            assert!(html.contains(text), "missing {text}");
        }
    }
}

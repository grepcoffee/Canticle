//! Planning Center plans in the sidebar, like ProPresenter: under PLAYLIST, each
//! service type lists its upcoming plans once you're signed in. Sign-in and account
//! options live in Settings › Planning Center; the toolbar button refreshes this list.
//! One click imports a plan (or opens it if already imported); imported plans are
//! checked for changes every five minutes (FreeShow `pcoPlanSync`) and show an Update
//! badge.

use super::{theme, CanticleApp, LibraryTab, PcoPlanStatus, PcoStatus};
use eframe::egui;
use std::time::{Duration, Instant};

/// FreeShow checks tracked plans every five minutes.
const UPDATE_INTERVAL: Duration = Duration::from_secs(5 * 60);

const PCO_FILE: &str = "proworship-pco.json";

/// Planning Center options (Settings → Integrations → Planning Center).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PcoSettings {
    /// Imported plans are checked for changes every five minutes.
    pub auto_check_updates: bool,
    /// Songs missing from the library are split into slides of this many lines
    /// (FreeShow's "split lines"); 0 keeps a whole section on one slide.
    pub lines_per_slide: usize,
    /// Download lyrics Planning Center doesn't have (FreeShow's lyric search).
    pub download_lyrics: bool,
}

impl Default for PcoSettings {
    fn default() -> Self {
        PcoSettings {
            auto_check_updates: true,
            lines_per_slide: canticle_cloud::pco_songs::LINES_PER_SLIDE,
            download_lyrics: true,
        }
    }
}

/// Sidebar state for the Planning Center section.
#[derive(Default)]
pub struct PcoSidebar {
    pub settings: PcoSettings,
    saved: PcoSettings,
    persist: bool,
    /// Upcoming plans per service type id.
    pub plans: std::collections::HashMap<String, Vec<canticle_cloud::pco::Plan>>,
    /// Service types the user collapsed (all start open).
    pub collapsed: std::collections::HashSet<String>,
    pub loading: std::collections::HashSet<String>,
    pub last_update_check: Option<Instant>,
    pub section_collapsed: bool,
}

impl PcoSidebar {
    pub fn load(config_dir: &std::path::Path) -> Self {
        let (settings, warning) =
            canticle_store::load_with_backup::<PcoSettings>(&config_dir.join(PCO_FILE));
        if let Some(warning) = warning {
            eprintln!("{warning}");
        }
        let settings = settings.unwrap_or_default();
        PcoSidebar {
            saved: settings.clone(),
            settings,
            persist: true,
            ..Default::default()
        }
    }

    pub fn reload_persisted(&mut self, config_dir: &std::path::Path) {
        let persist = self.persist;
        let loaded = Self::load(config_dir);
        self.settings = loaded.settings;
        self.saved = loaded.saved;
        self.persist = persist;
    }

    pub fn save_if_changed(&mut self, config_dir: Option<&std::path::Path>) {
        if !self.persist || self.settings == self.saved {
            return;
        }
        if let Some(dir) = config_dir {
            if canticle_store::save_prefs(&dir.join(PCO_FILE), &self.settings).is_err() {
                return;
            }
        }
        self.saved = self.settings.clone();
    }
}

/// "2026-12-14T09:00:00Z" -> "Dec 14".
pub(super) fn short_date(sort_date: Option<&str>) -> String {
    let Some(date) = sort_date else {
        return String::new();
    };
    let mut parts = date.get(..10).unwrap_or(date).split('-');
    let (Some(_), Some(m), Some(d)) = (parts.next(), parts.next(), parts.next()) else {
        return String::new();
    };
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    match (m.parse::<usize>(), d.parse::<u32>()) {
        (Ok(m), Ok(d)) if (1..=12).contains(&m) => format!("{} {d}", MONTHS[m - 1]),
        _ => String::new(),
    }
}

fn plan_label(plan: &canticle_cloud::pco::Plan) -> String {
    let title = plan.title.trim();
    let title = if title.is_empty() {
        plan.series_title.as_deref().unwrap_or("Untitled plan")
    } else {
        title
    };
    title.to_string()
}

impl CanticleApp {
    pub(super) fn pco_project_id(plan_id: &str) -> String {
        format!("pco-plan-{plan_id}")
    }

    /// Load recent and upcoming plans for every service type (called when the types arrive).
    pub(super) fn fetch_all_pco_plans(&mut self) {
        let ids: Vec<String> = self
            .pco_service_types
            .iter()
            .map(|s| s.id.clone())
            .collect();
        for id in ids {
            self.fetch_pco_plans(&id);
        }
    }

    /// Per frame: check imported plans for changes every five minutes.
    pub(super) fn pco_sidebar_tick(&mut self) {
        if self.pco_status != PcoStatus::LoggedIn || !self.pco_sidebar.settings.auto_check_updates {
            return;
        }
        if self
            .pco_sidebar
            .last_update_check
            .is_some_and(|t| t.elapsed() < UPDATE_INTERVAL)
        {
            return;
        }
        if self.pco_service_types.is_empty() {
            return;
        }
        self.pco_sidebar.last_update_check = Some(Instant::now());
        let imported: Vec<String> = self
            .projects
            .as_ref()
            .map(|p| {
                p.projects
                    .iter()
                    .filter(|(_, project)| project.origin.as_deref() == Some("pco"))
                    .map(|(id, _)| id.clone())
                    .collect()
            })
            .unwrap_or_default();
        for id in imported {
            if self.pco_updates.get(&id) != Some(&PcoPlanStatus::Checking) {
                self.check_pco_update(&id);
            }
        }
    }

    /// Open an imported plan, or import it first.
    fn open_or_import_pco_plan(&mut self, service_type_id: &str, plan: &canticle_cloud::pco::Plan) {
        let project_id = Self::pco_project_id(&plan.id);
        let imported = self
            .projects
            .as_ref()
            .is_some_and(|p| p.projects.contains_key(&project_id));
        if imported {
            if self.selected_plan.as_deref() != Some(project_id.as_str()) {
                self.selected_plan_entry = None;
            }
            self.selected_plan = Some(project_id);
            self.library_tab = LibraryTab::Plans;
            self.show_pco = false;
        } else if self.library_editing_allowed() {
            self.import_pco_plan(plan.clone(), service_type_id.to_string());
            self.show_pco = false;
        } else {
            self.refuse_library_change("import a Planning Center plan");
        }
    }

    /// Focus the sidebar plan list and refresh upcoming plans (toolbar Planning Center).
    pub(super) fn open_pco_plans(&mut self) {
        self.library_hidden = false;
        self.show_settings = false;
        self.show_remote = false;
        self.show_pco = false;
        self.pco_sidebar.section_collapsed = false;
        if self.pco_service_types.is_empty() {
            self.fetch_pco_service_types();
        } else {
            self.fetch_all_pco_plans();
        }
        self.pco_sidebar.last_update_check = None;
    }

    /// The PLANNING CENTER section of the sidebar: upcoming plans only. Sign-in lives in
    /// Settings › Planning Center, so nothing is shown here until you're logged in.
    pub(super) fn pco_sidebar(&mut self, ui: &mut egui::Ui) {
        if self.pco_status != PcoStatus::LoggedIn {
            return;
        }
        ui.add_space(6.0);
        let (bar, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), egui::Sense::hover());
        let header = ui.interact(
            egui::Rect::from_min_max(bar.min, egui::pos2(bar.right() - 30.0, bar.bottom())),
            ui.scope_id().with("pco_section"),
            egui::Sense::click(),
        );
        let chevron = if self.pco_sidebar.section_collapsed {
            "▸"
        } else {
            "▾"
        };
        ui.painter().text(
            bar.left_center() + egui::vec2(8.0, 0.0),
            egui::Align2::LEFT_CENTER,
            format!("PLANNING CENTER {chevron}"),
            egui::FontId::new(11.5, egui::FontFamily::Name("bold".into())),
            egui::Color32::from_gray(0xc8),
        );
        if header.clicked() {
            self.pco_sidebar.section_collapsed = !self.pco_sidebar.section_collapsed;
        }
        let r = egui::Rect::from_center_size(
            bar.right_center() - egui::vec2(14.0, 0.0),
            egui::vec2(20.0, 20.0),
        );
        let resp = ui
            .interact(r, ui.scope_id().with("pco_refresh"), egui::Sense::click())
            .on_hover_text("Refresh plans and check for updates");
        let busy = !self.pco_sidebar.loading.is_empty();
        ui.painter().text(
            r.center(),
            egui::Align2::CENTER_CENTER,
            if busy { "…" } else { "⟳" },
            egui::FontId::proportional(13.0),
            if resp.hovered() {
                egui::Color32::WHITE
            } else {
                egui::Color32::from_gray(0xc8)
            },
        );
        if resp.clicked() && !busy {
            if self.pco_service_types.is_empty() {
                self.fetch_pco_service_types();
            } else {
                self.fetch_all_pco_plans();
            }
            self.pco_sidebar.last_update_check = None;
        }
        if self.pco_sidebar.section_collapsed {
            return;
        }

        if self.pco_service_types.is_empty() {
            if !self.presenter_mode() || self.shows(super::app_mode::Panel::Integrations) {
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.label(
                        egui::RichText::new("Loading service types…")
                            .size(12.0)
                            .color(theme::TEXT_SECONDARY),
                    );
                });
            }
            return;
        }

        let mut open: Option<(String, canticle_cloud::pco::Plan)> = None;
        let mut update: Option<(String, canticle_cloud::pco::Plan)> = None;
        let mut toggle: Option<String> = None;
        let projects = self.projects.as_ref();
        for st in &self.pco_service_types {
            let plans = self.pco_sidebar.plans.get(&st.id);
            if self.presenter_mode()
                && !self.shows(super::app_mode::Panel::Integrations)
                && plans.is_none_or(Vec::is_empty)
            {
                continue;
            }
            let collapsed = self.pco_sidebar.collapsed.contains(&st.id);
            let count = plans.map(|p| p.len());
            let label = format!("{} {}", if collapsed { "▸" } else { "▾" }, st.name);
            if super::tree_row(ui, false, None, &label, 0.0, count) {
                toggle = Some(st.id.clone());
            }
            if collapsed {
                continue;
            }
            match plans {
                None if self.pco_sidebar.loading.contains(&st.id) => {
                    ui.horizontal(|ui| {
                        ui.add_space(30.0);
                        ui.label(
                            egui::RichText::new("Loading…")
                                .size(12.0)
                                .color(theme::TEXT_SECONDARY),
                        );
                    });
                }
                Some(list) if list.is_empty() => {
                    ui.horizontal(|ui| {
                        ui.add_space(30.0);
                        ui.label(
                            egui::RichText::new("No recent or upcoming plans")
                                .size(12.0)
                                .color(theme::TEXT_SECONDARY),
                        );
                    });
                }
                None => {}
                Some(list) => {
                    for plan in list {
                        let project_id = Self::pco_project_id(&plan.id);
                        let imported =
                            projects.is_some_and(|p| p.projects.contains_key(&project_id));
                        let status = self.pco_updates.get(&project_id).copied();
                        let selected = self.library_tab == LibraryTab::Plans
                            && self.selected_plan.as_deref() == Some(project_id.as_str());
                        let (row, badge_clicked) = plan_row(
                            ui,
                            selected,
                            &short_date(plan.sort_date.as_deref()),
                            &plan_label(plan),
                            plan.items_count,
                            imported,
                            status,
                        );
                        if badge_clicked {
                            update = Some((st.id.clone(), plan.clone()));
                        } else if row {
                            open = Some((st.id.clone(), plan.clone()));
                        }
                    }
                }
            }
        }
        if let Some(id) = toggle {
            if !self.pco_sidebar.collapsed.remove(&id) {
                self.pco_sidebar.collapsed.insert(id);
            }
        }
        if let Some((st, plan)) = update {
            self.import_pco_plan(plan, st);
        } else if let Some((st, plan)) = open {
            self.open_or_import_pco_plan(&st, &plan);
        }
    }
}

/// One plan: date, title, and its state on the right (imported ✓, Update, importing…).
/// Returns (row clicked, Update badge clicked).
fn plan_row(
    ui: &mut egui::Ui,
    selected: bool,
    date: &str,
    title: &str,
    items: Option<i64>,
    imported: bool,
    status: Option<PcoPlanStatus>,
) -> (bool, bool) {
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::click());
    let row = rect.shrink2(egui::vec2(3.0, 1.0));
    if selected {
        ui.painter().rect_filled(row, 3.0, theme::SOURCE_SELECTED);
        ui.painter().rect_stroke(
            row,
            3.0,
            egui::Stroke::new(1.0, egui::Color32::from_gray(0x70)),
            egui::StrokeKind::Inside,
        );
    } else if resp.hovered() {
        ui.painter()
            .rect_filled(row, 3.0, egui::Color32::from_white_alpha(10));
    }
    let x = row.left() + 30.0;
    // badge on the right
    let mut badge_clicked = false;
    let mut right = row.right() - 8.0;
    let badge = match status {
        Some(PcoPlanStatus::Checking) => Some(("…", theme::TEXT_SECONDARY, false)),
        Some(PcoPlanStatus::UpdateAvailable) => Some(("Update", theme::ACCENT, true)),
        _ if imported => Some(("✓", theme::SYS_GREEN, false)),
        _ => None,
    };
    if let Some((text, color, clickable)) = badge {
        let galley = ui.painter().layout_no_wrap(
            text.to_string(),
            egui::FontId::proportional(11.0),
            if clickable {
                egui::Color32::WHITE
            } else {
                color
            },
        );
        let size = galley.size()
            + if clickable {
                egui::vec2(12.0, 4.0)
            } else {
                egui::Vec2::ZERO
            };
        let r = egui::Rect::from_min_size(
            egui::pos2(right - size.x, row.center().y - size.y / 2.0),
            size,
        );
        if clickable {
            let b = ui
                .interact(
                    r,
                    ui.scope_id().with(("pco_update", title, date)),
                    egui::Sense::click(),
                )
                .on_hover_text(
                    "Planning Center changed this plan. Click to update it (your links are kept).",
                );
            ui.painter().rect_filled(
                r,
                r.height() / 2.0,
                if b.hovered() {
                    theme::FILL_STRONG
                } else {
                    color
                },
            );
            badge_clicked = b.clicked();
        }
        ui.painter()
            .galley(r.center() - galley.size() / 2.0, galley, color);
        right = r.left() - 6.0;
    }
    let width = (right - x).max(10.0);
    let mut job = egui::text::LayoutJob::single_section(
        title.to_owned(),
        egui::TextFormat::simple(egui::FontId::proportional(13.0), theme::TEXT_PRIMARY),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    let galley = ui.painter().layout_job(job);
    ui.painter()
        .galley(egui::pos2(x, row.top() + 3.0), galley, theme::TEXT_PRIMARY);
    let detail = match items {
        Some(n) => format!("{date} · {n} items"),
        None => date.to_string(),
    };
    ui.painter().text(
        egui::pos2(x, row.bottom() - 3.0),
        egui::Align2::LEFT_BOTTOM,
        detail,
        egui::FontId::proportional(11.0),
        theme::TEXT_SECONDARY,
    );
    egui::Image::new(egui::include_image!("../assets/icons/fs_calendar.svg"))
        .tint(if imported {
            egui::Color32::from_rgb(0xf0, 0x8a, 0x3c)
        } else {
            egui::Color32::from_gray(0x9a)
        })
        .paint_at(
            ui,
            egui::Rect::from_center_size(
                egui::pos2(row.left() + 16.0, row.center().y),
                egui::vec2(14.0, 14.0),
            ),
        );
    (resp.clicked(), badge_clicked)
}

#[cfg(test)]
mod tests {
    #[test]
    fn short_dates() {
        assert_eq!(super::short_date(Some("2026-12-14T09:00:00Z")), "Dec 14");
        assert_eq!(super::short_date(Some("garbage")), "");
        assert_eq!(super::short_date(None), "");
    }
}

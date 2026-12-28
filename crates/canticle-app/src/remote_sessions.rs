//! Settings › Remote Control: issue, list and revoke phone sessions.
//!
//! Session tokens stay in the remote hub's memory. They are never written to
//! `proworship-remote.json` or any other file. The operator sees a link once, then
//! only the session name, role, scope and time left.

use super::settings_window::{footnote, group, heading};
use super::{theme, CanticleApp};
use canticle_remote_server::sessions::{
    IssueError, NewSession, SessionInfo, SessionRole, SessionScope, MAX_TTL, MIN_TTL,
};
use eframe::egui;
use std::time::Duration;

struct LiveRemoteItem {
    scope_id: String,
    plan_id: Option<String>,
    entry: Option<usize>,
}

#[derive(Clone)]
struct SessionDraft {
    label: String,
    role: SessionRole,
    hours: u64,
    this_item: bool,
    issued_link: Option<String>,
    error: Option<String>,
}

impl Default for SessionDraft {
    fn default() -> Self {
        Self {
            label: String::new(),
            role: SessionRole::Control,
            hours: 4,
            this_item: false,
            issued_link: None,
            error: None,
        }
    }
}

impl CanticleApp {
    /// Identity a speaker session may drive. Plan items use a stable row id, not
    /// the show id (the same song can appear twice). Scope is allowed only while
    /// the selected show and the previewed output both show that item.
    pub(super) fn remote_item_id(&self) -> Option<String> {
        self.validated_remote_item().map(|item| item.scope_id)
    }

    fn preview_shows(&self, show_id: &str) -> bool {
        let Some(index) = self.preview_output_index() else {
            return false;
        };
        self.outputs
            .get(index)
            .and_then(|output| output.source.as_deref())
            == Some(show_id)
    }

    /// The live item, only when selection and the previewed output agree.
    fn validated_remote_item(&self) -> Option<LiveRemoteItem> {
        let selected = self.listings.get(self.selected?)?;
        if !self.preview_shows(&selected.id) {
            return None;
        }
        if self.plan_live_item_id.is_some() || self.plan_live_entry.is_some() {
            let plan_id = self
                .plan_live_entry
                .as_ref()
                .map(|(id, _)| id.clone())
                .or_else(|| self.selected_plan.clone())?;
            let item_id = self.plan_live_item_id.as_deref()?;
            let plan = self.projects.as_ref()?.projects.get(&plan_id)?;
            let entry = plan
                .shows
                .iter()
                .position(|row| row.plan_entry_id() == Some(item_id))?;
            let show_index = self.plan_entry_show(&plan_id, entry)?;
            let entry_show = self.listings.get(show_index)?;
            if entry_show.id != selected.id {
                return None;
            }
            if self
                .plan_live_show
                .as_deref()
                .is_some_and(|live| live != selected.id)
            {
                return None;
            }
            return Some(LiveRemoteItem {
                scope_id: format!("entry:{plan_id}:{item_id}"),
                plan_id: Some(plan_id),
                entry: Some(entry),
            });
        }
        Some(LiveRemoteItem {
            scope_id: format!("show:{}", selected.id),
            plan_id: None,
            entry: None,
        })
    }

    pub(super) fn remote_item_title(&self) -> Option<String> {
        self.validated_remote_item()?;
        let (now, _, _) = self.plan_stage_text();
        if now.is_some() {
            return now;
        }
        self.listings
            .get(self.selected?)
            .map(|listing| listing.name.clone())
    }

    /// Whether Previous/Next would leave the live item. Unknown state denies both.
    pub(super) fn remote_item_edges(&self) -> (bool, bool) {
        let Some(item) = self.validated_remote_item() else {
            return (true, true);
        };
        let Some(cursor) = &self.current_cursor else {
            return (true, true);
        };
        let Some(show) = self.load_selected_show() else {
            return (true, true);
        };
        if let (Some(plan_id), Some(entry)) = (item.plan_id.as_deref(), item.entry) {
            let Some(show_index) = self.plan_entry_show(plan_id, entry) else {
                return (true, true);
            };
            if self.selected != Some(show_index) {
                return (true, true);
            }
            let Some(layout) = self
                .plan_entry(plan_id, entry)
                .map(|e| e.layout_in(&show).map(str::to_string))
            else {
                return (true, true);
            };
            let positions = super::plan_view::slide_positions(&show, layout.as_deref());
            if positions.is_empty() {
                return (true, true);
            }
            let at_start = positions.first().is_some_and(|&p| cursor.index <= p);
            let at_end = positions.last().is_some_and(|&p| cursor.index >= p);
            return (at_start, at_end);
        }
        let last = cursor.len(&show).saturating_sub(1);
        (cursor.index == 0, cursor.index >= last)
    }

    /// Gives a plan row a stable id and saves it. Missing ids deny speaker scope.
    pub(super) fn ensure_plan_entry_id(&mut self, plan_id: &str, entry: usize) -> Option<String> {
        let existing = self
            .projects
            .as_ref()
            .and_then(|projects| projects.projects.get(plan_id))
            .and_then(|plan| plan.shows.get(entry))
            .and_then(|row| row.plan_entry_id().map(str::to_string));
        if existing.is_some() {
            return existing;
        }
        let id = crate::library_actions::new_plan_entry_id().ok()?;
        let paths = self.paths.as_ref().ok()?;
        let plan_id_owned = plan_id.to_string();
        let id_for_save = id.clone();
        crate::library_actions::set_plan_entry_id(paths, &plan_id_owned, entry, &id_for_save)
            .ok()?;
        if let Some(row) = self
            .projects
            .as_mut()
            .and_then(|projects| projects.projects.get_mut(plan_id))
            .and_then(|plan| plan.shows.get_mut(entry))
        {
            row.set_plan_entry_id(id.clone());
        }
        Some(id)
    }

    /// Applies one phone command. A speaker-scoped command is dropped when it would
    /// leave the item, even if the live slide changed after the server checked.
    pub(super) fn apply_remote_command(&mut self, command: canticle_remote_server::RemoteCommand) {
        if !self.allow_output(super::practice::OutputPath::PhoneRemote) {
            return;
        }
        if let Some(scope) = command.item_scope.as_deref() {
            if self.remote_item_id().as_deref() != Some(scope) {
                return;
            }
            let (at_start, at_end) = self.remote_item_edges();
            match command.action {
                canticle_remote_server::RemoteAction::Next if at_end => return,
                canticle_remote_server::RemoteAction::Previous if at_start => return,
                _ => {}
            }
        }
        match command.action {
            canticle_remote_server::RemoteAction::Next => {
                self.apply_live_command(super::live_commands::LiveCommand::Next)
            }
            canticle_remote_server::RemoteAction::Previous => {
                self.apply_live_command(super::live_commands::LiveCommand::Previous)
            }
        }
    }

    pub(super) fn remote_sessions_settings(&mut self, ui: &mut egui::Ui) {
        heading(ui, "Sessions");
        footnote(
            ui,
            "Give a phone a view, control or planner link that expires, without sharing the PIN. A planner link can reorder, add a library song, or remove an item. It cannot change the live slide. Links work only while Remote Control is on. Turning on Practice ends every session link, including planner links, and they do not come back when you leave Practice. This is still plain HTTP on the staff network: anyone who can read the Wi-Fi can read a session link, the same as the PIN.",
        );

        let draft_id = egui::Id::unique("remote-session-draft");
        let mut draft = ui
            .ctx()
            .data(|d| d.get_temp::<SessionDraft>(draft_id))
            .unwrap_or_default();

        let live_item = self.remote_item_id();
        let live_title = self.remote_item_title();
        let mut create = false;
        group(ui, |f| {
            f.row("Name", |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut draft.label)
                        .desired_width(180.0)
                        .hint_text("Speaker"),
                );
            });
            f.row("Role", |ui| {
                ui.selectable_value(&mut draft.role, SessionRole::View, "View");
                ui.selectable_value(&mut draft.role, SessionRole::Control, "Control");
                ui.selectable_value(&mut draft.role, SessionRole::Edit, "Planner");
            });
            f.row("Expires", |ui| {
                ui.selectable_value(&mut draft.hours, 1, "1 hour");
                ui.selectable_value(&mut draft.hours, 4, "4 hours");
                ui.selectable_value(&mut draft.hours, 12, "12 hours");
            });
            f.row("Limit", |ui| {
                let can_scope = draft.role != SessionRole::Edit;
                ui.add_enabled_ui(can_scope && live_item.is_some(), |ui| {
                    ui.selectable_value(&mut draft.this_item, true, "This item");
                });
                ui.selectable_value(&mut draft.this_item, false, "Whole service");
            });
            f.row("", |ui| {
                create = ui.button("Create session").clicked();
            });
        });
        if draft.role == SessionRole::Edit {
            draft.this_item = false;
            footnote(
                ui,
                "A planner session covers the whole open plan. Booth Undo still reverses a phone edit.",
            );
        } else if draft.this_item {
            if let Some(title) = &live_title {
                footnote(
                    ui,
                    &format!("This item is {title}. Next and Previous stay inside it."),
                );
            } else {
                footnote(
                    ui,
                    "Present the speaker's item first, then limit the session to it.",
                );
            }
        }

        if create {
            draft.error = None;
            draft.issued_link = None;
            match self.issue_remote_session(&draft) {
                Ok(link) => {
                    draft.issued_link = Some(link);
                    draft.label.clear();
                }
                Err(error) => draft.error = Some(error),
            }
        }

        if let Some(link) = &draft.issued_link {
            show_issued_session_link(ui, link);
        }
        if let Some(error) = &draft.error {
            ui.colored_label(theme::SYS_RED, error);
        }

        let sessions = self
            .remote_server
            .as_ref()
            .map(|server| server.hub.list_sessions())
            .unwrap_or_default();
        if sessions.is_empty() {
            footnote(ui, "No sessions are open.");
        } else {
            heading(ui, "Open sessions");
            let mut revoke = None;
            group(ui, |f| {
                for session in &sessions {
                    f.custom(|ui| {
                        ui.label(
                            egui::RichText::new(session_row(session)).color(theme::TEXT_PRIMARY),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Revoke").clicked() {
                                revoke = Some(session.id.clone());
                            }
                        });
                    });
                }
            });
            if let Some(id) = revoke {
                if let Some(server) = &self.remote_server {
                    server.hub.revoke_session(&id);
                }
            }
            footnote(
                ui,
                "Revoke ends that phone at once, including a page that is already open.",
            );
        }

        ui.ctx().data_mut(|d| d.insert_temp(draft_id, draft));
    }

    fn issue_remote_session(&self, draft: &SessionDraft) -> Result<String, String> {
        let Some(server) = &self.remote_server else {
            return Err("Turn Remote Control on first.".into());
        };
        let ttl = Duration::from_secs(draft.hours.saturating_mul(60 * 60));
        let ttl = ttl.clamp(MIN_TTL, MAX_TTL);
        let scope = if draft.role != SessionRole::Edit && draft.this_item {
            let Some(id) = self.remote_item_id() else {
                return Err(IssueError::NeedItem.to_string());
            };
            let title = self
                .remote_item_title()
                .unwrap_or_else(|| "This item".into());
            SessionScope::Item { id, title }
        } else {
            SessionScope::Service
        };
        let issued = server
            .hub
            .create_session(NewSession {
                label: draft.label.clone(),
                role: draft.role,
                ttl,
                scope,
            })
            .map_err(|e| e.to_string())?;
        let port = self.remote_listen_port();
        let base = super::remote_urls(port)
            .into_iter()
            .next()
            .unwrap_or_else(|| format!("http://127.0.0.1:{port}"));
        let base = base.split_whitespace().next().unwrap_or(&base);
        let path = if draft.role == SessionRole::Edit {
            "/planner"
        } else {
            "/"
        };
        Ok(format!("{base}{path}?session={}", issued.token))
    }
}

/// The one-time session link: label, truncated URL, and Copy. Copy always uses `link`.
fn show_issued_session_link(ui: &mut egui::Ui, link: &str) {
    heading(ui, "New session link");
    group(ui, |f| {
        f.row("Open on the phone", |ui| {
            if ui.button("Copy").clicked() {
                ui.ctx().copy_text(link.to_owned());
            }
            // The settings row is a fixed height and lays the control out from the
            // right, so an unconstrained URL paints over "Open on the phone".
            ui.add(
                egui::Label::new(
                    egui::RichText::new(link)
                        .monospace()
                        .color(theme::TEXT_PRIMARY),
                )
                .truncate(),
            );
        });
    });
    footnote(
        ui,
        "Copy this link now. Canticle never saves session secrets to a file.",
    );
}

fn session_row(session: &SessionInfo) -> String {
    let role = match session.role {
        SessionRole::View => "View",
        SessionRole::Control => "Control",
        SessionRole::Edit => "Planner",
    };
    let scope = match &session.scope {
        SessionScope::Service => "whole service".to_string(),
        SessionScope::Item { title, .. } => title.clone(),
    };
    let mins = session.expires_in_secs.div_ceil(60);
    format!("{} · {role} · {scope} · {mins} min left", session.label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CanticleApp;

    #[test]
    fn session_tokens_are_not_written_to_remote_settings() {
        let dir =
            std::env::temp_dir().join(format!("canticle-remote-session-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(canticle_store::REMOTE_CONTROL_FILE),
            r#"{"enabled":true,"pin":"123456"}"#,
        )
        .unwrap();
        let mut app = CanticleApp::with_config(Some(&dir), true);
        app.set_remote_enabled(true);
        let server = app.remote_server.as_ref().expect("remote on");
        let issued = server
            .hub
            .create_session(NewSession {
                label: "Speaker".into(),
                role: SessionRole::Control,
                ttl: std::time::Duration::from_secs(4 * 60 * 60),
                scope: SessionScope::Service,
            })
            .unwrap();
        let saved = std::fs::read_to_string(dir.join(canticle_store::REMOTE_CONTROL_FILE)).unwrap();
        assert!(
            !saved.contains(&issued.token),
            "session token must not be saved: {saved}"
        );
        assert!(!saved.to_lowercase().contains("session"));
        drop(app);
        std::fs::remove_dir_all(&dir).ok();
    }

    fn app_with_plan() -> (std::path::PathBuf, CanticleApp, String, String, String) {
        let dir = std::env::temp_dir().join(format!(
            "canticle-remote-scope-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let paths = canticle_store::DataPaths {
            config_dir: dir.clone(),
            data_dir: dir.clone(),
        };
        crate::library_actions::initialize(&paths).unwrap();
        let (worship, _) = crate::library_actions::create_show(&paths, "Amazing Grace").unwrap();
        let (other, _) = crate::library_actions::create_show(&paths, "Unplanned Song").unwrap();
        let plan = crate::library_actions::create_plan(&paths, "Sunday").unwrap();
        crate::library_actions::add_show_to_plan(&paths, &plan, &worship).unwrap();
        crate::library_actions::add_show_to_plan(&paths, &plan, &other).unwrap();
        let mut app = CanticleApp::with_config(Some(&dir), false);
        app.refresh_listings().unwrap();
        app.projects = Some(canticle_store::load_projects(&paths).unwrap());
        app.library_tab = crate::LibraryTab::Plans;
        app.selected_plan = Some(plan.clone());
        app.continuous_plan = true;
        let worship_index = app.listing_index_for_show_id(&worship).unwrap();
        app.outputs
            .push(crate::OutputWindow::blank(egui::ViewportId::from_hash_of(
                "remote-scope-output",
            )));
        app.present_plan_slide(0, worship_index, 0);
        app.assign_output_source(0, Some(worship_index));
        (dir, app, plan, worship, other)
    }

    #[test]
    fn speaker_scope_follows_the_plan_entry_not_the_plan_index() {
        let (dir, mut app, plan, worship, other) = app_with_plan();
        let scoped = app.remote_item_id().expect("live entry is scoped");
        assert!(scoped.starts_with("entry:"));
        assert!(!scoped.contains(&format!("show:{worship}")));

        // Cue/select unplanned content: lyrics change, but the speaker must not
        // keep the old plan-index identity.
        let other_index = app.listing_index_for_show_id(&other).unwrap();
        app.select(other_index);
        assert_eq!(app.plan_live_entry, Some((plan.clone(), 0)));
        assert_eq!(app.remote_item_id(), None);
        let state = app.remote_state_for_current();
        assert_ne!(state.item_id.as_deref(), Some(scoped.as_str()));
        assert!(state.at_item_start && state.at_item_end);
        let before = app.current_cursor.as_ref().map(|c| c.index);
        app.apply_remote_command(canticle_remote_server::RemoteCommand {
            action: canticle_remote_server::RemoteAction::Next,
            item_scope: Some(scoped.clone()),
        });
        assert_eq!(app.current_cursor.as_ref().map(|c| c.index), before);

        // Put the planned show back, then reorder so index 0 is a different song.
        let worship_index = app.listing_index_for_show_id(&worship).unwrap();
        app.present_plan_slide(0, worship_index, 0);
        assert_eq!(app.remote_item_id().as_deref(), Some(scoped.as_str()));
        let paths = canticle_store::DataPaths {
            config_dir: dir.clone(),
            data_dir: dir.clone(),
        };
        crate::library_actions::move_plan_item(&paths, &plan, 0, 1).unwrap();
        app.projects = Some(canticle_store::load_projects(&paths).unwrap());
        app.sync_plan_live_index();
        assert_eq!(app.plan_live_entry, Some((plan.clone(), 1)));
        assert_eq!(
            app.remote_item_id().as_deref(),
            Some(scoped.as_str()),
            "reorder keeps the same plan-row id"
        );

        crate::library_actions::remove_plan_item(&paths, &plan, 1).unwrap();
        app.projects = Some(canticle_store::load_projects(&paths).unwrap());
        app.sync_plan_live_index();
        assert_eq!(
            app.remote_item_id(),
            None,
            "a removed plan row denies the session"
        );
        drop(app);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn speaker_scope_is_denied_when_the_preview_shows_another_song() {
        let dir = std::env::temp_dir().join(format!(
            "canticle-remote-preview-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let paths = canticle_store::DataPaths {
            config_dir: dir.clone(),
            data_dir: dir.clone(),
        };
        crate::library_actions::initialize(&paths).unwrap();
        let (a, _) = crate::library_actions::create_show(&paths, "Song A").unwrap();
        let (b, _) = crate::library_actions::create_show(&paths, "Song B").unwrap();
        let mut app = CanticleApp::with_config(Some(&dir), false);
        app.refresh_listings().unwrap();
        app.outputs
            .push(crate::OutputWindow::blank(egui::ViewportId::from_hash_of(
                "remote-preview-output",
            )));
        let a_index = app.listing_index_for_show_id(&a).unwrap();
        let b_index = app.listing_index_for_show_id(&b).unwrap();
        app.select(b_index);
        app.assign_output_source(0, Some(b_index));
        app.select(a_index);
        assert_eq!(app.outputs[0].source.as_deref(), Some(b.as_str()));
        assert_eq!(
            app.remote_item_id(),
            None,
            "selecting A while the output still shows B must deny scope"
        );
        drop(app);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_same_song_twice_in_a_plan_gets_two_session_scopes() {
        let dir = std::env::temp_dir().join(format!(
            "canticle-remote-dup-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let paths = canticle_store::DataPaths {
            config_dir: dir.clone(),
            data_dir: dir.clone(),
        };
        crate::library_actions::initialize(&paths).unwrap();
        let (song, _) = crate::library_actions::create_show(&paths, "Amazing Grace").unwrap();
        let plan = crate::library_actions::create_plan(&paths, "Sunday").unwrap();
        crate::library_actions::add_show_to_plan(&paths, &plan, &song).unwrap();
        crate::library_actions::add_show_to_plan(&paths, &plan, &song).unwrap();
        let mut app = CanticleApp::with_config(Some(&dir), false);
        app.refresh_listings().unwrap();
        app.projects = Some(canticle_store::load_projects(&paths).unwrap());
        app.library_tab = crate::LibraryTab::Plans;
        app.selected_plan = Some(plan.clone());
        app.continuous_plan = true;
        app.outputs
            .push(crate::OutputWindow::blank(egui::ViewportId::from_hash_of(
                "remote-dup-output",
            )));
        let index = app.listing_index_for_show_id(&song).unwrap();
        app.present_plan_slide(0, index, 0);
        app.assign_output_source(0, Some(index));
        let first = app.remote_item_id().unwrap();
        app.present_plan_slide(1, index, 0);
        app.assign_output_source(0, Some(index));
        let second = app.remote_item_id().unwrap();
        assert_ne!(first, second);
        app.apply_remote_command(canticle_remote_server::RemoteCommand {
            action: canticle_remote_server::RemoteAction::Next,
            item_scope: Some(first),
        });
        assert_eq!(app.plan_live_entry, Some((plan, 1)));
        drop(app);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_scoped_draw_batch_is_dropped_if_another_item_goes_live() {
        let (dir, mut app, _plan, _worship, other) = app_with_plan();
        let scoped = app.remote_item_id().unwrap();
        let other_index = app.listing_index_for_show_id(&other).unwrap();
        app.present_plan_slide(1, other_index, 0);
        app.assign_output_source(0, Some(other_index));
        assert_ne!(app.remote_item_id().as_deref(), Some(scoped.as_str()));
        app.apply_scoped_draw_for_test(
            Some(scoped),
            vec![serde_json::json!({"op":"laser","x":0.2,"y":0.2,"color":"red"})],
        );
        assert_eq!(
            app.draw_mark_count(),
            0,
            "a batch accepted for the first item must not apply after the second is live"
        );
        drop(app);
        std::fs::remove_dir_all(&dir).ok();
    }

    fn reload_plan(app: &mut CanticleApp, dir: &std::path::Path) {
        let paths = canticle_store::DataPaths {
            config_dir: dir.to_path_buf(),
            data_dir: dir.to_path_buf(),
        };
        app.projects = Some(canticle_store::load_projects(&paths).unwrap());
        app.sync_plan_live_index();
    }

    #[test]
    fn stage_text_and_next_follow_the_live_row_after_reorder_insert_and_remove() {
        let dir = std::env::temp_dir().join(format!(
            "canticle-remote-live-index-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let paths = canticle_store::DataPaths {
            config_dir: dir.clone(),
            data_dir: dir.clone(),
        };
        crate::library_actions::initialize(&paths).unwrap();
        let (worship, worship_name) =
            crate::library_actions::create_show(&paths, "Amazing Grace").unwrap();
        let (_, mut show) = canticle_store::load_show(&paths.shows_dir(), &worship_name).unwrap();
        let cursor = canticle_model::LayoutCursor::new(&show).unwrap();
        let original = cursor.layout(&show).unwrap().slides[0].clone();
        let mut next = show.slides[&original.id].clone();
        next.items[0].lines.as_mut().unwrap()[0].text[0].value = "Second slide".into();
        show.slides.insert("second".into(), next);
        let mut reference = original;
        reference.id = "second".into();
        show.layouts
            .get_mut(&cursor.layout_id)
            .unwrap()
            .slides
            .push(reference);
        let mut short = show.layouts.values().next().unwrap().clone();
        short.name = "Short".into();
        short.slides.truncate(1);
        show.layouts.insert("short".into(), short);
        canticle_store::save_show(&paths.shows_dir(), &worship, &worship_name, &show).unwrap();
        let (other, _) = crate::library_actions::create_show(&paths, "How Great Thou Art").unwrap();
        let plan = crate::library_actions::create_plan(&paths, "Sunday").unwrap();
        crate::library_actions::add_show_to_plan(&paths, &plan, &worship).unwrap();
        crate::library_actions::add_show_to_plan(&paths, &plan, &worship).unwrap();
        crate::library_actions::set_plan_item_layout(&paths, &plan, 1, Some("short")).unwrap();
        crate::library_actions::add_show_to_plan(&paths, &plan, &other).unwrap();

        let mut app = CanticleApp::with_config(Some(&dir), false);
        app.refresh_listings().unwrap();
        app.projects = Some(canticle_store::load_projects(&paths).unwrap());
        app.library_tab = crate::LibraryTab::Plans;
        app.selected_plan = Some(plan.clone());
        app.continuous_plan = true;
        app.outputs
            .push(crate::OutputWindow::blank(egui::ViewportId::from_hash_of(
                "remote-live-index-output",
            )));
        let worship_index = app.listing_index_for_show_id(&worship).unwrap();
        app.present_plan_slide(0, worship_index, 1);
        app.assign_output_source(0, Some(worship_index));
        let (now, next, _) = app.plan_stage_text();
        assert!(now
            .as_deref()
            .is_some_and(|text| text.contains("Amazing Grace")));
        assert_eq!(next.as_deref(), Some("Amazing Grace"));

        crate::library_actions::move_plan_item(&paths, &plan, 0, 1).unwrap();
        reload_plan(&mut app, &dir);
        assert_eq!(app.plan_live_entry, Some((plan.clone(), 1)));
        let (now, next, _) = app.plan_stage_text();
        assert!(now
            .as_deref()
            .is_some_and(|text| text.contains("Amazing Grace")));
        assert_eq!(next.as_deref(), Some("How Great Thou Art"));
        assert_eq!(app.remote_item_edges(), (false, true));
        assert_eq!(
            app.plan_boundary_target(1),
            Some(Some((2, app.listing_index_for_show_id(&other).unwrap(), 0)))
        );
        app.apply_remote_command(canticle_remote_server::RemoteCommand {
            action: canticle_remote_server::RemoteAction::Next,
            item_scope: None,
        });
        assert_eq!(
            app.plan_live_entry.as_ref().map(|(_, entry)| *entry),
            Some(2),
            "Next at the live item's end must follow the real next row, not the short layout now at the old index"
        );

        // Present the first Amazing Grace again after moving it back, then insert.
        app.present_plan_slide(1, worship_index, 1);
        app.assign_output_source(0, Some(worship_index));
        crate::library_actions::add_show_to_plan_at(&paths, &plan, &other, Some(0)).unwrap();
        reload_plan(&mut app, &dir);
        assert_eq!(app.plan_live_entry, Some((plan.clone(), 2)));
        let (now, next, _) = app.plan_stage_text();
        assert!(now
            .as_deref()
            .is_some_and(|text| text.contains("Amazing Grace")));
        assert_eq!(next.as_deref(), Some("How Great Thou Art"));

        crate::library_actions::remove_plan_item(&paths, &plan, 0).unwrap();
        reload_plan(&mut app, &dir);
        assert_eq!(app.plan_live_entry, Some((plan.clone(), 1)));
        let (now, _, _) = app.plan_stage_text();
        assert!(now
            .as_deref()
            .is_some_and(|text| text.contains("Amazing Grace")));

        drop(app);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn next_in_another_plan_from_the_same_template_does_not_follow_the_live_row() {
        let dir = std::env::temp_dir().join(format!(
            "canticle-remote-template-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let paths = canticle_store::DataPaths {
            config_dir: dir.clone(),
            data_dir: dir.clone(),
        };
        crate::library_actions::initialize(&paths).unwrap();
        let (song, _) = crate::library_actions::create_show(&paths, "Amazing Grace").unwrap();
        let (next_song, _) =
            crate::library_actions::create_show(&paths, "How Great Thou Art").unwrap();
        let source = crate::library_actions::create_plan(&paths, "Sunday").unwrap();
        crate::library_actions::add_show_to_plan(&paths, &source, &song).unwrap();
        crate::library_actions::add_show_to_plan(&paths, &source, &next_song).unwrap();
        let template =
            crate::library_actions::save_plan_as_template(&paths, &source, "Sunday template")
                .unwrap();
        let this_week =
            crate::library_actions::create_plan_from_template(&paths, &template, "This week")
                .unwrap();
        let next_week =
            crate::library_actions::create_plan_from_template(&paths, &template, "Next week")
                .unwrap();
        let projects = canticle_store::load_projects(&paths).unwrap();
        let this_ids: Vec<_> = projects.projects[&this_week]
            .shows
            .iter()
            .filter_map(|row| row.plan_entry_id().map(str::to_string))
            .collect();
        let next_ids: Vec<_> = projects.projects[&next_week]
            .shows
            .iter()
            .filter_map(|row| row.plan_entry_id().map(str::to_string))
            .collect();
        assert_eq!(this_ids.len(), 2);
        assert_eq!(next_ids.len(), 2);
        assert!(this_ids.iter().all(|id| !next_ids.contains(id)));

        let mut app = CanticleApp::with_config(Some(&dir), false);
        app.refresh_listings().unwrap();
        app.projects = Some(projects);
        app.library_tab = crate::LibraryTab::Plans;
        app.selected_plan = Some(this_week.clone());
        app.continuous_plan = true;
        app.outputs
            .push(crate::OutputWindow::blank(egui::ViewportId::from_hash_of(
                "remote-template-output",
            )));
        let song_index = app.listing_index_for_show_id(&song).unwrap();
        app.present_plan_slide(0, song_index, 0);
        app.assign_output_source(0, Some(song_index));
        assert_eq!(app.plan_live_entry, Some((this_week.clone(), 0)));

        app.selected_plan = Some(next_week.clone());
        assert_eq!(app.resolved_plan_live_index(&next_week), None);
        assert_eq!(app.plan_boundary_target(1), None);
        app.move_slide(1);
        assert_eq!(
            app.plan_live_entry,
            Some((this_week, 0)),
            "Next in next week's plan must not present that plan's following item"
        );
        assert_eq!(app.plan_live_show.as_deref(), Some(song.as_str()));

        drop(app);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn practice_keeps_phone_remote_and_scoped_sessions_off_outputs() {
        let dir = std::env::temp_dir().join(format!(
            "canticle-practice-remote-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(canticle_store::REMOTE_CONTROL_FILE),
            r#"{"enabled":true,"pin":"123456"}"#,
        )
        .unwrap();
        let paths = canticle_store::DataPaths {
            config_dir: dir.clone(),
            data_dir: dir.clone(),
        };
        crate::library_actions::initialize(&paths).unwrap();
        let (worship, worship_name) =
            crate::library_actions::create_show(&paths, "Amazing Grace").unwrap();
        let (_, mut show) = canticle_store::load_show(&paths.shows_dir(), &worship_name).unwrap();
        let cursor = canticle_model::LayoutCursor::new(&show).unwrap();
        let original = cursor.layout(&show).unwrap().slides[0].clone();
        let mut next = show.slides[&original.id].clone();
        next.items[0].lines.as_mut().unwrap()[0].text[0].value = "Second slide".into();
        show.slides.insert("second".into(), next);
        let mut reference = original;
        reference.id = "second".into();
        show.layouts
            .get_mut(&cursor.layout_id)
            .unwrap()
            .slides
            .push(reference);
        canticle_store::save_show(&paths.shows_dir(), &worship, &worship_name, &show).unwrap();
        let (other, _) = crate::library_actions::create_show(&paths, "How Great Thou Art").unwrap();
        let plan = crate::library_actions::create_plan(&paths, "Sunday").unwrap();
        crate::library_actions::add_show_to_plan(&paths, &plan, &worship).unwrap();
        crate::library_actions::add_show_to_plan(&paths, &plan, &other).unwrap();

        let mut app = CanticleApp::with_config(Some(&dir), true);
        app.refresh_listings().unwrap();
        app.projects = Some(canticle_store::load_projects(&paths).unwrap());
        app.library_tab = crate::LibraryTab::Plans;
        app.selected_plan = Some(plan.clone());
        app.continuous_plan = true;
        app.outputs
            .push(crate::OutputWindow::blank(egui::ViewportId::from_hash_of(
                "practice-remote-output",
            )));
        let worship_index = app.listing_index_for_show_id(&worship).unwrap();
        app.present_plan_slide(0, worship_index, 0);
        app.assign_output_source(0, Some(worship_index));
        let scoped = app.remote_item_id().expect("live item is scoped");
        let live = app.remote_state_for_current();
        assert_eq!(live.next.as_deref(), Some("How Great Thou Art"));
        let speaker = canticle_remote_server::sessions::Access::Session(SessionInfo {
            id: "spk".into(),
            label: "Speaker".into(),
            role: SessionRole::Control,
            scope: SessionScope::Item {
                id: scoped.clone(),
                title: "Amazing Grace".into(),
            },
            expires_in_secs: 3600,
        });
        let scoped_live = canticle_remote_server::sessions::state_for(&speaker, &live);
        assert_eq!(scoped_live.next, None);
        assert_eq!(scoped_live.next_section, None);
        assert_eq!(scoped_live.item_id.as_deref(), Some(scoped.as_str()));

        app.set_remote_enabled(true);
        assert!(
            app.remote_server.is_some(),
            "remote starts before Practice: {:?}",
            app.remote_error
        );
        app.turn_off_audience();
        assert!(app.outputs.is_empty());
        assert!(app.start_practice());
        assert!(app.practice_active());
        assert!(
            app.remote_server.is_none(),
            "Practice stops the phone remote"
        );
        assert!(
            app.remote_control.enabled,
            "the saved Remote switch stays on"
        );

        let before = app.current_cursor.as_ref().map(|c| c.index);
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        app.remote_action_rx = Some(rx);
        for command in [
            canticle_remote_server::RemoteCommand {
                action: canticle_remote_server::RemoteAction::Next,
                item_scope: None,
            },
            canticle_remote_server::RemoteCommand {
                action: canticle_remote_server::RemoteAction::Previous,
                item_scope: None,
            },
            canticle_remote_server::RemoteCommand {
                action: canticle_remote_server::RemoteAction::Next,
                item_scope: Some(scoped.clone()),
            },
        ] {
            tx.try_send(command.clone()).unwrap();
            app.apply_remote_command(command);
        }
        app.poll_remote_actions();
        app.sync_remote_state();
        app.start_remote_server();
        assert_eq!(app.practice.remote_applied, 0);
        assert_eq!(app.current_cursor.as_ref().map(|c| c.index), before);

        app.apply_live_command(crate::live_commands::LiveCommand::PresentCued);
        app.apply_live_command(crate::live_commands::LiveCommand::Cue(1));
        app.goto_slide(1);
        app.apply_live_command(crate::live_commands::LiveCommand::ClearAll);
        app.toggle_audience();
        let stroke = serde_json::json!({
            "op": "stroke",
            "id": 1,
            "tool": "pen",
            "color": "yellow",
            "width": 6.0,
            "points": [[0.1, 0.1], [0.2, 0.2]]
        });
        app.apply_scoped_draw_for_test(None, vec![stroke.clone()]);
        app.apply_scoped_draw_for_test(Some(scoped.clone()), vec![stroke]);
        app.apply_scoped_draw_for_test(None, vec![serde_json::json!({"op": "clear"})]);
        let ctx = egui::Context::default();
        app.draw_tick(&ctx);

        assert!(
            app.outputs.is_empty(),
            "remote and present stay off outputs"
        );
        assert!(app.remote_server.is_none());
        assert_eq!(app.draw_mark_count(), 0, "phone draw and clear stay off");
        assert_eq!(
            app.remote_item_id(),
            None,
            "Practice has no previewed output, so a speaker session is denied"
        );
        let waiting =
            canticle_remote_server::sessions::state_for(&speaker, &app.remote_state_for_current());
        assert_eq!(waiting.next, None);
        assert_eq!(waiting.next_section, None);
        assert_ne!(
            waiting.slide_text, "Second slide",
            "a scoped session must not learn another slide from Practice"
        );
        assert!(
            waiting
                .now
                .as_deref()
                .is_none_or(|now| !now.contains("How Great Thou Art")),
            "a scoped session must not learn the following song: {:?}",
            waiting.now
        );

        app.stop_practice();
        assert!(!app.practice_active());
        assert!(
            app.remote_server.is_some(),
            "leaving Practice restores the remote: {:?}",
            app.remote_error
        );
        app.outputs
            .push(crate::OutputWindow::blank(egui::ViewportId::from_hash_of(
                "practice-remote-output-after",
            )));
        app.present_plan_slide(0, worship_index, 0);
        app.assign_output_source(0, Some(worship_index));
        assert_eq!(app.remote_item_id().as_deref(), Some(scoped.as_str()));
        let after =
            canticle_remote_server::sessions::state_for(&speaker, &app.remote_state_for_current());
        assert_eq!(after.next, None);
        assert_eq!(after.next_section, None);
        app.apply_remote_command(canticle_remote_server::RemoteCommand {
            action: canticle_remote_server::RemoteAction::Next,
            item_scope: Some(scoped.clone()),
        });
        assert_eq!(app.current_cursor.as_ref().map(|c| c.index), Some(1));
        app.apply_remote_command(canticle_remote_server::RemoteCommand {
            action: canticle_remote_server::RemoteAction::Next,
            item_scope: Some(scoped),
        });
        assert_eq!(
            app.plan_live_entry,
            Some((plan, 0)),
            "after Practice a speaker session still cannot leave the item"
        );

        drop(app);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Content width of Settings: sidebar, divider, and page padding.
    const SETTINGS_NORMAL_CONTENT_W: f32 = 860.0 - 210.0 - 1.0 - 44.0;
    const SETTINGS_MIN_CONTENT_W: f32 = 680.0 - 210.0 - 1.0 - 44.0;
    const SESSION_LINK: &str =
        "http://192.168.100.200:5510/planner?session=0123456789abcdef0123456789abcdef";

    fn install_settings_fonts(ctx: &egui::Context) {
        let mut fonts = egui::FontDefinitions::default();
        let proportional = fonts
            .families
            .get(&egui::FontFamily::Proportional)
            .cloned()
            .unwrap_or_default();
        fonts
            .families
            .insert(egui::FontFamily::Name("bold".into()), proportional);
        ctx.set_fonts(fonts);
    }

    fn collect_text(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
        match shape {
            egui::Shape::Text(text) => {
                out.push((text.galley.text().to_owned(), text.visual_bounding_rect()));
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect_text(shape, out);
                }
            }
            _ => {}
        }
    }

    fn paint_issued_session_link(
        ctx: &egui::Context,
        width: f32,
        events: Vec<egui::Event>,
    ) -> (Vec<(String, egui::Rect)>, egui::FullOutput) {
        let mut texts = Vec::new();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 400.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                ui.set_width(width);
                show_issued_session_link(ui, SESSION_LINK);
            },
        );
        for clipped in &output.shapes {
            collect_text(&clipped.shape, &mut texts);
        }
        (texts, output)
    }

    fn text_rect(texts: &[(String, egui::Rect)], needle: &str) -> egui::Rect {
        texts
            .iter()
            .find(|(text, _)| text.contains(needle))
            .map(|(_, rect)| *rect)
            .unwrap_or_else(|| panic!("missing painted text {needle:?} in {texts:?}"))
    }

    fn assert_session_link_layout(width: f32) {
        let ctx = egui::Context::default();
        install_settings_fonts(&ctx);
        paint_issued_session_link(&ctx, width, vec![])
            .1
            .drop_without_applying_deltas();
        let (texts, output) = paint_issued_session_link(&ctx, width, vec![]);
        output.drop_without_applying_deltas();

        let label = text_rect(&texts, "Open on the phone");
        let url = texts
            .iter()
            .find(|(text, _)| text.contains("http://") || text.contains('…'))
            .map(|(_, rect)| *rect)
            .unwrap_or_else(|| panic!("missing painted session link in {texts:?}"));
        let copy = text_rect(&texts, "Copy");

        assert!(
            label.right() <= url.left() + 0.5,
            "label {label:?} overlaps URL {url:?} at width {width}"
        );
        assert!(
            url.right() <= copy.left() + 0.5,
            "URL {url:?} overlaps Copy {copy:?} at width {width}"
        );
        assert!(
            copy.right() <= width + 0.5,
            "Copy {copy:?} leaves the settings content width {width}"
        );
        assert!(
            url.left() >= 0.0 && url.right() <= width + 0.5,
            "URL {url:?} leaves the settings content width {width}"
        );
    }

    #[test]
    fn issued_session_link_does_not_overlap_at_settings_width() {
        assert_session_link_layout(SETTINGS_NORMAL_CONTENT_W);
        assert_session_link_layout(SETTINGS_MIN_CONTENT_W);
    }

    #[test]
    fn copy_session_link_copies_the_full_url() {
        let ctx = egui::Context::default();
        install_settings_fonts(&ctx);
        paint_issued_session_link(&ctx, SETTINGS_NORMAL_CONTENT_W, vec![])
            .1
            .drop_without_applying_deltas();
        let (texts, output) = paint_issued_session_link(&ctx, SETTINGS_NORMAL_CONTENT_W, vec![]);
        output.drop_without_applying_deltas();
        let copy = text_rect(&texts, "Copy").center();
        let button = |pressed| egui::Event::PointerButton {
            pos: copy,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        paint_issued_session_link(
            &ctx,
            SETTINGS_NORMAL_CONTENT_W,
            vec![egui::Event::PointerMoved(copy), button(true)],
        )
        .1
        .drop_without_applying_deltas();
        let (_, output) =
            paint_issued_session_link(&ctx, SETTINGS_NORMAL_CONTENT_W, vec![button(false)]);
        let copied = output.platform_output.commands.iter().find_map(|command| {
            if let egui::OutputCommand::CopyText(text) = command {
                Some(text.clone())
            } else {
                None
            }
        });
        output.drop_without_applying_deltas();
        assert_eq!(copied.as_deref(), Some(SESSION_LINK));
    }
}

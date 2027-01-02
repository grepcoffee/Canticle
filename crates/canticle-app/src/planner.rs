//! Phone planner: apply reorder / add / remove on the open plan without touching live.

use super::{practice, CanticleApp};
use canticle_remote_server::planner::{
    LibrarySong, PlannerEdit, PlannerItem, PlannerReply, PlannerState,
};

const PLANNER_EDITS_PER_FRAME: usize = 4;

impl CanticleApp {
    /// Snapshot the phone planner may show. This path never writes the library.
    pub(super) fn planner_state_for_current(&self) -> PlannerState {
        let Some(plan_id) = self.selected_plan.clone() else {
            return PlannerState {
                library: self.planner_library(),
                ..PlannerState::default()
            };
        };
        let Some(plan) = self
            .projects
            .as_ref()
            .and_then(|projects| projects.projects.get(&plan_id))
        else {
            return PlannerState {
                library: self.planner_library(),
                ..PlannerState::default()
            };
        };
        let items = plan
            .shows
            .iter()
            .filter_map(|row| {
                let entry_id = row.plan_entry_id()?.to_string();
                let title = row
                    .show_ref
                    .name
                    .clone()
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| "Untitled".into());
                let kind = if row.is_header() {
                    "header"
                } else if row.is_placeholder() {
                    "placeholder"
                } else {
                    "song"
                };
                Some(PlannerItem {
                    entry_id,
                    title,
                    kind: kind.into(),
                })
            })
            .collect();
        PlannerState {
            plan_id: Some(plan_id),
            plan_name: Some(plan.name.clone()),
            version: plan.plan_version(),
            items,
            library: self.planner_library(),
        }
    }

    fn planner_library(&self) -> Vec<LibrarySong> {
        self.listings
            .iter()
            .map(|listing| LibrarySong {
                id: listing.id.clone(),
                name: listing.name.clone(),
            })
            .collect()
    }

    pub(super) fn raise_plan_versions_after_restore(&mut self) -> anyhow::Result<()> {
        let paths = self
            .paths
            .as_ref()
            .map_err(|e| anyhow::anyhow!(e.to_string()))?
            .clone();
        let previous =
            self.backups
                .plans_before_restore
                .take()
                .unwrap_or(canticle_model::ProjectsFile {
                    projects: Default::default(),
                    folders: Default::default(),
                    project_templates: Default::default(),
                    extra: Default::default(),
                });
        self.projects = Some(crate::library_actions::raise_versions_after_restore(
            &paths, &previous,
        )?);
        Ok(())
    }

    pub(super) fn sync_planner_state(&self) {
        if self.remote_server.is_none()
            || self.restore_running()
            || !self.allow_output(practice::OutputPath::PhoneRemote)
        {
            return;
        }
        let state = self.planner_state_for_current();
        if let Some(server) = &self.remote_server {
            server.hub.push_planner_state(state);
        }
    }

    /// Applies queued phone planner edits. Practice and a restore drop them.
    pub(super) fn poll_planner_edits(&mut self) -> bool {
        let blocked =
            self.restore_running() || !self.allow_output(practice::OutputPath::PhoneRemote);
        let Some(rx) = &mut self.planner_edit_rx else {
            return false;
        };
        if blocked {
            while let Ok(request) = rx.try_recv() {
                let _ = request
                    .reply
                    .send(PlannerReply::Denied("The planner is not available.".into()));
            }
            return false;
        }
        let mut requests = Vec::with_capacity(PLANNER_EDITS_PER_FRAME);
        while requests.len() < PLANNER_EDITS_PER_FRAME {
            let Ok(request) = rx.try_recv() else { break };
            requests.push(request);
        }
        let more = requests.len() == PLANNER_EDITS_PER_FRAME;
        for request in requests {
            let reply = self.apply_planner_edit(request.edit);
            let _ = request.reply.send(reply);
        }
        more
    }

    pub(super) fn apply_planner_edit(&mut self, edit: PlannerEdit) -> PlannerReply {
        if self.practice_active() || !self.library_editing_allowed() {
            return PlannerReply::Denied("The planner cannot change the plan right now.".into());
        }
        let Some(plan_id) = self.selected_plan.clone() else {
            return PlannerReply::Denied("Open a plan on the presentation computer.".into());
        };
        if edit.plan_id() != plan_id {
            return PlannerReply::Stale {
                version: self
                    .projects
                    .as_ref()
                    .and_then(|projects| projects.projects.get(&plan_id))
                    .map(|plan| plan.plan_version())
                    .unwrap_or(0),
            };
        }
        let Some(plan) = self
            .projects
            .as_ref()
            .and_then(|projects| projects.projects.get(&plan_id))
            .cloned()
        else {
            return PlannerReply::Denied("That plan is no longer open.".into());
        };
        if plan.plan_version() != edit.version() {
            return PlannerReply::Stale {
                version: plan.plan_version(),
            };
        }
        if plan.shows.iter().any(|row| row.plan_entry_id().is_none()) {
            return PlannerReply::Denied("That plan is not ready for the planner yet.".into());
        }
        let live_before = self.live_output_fingerprint();
        let before = plan.clone();
        let previous_selection = self.selected_plan_entry;
        let selected_id = previous_selection
            .and_then(|index| plan.shows.get(index))
            .and_then(|row| row.plan_entry_id().map(str::to_string));
        let draft = self.plan_panel.editor.clone();
        let result = match &edit {
            PlannerEdit::Move { entry_id, to, .. } => self.planner_move(&plan_id, entry_id, *to),
            PlannerEdit::Remove { entry_id, .. } => self.planner_remove(&plan_id, entry_id),
            PlannerEdit::Add {
                show_id, after_id, ..
            } => self.planner_add(&plan_id, show_id, after_id.as_deref()),
        };
        if let Err(error) = result {
            return PlannerReply::Denied(error);
        }
        let Ok(paths) = &self.paths else {
            return PlannerReply::Denied("The library is not available.".into());
        };
        let after_file = match canticle_store::load_projects(paths) {
            Ok(file) => file,
            Err(error) => return PlannerReply::Denied(error.to_string()),
        };
        self.plan_undo.push(super::plan_undo::PlanEdit {
            label: match edit {
                PlannerEdit::Move { .. } => "Move item",
                PlannerEdit::Remove { .. } => "Remove item",
                PlannerEdit::Add { .. } => "Add item",
            },
            target: super::plan_undo::Target::Plan(plan_id.clone()),
            before: Some(before),
            after: after_file.projects.get(&plan_id).cloned(),
            before_selection: previous_selection,
            after_selection: self.selected_plan_entry,
        });
        self.projects = Some(after_file);
        self.selected_plan_entry = selected_id
            .as_deref()
            .and_then(|id| self.plan_index_for_entry(&plan_id, id));
        if let Some(id) = draft.for_entry_id.clone() {
            if let Some(index) = self.plan_index_for_entry(&plan_id, &id) {
                self.plan_panel.editor = draft;
                self.plan_panel.editor.for_entry = Some((plan_id.clone(), index));
                self.plan_panel.editor.for_entry_id = Some(id);
            } else {
                self.plan_panel.editor = Default::default();
            }
        }
        self.sync_plan_live_index();
        debug_assert_eq!(self.live_output_fingerprint(), live_before);
        self.sync_planner_state();
        self.sync_remote_state();
        PlannerReply::Ok(self.planner_state_for_current())
    }

    fn planner_move(&mut self, plan_id: &str, entry_id: &str, to: usize) -> Result<(), String> {
        let Some(from) = self.plan_index_for_entry(plan_id, entry_id) else {
            return Err("That item is no longer in the plan.".into());
        };
        let len = self
            .projects
            .as_ref()
            .and_then(|projects| projects.projects.get(plan_id))
            .map(|plan| plan.shows.len())
            .unwrap_or(0);
        if to >= len {
            return Err("That move is outside the plan.".into());
        }
        let paths = self.paths.as_ref().map_err(|e| e.to_string())?;
        crate::library_actions::move_plan_item(paths, plan_id, from, to)
            .map_err(|e| e.to_string())?;
        self.selected_plan_entry = Some(to);
        Ok(())
    }

    fn planner_remove(&mut self, plan_id: &str, entry_id: &str) -> Result<(), String> {
        let Some(index) = self.plan_index_for_entry(plan_id, entry_id) else {
            return Err("That item is no longer in the plan.".into());
        };
        let paths = self.paths.as_ref().map_err(|e| e.to_string())?;
        crate::library_actions::remove_plan_item(paths, plan_id, index)
            .map_err(|e| e.to_string())?;
        self.selected_plan_entry = None;
        Ok(())
    }

    fn planner_add(
        &mut self,
        plan_id: &str,
        show_id: &str,
        after_id: Option<&str>,
    ) -> Result<(), String> {
        if self.listing_index_for_show_id(show_id).is_none() {
            return Err("That song is not in the library.".into());
        }
        let at = match after_id {
            Some(entry_id) => {
                let Some(index) = self.plan_index_for_entry(plan_id, entry_id) else {
                    return Err("That item is no longer in the plan.".into());
                };
                Some(index + 1)
            }
            None => None,
        };
        let paths = self.paths.as_ref().map_err(|e| e.to_string())?;
        let index = crate::library_actions::add_show_to_plan_at(paths, plan_id, show_id, at)
            .map_err(|e| e.to_string())?;
        self.selected_plan_entry = Some(index);
        Ok(())
    }

    fn plan_index_for_entry(&self, plan_id: &str, entry_id: &str) -> Option<usize> {
        self.projects
            .as_ref()?
            .projects
            .get(plan_id)?
            .shows
            .iter()
            .position(|row| row.plan_entry_id() == Some(entry_id))
    }

    fn live_output_fingerprint(&self) -> Vec<(String, String)> {
        self.outputs
            .iter()
            .map(|output| {
                (
                    output.source.clone().unwrap_or_default(),
                    output.text.clone(),
                )
            })
            .collect()
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::CanticleApp;
    use canticle_remote_server::planner::{PlannerEdit, PlannerRequest};

    pub(crate) fn app_with_plan() -> (
        std::path::PathBuf,
        CanticleApp,
        String,
        String,
        String,
        String,
    ) {
        // The clock alone repeats between tests running side by side.
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "canticle-planner-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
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
        let (grace, _) = crate::library_actions::create_show(&paths, "Amazing Grace").unwrap();
        let (holy, _) = crate::library_actions::create_show(&paths, "Holy Holy Holy").unwrap();
        let (vision, _) = crate::library_actions::create_show(&paths, "Be Thou My Vision").unwrap();
        let plan = crate::library_actions::create_plan(&paths, "Sunday").unwrap();
        crate::library_actions::add_show_to_plan(&paths, &plan, &grace).unwrap();
        crate::library_actions::add_show_to_plan(&paths, &plan, &holy).unwrap();
        let mut app = CanticleApp::with_config(Some(&dir), true);
        app.refresh_listings().unwrap();
        app.projects = Some(canticle_store::load_projects(&paths).unwrap());
        app.library_tab = crate::LibraryTab::Plans;
        app.selected_plan = Some(plan.clone());
        app.continuous_plan = true;
        (dir, app, plan, grace, holy, vision)
    }

    fn entry_ids(app: &CanticleApp, plan: &str) -> Vec<String> {
        app.projects.as_ref().unwrap().projects[plan]
            .shows
            .iter()
            .map(|row| row.plan_entry_id().unwrap().to_string())
            .collect()
    }

    #[test]
    fn phone_reorder_keeps_the_live_row_and_does_not_change_the_output() {
        let (dir, mut app, plan, grace, holy, _) = app_with_plan();
        let holy_index = app.listing_index_for_show_id(&holy).unwrap();
        app.outputs.push(crate::OutputWindow::blank(
            eframe::egui::ViewportId::from_hash_of("planner-live"),
        ));
        app.present_plan_slide(1, holy_index, 0);
        app.assign_output_source(0, Some(holy_index));
        let live_text = app.outputs[0].text.clone();
        let live_id = app.plan_live_item_id.clone();
        let ids = entry_ids(&app, &plan);
        let version = app.projects.as_ref().unwrap().projects[&plan].plan_version();
        let reply = app.apply_planner_edit(PlannerEdit::Move {
            plan_id: plan.clone(),
            version,
            entry_id: ids[1].clone(),
            to: 0,
        });
        assert!(matches!(reply, PlannerReply::Ok(_)));
        assert_eq!(app.outputs[0].text, live_text);
        assert_eq!(app.outputs[0].source.as_deref(), Some(holy.as_str()));
        assert_eq!(app.plan_live_item_id, live_id);
        assert_eq!(app.resolved_plan_live_index(&plan), Some(0));
        let next = app.plan_boundary_target(1);
        assert!(matches!(next, Some(Some((1, _, _)))));
        let _ = grace;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn removing_the_live_row_leaves_the_slide_and_drops_plan_follow() {
        let (dir, mut app, plan, grace, _, _) = app_with_plan();
        let grace_index = app.listing_index_for_show_id(&grace).unwrap();
        app.outputs.push(crate::OutputWindow::blank(
            eframe::egui::ViewportId::from_hash_of("planner-remove-live"),
        ));
        app.present_plan_slide(0, grace_index, 0);
        app.assign_output_source(0, Some(grace_index));
        let live_text = app.outputs[0].text.clone();
        let ids = entry_ids(&app, &plan);
        let version = app.projects.as_ref().unwrap().projects[&plan].plan_version();
        let reply = app.apply_planner_edit(PlannerEdit::Remove {
            plan_id: plan.clone(),
            version,
            entry_id: ids[0].clone(),
        });
        assert!(matches!(reply, PlannerReply::Ok(_)));
        assert_eq!(app.outputs[0].text, live_text);
        assert_eq!(app.outputs[0].source.as_deref(), Some(grace.as_str()));
        assert_eq!(app.resolved_plan_live_index(&plan), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stale_phone_edit_does_not_overwrite_the_booth() {
        let (dir, mut app, plan, _, _, vision) = app_with_plan();
        let version = app.projects.as_ref().unwrap().projects[&plan].plan_version();
        app.apply_plan_action(
            &plan,
            crate::plan_panel::PlanAction::AddShow(app.listing_index_for_show_id(&vision).unwrap()),
        );
        let after_booth = app.projects.as_ref().unwrap().projects[&plan].shows.len();
        let ids = entry_ids(&app, &plan);
        let reply = app.apply_planner_edit(PlannerEdit::Remove {
            plan_id: plan.clone(),
            version,
            entry_id: ids[0].clone(),
        });
        assert!(matches!(reply, PlannerReply::Stale { .. }));
        assert_eq!(
            app.projects.as_ref().unwrap().projects[&plan].shows.len(),
            after_booth
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn booth_undo_restores_a_phone_edit() {
        let (dir, mut app, plan, _, _, vision) = app_with_plan();
        let version = app.projects.as_ref().unwrap().projects[&plan].plan_version();
        let reply = app.apply_planner_edit(PlannerEdit::Add {
            plan_id: plan.clone(),
            version,
            show_id: vision,
            after_id: None,
        });
        assert!(matches!(reply, PlannerReply::Ok(_)));
        assert_eq!(
            app.projects.as_ref().unwrap().projects[&plan].shows.len(),
            3
        );
        assert!(app.apply_plan_history(false));
        assert_eq!(
            app.projects.as_ref().unwrap().projects[&plan].shows.len(),
            2
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn practice_refuses_phone_plan_writes() {
        let (dir, mut app, plan, _, _, vision) = app_with_plan();
        app.set_remote_enabled(true);
        assert!(app.start_practice());
        assert!(app.remote_server.is_none());
        let version = app.projects.as_ref().unwrap().projects[&plan].plan_version();
        let before = std::fs::read(dir.join("projects.json")).ok();
        let reply = app.apply_planner_edit(PlannerEdit::Add {
            plan_id: plan.clone(),
            version,
            show_id: vision,
            after_id: None,
        });
        assert!(matches!(reply, PlannerReply::Denied(_)));
        assert_eq!(
            app.projects.as_ref().unwrap().projects[&plan].shows.len(),
            2
        );
        if let Some(before) = before {
            assert_eq!(std::fs::read(dir.join("projects.json")).unwrap(), before);
        }
        let (tx, rx) = canticle_remote_server::planner::queued_planner();
        app.planner_edit_rx = Some(rx);
        let (reply_tx, mut reply_rx) = tokio::sync::oneshot::channel();
        tx.try_send(PlannerRequest {
            edit: PlannerEdit::Remove {
                plan_id: plan.clone(),
                version,
                entry_id: "missing".into(),
            },
            reply: reply_tx,
        })
        .unwrap();
        app.poll_planner_edits();
        assert!(matches!(
            reply_rx.try_recv().unwrap(),
            PlannerReply::Denied(_)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_phone_edit_for_another_plan_is_rejected_after_the_booth_switches() {
        let (dir, mut app, plan, _, _, vision) = app_with_plan();
        let paths = canticle_store::DataPaths {
            config_dir: dir.clone(),
            data_dir: dir.clone(),
        };
        let other = crate::library_actions::create_plan(&paths, "Evening").unwrap();
        crate::library_actions::add_show_to_plan(&paths, &other, &vision).unwrap();
        app.projects = Some(canticle_store::load_projects(&paths).unwrap());
        let version = app.projects.as_ref().unwrap().projects[&plan].plan_version();
        let ids = entry_ids(&app, &plan);
        app.selected_plan = Some(other.clone());
        let reply = app.apply_planner_edit(PlannerEdit::Remove {
            plan_id: plan.clone(),
            version,
            entry_id: ids[0].clone(),
        });
        assert!(matches!(reply, PlannerReply::Stale { .. }));
        assert_eq!(
            app.projects.as_ref().unwrap().projects[&other].shows.len(),
            1
        );
        assert_eq!(
            app.projects.as_ref().unwrap().projects[&plan].shows.len(),
            2
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn undo_then_another_edit_rejects_the_old_phone_version() {
        let (dir, mut app, plan, _, _, vision) = app_with_plan();
        let version = app.projects.as_ref().unwrap().projects[&plan].plan_version();
        let reply = app.apply_planner_edit(PlannerEdit::Add {
            plan_id: plan.clone(),
            version,
            show_id: vision.clone(),
            after_id: None,
        });
        assert!(matches!(reply, PlannerReply::Ok(_)));
        let phone_version = app.projects.as_ref().unwrap().projects[&plan].plan_version();
        assert!(app.apply_plan_history(false));
        let after_undo = app.projects.as_ref().unwrap().projects[&plan].plan_version();
        assert!(after_undo > phone_version);
        app.apply_plan_action(
            &plan,
            crate::plan_panel::PlanAction::AddShow(app.listing_index_for_show_id(&vision).unwrap()),
        );
        let ids = entry_ids(&app, &plan);
        let stale = app.apply_planner_edit(PlannerEdit::Remove {
            plan_id: plan.clone(),
            version: phone_version,
            entry_id: ids[0].clone(),
        });
        assert!(matches!(stale, PlannerReply::Stale { .. }));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_phone_reorder_keeps_the_unsaved_booth_draft() {
        let (dir, mut app, plan, _, _, _) = app_with_plan();
        let ids = entry_ids(&app, &plan);
        app.selected_plan_entry = Some(0);
        app.plan_panel.editor.for_entry = Some((plan.clone(), 0));
        app.plan_panel.editor.for_entry_id = Some(ids[0].clone());
        app.plan_panel.editor.name = "Opening hymn".into();
        app.plan_panel.editor.notes = "Band only".into();
        app.plan_panel.editor.length = "4:00".into();
        let version = app.projects.as_ref().unwrap().projects[&plan].plan_version();
        let reply = app.apply_planner_edit(PlannerEdit::Move {
            plan_id: plan.clone(),
            version,
            entry_id: ids[0].clone(),
            to: 1,
        });
        assert!(matches!(reply, PlannerReply::Ok(_)));
        assert_eq!(app.selected_plan_entry, Some(1));
        assert_eq!(app.plan_panel.editor.name, "Opening hymn");
        assert_eq!(app.plan_panel.editor.notes, "Band only");
        assert_eq!(app.plan_panel.editor.length, "4:00");
        assert_eq!(
            app.plan_panel.editor.for_entry_id.as_deref(),
            Some(ids[0].as_str())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn planner_sync_does_not_write_and_undo_survives_a_plan_reload() {
        let (dir, mut app, plan, _, _, _) = app_with_plan();
        let before = std::fs::read(dir.join("projects.json")).unwrap();
        let version = app.projects.as_ref().unwrap().projects[&plan].plan_version();
        app.sync_planner_state();
        let _ = app.planner_state_for_current();
        assert_eq!(std::fs::read(dir.join("projects.json")).unwrap(), before);
        assert_eq!(
            app.projects.as_ref().unwrap().projects[&plan].plan_version(),
            version
        );
        app.apply_plan_action(&plan, crate::plan_panel::PlanAction::AddPlaceholder);
        app.sync_planner_state();
        assert!(app.apply_plan_history(false));
        assert_eq!(
            app.projects.as_ref().unwrap().projects[&plan].shows.len(),
            2
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

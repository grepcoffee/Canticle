//! The iPad control page's app side: publishes the plan as slides and presents
//! the one tapped.

use std::time::{Duration, Instant};

use canticle_model::LayoutCursor;
use canticle_remote_server::control::{
    fingerprint, ControlCommand, ControlItem, ControlLive, ControlReply, ControlSlide, ControlState,
};
use eframe::egui;

use super::{category_color, practice, slide_group_label, slide_preview_text, theme, CanticleApp};

const CONTROL_COMMANDS_PER_FRAME: usize = 4;
const CONTROL_SYNC_EVERY: Duration = Duration::from_millis(500);

impl CanticleApp {
    /// The plan the page shows: the live one, else the one open on the computer.
    fn control_plan_id(&self) -> Option<String> {
        let projects = &self.projects.as_ref()?.projects;
        self.plan_live_entry
            .as_ref()
            .map(|(plan, _)| plan)
            .filter(|plan| projects.contains_key(*plan))
            .or(self.selected_plan.as_ref())
            .filter(|plan| projects.contains_key(*plan))
            .cloned()
    }

    /// One plan row as the page draws it. Taps are checked against a fresh copy.
    fn control_item(&mut self, plan_id: &str, index: usize) -> Option<ControlItem> {
        let entry = self.plan_entry(plan_id, index)?;
        if entry.is_hidden() {
            return None;
        }
        let mut item = ControlItem {
            entry_id: control_entry_id(&entry, index),
            title: entry
                .show_ref
                .name
                .clone()
                .unwrap_or_else(|| "Untitled".into()),
            kind: if entry.is_header() {
                "header".into()
            } else {
                "unavailable".into()
            },
            slides: Vec::new(),
        };
        if entry.is_header() || entry.is_placeholder() {
            return Some(item);
        }
        let Some(show) = self
            .listing_index_for_show_id(&entry.show_ref.id)
            .and_then(|show_index| self.plan_show(show_index))
        else {
            return Some(item);
        };
        let Some(cursor) = LayoutCursor::for_layout(&show, entry.layout_in(&show)) else {
            return Some(item);
        };
        item.kind = "song".into();
        item.slides = (0..cursor.len(&show))
            .filter_map(|position| {
                let resolved = cursor.resolve_at(&show, position)?;
                let section = slide_group_label(resolved.slide).map(str::to_owned);
                // Same colour as the slide grid on the computer.
                let color = resolved
                    .slide_data
                    .color
                    .as_ref()
                    .or(resolved.slide.color.as_ref())
                    .and_then(|color| egui::Color32::from_hex(color).ok())
                    .unwrap_or_else(|| {
                        section
                            .as_deref()
                            .map(category_color)
                            .unwrap_or(theme::PRIMARY_LIGHTER)
                    });
                let text = slide_preview_text(resolved.slide);
                Some(ControlSlide {
                    position,
                    fingerprint: fingerprint(section.as_deref(), &text),
                    section,
                    color: format!("#{:02x}{:02x}{:02x}", color.r(), color.g(), color.b()),
                    text,
                })
            })
            .collect();
        Some(item)
    }

    /// The plan slide the outputs are showing, if it is one.
    fn control_live(&self, plan_id: &str) -> Option<ControlLive> {
        let live_show = self.plan_live_show.as_deref()?;
        let index = self.validated_live_plan_entry(plan_id)?;
        let shows_it = |output: &&crate::OutputWindow| output.live_show_id() == Some(live_show);
        let position = self
            .preview_output_index()
            .and_then(|i| self.outputs.get(i))
            .filter(shows_it)
            .or_else(|| self.outputs.iter().find(shows_it))?
            .slide_index?;
        let entry = self
            .projects
            .as_ref()?
            .projects
            .get(plan_id)?
            .shows
            .get(index)?;
        Some(ControlLive {
            entry_id: control_entry_id(entry, index),
            position,
        })
    }

    pub(super) fn control_state_for_current(&mut self) -> ControlState {
        let Some(plan_id) = self.control_plan_id() else {
            return ControlState::default();
        };
        let Some((name, rows)) = self
            .projects
            .as_ref()
            .and_then(|projects| projects.projects.get(&plan_id))
            .map(|plan| (plan.name.clone(), plan.shows.len()))
        else {
            return ControlState::default();
        };
        let items = (0..rows)
            .filter_map(|index| self.control_item(&plan_id, index))
            .collect();
        ControlState {
            live: self.control_live(&plan_id),
            plan_name: Some(name),
            plan_id: Some(plan_id),
            items,
        }
    }

    pub(super) fn apply_control_command(&mut self, command: ControlCommand) -> ControlReply {
        if self.practice_active() || self.restore_running() {
            return ControlReply::Denied("The iPad cannot control the room right now.".into());
        }
        match command {
            ControlCommand::Clear => {
                self.clear_everything();
                ControlReply::Ok
            }
            ControlCommand::GoLive {
                plan_id,
                entry_id,
                position,
                fingerprint,
            } => self.control_go_live(plan_id, &entry_id, position, &fingerprint),
        }
    }

    /// Presents a tapped slide, only if it still reads as it did on the iPad.
    fn control_go_live(
        &mut self,
        plan_id: String,
        entry_id: &str,
        position: usize,
        tapped: &str,
    ) -> ControlReply {
        if self.control_plan_id().as_deref() != Some(plan_id.as_str()) {
            return ControlReply::Stale;
        }
        let Some((index, show_id)) = self
            .projects
            .as_ref()
            .and_then(|projects| projects.projects.get(&plan_id))
            .and_then(|plan| {
                plan.shows
                    .iter()
                    .enumerate()
                    .find(|(index, entry)| control_entry_id(entry, *index) == entry_id)
                    .map(|(index, entry)| (index, entry.show_ref.id.clone()))
            })
        else {
            return ControlReply::Stale;
        };
        let unchanged = self.control_item(&plan_id, index).is_some_and(|item| {
            item.slides
                .iter()
                .any(|slide| slide.position == position && slide.fingerprint == tapped)
        });
        let Some(show_index) = self.listing_index_for_show_id(&show_id) else {
            return ControlReply::Stale;
        };
        if !unchanged {
            return ControlReply::Stale;
        }
        if !self.flush_editor_or_set_aside(false) {
            return ControlReply::Denied("Finish the edit on the computer first.".into());
        }
        self.selected_plan = Some(plan_id);
        self.selected_plan_entry = Some(index);
        self.plan_scroll_to = Some(index);
        self.present_plan_slide(index, show_index, position);
        ControlReply::Ok
    }

    /// Applies queued iPad commands. Practice and a restore refuse them.
    pub(super) fn poll_control_commands(&mut self) -> bool {
        let blocked =
            self.restore_running() || !self.allow_output(practice::OutputPath::PhoneRemote);
        let Some(rx) = &mut self.control_rx else {
            return false;
        };
        if blocked {
            while let Ok(request) = rx.try_recv() {
                let _ = request.reply.send(ControlReply::Denied(
                    "The iPad cannot control the room right now.".into(),
                ));
            }
            return false;
        }
        let mut requests = Vec::with_capacity(CONTROL_COMMANDS_PER_FRAME);
        while requests.len() < CONTROL_COMMANDS_PER_FRAME {
            let Ok(request) = rx.try_recv() else { break };
            requests.push(request);
        }
        let more = requests.len() == CONTROL_COMMANDS_PER_FRAME;
        for request in requests {
            let reply = self.apply_control_command(request.command);
            // Published first: the page asks for the state as soon as it hears back.
            self.push_control_state();
            let _ = request.reply.send(reply);
        }
        more
    }

    /// Publishes the plan while a page is watching, no more than twice a second.
    pub(super) fn sync_control_state(&mut self) {
        let watched = self
            .remote_server
            .as_ref()
            .is_some_and(|server| server.hub.control_watched());
        if !watched
            || self
                .control_synced_at
                .is_some_and(|at| at.elapsed() < CONTROL_SYNC_EVERY)
        {
            return;
        }
        self.push_control_state();
    }

    fn push_control_state(&mut self) {
        if self.remote_server.is_none()
            || self.restore_running()
            || !self.allow_output(practice::OutputPath::PhoneRemote)
        {
            return;
        }
        self.control_synced_at = Some(Instant::now());
        let state = self.control_state_for_current();
        if let Some(server) = &self.remote_server {
            server.hub.push_control_state(state);
        }
    }
}

/// The row's stored id, or its place in the plan for rows that never got one.
fn control_entry_id(entry: &canticle_model::ProjectShowRef, index: usize) -> String {
    entry
        .plan_entry_id()
        .map_or_else(|| format!("row-{index}"), str::to_string)
}

#[cfg(test)]
mod tests {
    use crate::planner::tests::app_with_plan;
    use crate::CanticleApp;
    use canticle_remote_server::control::{
        ControlCommand, ControlItem, ControlReply, ControlState,
    };

    /// Puts an output on screen that follows the selected song.
    fn with_output(app: &mut CanticleApp, show_id: &str) {
        let index = app.listing_index_for_show_id(show_id).unwrap();
        app.select(index);
        let mut output =
            crate::OutputWindow::blank(eframe::egui::ViewportId::from_hash_of("control-output"));
        output.source = Some(show_id.to_string());
        app.outputs.push(output);
    }

    fn tap(state: &ControlState, item: &ControlItem, position: usize) -> ControlCommand {
        let slide = item
            .slides
            .iter()
            .find(|slide| slide.position == position)
            .unwrap();
        ControlCommand::GoLive {
            plan_id: state.plan_id.clone().unwrap(),
            entry_id: item.entry_id.clone(),
            position,
            fingerprint: slide.fingerprint.clone(),
        }
    }

    #[test]
    fn snapshot_lists_entries_and_slides() {
        let (dir, mut app, plan, _, _, _) = app_with_plan();
        let state = app.control_state_for_current();
        assert_eq!(state.plan_id.as_deref(), Some(plan.as_str()));
        assert_eq!(state.plan_name.as_deref(), Some("Sunday"));
        let titles: Vec<_> = state.items.iter().map(|item| item.title.as_str()).collect();
        assert_eq!(titles, ["Amazing Grace", "Holy Holy Holy"]);
        assert_eq!(state.items[0].kind, "song");
        assert_eq!(state.items[0].slides.len(), 1);
        assert!(state.items[0].slides[0].text.contains("Add your text"));
        assert!(state.items[0].slides[0].color.starts_with('#'));
        assert_eq!(state.live, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn go_live_presents_and_marks_live() {
        let (dir, mut app, _, grace, holy, _) = app_with_plan();
        with_output(&mut app, &grace);
        let state = app.control_state_for_current();
        let reply = app.apply_control_command(tap(&state, &state.items[1], 0));
        assert_eq!(reply, ControlReply::Ok);
        assert_eq!(app.outputs[0].live_show_id(), Some(holy.as_str()));
        assert!(app.outputs[0].text.contains("Add your text"));
        assert_eq!(app.selected_plan_entry, Some(1));
        let live = app.control_state_for_current().live.unwrap();
        assert_eq!(live.entry_id, state.items[1].entry_id);
        assert_eq!(live.position, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn edited_slide_is_stale_and_output_unchanged() {
        let (dir, mut app, _, grace, _, _) = app_with_plan();
        with_output(&mut app, &grace);
        let state = app.control_state_for_current();
        let shows = app.paths.as_ref().unwrap().shows_dir();
        let path = shows.join("Holy Holy Holy.show");
        let raw = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, raw.replace("Add your text", "New words for today")).unwrap();
        let before = app.outputs[0].text.clone();
        let reply = app.apply_control_command(tap(&state, &state.items[1], 0));
        assert_eq!(reply, ControlReply::Stale);
        assert_eq!(app.outputs[0].text, before);
        assert_eq!(app.plan_live_entry, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn same_song_twice_marks_only_tapped_row() {
        let (dir, mut app, plan, grace, _, _) = app_with_plan();
        let paths = app.paths.as_ref().unwrap().clone();
        crate::library_actions::add_show_to_plan(&paths, &plan, &grace).unwrap();
        app.projects = Some(canticle_store::load_projects(&paths).unwrap());
        with_output(&mut app, &grace);
        let state = app.control_state_for_current();
        assert_ne!(state.items[0].entry_id, state.items[2].entry_id);
        let reply = app.apply_control_command(tap(&state, &state.items[2], 0));
        assert_eq!(reply, ControlReply::Ok);
        let live = app.control_state_for_current().live.unwrap();
        assert_eq!(live.entry_id, state.items[2].entry_id);
        assert_eq!(app.selected_plan_entry, Some(2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn row_without_id_is_tappable() {
        let (dir, mut app, plan, grace, _, _) = app_with_plan();
        for row in &mut app
            .projects
            .as_mut()
            .unwrap()
            .projects
            .get_mut(&plan)
            .unwrap()
            .shows
        {
            row.extra.clear();
        }
        assert!(app.projects.as_ref().unwrap().projects[&plan].shows[1]
            .plan_entry_id()
            .is_none());
        with_output(&mut app, &grace);
        let state = app.control_state_for_current();
        assert_eq!(state.items[1].entry_id, "row-1");
        let reply = app.apply_control_command(tap(&state, &state.items[1], 0));
        assert_eq!(reply, ControlReply::Ok);
        let after = app.control_state_for_current();
        assert_eq!(after.live.unwrap().entry_id, after.items[1].entry_id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn other_plan_selected_still_presents_live_plan() {
        let (dir, mut app, plan, grace, _, _) = app_with_plan();
        with_output(&mut app, &grace);
        let state = app.control_state_for_current();
        assert_eq!(
            app.apply_control_command(tap(&state, &state.items[0], 0)),
            ControlReply::Ok
        );
        let paths = app.paths.as_ref().unwrap().clone();
        let other = crate::library_actions::create_plan(&paths, "Next week").unwrap();
        app.projects = Some(canticle_store::load_projects(&paths).unwrap());
        app.selected_plan = Some(other);
        let state = app.control_state_for_current();
        assert_eq!(state.plan_id.as_deref(), Some(plan.as_str()));
        assert_eq!(
            app.apply_control_command(tap(&state, &state.items[1], 0)),
            ControlReply::Ok
        );
        assert_eq!(app.selected_plan.as_deref(), Some(plan.as_str()));
        assert_eq!(app.plan_live_entry, Some((plan.clone(), 1)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clear_removes_live_marker() {
        let (dir, mut app, _, grace, _, _) = app_with_plan();
        with_output(&mut app, &grace);
        let state = app.control_state_for_current();
        app.apply_control_command(tap(&state, &state.items[1], 0));
        assert!(app.control_state_for_current().live.is_some());
        assert_eq!(
            app.apply_control_command(ControlCommand::Clear),
            ControlReply::Ok
        );
        assert!(app.outputs[0].text.is_empty());
        assert_eq!(app.control_state_for_current().live, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn practice_denies() {
        let (dir, mut app, _, _, _, _) = app_with_plan();
        app.set_remote_enabled(true);
        assert!(app.start_practice());
        let state = app.control_state_for_current();
        let reply = app.apply_control_command(tap(&state, &state.items[0], 0));
        assert!(matches!(reply, ControlReply::Denied(_)));
        assert!(matches!(
            app.apply_control_command(ControlCommand::Clear),
            ControlReply::Denied(_)
        ));
        app.set_remote_enabled(false);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

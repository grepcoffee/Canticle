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
        // An arrangement with nothing to show stays greyed.
        if !item.slides.is_empty() {
            item.kind = "song".into();
        }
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

    /// `claim` is asked last, right before the screen changes; false changes nothing.
    fn apply_control_command(
        &mut self,
        command: ControlCommand,
        claim: impl FnOnce() -> bool,
    ) -> ControlReply {
        if self.practice_active() || self.restore_running() {
            return ControlReply::Denied("The iPad cannot control the room right now.".into());
        }
        match command {
            ControlCommand::Clear => {
                if !claim() {
                    return ControlReply::Expired;
                }
                self.clear_everything();
                ControlReply::Ok
            }
            ControlCommand::GoLive {
                plan_id,
                entry_id,
                position,
                fingerprint,
            } => self.control_go_live(plan_id, &entry_id, position, &fingerprint, claim),
        }
    }

    /// Presents a tapped slide, only if it still reads as it did on the iPad.
    fn control_go_live(
        &mut self,
        plan_id: String,
        entry_id: &str,
        position: usize,
        tapped: &str,
        claim: impl FnOnce() -> bool,
    ) -> ControlReply {
        if self.control_plan_id().as_deref() != Some(plan_id.as_str()) {
            return ControlReply::Stale;
        }
        // Saved before the check: presenting saves the editor, so the card must be
        // compared with the words that would actually go up.
        if !self.flush_editor_or_set_aside(false) {
            return ControlReply::Denied("Finish the edit on the computer first.".into());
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
        if !claim() {
            return ControlReply::Expired;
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
            let claim = request.claim;
            // The UI may have stalled: a command the iPad gave up on is dropped.
            if claim.is_dead() {
                let _ = request.reply.send(ControlReply::Expired);
                continue;
            }
            let reply = self.apply_control_command(request.command, || claim.take());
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

/// The row's stored id. Rows that never got one are named by place and by what they
/// hold, so reordering them makes an old tap stale.
fn control_entry_id(entry: &canticle_model::ProjectShowRef, index: usize) -> String {
    entry.plan_entry_id().map_or_else(
        || {
            format!(
                "row-{index}-{}-{}",
                entry.show_ref.id,
                entry.layout.as_deref().unwrap_or_default()
            )
        },
        str::to_string,
    )
}

#[cfg(test)]
mod tests {
    use crate::planner::tests::app_with_plan;
    use crate::CanticleApp;
    use canticle_remote_server::control::{
        ControlCommand, ControlItem, ControlReply, ControlRequest, ControlState,
    };
    use std::time::Duration;

    impl CanticleApp {
        /// A tap the iPad is still waiting for.
        fn apply(&mut self, command: ControlCommand) -> ControlReply {
            self.apply_control_command(command, || true)
        }
    }

    /// Puts an output on screen that follows the selected song.
    fn with_output(app: &mut CanticleApp, show_id: &str) {
        let index = app.listing_index_for_show_id(show_id).unwrap();
        app.select(index);
        let mut output =
            crate::OutputWindow::blank(eframe::egui::ViewportId::from_hash_of("control-output"));
        output.source = Some(show_id.to_string());
        app.outputs.push(output);
    }

    /// Swaps the plan's two rows, both without stored ids.
    fn swap_rows_without_ids(app: &mut CanticleApp, plan: &str) {
        let shows = &mut app
            .projects
            .as_mut()
            .unwrap()
            .projects
            .get_mut(plan)
            .unwrap()
            .shows;
        shows.swap(0, 1);
    }

    fn strip_row_ids(app: &mut CanticleApp, plan: &str) {
        for row in &mut app
            .projects
            .as_mut()
            .unwrap()
            .projects
            .get_mut(plan)
            .unwrap()
            .shows
        {
            row.extra.clear();
        }
    }

    #[test]
    fn unsaved_editor_words_are_never_projected_by_a_stale_tap() {
        let (dir, mut app, _, grace, holy, _) = app_with_plan();
        with_output(&mut app, &grace);
        let state = app.control_state_for_current();
        app.select(app.listing_index_for_show_id(&holy).unwrap());
        let items = app.editbox.as_ref().unwrap().items().to_vec();
        let raw = serde_json::to_string(&items).unwrap();
        assert!(raw.contains("Add your text"));
        let edited: Vec<canticle_model::Item> =
            serde_json::from_str(&raw.replace("Add your text", "Not saved yet")).unwrap();
        app.editbox = Some(app.new_slide_editor(&edited));
        app.edit_mode = true;
        app.mark_editor_dirty();
        let before = app.outputs[0].text.clone();
        let reply = app.apply(tap(&state, &state.items[1], 0));
        assert_eq!(reply, ControlReply::Stale);
        assert_eq!(app.outputs[0].text, before);
        assert_eq!(app.plan_live_entry, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn abandoned_command_is_not_applied_when_the_ui_resumes() {
        let (dir, mut app, _, grace, _, _) = app_with_plan();
        with_output(&mut app, &grace);
        let state = app.control_state_for_current();
        let (tx, rx) = canticle_remote_server::control::queued_control();
        app.control_rx = Some(rx);
        let before = app.outputs[0].text.clone();
        let tapped = tap(&state, &state.items[1], 0);
        let (request, ticket, _answer) =
            ControlRequest::new(tapped.clone(), Duration::from_secs(60));
        assert!(tx.try_send(request).is_ok());
        drop(ticket);
        // Expired, though nobody has given it up yet.
        let (request, _ticket, mut answer) = ControlRequest::new(tapped.clone(), Duration::ZERO);
        assert!(tx.try_send(request).is_ok());
        app.poll_control_commands();
        assert_eq!(app.outputs[0].text, before);
        assert_eq!(app.plan_live_entry, None);
        assert_eq!(answer.try_recv(), Ok(ControlReply::Expired));

        let (request, _ticket, mut answer) = ControlRequest::new(tapped, Duration::from_secs(60));
        assert!(tx.try_send(request).is_ok());
        app.poll_control_commands();
        assert_eq!(answer.try_recv(), Ok(ControlReply::Ok));
        assert!(app.plan_live_entry.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn command_that_dies_while_being_checked_is_not_applied() {
        let (dir, mut app, _, grace, _, _) = app_with_plan();
        with_output(&mut app, &grace);
        let state = app.control_state_for_current();
        let before = app.outputs[0].text.clone();
        for command in [tap(&state, &state.items[1], 0), ControlCommand::Clear] {
            let reply = app.apply_control_command(command, || false);
            assert_eq!(reply, ControlReply::Expired);
            assert_eq!(app.outputs[0].text, before);
            assert_eq!(app.plan_live_entry, None);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reordered_rows_without_ids_make_an_old_tap_stale() {
        let (dir, mut app, plan, grace, _, _) = app_with_plan();
        strip_row_ids(&mut app, &plan);
        with_output(&mut app, &grace);
        let state = app.control_state_for_current();
        assert_eq!(state.items[0].slides, state.items[1].slides);
        swap_rows_without_ids(&mut app, &plan);
        let before = app.outputs[0].text.clone();
        let reply = app.apply(tap(&state, &state.items[0], 0));
        assert_eq!(reply, ControlReply::Stale);
        assert_eq!(app.outputs[0].text, before);
        assert_eq!(app.plan_live_entry, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn arrangement_without_slides_is_unavailable() {
        let (dir, mut app, _, _, _, _) = app_with_plan();
        let shows = app.paths.as_ref().unwrap().shows_dir();
        let (id, mut show) = canticle_store::load_show(&shows, "Holy Holy Holy").unwrap();
        for layout in show.layouts.values_mut() {
            layout.slides.clear();
        }
        canticle_store::save_show(&shows, &id, "Holy Holy Holy", &show).unwrap();
        app.plan_show_cache.clear();
        let state = app.control_state_for_current();
        assert_eq!(state.items[1].kind, "unavailable");
        assert!(state.items[1].slides.is_empty());
        assert_eq!(state.items[0].kind, "song");
        let _ = std::fs::remove_dir_all(&dir);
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
        let reply = app.apply(tap(&state, &state.items[1], 0));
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
        let reply = app.apply(tap(&state, &state.items[1], 0));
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
        let reply = app.apply(tap(&state, &state.items[2], 0));
        assert_eq!(reply, ControlReply::Ok);
        let live = app.control_state_for_current().live.unwrap();
        assert_eq!(live.entry_id, state.items[2].entry_id);
        assert_eq!(app.selected_plan_entry, Some(2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn row_without_id_is_tappable() {
        let (dir, mut app, plan, grace, _, _) = app_with_plan();
        strip_row_ids(&mut app, &plan);
        assert!(app.projects.as_ref().unwrap().projects[&plan].shows[1]
            .plan_entry_id()
            .is_none());
        with_output(&mut app, &grace);
        let state = app.control_state_for_current();
        assert!(state.items[1].entry_id.starts_with("row-1-"));
        let reply = app.apply(tap(&state, &state.items[1], 0));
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
        assert_eq!(app.apply(tap(&state, &state.items[0], 0)), ControlReply::Ok);
        let paths = app.paths.as_ref().unwrap().clone();
        let other = crate::library_actions::create_plan(&paths, "Next week").unwrap();
        app.projects = Some(canticle_store::load_projects(&paths).unwrap());
        app.selected_plan = Some(other);
        let state = app.control_state_for_current();
        assert_eq!(state.plan_id.as_deref(), Some(plan.as_str()));
        assert_eq!(app.apply(tap(&state, &state.items[1], 0)), ControlReply::Ok);
        assert_eq!(app.selected_plan.as_deref(), Some(plan.as_str()));
        assert_eq!(app.plan_live_entry, Some((plan.clone(), 1)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clear_removes_live_marker() {
        let (dir, mut app, _, grace, _, _) = app_with_plan();
        with_output(&mut app, &grace);
        let state = app.control_state_for_current();
        app.apply(tap(&state, &state.items[1], 0));
        assert!(app.control_state_for_current().live.is_some());
        assert_eq!(app.apply(ControlCommand::Clear), ControlReply::Ok);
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
        let reply = app.apply(tap(&state, &state.items[0], 0));
        assert!(matches!(reply, ControlReply::Denied(_)));
        assert!(matches!(
            app.apply(ControlCommand::Clear),
            ControlReply::Denied(_)
        ));
        app.set_remote_enabled(false);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

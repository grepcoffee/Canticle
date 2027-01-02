//! The iPad control page's app side: publishes the plan as slides and presents
//! the one tapped.

use std::time::{Duration, Instant};

use canticle_model::{LayoutCursor, Show};
use canticle_remote_server::control::{
    fingerprint, ControlCommand, ControlItem, ControlLive, ControlReply, ControlSlide, ControlState,
};
use eframe::egui;

use super::{
    category_color, live_commands::LiveCommand, next_slide::AdvanceTarget, practice,
    slide_group_label, slide_preview_text, theme, CanticleApp,
};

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
            title: control_title(&entry),
            kind: if entry.is_header() {
                "header".into()
            } else {
                "unavailable".into()
            },
            slides: Vec::new(),
            problem: None,
        };
        let (show, cursor) = match self.control_row_song(plan_id, index) {
            Ok(Some(song)) => song,
            Ok(None) => return Some(item),
            Err(problem) => {
                item.kind = "problem".into();
                item.problem = Some(format!("This song {problem}."));
                return Some(item);
            }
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

    /// The song a row presents, or why it cannot be had. `Ok(None)` for a row that
    /// holds none by design: a header, a placeholder or a hidden row.
    fn control_row_song(
        &mut self,
        plan_id: &str,
        index: usize,
    ) -> Result<Option<(Show, LayoutCursor)>, &'static str> {
        let Some(entry) = self.plan_entry(plan_id, index) else {
            return Ok(None);
        };
        if entry.is_header() || entry.is_placeholder() || entry.is_hidden() {
            return Ok(None);
        }
        let show_index = self
            .listing_index_for_show_id(&entry.show_ref.id)
            .ok_or("is not in the library on the computer")?;
        let show = self
            .plan_show(show_index)
            .ok_or("cannot be read on the computer")?;
        let cursor = LayoutCursor::for_layout(&show, entry.layout_in(&show))
            .filter(|cursor| {
                let slides = cursor.len(&show);
                slides == 0 || (0..slides).any(|i| cursor.resolve_at(&show, i).is_some())
            })
            .ok_or("has an arrangement the computer cannot read")?;
        Ok(Some((show, cursor)))
    }

    /// Drops the parsed copy of a row's song, so that it is read from its file again.
    /// For the songs an action is about to act on: a file can change without its size
    /// or time changing. Every other song is only checked by those.
    fn control_forget_row(&mut self, plan_id: &str, index: usize) {
        let name = self
            .plan_entry(plan_id, index)
            .and_then(|entry| self.listing_index_for_show_id(&entry.show_ref.id))
            .and_then(|show| self.listings.get(show))
            .map(|listing| listing.name.clone());
        if let Some(name) = name {
            self.plan_show_cache.remove(&name);
        }
    }

    /// The output the page reports: the preview's, else the first showing the live item.
    fn control_live_output(&self) -> Option<&crate::OutputWindow> {
        let live_show = self.plan_live_show.as_deref()?;
        let shows_it = |output: &&crate::OutputWindow| output.live_show_id() == Some(live_show);
        self.preview_output_index()
            .and_then(|i| self.outputs.get(i))
            .filter(shows_it)
            .or_else(|| self.outputs.iter().find(shows_it))
    }

    /// The plan slide on the projector, if it is one. This is the only definition of
    /// "live": the page marks it, and Next and Previous are taken only from it. The
    /// output must show the row's song, on the arrangement the row resolves to now,
    /// with the words that slide holds now. Anything changed on the computer since it
    /// was put up makes nothing live.
    fn control_live(&mut self, plan_id: &str) -> Option<ControlLive> {
        let index = self.validated_live_plan_entry(plan_id)?;
        let row = self.plan_entry(plan_id, index)?;
        if row.is_hidden() || row.is_header() || row.is_placeholder() {
            return None;
        }
        let show_index = self.listing_index_for_show_id(&row.show_ref.id)?;
        let show = self.plan_show(show_index)?;
        let cursor = LayoutCursor::for_layout(&show, row.layout_in(&show))?;
        let output = self.control_live_output()?;
        let position = output.slide_index?;
        let resolved = cursor.resolve_at(&show, position)?;
        let text = slide_preview_text(resolved.slide);
        if output.show_layout.as_ref() != Some(&cursor.layout_id)
            || output.slide_items != resolved.slide.items
            || output.text != text
        {
            return None;
        }
        let words = fingerprint(slide_group_label(resolved.slide), &text);
        Some(ControlLive {
            entry_id: control_entry_id(&row, index),
            position,
            stamp: fingerprint(
                Some(&cursor.layout_id),
                &format!("{}\n{words}", resolved.slide_data.id),
            ),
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
        // Presenting saves the editor, which would put unsaved words on screen even for
        // a tap that is then refused. Clear saves nothing.
        if command != ControlCommand::Clear && self.editor_dirty {
            return ControlReply::Denied("Finish the edit on the computer first.".into());
        }
        match command {
            ControlCommand::Next { plan_id, from } => self.control_step(&plan_id, from, 1, claim),
            ControlCommand::Previous { plan_id, from } => {
                self.control_step(&plan_id, from, -1, claim)
            }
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
        // Compare with the file itself, not a parsed copy that may no longer be readable.
        self.control_forget_row(&plan_id, index);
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
        if let Err(refused) = self.control_ready_arrangement(&plan_id, index, show_index) {
            return refused;
        }
        // An output still on this slide's earlier words would otherwise be left alone.
        for output in &mut self.outputs {
            if output.source.as_deref() == Some(show_id.as_str()) {
                output.needs_restore = true;
            }
        }
        self.selected_plan = Some(plan_id);
        self.selected_plan_entry = Some(index);
        self.plan_scroll_to = Some(index);
        self.present_plan_slide(index, show_index, position);
        ControlReply::Ok
    }

    /// Switches the row's arrangement before anything on screen moves. Clicking on the
    /// computer carries on with the old one when that fails; an iPad tap must not.
    fn control_ready_arrangement(
        &mut self,
        plan_id: &str,
        entry: usize,
        show_index: usize,
    ) -> Result<(), ControlReply> {
        let refused = || {
            ControlReply::Denied(
                "The computer could not switch the arrangement. Nothing was put up.".into(),
            )
        };
        self.try_apply_entry_layout(plan_id, entry, show_index)
            .map_err(|_| refused())?;
        if self.selected != Some(show_index) {
            return Ok(());
        }
        // The selected song may still hold an older arrangement than the cards show.
        let row = self.plan_entry(plan_id, entry).ok_or_else(refused)?;
        let show = self.plan_show(show_index).ok_or_else(refused)?;
        let wanted = LayoutCursor::for_layout(&show, row.layout_in(&show))
            .ok_or_else(refused)?
            .layout_id;
        let holds = |app: &Self| {
            app.current_cursor
                .as_ref()
                .is_some_and(|cursor| cursor.layout_id == wanted)
        };
        if !holds(self) {
            self.current_cursor = None;
            self.select(show_index);
        }
        if holds(self) {
            Ok(())
        } else {
            Err(refused())
        }
    }

    /// Stepping on the computer passes over a song it cannot get, which would put up
    /// one further on than the person meant. Reads each song between `from` and the one
    /// a step would land on, and refuses at the first that cannot be had.
    fn control_check_step(
        &mut self,
        plan_id: &str,
        from: usize,
        delta: i64,
    ) -> Result<(), ControlReply> {
        let count = self
            .projects
            .as_ref()
            .and_then(|projects| projects.projects.get(plan_id))
            .map_or(0, |plan| plan.shows.len());
        let rows: Vec<usize> = if delta > 0 {
            (from + 1..count).collect()
        } else {
            (0..from).rev().collect()
        };
        for row in rows {
            self.control_forget_row(plan_id, row);
            let song = self.control_row_song(plan_id, row).map_err(|problem| {
                let title = self
                    .plan_entry(plan_id, row)
                    .map(|entry| control_title(&entry))
                    .unwrap_or_default();
                ControlReply::Denied(format!(
                    "\u{201c}{title}\u{201d} {problem}. Nothing was put up. Tap a slide instead."
                ))
            })?;
            // The same test stepping uses for a slide it can land on.
            let lands = song.is_some_and(|(show, cursor)| {
                (0..cursor.len(&show)).any(|i| {
                    cursor
                        .resolve_at(&show, i)
                        .is_some_and(|slide| slide.slide_data.disabled != Some(true))
                })
            });
            if lands {
                break;
            }
        }
        Ok(())
    }

    /// Next or Previous, only from the slide the page showed, with the computer on it.
    fn control_step(
        &mut self,
        plan_id: &str,
        from: ControlLive,
        delta: i64,
        claim: impl FnOnce() -> bool,
    ) -> ControlReply {
        if self.control_plan_id().as_deref() != Some(plan_id) {
            return ControlReply::Stale;
        }
        if let Some(live) = self.validated_live_plan_entry(plan_id) {
            self.control_forget_row(plan_id, live);
        }
        if self.control_live(plan_id).as_ref() != Some(&from) {
            return ControlReply::Stale;
        }
        if self.selected_plan.as_deref() != Some(plan_id) {
            return ControlReply::Denied(
                "The computer has another plan open. Tap a slide instead.".into(),
            );
        }
        // Next on the computer steps its selected song, which need not be the live one.
        // `from` matched, so the output is on the row's arrangement.
        let on_live_slide = self
            .selected
            .and_then(|i| self.listings.get(i))
            .is_some_and(|listing| Some(&listing.id) == self.plan_live_show.as_ref())
            && self.current_cursor.as_ref().is_some_and(|cursor| {
                cursor.index == from.position
                    && self.control_live_output().is_some_and(|output| {
                        output.show_layout.as_ref() == Some(&cursor.layout_id)
                    })
            });
        if !on_live_slide {
            return ControlReply::Denied(
                "The computer is on a different slide. Tap a slide instead.".into(),
            );
        }
        if self.recording_slide_timings() {
            return ControlReply::Denied(
                "The computer is recording slide timings. Tap a slide instead.".into(),
            );
        }
        let Some(from_entry) = self.resolved_plan_live_index(plan_id) else {
            return ControlReply::Stale;
        };
        let mut target = self.advance_target(delta);
        // Anything but another slide of this song leaves it.
        if !matches!(target, Some(AdvanceTarget::Slide { .. })) {
            if let Err(refused) = self.control_check_step(plan_id, from_entry, delta) {
                return refused;
            }
            // Worked out again from the files just read.
            target = self.advance_target(delta);
        }
        if !claim() {
            return ControlReply::Expired;
        }
        match target {
            // Into another item: switch its arrangement first, then present exactly that
            // slide. Working the step out again afterwards could land somewhere else.
            Some(AdvanceTarget::Plan {
                entry,
                show_index,
                position,
            }) => {
                if let Err(refused) = self.control_ready_arrangement(plan_id, entry, show_index) {
                    return refused;
                }
                self.plan_scroll_to = Some(entry);
                self.present_plan_slide(entry, show_index, position);
            }
            _ => self.apply_live_command(if delta > 0 {
                LiveCommand::Next
            } else {
                LiveCommand::Previous
            }),
        }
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

fn control_title(entry: &canticle_model::ProjectShowRef) -> String {
    entry
        .show_ref
        .name
        .clone()
        .unwrap_or_else(|| "Untitled".into())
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
        assert!(matches!(reply, ControlReply::Denied(_)), "{reply:?}");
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

    /// Adds an "alt" arrangement to a show on disk whose one slide reads `words`.
    fn add_arrangement(app: &CanticleApp, name: &str, words: &str) {
        let shows = app.paths.as_ref().unwrap().shows_dir();
        let (id, mut show) = canticle_store::load_show(&shows, name).unwrap();
        let mut layout = show.layouts[&show.settings.active_layout].clone();
        let raw = serde_json::to_string(&show.slides[&layout.slides[0].id]).unwrap();
        let slide = serde_json::from_str(&raw.replace("Add your text", words)).unwrap();
        show.slides.insert("alt-slide".into(), slide);
        layout.slides[0].id = "alt-slide".into();
        show.layouts.insert("alt".into(), layout);
        canticle_store::save_show(&shows, &id, name, &show).unwrap();
    }

    #[test]
    fn unsaved_edit_of_the_projected_slide_is_not_put_up_by_its_old_card() {
        let (dir, mut app, _, grace, _, _) = app_with_plan();
        with_output(&mut app, &grace);
        let state = app.control_state_for_current();
        assert_eq!(app.apply(tap(&state, &state.items[1], 0)), ControlReply::Ok);
        let state = app.control_state_for_current();
        let items = app.editbox.as_ref().unwrap().items().to_vec();
        let raw = serde_json::to_string(&items).unwrap();
        assert!(raw.contains("Add your text"));
        let edited: Vec<canticle_model::Item> =
            serde_json::from_str(&raw.replace("Add your text", "Not saved yet")).unwrap();
        app.editbox = Some(app.new_slide_editor(&edited));
        app.edit_mode = true;
        app.mark_editor_dirty();
        let path = app.paths.as_ref().unwrap().shows_dir();
        let path = path.join("Holy Holy Holy.show");
        let file = std::fs::read(&path).unwrap();
        let before = app.outputs[0].text.clone();
        let reply = app.apply(tap(&state, &state.items[1], 0));
        assert_eq!(
            reply,
            ControlReply::Denied("Finish the edit on the computer first.".into())
        );
        assert_eq!(app.outputs[0].text, before);
        assert!(app.editor_dirty && app.edit_mode);
        assert_eq!(std::fs::read(&path).unwrap(), file);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn arrangement_that_cannot_be_switched_puts_nothing_up() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, mut app, plan, grace, _, _) = app_with_plan();
        add_arrangement(&app, "Holy Holy Holy", "Other arrangement");
        app.projects
            .as_mut()
            .unwrap()
            .projects
            .get_mut(&plan)
            .unwrap()
            .shows[1]
            .layout = Some("alt".into());
        with_output(&mut app, &grace);
        let state = app.control_state_for_current();
        assert_eq!(app.apply(tap(&state, &state.items[0], 0)), ControlReply::Ok);
        let shows = app.paths.as_ref().unwrap().shows_dir();
        let writable = std::fs::metadata(&shows).unwrap().permissions();
        std::fs::set_permissions(&shows, std::fs::Permissions::from_mode(0o555)).unwrap();
        let before = app.outputs[0].text.clone();
        let reply = app.apply(tap(&state, &state.items[1], 0));
        std::fs::set_permissions(&shows, writable).unwrap();
        assert!(matches!(reply, ControlReply::Denied(_)), "{reply:?}");
        assert_eq!(app.outputs[0].source.as_deref(), Some(grace.as_str()));
        assert_eq!(app.outputs[0].slide_index, Some(0));
        assert_eq!(app.outputs[0].text, before);
        assert_eq!(app.plan_live_entry, Some((plan, 0)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tap_puts_up_the_cards_words_when_the_selected_song_is_on_an_old_arrangement() {
        let (dir, mut app, _, grace, holy, _) = app_with_plan();
        add_arrangement(&app, "Holy Holy Holy", "Other arrangement");
        with_output(&mut app, &grace);
        app.select(app.listing_index_for_show_id(&holy).unwrap());
        // The arrangement changes on disk while the computer still holds the old one.
        let shows = app.paths.as_ref().unwrap().shows_dir();
        let (id, mut show) = canticle_store::load_show(&shows, "Holy Holy Holy").unwrap();
        show.settings.active_layout = "alt".into();
        canticle_store::save_show(&shows, &id, "Holy Holy Holy", &show).unwrap();
        app.plan_show_cache.clear();
        let state = app.control_state_for_current();
        assert!(state.items[1].slides[0].text.contains("Other arrangement"));
        assert_eq!(app.apply(tap(&state, &state.items[1], 0)), ControlReply::Ok);
        assert!(
            app.outputs[0].text.contains("Other arrangement"),
            "{}",
            app.outputs[0].text
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Next or Previous as the page sends it: with the live slide it was showing.
    fn step(state: &ControlState, delta: i64) -> ControlCommand {
        let plan_id = state.plan_id.clone().unwrap();
        let from = state.live.clone().unwrap();
        if delta > 0 {
            ControlCommand::Next { plan_id, from }
        } else {
            ControlCommand::Previous { plan_id, from }
        }
    }

    /// Amazing Grace live from row 0, and the state the page then holds.
    fn first_row_live(app: &mut CanticleApp, grace: &str) -> ControlState {
        with_output(app, grace);
        let state = app.control_state_for_current();
        assert_eq!(app.apply(tap(&state, &state.items[0], 0)), ControlReply::Ok);
        app.control_state_for_current()
    }

    #[test]
    fn next_and_previous_move_from_the_slide_the_ipad_showed() {
        let (dir, mut app, _, grace, holy, _) = app_with_plan();
        let state = first_row_live(&mut app, &grace);
        assert_eq!(app.apply(step(&state, 1)), ControlReply::Ok);
        assert_eq!(app.outputs[0].live_show_id(), Some(holy.as_str()));
        let state = app.control_state_for_current();
        assert_eq!(app.apply(step(&state, -1)), ControlReply::Ok);
        assert_eq!(app.outputs[0].live_show_id(), Some(grace.as_str()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn next_is_refused_when_late_or_from_an_old_live_slide() {
        let (dir, mut app, _, grace, holy, _) = app_with_plan();
        let old = first_row_live(&mut app, &grace);
        assert_eq!(
            app.apply_control_command(step(&old, 1), || false),
            ControlReply::Expired
        );
        assert_eq!(app.outputs[0].live_show_id(), Some(grace.as_str()));
        assert_eq!(app.apply(step(&old, 1)), ControlReply::Ok);
        // A second press from the same picture must not move twice.
        assert_eq!(app.apply(step(&old, 1)), ControlReply::Stale);
        assert_eq!(app.outputs[0].live_show_id(), Some(holy.as_str()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn next_is_refused_while_the_computer_is_somewhere_else() {
        let (dir, mut app, plan, grace, _, vision) = app_with_plan();
        let state = first_row_live(&mut app, &grace);
        let before = app.outputs[0].text.clone();
        let refused = |app: &mut CanticleApp| {
            let reply = app.apply(step(&state, 1));
            assert!(matches!(reply, ControlReply::Denied(_)), "{reply:?}");
            assert_eq!(app.outputs[0].live_show_id(), Some(grace.as_str()));
            assert_eq!(app.outputs[0].text, before);
        };
        app.mark_editor_dirty();
        refused(&mut app);
        assert!(app.editor_dirty);
        app.editor_dirty = false;
        app.select(app.listing_index_for_show_id(&vision).unwrap());
        refused(&mut app);
        app.select(app.listing_index_for_show_id(&grace).unwrap());
        // Another plan open: its idea of the next item is not what the iPad lists.
        let paths = app.paths.as_ref().unwrap().clone();
        let other = crate::library_actions::create_plan(&paths, "Next week").unwrap();
        app.projects = Some(canticle_store::load_projects(&paths).unwrap());
        app.selected_plan = Some(other);
        refused(&mut app);
        app.selected_plan = Some(plan);
        assert_eq!(app.apply(step(&state, 1)), ControlReply::Ok);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn next_into_the_same_song_on_another_arrangement_shows_that_arrangement() {
        let (dir, mut app, plan, grace, _, _) = app_with_plan();
        add_arrangement(&app, "Amazing Grace", "Other arrangement");
        let paths = app.paths.as_ref().unwrap().clone();
        crate::library_actions::add_show_to_plan(&paths, &plan, &grace).unwrap();
        app.projects = Some(canticle_store::load_projects(&paths).unwrap());
        let rows = &mut app
            .projects
            .as_mut()
            .unwrap()
            .projects
            .get_mut(&plan)
            .unwrap()
            .shows;
        let shows = paths.shows_dir();
        let (_, show) = canticle_store::load_show(&shows, "Amazing Grace").unwrap();
        rows[0].layout = Some(show.settings.active_layout.clone());
        rows[2].layout = Some("alt".into());
        rows.swap(1, 2);
        let state = first_row_live(&mut app, &grace);
        assert_eq!(app.apply(step(&state, 1)), ControlReply::Ok);
        assert!(app.outputs[0].text.contains("Other arrangement"));
        assert_eq!(app.plan_live_entry, Some((plan, 1)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn next_into_an_arrangement_that_cannot_be_switched_puts_nothing_up() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, mut app, plan, grace, _, _) = app_with_plan();
        add_arrangement(&app, "Holy Holy Holy", "Other arrangement");
        app.projects
            .as_mut()
            .unwrap()
            .projects
            .get_mut(&plan)
            .unwrap()
            .shows[1]
            .layout = Some("alt".into());
        let state = first_row_live(&mut app, &grace);
        let shows = app.paths.as_ref().unwrap().shows_dir();
        let writable = std::fs::metadata(&shows).unwrap().permissions();
        std::fs::set_permissions(&shows, std::fs::Permissions::from_mode(0o555)).unwrap();
        let before = app.outputs[0].text.clone();
        let reply = app.apply(step(&state, 1));
        std::fs::set_permissions(&shows, writable).unwrap();
        assert!(matches!(reply, ControlReply::Denied(_)), "{reply:?}");
        assert_eq!(app.outputs[0].source.as_deref(), Some(grace.as_str()));
        assert_eq!(app.outputs[0].text, before);
        assert_eq!(app.plan_live_entry, Some((plan, 0)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn next_does_not_jump_over_a_song_that_cannot_be_read() {
        let (dir, mut app, plan, grace, _, vision) = app_with_plan();
        crate::library_actions::add_show_to_plan(app.paths.as_ref().unwrap(), &plan, &vision)
            .unwrap();
        app.projects = Some(canticle_store::load_projects(app.paths.as_ref().unwrap()).unwrap());
        let state = first_row_live(&mut app, &grace);
        let shows = app.paths.as_ref().unwrap().shows_dir();
        let holy = std::fs::read_dir(&shows)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.to_string_lossy().contains("Holy Holy Holy"))
            .unwrap();
        std::fs::write(holy, "not a show").unwrap();
        let before = app.outputs[0].text.clone();
        let reply = app.apply(step(&state, 1));
        assert!(matches!(reply, ControlReply::Denied(_)), "{reply:?}");
        assert_eq!(app.outputs[0].source.as_deref(), Some(grace.as_str()));
        assert_eq!(app.outputs[0].text, before);
        assert_eq!(app.plan_live_entry, Some((plan, 0)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn rows<'a>(
        app: &'a mut CanticleApp,
        plan: &str,
    ) -> &'a mut Vec<canticle_model::ProjectShowRef> {
        &mut app
            .projects
            .as_mut()
            .unwrap()
            .projects
            .get_mut(plan)
            .unwrap()
            .shows
    }

    /// A live plan whose rows never got ids, where only their places identify them.
    fn forget_row_ids(app: &mut CanticleApp, plan: &str) {
        strip_row_ids(app, plan);
        app.plan_live_item_id = None;
    }

    /// The plan as Amazing Grace, Amazing Grace on "alt", Holy Holy Holy.
    fn grace_twice(app: &mut CanticleApp, plan: &str, grace: &str) {
        add_arrangement(app, "Amazing Grace", "Other arrangement");
        let paths = app.paths.as_ref().unwrap().clone();
        crate::library_actions::add_show_to_plan(&paths, plan, grace).unwrap();
        app.projects = Some(canticle_store::load_projects(&paths).unwrap());
        let (_, show) = canticle_store::load_show(&paths.shows_dir(), "Amazing Grace").unwrap();
        let rows = rows(app, plan);
        rows[0].layout = Some(show.settings.active_layout.clone());
        rows[2].layout = Some("alt".into());
        rows.swap(1, 2);
    }

    /// Nothing is marked live, and neither step from the old picture moves the projector.
    fn assert_not_live(app: &mut CanticleApp, old: &ControlState) {
        assert_eq!(app.control_state_for_current().live, None);
        let before = app.outputs[0].text.clone();
        for delta in [1, -1] {
            assert_eq!(app.apply(step(old, delta)), ControlReply::Stale);
            assert_eq!(app.outputs[0].text, before);
        }
    }

    #[test]
    fn changing_the_live_rows_arrangement_unmarks_it_and_refuses_next() {
        let (dir, mut app, plan, grace, _, _) = app_with_plan();
        add_arrangement(&app, "Amazing Grace", "Other arrangement");
        let state = first_row_live(&mut app, &grace);
        rows(&mut app, &plan)[0].layout = Some("alt".into());
        assert_not_live(&mut app, &state);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn same_song_twice_is_live_only_on_the_arrangement_projected() {
        let (dir, mut app, plan, grace, _, _) = app_with_plan();
        grace_twice(&mut app, &plan, &grace);
        with_output(&mut app, &grace);
        let state = app.control_state_for_current();
        assert_eq!(app.apply(tap(&state, &state.items[1], 0)), ControlReply::Ok);
        let state = app.control_state_for_current();
        let live = state.live.clone().unwrap();
        assert_eq!(live.entry_id, state.items[1].entry_id);
        let active = rows(&mut app, &plan)[0].layout.clone();
        rows(&mut app, &plan)[1].layout = active;
        assert_not_live(&mut app, &state);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reordering_the_live_row_keeps_it_marked() {
        let (dir, mut app, plan, grace, _, _) = app_with_plan();
        grace_twice(&mut app, &plan, &grace);
        let state = first_row_live(&mut app, &grace);
        rows(&mut app, &plan).swap(0, 1);
        assert_eq!(app.control_state_for_current().live, state.live);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn removing_the_live_row_does_not_mark_the_other_arrangement() {
        for ids in [true, false] {
            let (dir, mut app, plan, grace, _, _) = app_with_plan();
            grace_twice(&mut app, &plan, &grace);
            let state = first_row_live(&mut app, &grace);
            if !ids {
                forget_row_ids(&mut app, &plan);
            }
            rows(&mut app, &plan).remove(0);
            assert_not_live(&mut app, &state);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn reordered_rows_without_ids_do_not_mark_the_other_arrangement() {
        let (dir, mut app, plan, grace, _, _) = app_with_plan();
        grace_twice(&mut app, &plan, &grace);
        let state = first_row_live(&mut app, &grace);
        forget_row_ids(&mut app, &plan);
        rows(&mut app, &plan).swap(0, 1);
        assert_not_live(&mut app, &state);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn late_next_is_refused_once_the_computer_projects_another_arrangement() {
        let (dir, mut app, plan, grace, _, _) = app_with_plan();
        add_arrangement(&app, "Amazing Grace", "Other arrangement");
        let old = first_row_live(&mut app, &grace);
        rows(&mut app, &plan)[0].layout = Some("alt".into());
        let show_index = app.listing_index_for_show_id(&grace).unwrap();
        app.present_plan_slide(0, show_index, 0);
        assert!(app.outputs[0].text.contains("Other arrangement"));
        let before = app.outputs[0].text.clone();
        assert_eq!(app.apply(step(&old, 1)), ControlReply::Stale);
        assert_eq!(app.outputs[0].text, before);
        assert!(app.control_state_for_current().live.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saved_words_not_yet_projected_are_not_live_until_tapped() {
        let (dir, mut app, _, grace, _, _) = app_with_plan();
        let old = first_row_live(&mut app, &grace);
        let shows = app.paths.as_ref().unwrap().shows_dir();
        let path = shows.join("Amazing Grace.show");
        let raw = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, raw.replace("Add your text", "New words for today")).unwrap();
        app.plan_show_cache.clear();
        assert_not_live(&mut app, &old);
        let state = app.control_state_for_current();
        assert_eq!(app.apply(tap(&state, &state.items[0], 0)), ControlReply::Ok);
        assert!(
            app.outputs[0].text.contains("New words for today"),
            "{}",
            app.outputs[0].text
        );
        assert!(app.control_state_for_current().live.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Takes a song out of the library index, leaving its plan row behind.
    fn unindex(app: &mut CanticleApp, show_id: &str) {
        let index = app.listing_index_for_show_id(show_id).unwrap();
        app.listings.remove(index);
        app.selected = None;
        app.current_cursor = None;
    }

    /// Adds Be Thou My Vision as the plan's third row.
    fn add_vision(app: &mut CanticleApp, plan: &str, vision: &str) {
        let paths = app.paths.as_ref().unwrap().clone();
        crate::library_actions::add_show_to_plan(&paths, plan, vision).unwrap();
        app.projects = Some(canticle_store::load_projects(&paths).unwrap());
    }

    #[test]
    fn a_song_missing_from_the_library_stops_stepping_instead_of_being_skipped() {
        for (start, delta) in [(0, 1), (2, -1)] {
            let (dir, mut app, plan, grace, holy, vision) = app_with_plan();
            add_vision(&mut app, &plan, &vision);
            unindex(&mut app, &holy);
            let live = if start == 0 { &grace } else { &vision };
            with_output(&mut app, live);
            let state = app.control_state_for_current();
            assert_eq!(state.items[1].kind, "problem");
            assert_eq!(
                app.apply(tap(&state, &state.items[start], 0)),
                ControlReply::Ok
            );
            let state = app.control_state_for_current();
            let before = app.outputs[0].text.clone();
            let reply = app.apply(step(&state, delta));
            assert!(
                matches!(&reply, ControlReply::Denied(why) if why.contains("Holy Holy Holy")),
                "{reply:?}"
            );
            assert_eq!(app.outputs[0].live_show_id(), Some(live.as_str()));
            assert_eq!(app.outputs[0].text, before);
            assert_eq!(app.plan_live_entry, Some((plan, start)));
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn a_missing_last_song_is_reported_rather_than_ignored() {
        let (dir, mut app, _, grace, holy, _) = app_with_plan();
        unindex(&mut app, &holy);
        let state = first_row_live(&mut app, &grace);
        let reply = app.apply(step(&state, 1));
        assert!(matches!(reply, ControlReply::Denied(_)), "{reply:?}");
        assert_eq!(app.outputs[0].live_show_id(), Some(grace.as_str()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Marks a song's parsed copy, so a reread from disk would show.
    fn mark_cached(app: &mut CanticleApp, name: &str) {
        app.plan_show_cache.get_mut(name).unwrap().1.name = "not reread".into();
    }

    fn still_cached(app: &CanticleApp, name: &str) -> bool {
        app.plan_show_cache[name].1.name == "not reread"
    }

    #[test]
    fn taps_and_steps_reread_only_the_songs_they_need() {
        let (dir, mut app, plan, grace, holy, vision) = app_with_plan();
        add_vision(&mut app, &plan, &vision);
        let state = first_row_live(&mut app, &grace);
        mark_cached(&mut app, "Be Thou My Vision");
        assert_eq!(app.apply(step(&state, 1)), ControlReply::Ok);
        assert_eq!(app.outputs[0].live_show_id(), Some(holy.as_str()));
        app.control_state_for_current();
        assert!(still_cached(&app, "Be Thou My Vision"));
        let state = app.control_state_for_current();
        assert_eq!(app.apply(tap(&state, &state.items[0], 0)), ControlReply::Ok);
        app.control_state_for_current();
        assert!(still_cached(&app, "Be Thou My Vision"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Rewrites a song's words, keeping the file's modified time.
    fn rewrite_keeping_time(app: &CanticleApp, name: &str, words: &str) {
        let shows = app.paths.as_ref().unwrap().shows_dir();
        let path = shows.join(format!("{name}.show"));
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, raw.replace("Add your text", words)).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
    }

    #[test]
    fn a_changed_size_is_noticed_when_the_modified_time_is_not() {
        let (dir, mut app, _, _, _, _) = app_with_plan();
        app.control_state_for_current();
        rewrite_keeping_time(&app, "Holy Holy Holy", "Longer words for today");
        let state = app.control_state_for_current();
        assert!(state.items[1].slides[0].text.contains("Longer words"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Same size and time as before: only reading the file shows the change.
    const SAME_LENGTH: &str = "Add new texts";

    #[test]
    fn a_step_puts_up_the_targets_words_as_saved_now() {
        let (dir, mut app, _, grace, _, _) = app_with_plan();
        let state = first_row_live(&mut app, &grace);
        rewrite_keeping_time(&app, "Holy Holy Holy", SAME_LENGTH);
        assert_eq!(app.apply(step(&state, 1)), ControlReply::Ok);
        assert!(app.outputs[0].text.contains(SAME_LENGTH));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_step_from_words_since_changed_is_stale() {
        let (dir, mut app, _, grace, _, _) = app_with_plan();
        let state = first_row_live(&mut app, &grace);
        rewrite_keeping_time(&app, "Amazing Grace", SAME_LENGTH);
        let before = app.outputs[0].text.clone();
        assert_eq!(app.apply(step(&state, 1)), ControlReply::Stale);
        assert_eq!(app.outputs[0].text, before);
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

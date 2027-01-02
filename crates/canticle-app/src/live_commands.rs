//! One command boundary for live cue, next, previous, group jumps and clear.
//!
//! Keyboard, clicker, on-screen buttons, remote, macros and MIDI all enter through
//! [`CanticleApp::apply_live_command`]. Input-specific guards stay at the call site
//! so this extract does not change behaviour.
//!
//! Known inconsistencies, left as they are:
//! - Menu and MIDI Next/Previous run only while presenting (`!edit_mode` and no
//!   focused text field). Keyboard and clicker also skip when Settings, Remote or
//!   Planning Center is open. Macros, remote and on-screen buttons do not use those
//!   gates.
//! - The right-panel transport disables Next on the last slide of the current show,
//!   even when continuous plan mode would advance into the next item. Presenter-mode
//!   Next stays enabled whenever a show is selected.
//! - The phone remote can Next/Previous only; it cannot cue a slide or clear.
//! - Clear All from Shift+Esc uses the Esc guard and cooldown. Menu, MIDI, macros
//!   and on-screen Clear All call [`CanticleApp::clear_everything`] immediately.
//! - MIDI Next/Previous/Clear go through menu commands, so they inherit the menu
//!   presenting gate and Presenter-mode allow list.
//! - Plain Esc from a clicker's start/stop button never clears.

use super::{show_keys, CanticleApp, ClearLayer};
use eframe::egui;

/// A live-service command. Cue jumps to a layout position; Next/Previous step;
/// Clear takes one layer off; ClearAll is ProPresenter's Clear All.
/// PresentCued puts the cue pad on screen; ReturnToPlan restores the saved plan slide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LiveCommand {
    Cue(usize),
    Next,
    Previous,
    Clear(ClearLayer),
    ClearAll,
    PresentCued,
    ReturnToPlan,
}

impl CanticleApp {
    /// Apply one live command. Callers keep their own gates (edit mode, restore,
    /// Esc cooldown, disabled buttons) and only invoke this when the input should run.
    pub(crate) fn apply_live_command(&mut self, command: LiveCommand) {
        record_live_command(command);
        match command {
            LiveCommand::Cue(position) => self.goto_slide(position),
            LiveCommand::Next => self.next_slide_or_part(1),
            LiveCommand::Previous => self.next_slide_or_part(-1),
            LiveCommand::Clear(layer) => self.clear_outputs(layer),
            LiveCommand::ClearAll => self.clear_everything(),
            LiveCommand::PresentCued => self.present_cued(),
            LiveCommand::ReturnToPlan => self.return_to_plan(),
        }
    }

    /// A split verse that is live steps through its parts, and holds at either end rather
    /// than move the show hidden behind it.
    fn next_slide_or_part(&mut self, delta: i64) {
        match self.verse_step(delta as isize) {
            Some(true) => self.step_verse_part(delta as isize),
            Some(false) => {}
            None => self.move_slide(delta),
        }
    }

    /// Show-mode slide and group keys stay quiet in Edit, on full-page panels, in a
    /// text field, and while a modal prompt from the previous frame is still open.
    fn live_show_keys_allowed(&self, ui: &egui::Ui) -> bool {
        !self.edit_mode
            && !self.show_settings
            && !self.show_remote
            && !self.show_pco
            && !ui.ctx().text_edit_focused()
            && ui.ctx().memory(|m| m.top_modal_layer().is_none())
    }

    /// Arrows, and Page Down / Page Up from a presentation clicker. Smart's song follow
    /// takes the page keys first, to step within the song it is listening to.
    pub(super) fn handle_show_slide_keys(&mut self, ui: &mut egui::Ui) {
        if self.live_show_keys_allowed(ui) {
            for (key, action) in show_keys::SLIDE_KEYS {
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key)) {
                    self.apply_live_command(if action == show_keys::ShowKey::Next {
                        LiveCommand::Next
                    } else {
                        LiveCommand::Previous
                    });
                }
            }
        }
    }

    /// C, V and B jump to the current song's Chorus, Verse and Bridge groups.
    /// Repeated presses cycle later groups of that kind. A missing group does nothing.
    pub(super) fn handle_show_group_keys(&mut self, ui: &mut egui::Ui) {
        if self.live_show_keys_allowed(ui) {
            for (key, group) in show_keys::GROUP_KEYS {
                if ui.input_mut(|i| show_keys::consume_unmodified_key(i, key)) {
                    if let Some(position) = self.group_jump_position(group) {
                        self.apply_live_command(LiveCommand::Cue(position));
                    }
                }
            }
        }
    }

    fn group_jump_position(&self, group: show_keys::SongGroup) -> Option<usize> {
        let show_index = self.selected?;
        let Ok(paths) = &self.paths else {
            return None;
        };
        let listing = self.listings.get(show_index)?;
        let (_, show) = canticle_store::load_show(&paths.shows_dir(), &listing.name).ok()?;
        let cursor = self.current_cursor.as_ref()?;
        let slides: Vec<_> = (0..cursor.len(&show))
            .map(|i| {
                cursor.resolve_at(&show, i).map_or_else(
                    || show_keys::slide_group(None, None),
                    |resolved| {
                        show_keys::slide_group(
                            resolved.slide.group.as_deref(),
                            resolved.slide.global_group.as_deref(),
                        )
                    },
                )
            })
            .collect();
        show_keys::next_group_jump(&slides, cursor.index, group)
    }

    /// Shift+Esc = Clear All in Show mode, once nothing else on screen has used Esc.
    /// Plain Esc never clears.
    pub(super) fn handle_show_clear_all(
        &mut self,
        ui: &mut egui::Ui,
        esc_pressed: bool,
        esc_guard: show_keys::EscGuard,
    ) {
        if esc_pressed && !self.restore_running() {
            let consumed = !ui.input(|i| i.key_pressed(show_keys::CLEAR_ALL_KEY));
            let shift_esc = !consumed
                && esc_guard.allows_clear_all()
                && ui.input_mut(|i| {
                    i.consume_key(show_keys::CLEAR_ALL_MODIFIERS, show_keys::CLEAR_ALL_KEY)
                });
            if self
                .esc_state
                .on_esc(esc_guard, shift_esc, consumed, std::time::Instant::now())
            {
                self.apply_live_command(LiveCommand::ClearAll);
            }
        }
    }
}

/// Record the command as a typed flight-log event. Lyrics, titles and paths stay out.
fn record_live_command(command: LiveCommand) {
    let event = match command {
        LiveCommand::Cue(position) => crate::flight_log::Event::Cue {
            position: u32::try_from(position).unwrap_or(u32::MAX),
        },
        LiveCommand::Next => crate::flight_log::Event::Next,
        LiveCommand::Previous => crate::flight_log::Event::Previous,
        LiveCommand::Clear(ClearLayer::Background) => crate::flight_log::Event::ClearBackground,
        LiveCommand::Clear(ClearLayer::Effect) => crate::flight_log::Event::ClearEffect,
        LiveCommand::Clear(ClearLayer::Text) => crate::flight_log::Event::ClearText,
        LiveCommand::Clear(ClearLayer::All) => crate::flight_log::Event::ClearLayers,
        LiveCommand::ClearAll => crate::flight_log::Event::ClearAll,
        LiveCommand::PresentCued => crate::flight_log::Event::PresentCued,
        LiveCommand::ReturnToPlan => crate::flight_log::Event::ReturnToPlan,
    };
    crate::flight_log::record(event);
}

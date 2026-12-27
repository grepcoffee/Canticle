//! First-run checklist and a session-only Practice flag.
//!
//! Practice lets an operator click through a service in the control window. Every
//! output path is gated here and at the boundary that would otherwise send: audience,
//! stage and virtual windows, NDI, Syphon, lower third / stream, Arena / Resolume,
//! MIDI out, phone remote, macros and timers. Practice never writes CCLI usage,
//! live-restore state or the real library. The flag is never saved, so a restart
//! always comes back live-capable with Practice off.

use super::{theme, CanticleApp, LibraryNotice};
use eframe::egui;

/// Every path that can leave the control window. Tests iterate this list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OutputPath {
    AudienceWindow,
    StageWindow,
    VirtualWindow,
    Ndi,
    Syphon,
    LowerThird,
    Arena,
    MidiOut,
    PhoneRemote,
    Macro,
    Timer,
    Audio,
}

impl OutputPath {
    #[cfg(test)]
    pub(super) const ALL: [OutputPath; 12] = [
        OutputPath::AudienceWindow,
        OutputPath::StageWindow,
        OutputPath::VirtualWindow,
        OutputPath::Ndi,
        OutputPath::Syphon,
        OutputPath::LowerThird,
        OutputPath::Arena,
        OutputPath::MidiOut,
        OutputPath::PhoneRemote,
        OutputPath::Macro,
        OutputPath::Timer,
        OutputPath::Audio,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            OutputPath::AudienceWindow => "audience window",
            OutputPath::StageWindow => "stage window",
            OutputPath::VirtualWindow => "virtual window",
            OutputPath::Ndi => "NDI",
            OutputPath::Syphon => "Syphon",
            OutputPath::LowerThird => "lower third",
            OutputPath::Arena => "Arena",
            OutputPath::MidiOut => "MIDI out",
            OutputPath::PhoneRemote => "phone remote",
            OutputPath::Macro => "macro",
            OutputPath::Timer => "timer",
            OutputPath::Audio => "audio",
        }
    }
}

/// Session state. Practice itself is never written to disk.
#[derive(Debug, Clone, Default)]
pub(super) struct PracticeState {
    pub active: bool,
    /// First-run checklist is showing.
    pub checklist_open: bool,
    /// Operator dismissed the checklist on this machine.
    pub first_run_done: bool,
    /// Live-restore persist flag before Practice paused it.
    restore_persist: bool,
    /// MIDI bytes that reached the output boundary (tests).
    #[cfg(test)]
    pub midi_out: Vec<[u8; 3]>,
    /// Remote actions that reached the live-command boundary (tests).
    #[cfg(test)]
    pub remote_applied: u32,
    /// Macros that were allowed to run (tests).
    #[cfg(test)]
    pub macros_ran: u32,
    /// Timers that were allowed to start for live (tests).
    #[cfg(test)]
    pub timers_started: u32,
    /// Booth replies that reached the phone remote (tests).
    #[cfg(test)]
    pub booth_replies_sent: u32,
}

/// Short first-run steps. Kept in one place so the window and the guide match.
pub(super) const FIRST_RUN_STEPS: [&str; 4] = [
    "Open a song from the Library, or one of the example hymns.",
    "Click a slide and watch the preview on the right. Nothing is live yet.",
    "Start Practice to click through a plan with every output held off.",
    "When you are ready for a service, leave Practice and turn on Audience.",
];

pub(super) const PRACTICE_BANNER: &str = "PRACTICE — outputs stay off";

impl CanticleApp {
    /// True when this output path may leave the control window.
    pub(crate) fn allow_output(&self, path: OutputPath) -> bool {
        if !self.practice.active {
            return true;
        }
        let _ = path;
        false
    }

    /// Audience, stage, virtual, NDI, Syphon, stream, Arena or a presenting remote.
    pub(super) fn anything_is_live(&self) -> bool {
        !self.outputs.is_empty()
            || !self.stage.screens.is_empty()
            || self.ndi_output.enabled()
            || self.lyrics_feeds.syphon_running()
            || self.lower_third.server_running()
            || (self.resolume.enabled() && self.resolume.is_online())
            || self.rp.audio_output_active()
    }

    pub(crate) fn practice_active(&self) -> bool {
        self.practice.active
    }

    /// Start Practice. Refuses while anything is live. Never persisted.
    pub(super) fn start_practice(&mut self) -> bool {
        if self.practice.active {
            return true;
        }
        if self.anything_is_live() {
            self.library_message = Some(LibraryNotice::warn(
                "Practice cannot start while anything is live. Turn outputs off first.",
            ));
            return false;
        }
        if !self.flush_editor() {
            self.library_message = Some(LibraryNotice::warn(
                "Save or set aside unsaved edits before starting Practice.",
            ));
            return false;
        }
        if self.edit_mode {
            self.edit_mode = false;
        }
        self.practice.restore_persist = self.live_restore.persist_enabled();
        self.live_restore.set_persist(false);
        self.practice.active = true;
        self.resolume.set_practice_block(true);
        canticle_store::set_library_writes_blocked(true);
        // Phones already connected must drop now. The saved Remote on/off stays as it was.
        self.stop_remote_server();
        self.library_message = Some(LibraryNotice::warn(PRACTICE_BANNER));
        true
    }

    pub(super) fn stop_practice(&mut self) {
        if !self.practice.active {
            return;
        }
        self.practice.active = false;
        self.resolume.set_practice_block(false);
        canticle_store::set_library_writes_blocked(false);
        self.reload_persisted_state();
        self.live_restore.set_persist(self.practice.restore_persist);
        if self.remote_control.enabled {
            self.start_remote_server();
        }
        if self
            .library_message
            .as_ref()
            .is_some_and(|notice| notice.text.contains("PRACTICE"))
        {
            self.library_message = None;
        }
    }

    pub(super) fn toggle_practice(&mut self) {
        if self.practice.active {
            self.stop_practice();
        } else {
            self.start_practice();
        }
    }

    /// Refuse an output while Practice is on. Returns true when the caller should stop.
    pub(crate) fn refuse_output(&mut self, path: OutputPath) -> bool {
        if self.allow_output(path) {
            return false;
        }
        self.library_message = Some(LibraryNotice::warn(format!(
            "Practice is on. The {} stays off.",
            path.label()
        )));
        true
    }

    /// Stage light / ⌘4 / auto-open: blocked in Practice.
    pub(crate) fn try_open_stage(&mut self) {
        if self.refuse_output(OutputPath::StageWindow) {
            return;
        }
        self.stage.open_all();
    }

    /// MIDI output boundary. Practice never sends.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn send_midi_out(&mut self, bytes: [u8; 3]) -> bool {
        if !self.allow_output(OutputPath::MidiOut) {
            return false;
        }
        #[cfg(test)]
        self.practice.midi_out.push(bytes);
        #[cfg(not(test))]
        let _ = bytes;
        true
    }

    /// Load first-run state from view preferences. Practice always starts off.
    pub(super) fn apply_first_run_prefs(&mut self, first_run_done: bool) {
        self.practice.active = false;
        self.practice.first_run_done = first_run_done;
        self.practice.checklist_open = !first_run_done && self.capture.is_none();
        self.resolume.set_practice_block(false);
        canticle_store::set_library_writes_blocked(false);
    }

    pub(super) fn dismiss_first_run(&mut self) {
        self.practice.checklist_open = false;
        self.practice.first_run_done = true;
    }

    /// Unmistakable Practice label and first-run checklist, both on the control window.
    pub(super) fn practice_windows(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if self.practice.active {
            egui::Area::new(egui::Id::unique("canticle_practice_banner"))
                .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 8.0))
                .order(egui::Order::Foreground)
                .show(&ctx, |ui| {
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgb(0x2c, 0x2c, 0x2e))
                        .stroke(egui::Stroke::new(1.0, theme::ACCENT))
                        .inner_margin(egui::Margin::symmetric(12, 6))
                        .corner_radius(6.0)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::Image::new(egui::include_image!(
                                        "../assets/icons/practice_lock.svg"
                                    ))
                                    .fit_to_exact_size(egui::vec2(16.0, 16.0))
                                    .tint(theme::ACCENT),
                                );
                                ui.label(
                                    egui::RichText::new(PRACTICE_BANNER)
                                        .strong()
                                        .color(theme::ACCENT),
                                );
                                if ui
                                    .button(
                                        egui::RichText::new("Leave Practice").color(theme::ACCENT),
                                    )
                                    .clicked()
                                {
                                    self.stop_practice();
                                }
                            });
                        });
                });
        }
        self.first_run_window(&ctx);
    }

    fn first_run_window(&mut self, ctx: &egui::Context) {
        if !self.practice.checklist_open {
            return;
        }
        let mut open = true;
        let mut start_practice = false;
        let mut dismiss = false;
        egui::Window::new("First steps")
            .id(egui::Id::unique("canticle_first_run"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .fade_in(false)
            .default_width(420.0)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .frame(
                egui::Frame::window(&ctx.global_style())
                    .fill(egui::Color32::from_rgb(0x1c, 0x1c, 0x1e))
                    .stroke(egui::Stroke::new(1.0, theme::ACCENT)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::Image::new(egui::include_image!("../assets/icons/first_run.svg"))
                            .fit_to_exact_size(egui::vec2(20.0, 20.0))
                            .tint(theme::ACCENT),
                    );
                    ui.label(
                        egui::RichText::new("A short checklist before you go live")
                            .color(theme::TEXT_PRIMARY),
                    );
                });
                ui.add_space(8.0);
                for (i, step) in FIRST_RUN_STEPS.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!("{}.", i + 1))
                                .color(theme::ACCENT)
                                .strong(),
                        );
                        ui.label(egui::RichText::new(*step).color(theme::TEXT_SECONDARY));
                    });
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui
                        .button(egui::RichText::new("Start Practice").color(theme::ACCENT))
                        .clicked()
                    {
                        start_practice = true;
                    }
                    if ui.button("Done").clicked() {
                        dismiss = true;
                    }
                });
            });
        if start_practice {
            self.start_practice();
        }
        if dismiss || !open {
            self.dismiss_first_run();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library_actions;
    use crate::live_commands::LiveCommand;
    use crate::right_panel::{MacroAction, MacroDef};
    use crate::screens::ScreenConfig;
    use crate::startup;
    use crate::OutputWindow;
    use canticle_resolume::Command;
    use canticle_store::DataPaths;

    struct Scratch(std::path::PathBuf);
    impl Scratch {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "canticle-practice-{name}-{}-{}",
                std::process::id(),
                crate::uid()
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn paths(&self) -> DataPaths {
            DataPaths {
                config_dir: self.0.clone(),
                data_dir: self.0.clone(),
            }
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Public-domain hymn, no network, no AI. File names avoid ':'.
    fn app_with_hymn(name: &str) -> (Scratch, CanticleApp, String) {
        let scratch = Scratch::new(name);
        let paths = scratch.paths();
        library_actions::initialize(&paths).unwrap();
        let (id, show_name) = library_actions::create_show_with_lyrics(
            &paths,
            "Amazing Grace",
            "Amazing grace, how sweet the sound\nThat saved a wretch like me",
            canticle_model::resplit::LyricSplit::WholeSection,
        )
        .unwrap();
        let mut app = CanticleApp::with_config(Some(&scratch.0), false);
        app.select(0);
        let _ = show_name;
        (scratch, app, id)
    }

    fn snapshot_library(dir: &std::path::Path) -> Vec<(String, Vec<u8>)> {
        let mut files = Vec::new();
        fn walk(dir: &std::path::Path, prefix: &str, files: &mut Vec<(String, Vec<u8>)>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let name = if prefix.is_empty() {
                    entry.file_name().to_string_lossy().into_owned()
                } else {
                    format!("{prefix}/{}", entry.file_name().to_string_lossy())
                };
                if path.is_dir() {
                    walk(&path, &name, files);
                } else if let Ok(bytes) = std::fs::read(&path) {
                    files.push((name, bytes));
                }
            }
        }
        walk(dir, "", &mut files);
        files.sort_by(|a, b| a.0.cmp(&b.0));
        files
    }

    #[test]
    fn practice_is_off_after_restart() {
        let (_scratch, mut app, _) = app_with_hymn("restart");
        assert!(!app.practice_active());
        assert!(app.start_practice());
        assert!(app.practice_active());
        let relaunched = CanticleApp::with_config(Some(&_scratch.0), false);
        assert!(
            !relaunched.practice_active(),
            "Practice is a session flag and stays off after restart"
        );
        app.stop_practice();
        assert!(!app.practice_active());
    }

    #[test]
    fn practice_refuses_to_start_while_anything_is_live() {
        let (_scratch, mut app, _) = app_with_hymn("live");
        app.outputs
            .push(OutputWindow::blank(egui::ViewportId::from_hash_of(
                "practice-live",
            )));
        assert!(app.anything_is_live());
        assert!(!app.start_practice());
        assert!(!app.practice_active());
        app.outputs.clear();
        app.stage.open_all();
        assert!(!app.start_practice(), "stage counts as live");
        app.stage.close_all();
        app.ndi_output.set_enabled(true);
        assert!(!app.start_practice(), "NDI counts as live");
        app.ndi_output.set_enabled(false);
        assert!(app.start_practice());
    }

    #[test]
    fn every_output_path_is_blocked_in_practice() {
        let (_scratch, mut app, _) = app_with_hymn("paths");
        assert!(app.start_practice());
        for path in OutputPath::ALL {
            assert!(
                !app.allow_output(path),
                "{} must be blocked in Practice",
                path.label()
            );
        }
        app.stop_practice();
        for path in OutputPath::ALL {
            assert!(
                app.allow_output(path),
                "{} is open outside Practice",
                path.label()
            );
        }
    }

    #[test]
    fn audience_stage_and_virtual_windows_stay_closed() {
        let (_scratch, mut app, _) = app_with_hymn("windows");
        app.screens.screens = vec![
            ScreenConfig {
                name: "Audience".into(),
                ..ScreenConfig::default()
            },
            ScreenConfig {
                name: "Preview".into(),
                virtual_screen: true,
                ..ScreenConfig::default()
            },
        ];
        assert!(app.start_practice());
        app.open_all_screens();
        app.toggle_audience();
        app.try_open_stage();
        app.open_screens_for_presenting();
        assert!(
            app.outputs.is_empty(),
            "audience and virtual windows stay closed"
        );
        assert!(app.stage.screens.is_empty(), "stage windows stay closed");
        app.goto_slide(0);
        assert!(app.outputs.is_empty());
    }

    #[test]
    fn ndi_syphon_and_lower_third_do_not_start() {
        let (_scratch, mut app, _) = app_with_hymn("feeds");
        app.ndi_output.set_enabled(false);
        app.lower_third.set_enabled_for_test(true);
        assert!(app.start_practice());
        let ctx = egui::Context::default();
        app.ndi_tick(&ctx);
        app.lower_third_tick();
        app.text_block_tick();
        assert!(!app.ndi_output.worker_started());
        assert!(!app.lyrics_feeds.syphon_running());
        assert!(!app.lower_third.server_running());
    }

    #[test]
    fn arena_commands_never_leave_practice() {
        let (_scratch, mut app, _) = app_with_hymn("arena");
        assert!(app.start_practice());
        app.resolume.send(Command::TapTempo);
        app.resolume
            .send(Command::SetClipText(112, "Amazing grace".into()));
        app.resolume.send_if_online(Command::TapTempo);
        assert!(
            app.resolume.sent_commands.borrow().is_empty(),
            "Arena must not receive Practice commands"
        );
    }

    #[test]
    fn midi_out_is_blocked() {
        let (_scratch, mut app, _) = app_with_hymn("midi");
        assert!(app.start_practice());
        assert!(!app.send_midi_out([0x90, 60, 100]));
        assert!(app.practice.midi_out.is_empty());
        app.stop_practice();
        assert!(app.send_midi_out([0x90, 60, 100]));
        assert_eq!(app.practice.midi_out, vec![[0x90, 60, 100]]);
    }

    #[test]
    fn phone_remote_cannot_drive_outputs() {
        let (_scratch, mut app, _) = app_with_hymn("remote");
        let (tx, rx) = tokio::sync::mpsc::channel(4);
        app.remote_action_rx = Some(rx);
        tx.try_send(canticle_remote_server::RemoteCommand {
            action: canticle_remote_server::RemoteAction::Next,
            item_scope: None,
        })
        .unwrap();
        assert!(app.start_practice());
        app.poll_remote_actions();
        app.sync_remote_state();
        app.start_remote_server();
        assert_eq!(app.practice.remote_applied, 0);
        assert!(app.outputs.is_empty());
        assert!(app.remote_server.is_none());
    }

    #[test]
    fn macros_and_timers_cannot_reach_outputs() {
        let (_scratch, mut app, _) = app_with_hymn("macros");
        app.rp.data.macros.push(MacroDef {
            name: "Next".into(),
            actions: vec![
                MacroAction::NextSlide,
                MacroAction::StartTimer("Countdown 1".into()),
            ],
        });
        if app.rp.data.timers.is_empty() {
            app.rp.data.timers.push(crate::right_panel::TimerDef {
                name: "Countdown 1".into(),
                kind: crate::right_panel::TimerKind::Countdown { seconds: 60 },
                template: Default::default(),
                screen: Default::default(),
                at_zero: Default::default(),
            });
        }
        assert!(app.start_practice());
        app.run_macro(0);
        app.toggle_timer_for_live(0);
        assert_eq!(app.practice.macros_ran, 0);
        assert_eq!(app.practice.timers_started, 0);
        assert!(app.outputs.is_empty());
        assert!(app.stage.screens.is_empty());
    }

    #[test]
    fn practice_does_not_write_ccli_restore_or_library() {
        let (scratch, mut app, id) = app_with_hymn("writes");
        app.start_live_session_for_test();
        let before = snapshot_library(&scratch.0);
        let usage_before = std::fs::read(scratch.0.join("ccli_usage.json")).ok();
        let restore_before =
            std::fs::read(scratch.0.join(crate::live_restore::LIVE_STATE_FILE)).ok();
        assert!(app.start_practice());
        app.ccli_record_presented(&id);
        app.goto_slide(0);
        app.apply_live_command(LiveCommand::Next);
        app.note_live_state_if_changed();
        app.mark_editor_dirty();
        assert!(
            !app.flush_editor(),
            "Practice must not report a save that did not happen"
        );
        assert!(app.editor_dirty);
        let after = snapshot_library(&scratch.0);
        assert_eq!(
            std::fs::read(scratch.0.join("ccli_usage.json")).ok(),
            usage_before,
            "Practice must not write CCLI usage"
        );
        assert_eq!(
            std::fs::read(scratch.0.join(crate::live_restore::LIVE_STATE_FILE)).ok(),
            restore_before,
            "Practice must not write live-restore state"
        );
        let show_files: Vec<_> = after
            .iter()
            .filter(|(name, _)| {
                name.ends_with(".show") || name == "shows.json" || name == "projects.json"
            })
            .cloned()
            .collect();
        let show_before: Vec<_> = before
            .iter()
            .filter(|(name, _)| {
                name.ends_with(".show") || name == "shows.json" || name == "projects.json"
            })
            .cloned()
            .collect();
        assert_eq!(
            show_files, show_before,
            "Practice must not write the real library"
        );
    }

    #[test]
    fn practice_is_unmistakably_labelled() {
        assert!(PRACTICE_BANNER.contains("PRACTICE"));
        assert!(PRACTICE_BANNER.contains("outputs stay off"));
        let (_scratch, mut app, _) = app_with_hymn("label");
        assert!(app.start_practice());
        let notice = app.library_message.as_ref().map(|m| m.text.as_str());
        assert_eq!(notice, Some(PRACTICE_BANNER));
    }

    #[test]
    fn first_run_checklist_shows_until_dismissed_and_is_not_practice() {
        let scratch = Scratch::new("firstrun");
        library_actions::initialize(&scratch.paths()).unwrap();
        let mut app = CanticleApp::with_config(Some(&scratch.0), false);
        app.apply_first_run_prefs(false);
        assert!(app.practice.checklist_open);
        assert!(!app.practice_active());
        app.dismiss_first_run();
        assert!(!app.practice.checklist_open);
        assert!(app.practice.first_run_done);
        let prefs = startup::UiPrefs {
            first_run_done: true,
            ..startup::UiPrefs::default()
        };
        prefs.save(&scratch.0).unwrap();
        let loaded = startup::UiPrefs::load(&scratch.0);
        assert!(loaded.first_run_done);
        let mut again = CanticleApp::with_config(Some(&scratch.0), false);
        again.apply_first_run_prefs(loaded.first_run_done);
        assert!(!again.practice.checklist_open);
        assert!(!again.practice_active());
    }

    #[test]
    fn existing_ui_prefs_without_the_key_skip_the_checklist() {
        let scratch = Scratch::new("existing-prefs");
        std::fs::write(
            scratch.0.join("proworship-ui.json"),
            "{\"drawerCollapsed\":true}",
        )
        .unwrap();
        let loaded = startup::UiPrefs::load(&scratch.0);
        assert!(
            loaded.first_run_done,
            "machines that already ran Canticle do not get a surprise checklist"
        );
    }

    #[test]
    fn existing_library_without_ui_prefs_skips_the_checklist() {
        let scratch = Scratch::new("existing-library");
        library_actions::initialize(&scratch.paths()).unwrap();
        assert!(!scratch.0.join("proworship-ui.json").exists());
        let loaded = startup::UiPrefs::load(&scratch.0);
        assert!(
            loaded.first_run_done,
            "an existing library is not a first run"
        );
        let mut app = CanticleApp::with_config(Some(&scratch.0), false);
        app.apply_first_run_prefs(loaded.first_run_done);
        assert!(!app.practice.checklist_open);
    }

    #[test]
    fn running_audio_blocks_practice_and_practice_blocks_playback() {
        let (_scratch, mut app, _) = app_with_hymn("audio");
        app.rp.audio_live_for_test = true;
        assert!(app.anything_is_live());
        assert!(!app.start_practice());
        app.rp.audio_live_for_test = false;
        assert!(app.start_practice());
        app.play_service_audio(0);
        assert!(!app.allow_output(OutputPath::Audio));
        assert!(!app.rp.audio_output_active());
    }

    #[test]
    fn practice_disables_editing_and_does_not_claim_a_save() {
        let (_scratch, mut app, _) = app_with_hymn("edit");
        app.edit_mode = true;
        app.mark_editor_dirty();
        let selected = app.selected;
        app.selected = None;
        assert!(
            !app.start_practice(),
            "Practice must not start if pending edits cannot be saved"
        );
        app.selected = selected;
        assert!(
            app.start_practice(),
            "pending edits are flushed before Practice starts"
        );
        assert!(!app.editor_dirty, "Practice starts only after a real save");
        assert!(!app.edit_mode);
        app.try_enter_edit_mode();
        assert!(!app.edit_mode);
        app.mark_editor_dirty();
        assert!(!app.flush_editor());
        assert!(app.editor_dirty);
    }

    #[test]
    fn store_write_gate_blocks_library_changes_in_practice() {
        let (scratch, mut app, _) = app_with_hymn("store-gate");
        let before = snapshot_library(&scratch.0);
        assert!(app.start_practice());
        let err = library_actions::create_show(&scratch.paths(), "Holy Holy Holy").unwrap_err();
        assert!(err.to_string().contains("Practice"), "{err}");
        assert_eq!(snapshot_library(&scratch.0), before);
        app.stop_practice();
        library_actions::create_show(&scratch.paths(), "Holy Holy Holy").unwrap();
    }

    #[test]
    fn booth_reply_does_not_reach_phones_in_practice() {
        let (_scratch, mut app, _) = app_with_hymn("booth");
        app.stage.team.reply = "Stand by".into();
        assert!(app.start_practice());
        app.send_booth_reply();
        assert_eq!(app.practice.booth_replies_sent, 0);
        assert_eq!(app.stage.team.reply, "Stand by");
    }

    #[test]
    fn practice_panel_edits_are_discarded_on_stop_and_never_saved() {
        let (scratch, mut app, _) = app_with_hymn("panel-restore");
        app.rp.persist = true;
        if app.rp.data.timers.is_empty() {
            app.rp.data.timers.push(crate::right_panel::TimerDef {
                name: "Original".into(),
                kind: crate::right_panel::TimerKind::Countdown { seconds: 60 },
                template: Default::default(),
                screen: Default::default(),
                at_zero: Default::default(),
            });
        } else {
            app.rp.data.timers[0].name = "Original".into();
        }
        app.rp.data.save(&scratch.0).unwrap();
        app.rp = crate::right_panel::RightPanel::load(&scratch.0);
        assert_eq!(app.rp.data.timers[0].name, "Original");
        assert!(app.start_practice());
        app.rp.data.timers[0].name = "Practice".into();
        app.rp.save_if_changed(Some(&scratch.0));
        assert!(
            canticle_store::save_prefs(&scratch.0.join("proworship-panel.json"), &app.rp.data)
                .is_err(),
            "panel writes stay gated during Practice"
        );
        app.stop_practice();
        assert_eq!(app.rp.data.timers[0].name, "Original");
        app.rp.save_if_changed(Some(&scratch.0));
        let reloaded = crate::right_panel::RightPanel::load(&scratch.0);
        assert_eq!(reloaded.data.timers[0].name, "Original");
    }

    #[test]
    fn practice_visuals_edits_do_not_write_and_are_restored() {
        let (scratch, mut app, _) = app_with_hymn("visuals-restore");
        app.visuals_deck.tempo.bpm = 90.0;
        canticle_store::save_visuals(&scratch.0, &app.visuals_deck).unwrap();
        assert!(app.start_practice());
        app.visuals_deck.tempo.bpm = 140.0;
        assert!(canticle_store::save_visuals(&scratch.0, &app.visuals_deck).is_err());
        let on_disk = canticle_store::load_visuals(&scratch.0).unwrap();
        assert_eq!(on_disk.tempo.bpm, 90.0);
        app.stop_practice();
        assert_eq!(app.visuals_deck.tempo.bpm, 90.0);
    }

    #[test]
    fn practice_write_gate_covers_prefs_settings_and_screens() {
        let (scratch, mut app, _) = app_with_hymn("prefs-gate");
        let screens_before = std::fs::read(scratch.0.join("proworship-screens.json")).ok();
        assert!(app.start_practice());
        assert!(canticle_store::save_prefs(
            &scratch.0.join("proworship-ui.json"),
            &startup::UiPrefs::default()
        )
        .is_err());
        app.screens.screens[0].name = "Practice Screen".into();
        app.screens.save_if_changed(Some(&scratch.0));
        assert_eq!(
            std::fs::read(scratch.0.join("proworship-screens.json")).ok(),
            screens_before
        );
        app.stop_practice();
        assert_ne!(app.screens.screens[0].name, "Practice Screen");
    }

    #[test]
    fn countdown_and_stage_message_survive_practice_enter_and_leave() {
        let (_scratch, mut app, _) = app_with_hymn("runtime-survive");
        assert!(
            !app.rp.data.timers.is_empty(),
            "starter panel has a countdown"
        );
        app.toggle_timer_for_live(0);
        assert!(app.rp.timer_is_running(0), "countdown is running");
        app.stage.message = "Stand by".into();
        app.stage.show_message(true);
        assert!(app.stage.message_shown);
        assert!(app.start_practice());
        assert!(app.practice.active);
        assert!(
            app.rp.timer_is_running(0),
            "countdown keeps running in Practice"
        );
        assert_eq!(app.stage.message, "Stand by");
        assert!(app.stage.message_shown);
        app.stop_practice();
        assert!(!app.practice.active);
        assert!(
            app.rp.timer_is_running(0),
            "countdown survives leaving Practice"
        );
        assert_eq!(app.stage.message, "Stand by");
        assert!(
            app.stage.message_shown,
            "stage message stays armed after leaving Practice"
        );
    }
}

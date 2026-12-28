//! What each native menu bar command does (see `menu_bar.rs` for the menus themselves).
//! Every command here is also reachable from the toolbar or a panel; the menu bar adds
//! the keyboard shortcuts and makes them discoverable, as the HIG asks.

use super::menu_bar::{self, MenuCommand, MenuState};
use super::{theme, CanticleApp, ClearLayer, PcoStatus, SettingsTab};
use eframe::egui;

/// An entry in the toolbar's More menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MoreItem {
    PresenterMode,
    Remote,
    ConfigureScreens,
    SmartFeatures,
    StageEditor,
    ThemeEditor,
}

impl MoreItem {
    pub(super) fn label(self) -> &'static str {
        match self {
            MoreItem::PresenterMode => "Presenter Mode",
            MoreItem::Remote => "Remote…",
            MoreItem::ConfigureScreens => "Configure Screens…",
            MoreItem::SmartFeatures => "Smart Features…",
            MoreItem::StageEditor => "Stage Editor",
            MoreItem::ThemeEditor => "Theme Editor",
        }
    }
}

/// The More menu, in sections. Presenter Mode comes first. More is hidden in Presenter
/// mode; the toolbar's mode chip, View > Presenter Mode and Cmd+Shift+P lead back out.
/// Media bin tabs are not repeated here; the bin's sidebar has them.
pub(super) const MORE_MENU: [&[MoreItem]; 2] = [
    &[MoreItem::PresenterMode, MoreItem::Remote],
    &[
        MoreItem::ConfigureScreens,
        MoreItem::SmartFeatures,
        MoreItem::StageEditor,
        MoreItem::ThemeEditor,
    ],
];

impl CanticleApp {
    fn menu_state(&self) -> MenuState {
        MenuState {
            edit_mode: self.edit_mode,
            presenter_mode: self.presenter_mode(),
            volunteer: self.volunteer_parts,
            sidebar_visible: !self.library_hidden,
            media_bin_visible: !self.drawer_collapsed,
            audience_on: !self.outputs.is_empty(),
            stage_on: !self.stage.screens.is_empty(),
            listening: self.smart.stt.listener.is_some(),
            smart_enabled: self.smart.engine.settings.enabled,
            has_show: self.selected.is_some(),
            anything_on_screen: !self.outputs.is_empty(),
        }
    }

    /// Run the commands chosen in the menu bar since the last frame and update its
    /// check marks. Edit commands become input events for the next frame.
    pub(super) fn menu_bar_tick(&mut self, ctx: &egui::Context) {
        let Some(bar) = &self.menu_bar else { return };
        let commands = bar.poll();
        // While a restore swaps the library, menu commands are dropped, not queued.
        let commands = if self.restore_running() {
            Vec::new()
        } else {
            commands
        };
        for command in commands {
            let events = menu_bar::edit_events(command);
            if events.is_empty() {
                self.run_menu_command(ctx, command);
            } else {
                self.menu_edit_events.extend(events);
                ctx.request_repaint();
            }
        }
        let state = self.menu_state();
        if let Some(bar) = &mut self.menu_bar {
            bar.sync(&state);
        }
    }

    /// Handle native Edit menu events and keyboard shortcuts after text widgets have
    /// had a chance to handle them, including the slide editor's rich-text field.
    pub(super) fn plan_history_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.text_edit_focused() || !self.shows(super::Panel::PlanEditing) {
            return;
        }
        let shortcuts = ctx.input_mut(|input| {
            let mut shortcuts = Vec::new();
            input.events.retain(|event| match event {
                egui::Event::Key {
                    key: egui::Key::Z,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.command && !modifiers.alt => {
                    shortcuts.push(modifiers.shift);
                    false
                }
                _ => true,
            });
            shortcuts
        });
        for redo in shortcuts {
            if self.apply_plan_history(redo) {
                ctx.request_repaint();
            }
        }
    }

    pub(super) fn leave_pages(&mut self) {
        self.show_settings = false;
        self.show_remote = false;
        self.show_pco = false;
    }

    pub(super) fn run_menu_command(&mut self, ctx: &egui::Context, command: MenuCommand) {
        use MenuCommand::*;
        // Presenter ignores commands (and their shortcuts) that edit or open setup.
        if !self.allows_command(command) {
            return;
        }
        let presenting = !self.edit_mode && !ctx.text_edit_focused();
        match command {
            About | Help => self.show_about = true,
            Troubleshoot => self
                .help
                .open_topic(super::help_panel::HelpTopic::BlackScreen),
            // Same path as the window's close button, so the restore and unsaved-edits
            // guards in `ui()` apply. (The Dock's Quit still asks AppKit to terminate.)
            // While asking, a repeated Cmd+Q (now landing here) must not skip the answer.
            Quit if self.output_process.confirming_quit() => {}
            // One Cmd+Q never ends a live show, wherever it was typed.
            Quit if self.anything_is_live() => self.ask_before_quit(ctx),
            Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Settings => self.open_settings(self.settings_tab),
            NewShow => {
                self.open_new_entry(super::NewEntryKind::Show);
            }
            NewSermon => self.open_sermon_builder(),
            Import => self.open_settings(SettingsTab::Import),
            BackUpNow => self.back_up_now(ctx),
            RestoreFromBackup => self.open_backups_settings(),
            ShowBackups => self.show_backups_in_finder(),
            Save => {
                self.flush_editor();
            }
            Find => {
                self.library_hidden = false;
                self.focus_filter = true;
            }
            ShowMode => {
                self.leave_pages();
                self.edit_mode = false;
            }
            EditMode => {
                if self.selected.is_some() {
                    self.leave_pages();
                    self.try_enter_edit_mode();
                }
            }
            TogglePresenterMode => self.toggle_presenter_mode(),
            ToggleSidebar => self.library_hidden = !self.library_hidden,
            ToggleMediaBin => self.drawer_collapsed = !self.drawer_collapsed,
            ToggleFullScreen => {
                let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
            }
            NextSlide if presenting => {
                self.apply_live_command(super::live_commands::LiveCommand::Next)
            }
            PreviousSlide if presenting => {
                self.apply_live_command(super::live_commands::LiveCommand::Previous)
            }
            NextSlide | PreviousSlide => {}
            ClearSlide => {
                self.apply_live_command(super::live_commands::LiveCommand::Clear(ClearLayer::Text))
            }
            ClearMedia => self.apply_live_command(super::live_commands::LiveCommand::Clear(
                ClearLayer::Background,
            )),
            ClearProps => {
                self.rp.active_props.clear();
                self.refresh_global_overlays();
            }
            ClearAudio => self.rp.stop_audio(),
            ClearAll => self.apply_live_command(super::live_commands::LiveCommand::ClearAll),
            ToggleAudience => self.toggle_audience(),
            ToggleStage => {
                if self.stage.screens.is_empty() {
                    self.try_open_stage();
                } else {
                    self.stage.close_all();
                }
            }
            ConfigureScreens => {
                self.leave_pages();
                self.open_configure_screens();
            }
            IdentifyScreens => {
                self.screens.identify_until =
                    Some(std::time::Instant::now() + std::time::Duration::from_secs(4))
            }
            ToggleListening => {
                let listening = self.smart.stt.listener.is_some();
                if listening
                    || (self.smart.engine.settings.enabled
                        && self.smart.stt.model == Some(canticle_stt::ModelIntegrity::Ok))
                {
                    self.smart_toggle_listening();
                } else {
                    self.open_smart_setup();
                }
            }
            SmartSettings => self.open_settings(SettingsTab::Smart),
            StageEditor => {
                self.leave_pages();
                self.theme_editor = None;
                self.screens.open = false;
                self.stage.editor = Some((0, None));
            }
            ThemeEditor => {
                self.leave_pages();
                self.screens.open = false;
                let id = self
                    .current_show_theme()
                    .or_else(|| self.theme_list().first().map(|(id, _)| id.clone()));
                if let Some(id) = id {
                    self.open_theme_editor(&id);
                }
            }
            PlanningCenter => self.open_planning_center(),
            // Handled as input events in `menu_bar_tick`.
            Undo | Redo | Cut | Copy | Paste | SelectAll => {}
            Remote => self.toggle_remote(),
        }
    }

    /// Show or hide the Remote page (Window > Remote…, More > Remote…).
    pub(super) fn toggle_remote(&mut self) {
        let open = !self.show_remote;
        self.leave_pages();
        self.show_remote = open;
    }

    /// The toolbar's Plan button and Window > Planning Center…: the plans in the
    /// sidebar when signed in, otherwise Settings > Planning Center to sign in.
    pub(super) fn open_planning_center(&mut self) {
        if self.pco_status == PcoStatus::LoggedIn {
            self.open_pco_plans();
        } else {
            self.open_settings(SettingsTab::PlanningCenter);
        }
    }

    /// What the More menu's `item` does.
    pub(super) fn run_more_item(&mut self, item: MoreItem) {
        match item {
            MoreItem::PresenterMode => self.toggle_presenter_mode(),
            MoreItem::Remote if self.shows(super::Panel::Integrations) => self.toggle_remote(),
            MoreItem::ConfigureScreens if self.shows(super::Panel::Settings) => {
                self.open_configure_screens()
            }
            MoreItem::SmartFeatures if self.shows(super::Panel::Settings) => {
                self.open_settings(SettingsTab::Smart)
            }
            MoreItem::StageEditor if self.shows(super::Panel::ShowLookEditing) => {
                self.theme_editor = None;
                self.screens.open = false;
                self.stage.editor = Some((0, None));
            }
            MoreItem::ThemeEditor if self.shows(super::Panel::ShowLookEditing) => {
                self.screens.open = false;
                let id = self
                    .current_show_theme()
                    .or_else(|| self.theme_list().first().map(|(id, _)| id.clone()));
                if let Some(id) = id {
                    self.open_theme_editor(&id);
                }
            }
            _ => {}
        }
    }

    /// The toolbar's More menu: one section per group, separated by a line.
    pub(super) fn more_menu(&mut self, ui: &mut egui::Ui) {
        ui.set_min_width(190.0);
        for (i, section) in MORE_MENU.iter().enumerate() {
            if i > 0 {
                ui.separator();
            }
            for &item in *section {
                let allowed = match item {
                    MoreItem::PresenterMode => true,
                    MoreItem::Remote => self.shows(super::Panel::Integrations),
                    MoreItem::ConfigureScreens | MoreItem::SmartFeatures => {
                        self.shows(super::Panel::Settings)
                    }
                    MoreItem::StageEditor | MoreItem::ThemeEditor => {
                        self.shows(super::Panel::ShowLookEditing)
                    }
                };
                if !allowed {
                    continue;
                }
                let mut button = egui::Button::new(item.label());
                if item == MoreItem::PresenterMode {
                    button = button.right_text(if self.presenter_mode() { "✓" } else { "" });
                }
                if ui.add(button).clicked() {
                    self.run_more_item(item);
                }
            }
        }
    }

    /// About Canticle, with the main keyboard shortcuts (also what Help shows).
    pub(super) fn about_window(&mut self, ctx: &egui::Context) {
        if !self.show_about {
            return;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.show_about = false;
            return;
        }
        let mut open = true;
        egui::Window::new("About Canticle")
            .id(egui::Id::unique("canticle_about"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .fade_in(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(300.0);
                ui.vertical_centered(|ui| {
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new("Canticle")
                            .size(22.0)
                            .family(egui::FontFamily::Name("bold".into())),
                    );
                    ui.label(
                        egui::RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION")))
                            .size(11.0)
                            .color(theme::TEXT_SECONDARY),
                    );
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let checking = matches!(
                        self.update_check.status,
                        Some(super::update_check::UpdateStatus::Checking)
                    );
                    if ui
                        .add_enabled(
                            !checking,
                            egui::Button::new(if checking {
                                "Checking…"
                            } else {
                                "Check for Updates"
                            }),
                        )
                        .clicked()
                    {
                        self.update_check.start(ui.ctx());
                    }
                    match &self.update_check.status {
                        Some(super::update_check::UpdateStatus::UpToDate) => {
                            ui.label(
                                egui::RichText::new("You're up to date.")
                                    .size(11.0)
                                    .color(theme::TEXT_SECONDARY),
                            );
                        }
                        Some(super::update_check::UpdateStatus::Available { version, .. }) => {
                            if ui.button(format!("Download {version}…")).clicked() {
                                self.update_check.open_download_page();
                            }
                        }
                        Some(super::update_check::UpdateStatus::Failed(error)) => {
                            ui.label(
                                egui::RichText::new(error)
                                    .size(11.0)
                                    .color(theme::SYS_ORANGE),
                            );
                        }
                        _ => {}
                    }
                });
                if self.update_check.reminder_hidden() {
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(
                            "Reminder hidden for about 3 days. You can still download it here.",
                        )
                        .size(11.0)
                        .color(theme::TEXT_SECONDARY),
                    );
                }
                ui.add_space(12.0);
                egui::Grid::new("about_shortcuts")
                    .num_columns(2)
                    .spacing([24.0, 4.0])
                    .show(ui, |ui| {
                        for (what, keys) in [
                            ("Next / previous slide", "→  ←  Page Down / Up"),
                            ("Chorus / Verse / Bridge", "C  V  B"),
                            ("Show / Edit", "⌘1  ⌘2"),
                            ("Audience / Stage", "⌘3  ⌘4"),
                            ("Clear All", "⇧Esc  ⌥⌘5"),
                            ("Start or stop listening", "⌘L"),
                            ("Find", "⌘F"),
                            ("Settings", "⌘,"),
                        ] {
                            ui.label(egui::RichText::new(what).size(12.0));
                            ui.label(
                                egui::RichText::new(keys)
                                    .size(12.0)
                                    .color(theme::TEXT_SECONDARY),
                            );
                            ui.end_row();
                        }
                    });
            });
        if !open {
            self.show_about = false;
        }
    }

    /// Banner under the toolbar when a newer build is waiting. Hidden after Remind me
    /// later, and omitted entirely in UI captures (those skip the launch check too).
    pub(super) fn update_available_banner(&mut self, ui: &mut egui::Ui) {
        if self.capture.is_some() {
            return;
        }
        let Some(version) = self.update_check.banner_version().map(str::to_owned) else {
            return;
        };
        egui::Panel::top("update_available_banner")
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(theme::HEADER_BG)
                    .inner_margin(egui::Margin::symmetric(12, 6)),
            )
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(
                        egui::RichText::new(format!("Canticle {version} is available."))
                            .color(theme::SYS_YELLOW),
                    );
                    if ui.button("Download").clicked() {
                        self.update_check.open_download_page();
                    }
                    if ui.button("Remind me later").clicked() {
                        self.update_check.remind_later();
                    }
                });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn app() -> (Scratch, CanticleApp) {
        let scratch = Scratch(
            std::env::temp_dir().join(format!("canticle-more-menu-{}", super::super::uid())),
        );
        std::fs::create_dir_all(&scratch.0).unwrap();
        let app = CanticleApp::with_config(Some(&scratch.0), false);
        (scratch, app)
    }

    #[test]
    fn more_menu_starts_with_presenter_mode_and_offers_remote() {
        let items: Vec<MoreItem> = MORE_MENU.iter().flat_map(|s| s.iter().copied()).collect();
        assert_eq!(items.first(), Some(&MoreItem::PresenterMode));
        assert!(items.contains(&MoreItem::Remote));
        assert_eq!(MoreItem::PresenterMode.label(), "Presenter Mode");
        assert_eq!(MoreItem::Remote.label(), "Remote…");
    }

    #[test]
    fn more_menu_toggles_presenter_mode_and_remote() {
        let (_scratch, mut app) = app();
        app.run_more_item(MoreItem::PresenterMode);
        assert!(app.presenter_mode());
        app.run_more_item(MoreItem::PresenterMode);
        assert!(!app.presenter_mode());

        app.show_settings = true;
        app.run_more_item(MoreItem::Remote);
        assert!(app.show_remote && !app.show_settings);
        app.run_more_item(MoreItem::Remote);
        assert!(!app.show_remote);
    }

    #[test]
    fn planning_center_menu_opens_sign_in_when_signed_out() {
        let (_scratch, mut app) = app();
        app.pco_status = PcoStatus::LoggedOut;
        app.run_menu_command(&egui::Context::default(), MenuCommand::PlanningCenter);
        assert!(app.show_settings);
        assert_eq!(app.settings_tab, SettingsTab::PlanningCenter);
    }
}

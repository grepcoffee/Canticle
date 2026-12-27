//! Presenter, Setup and Admin: how much of Canticle this machine shows.
//!
//! - **Presenter** is run-only, for volunteers: the service plan, the slide grid, big
//!   go live / previous / next / clear buttons, stage messages and timers. Editing,
//!   Settings and integrations are out of sight unless an admin turns those parts on.
//! - **Setup** is the full everyday UI (and the default).
//! - **Admin** is Setup plus a strip of shortcuts to the machine's settings and
//!   integrations (screens, remote PIN, NDI/Syphon, Resolume, YouVersion, backups).
//!
//! Modes only hide UI; nothing is removed, and there is no PIN or lock: anyone can switch
//! from the toolbar chip. The choice is per machine, in `proworship-modes.json` in the
//! config folder. Presenter's optional parts live in the same file; missing keys keep
//! today's Presenter layout. Live safety (next, previous, clear, black) and the way
//! back out of Presenter cannot be turned off.

use super::menu_bar::MenuCommand;
use super::settings_window::SettingsTab;
use std::path::Path;

const MODES_FILE: &str = "proworship-modes.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum AppMode {
    Presenter,
    Admin,
    /// Unknown names (from a newer build) read as Setup. (`other` must be last.)
    #[default]
    #[serde(other)]
    Setup,
}

/// A part of the UI that a mode shows or hides. Plan/slides, live controls and stage
/// messages/timers are shown in every mode; they are listed so the matrix is complete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(super) enum Panel {
    /// Service plan / playlist list and the slide grid.
    PlanAndSlides,
    /// Go live, next, previous and clear.
    LiveControls,
    /// The large volunteer control bar.
    BigLiveControls,
    /// Stage messages and timers in the right column.
    StageMessagesTimers,
    /// Countdown timers in the right column.
    Countdowns,
    /// Stage messages in the right column.
    Messages,
    /// The Visuals (and Resolume) drawer.
    Visuals,
    /// Smart listening and the Smart drawer.
    Smart,
    /// Song / slide editor (the toolbar's Edit).
    SongEditor,
    /// Themes (looks), stage layouts, props and macros.
    ShowLookEditing,
    /// Plan editing: add, move, remove, link items; templates.
    PlanEditing,
    /// New show / playlist and library deletion.
    LibraryEditing,
    Settings,
    /// Planning Center, Remote, Smart setup and the More menu.
    Integrations,
    /// The Admin strip of settings shortcuts under the toolbar.
    AdminShortcuts,
}

impl Panel {
    #[cfg(test)]
    pub(super) const ALL: [Panel; 15] = [
        Panel::PlanAndSlides,
        Panel::LiveControls,
        Panel::BigLiveControls,
        Panel::StageMessagesTimers,
        Panel::Countdowns,
        Panel::Messages,
        Panel::Visuals,
        Panel::Smart,
        Panel::SongEditor,
        Panel::ShowLookEditing,
        Panel::PlanEditing,
        Panel::LibraryEditing,
        Panel::Settings,
        Panel::Integrations,
        Panel::AdminShortcuts,
    ];
}

/// Parts of Presenter an admin can show or hide. Defaults match Presenter today:
/// run tools stay visible; library changes, editing and Settings stay hidden.
/// Live safety and the mode chip are not in this list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct VolunteerParts {
    /// New shows, import, delete and other library changes.
    pub library: bool,
    /// Slide editor, plan editing, themes, stage layouts, props and macros.
    pub editing: bool,
    /// Visuals deck and Resolume.
    pub visuals: bool,
    /// Stage messages.
    pub messages: bool,
    /// Countdown timers.
    pub countdowns: bool,
    /// Smart listening and the Smart drawer.
    pub smart: bool,
    /// Settings, Planning Center, Remote and other setup pages.
    pub settings: bool,
}

impl Default for VolunteerParts {
    fn default() -> Self {
        Self {
            library: false,
            editing: false,
            visuals: true,
            messages: true,
            countdowns: true,
            smart: true,
            settings: false,
        }
    }
}

type VolunteerToggle = (&'static str, fn(&mut VolunteerParts) -> &mut bool);

impl VolunteerParts {
    pub(super) const TOGGLES: [VolunteerToggle; 7] = [
        ("Library changes", |p| &mut p.library),
        ("Editing", |p| &mut p.editing),
        ("Visuals", |p| &mut p.visuals),
        ("Messages", |p| &mut p.messages),
        ("Countdowns", |p| &mut p.countdowns),
        ("Smart", |p| &mut p.smart),
        ("Settings", |p| &mut p.settings),
    ];
}

/// The Admin strip: label and the Settings page it opens.
pub(super) const ADMIN_SHORTCUTS: [(&str, SettingsTab); 7] = [
    ("Screens & Outputs", SettingsTab::Screens),
    ("NDI / Syphon", SettingsTab::Screens),
    ("Remote & PIN", SettingsTab::Remote),
    ("Resolume", SettingsTab::Resolume),
    ("YouVersion", SettingsTab::Bible),
    ("Integrations", SettingsTab::Integrations),
    ("Backups", SettingsTab::Backups),
];

/// Which Admin chip to highlight while Settings shows `open_tab`. Two chips open the
/// Screens page, so the one last clicked wins; otherwise the first chip for the page.
pub(super) fn highlighted_admin_shortcut(
    open_tab: Option<SettingsTab>,
    last_clicked: Option<usize>,
) -> Option<usize> {
    let open_tab = open_tab?;
    last_clicked
        .filter(|&i| {
            ADMIN_SHORTCUTS
                .get(i)
                .is_some_and(|(_, tab)| *tab == open_tab)
        })
        .or_else(|| ADMIN_SHORTCUTS.iter().position(|(_, tab)| *tab == open_tab))
}

#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct ModesFile {
    pub mode: AppMode,
    pub volunteer: VolunteerParts,
}

impl AppMode {
    pub(super) const ALL: [AppMode; 3] = [AppMode::Presenter, AppMode::Setup, AppMode::Admin];

    pub(super) fn label(self) -> &'static str {
        match self {
            AppMode::Presenter => "Presenter",
            AppMode::Setup => "Setup",
            AppMode::Admin => "Admin",
        }
    }

    pub(super) fn description(self) -> &'static str {
        match self {
            AppMode::Presenter => "Run the service: plan, slides, go live. Editing is hidden.",
            AppMode::Setup => "Everything for building shows and plans.",
            AppMode::Admin => "Setup plus screens, remote, integrations and backups up front.",
        }
    }

    pub(super) fn is_presenter(self) -> bool {
        self == AppMode::Presenter
    }

    /// Whether this mode shows `panel`, using today's Presenter defaults.
    #[cfg(test)]
    pub(super) fn shows(self, panel: Panel) -> bool {
        self.shows_with(panel, &VolunteerParts::default())
    }

    /// Whether this mode shows `panel`. Presenter consults `parts`; live safety stays on.
    pub(super) fn shows_with(self, panel: Panel, parts: &VolunteerParts) -> bool {
        use Panel::*;
        match self {
            AppMode::Presenter => match panel {
                PlanAndSlides | LiveControls | BigLiveControls => true,
                StageMessagesTimers => parts.messages || parts.countdowns,
                Countdowns => parts.countdowns,
                Messages => parts.messages,
                Visuals => parts.visuals,
                Smart => parts.smart,
                SongEditor | ShowLookEditing | PlanEditing => parts.editing,
                LibraryEditing => parts.library,
                Settings | Integrations => parts.settings,
                AdminShortcuts => false,
            },
            AppMode::Setup => !matches!(panel, BigLiveControls | AdminShortcuts),
            AppMode::Admin => panel != BigLiveControls,
        }
    }

    /// Whether a menu-bar command (and its keyboard shortcut) runs in this mode, using
    /// today's Presenter defaults.
    #[cfg(test)]
    pub(super) fn allows_command(self, command: MenuCommand) -> bool {
        self.allows_command_with(command, &VolunteerParts::default())
    }

    /// Whether a menu-bar command (and its keyboard shortcut) runs in this mode.
    /// Presenter ignores commands for parts that are off; live control and leaving
    /// Presenter always work. Undo/Redo still reach text fields (stage messages);
    /// plan undo is off via `PlanEditing`.
    pub(super) fn allows_command_with(self, command: MenuCommand, parts: &VolunteerParts) -> bool {
        use MenuCommand::*;
        if !self.is_presenter() {
            return true;
        }
        match command {
            NextSlide | PreviousSlide | ClearSlide | ClearMedia | ClearProps | ClearAudio
            | ClearAll | ToggleAudience | ToggleStage | TogglePresenterMode | IdentifyScreens => {
                true
            }
            Settings | ConfigureScreens | PlanningCenter | Remote | SmartSettings => parts.settings,
            NewShow | NewSermon | Import | RestoreFromBackup => parts.library,
            EditMode | StageEditor | ThemeEditor => parts.editing,
            ToggleListening => parts.smart,
            _ => true,
        }
    }
}

/// Practice never opens audience or stage outputs. Other commands still run in the
/// control window so an operator can click through a plan.
pub(super) fn practice_allows_command(practice: bool, command: MenuCommand) -> bool {
    if !practice {
        return true;
    }
    !matches!(
        command,
        MenuCommand::ToggleAudience
            | MenuCommand::ToggleStage
            | MenuCommand::IdentifyScreens
            | MenuCommand::EditMode
    )
}

impl AppMode {
    /// Mode stored for this machine: `None` if there is no file yet; Setup if it is
    /// unreadable (after trying its backup).
    pub(super) fn load_stored(config_dir: &Path) -> Option<Self> {
        Self::load_file(config_dir).map(|file| file.mode)
    }

    fn load_file(config_dir: &Path) -> Option<ModesFile> {
        let path = config_dir.join(MODES_FILE);
        if !path.exists() && !path.with_extension("json.bak").exists() {
            return None;
        }
        let (file, warning) = canticle_store::load_with_backup::<ModesFile>(&path);
        if let Some(warning) = warning {
            eprintln!("{warning}");
        }
        Some(file.unwrap_or_default())
    }

    /// The mode to start in. Machines that had the older Presenter Mode switch on (and
    /// no modes file yet) start in Presenter; everything else defaults to Setup.
    pub(super) fn load(config_dir: &Path, legacy_presenter: bool) -> Self {
        Self::load_stored(config_dir).unwrap_or(if legacy_presenter {
            AppMode::Presenter
        } else {
            AppMode::Setup
        })
    }

    /// Volunteer parts stored for this machine. Missing files and missing keys keep
    /// today's Presenter layout.
    pub(super) fn load_volunteer(config_dir: &Path) -> VolunteerParts {
        Self::load_file(config_dir)
            .map(|file| file.volunteer)
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(super) fn save(self, config_dir: &Path) -> anyhow::Result<()> {
        Self::save_with(self, Self::load_volunteer(config_dir), config_dir)
    }

    pub(super) fn save_with(
        self,
        volunteer: VolunteerParts,
        config_dir: &Path,
    ) -> anyhow::Result<()> {
        canticle_store::save_prefs(
            &config_dir.join(MODES_FILE),
            &ModesFile {
                mode: self,
                volunteer,
            },
        )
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

    fn scratch(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!(
            "canticle-modes-{name}-{}-{}",
            std::process::id(),
            super::super::uid()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    #[test]
    fn missing_file_defaults_to_setup() {
        let dir = scratch("missing");
        assert_eq!(AppMode::load_stored(&dir.0), None);
        assert_eq!(AppMode::load(&dir.0, false), AppMode::Setup);
    }

    #[test]
    fn older_presenter_switch_migrates_only_without_a_modes_file() {
        let dir = scratch("legacy");
        assert_eq!(AppMode::load(&dir.0, true), AppMode::Presenter);
        AppMode::Admin.save(&dir.0).unwrap();
        assert_eq!(AppMode::load(&dir.0, true), AppMode::Admin);
    }

    #[test]
    fn each_mode_round_trips() {
        let dir = scratch("round-trip");
        for mode in AppMode::ALL {
            mode.save(&dir.0).unwrap();
            assert_eq!(AppMode::load(&dir.0, false), mode);
        }
        let text = std::fs::read_to_string(dir.0.join(MODES_FILE)).unwrap();
        assert!(text.contains("\"mode\": \"admin\""), "{text}");
    }

    #[test]
    fn corrupt_or_unknown_values_fall_back_to_setup() {
        let dir = scratch("corrupt");
        let path = dir.0.join(MODES_FILE);
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(AppMode::load(&dir.0, true), AppMode::Setup);
        std::fs::write(&path, r#"{"mode": "kiosk-from-the-future"}"#).unwrap();
        assert_eq!(AppMode::load(&dir.0, false), AppMode::Setup);
        std::fs::write(&path, r#"{"mode": 7}"#).unwrap();
        assert_eq!(AppMode::load(&dir.0, false), AppMode::Setup);
        std::fs::write(&path, "{}").unwrap();
        assert_eq!(AppMode::load(&dir.0, false), AppMode::Setup);
    }

    #[test]
    fn saving_keeps_unknown_keys() {
        let dir = scratch("unknown-keys");
        let path = dir.0.join(MODES_FILE);
        std::fs::write(&path, r#"{"mode": "presenter", "futureSetting": [1, 2]}"#).unwrap();
        assert_eq!(AppMode::load(&dir.0, false), AppMode::Presenter);
        AppMode::Admin.save(&dir.0).unwrap();
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["futureSetting"], serde_json::json!([1, 2]));
        assert_eq!(saved["mode"], "admin");
    }

    #[test]
    fn presenter_shows_only_run_panels() {
        let shown: Vec<Panel> = Panel::ALL
            .into_iter()
            .filter(|p| AppMode::Presenter.shows(*p))
            .collect();
        assert_eq!(
            shown,
            [
                Panel::PlanAndSlides,
                Panel::LiveControls,
                Panel::BigLiveControls,
                Panel::StageMessagesTimers,
                Panel::Countdowns,
                Panel::Messages,
                Panel::Visuals,
                Panel::Smart
            ]
        );
    }

    #[test]
    fn setup_shows_todays_ui_and_admin_adds_shortcuts() {
        for panel in Panel::ALL {
            let setup = AppMode::Setup.shows(panel);
            let admin = AppMode::Admin.shows(panel);
            match panel {
                Panel::BigLiveControls => assert!(!setup && !admin),
                Panel::AdminShortcuts => assert!(!setup && admin),
                _ => assert!(setup && admin, "{panel:?} is in Setup and Admin"),
            }
        }
    }

    #[test]
    fn presenter_ignores_editing_commands_but_keeps_live_control() {
        use MenuCommand::*;
        for command in [
            NextSlide,
            PreviousSlide,
            ClearSlide,
            ClearMedia,
            ClearProps,
            ClearAudio,
            ClearAll,
            ToggleAudience,
            ToggleStage,
            ShowMode,
            TogglePresenterMode,
            ToggleListening,
            ToggleFullScreen,
            Find,
            Copy,
            Undo,
        ] {
            assert!(AppMode::Presenter.allows_command(command), "{command:?}");
        }
        for command in [
            Settings,
            EditMode,
            NewShow,
            Import,
            ThemeEditor,
            StageEditor,
            Remote,
        ] {
            assert!(!AppMode::Presenter.allows_command(command), "{command:?}");
            assert!(AppMode::Setup.allows_command(command));
            assert!(AppMode::Admin.allows_command(command));
        }
    }

    #[test]
    fn old_modes_files_keep_todays_presenter_parts() {
        let dir = scratch("old-volunteer");
        let path = dir.0.join(MODES_FILE);
        std::fs::write(&path, r#"{"mode": "presenter"}"#).unwrap();
        assert_eq!(AppMode::load(&dir.0, false), AppMode::Presenter);
        assert_eq!(AppMode::load_volunteer(&dir.0), VolunteerParts::default());
        std::fs::write(&path, r#"{"mode": "presenter", "volunteer": {}}"#).unwrap();
        assert_eq!(AppMode::load_volunteer(&dir.0), VolunteerParts::default());
        std::fs::write(
            &path,
            r#"{"mode": "presenter", "volunteer": {"library": true}}"#,
        )
        .unwrap();
        let parts = AppMode::load_volunteer(&dir.0);
        assert!(parts.library);
        assert!(!parts.editing && !parts.settings);
        assert!(parts.visuals && parts.messages && parts.countdowns && parts.smart);
    }

    #[test]
    fn volunteer_parts_round_trip_and_keep_unknown_keys() {
        let dir = scratch("volunteer-round-trip");
        let path = dir.0.join(MODES_FILE);
        std::fs::write(
            &path,
            r#"{"mode": "presenter", "futureSetting": [1, 2], "volunteer": {"visuals": false}}"#,
        )
        .unwrap();
        let mut parts = AppMode::load_volunteer(&dir.0);
        assert!(!parts.visuals);
        parts.messages = false;
        AppMode::Presenter.save_with(parts, &dir.0).unwrap();
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["futureSetting"], serde_json::json!([1, 2]));
        assert_eq!(saved["volunteer"]["visuals"], false);
        assert_eq!(saved["volunteer"]["messages"], false);
        assert_eq!(AppMode::load_volunteer(&dir.0), parts);
    }

    #[test]
    fn live_safety_and_leaving_presenter_stay_on_when_every_part_is_off() {
        use MenuCommand::*;
        let parts = VolunteerParts {
            library: false,
            editing: false,
            visuals: false,
            messages: false,
            countdowns: false,
            smart: false,
            settings: false,
        };
        for panel in [
            Panel::PlanAndSlides,
            Panel::LiveControls,
            Panel::BigLiveControls,
        ] {
            assert!(
                AppMode::Presenter.shows_with(panel, &parts),
                "{panel:?} stays on"
            );
        }
        for panel in [
            Panel::LibraryEditing,
            Panel::SongEditor,
            Panel::PlanEditing,
            Panel::ShowLookEditing,
            Panel::Visuals,
            Panel::Messages,
            Panel::Countdowns,
            Panel::Smart,
            Panel::Settings,
            Panel::Integrations,
        ] {
            assert!(
                !AppMode::Presenter.shows_with(panel, &parts),
                "{panel:?} can be hidden"
            );
        }
        for command in [
            NextSlide,
            PreviousSlide,
            ClearSlide,
            ClearMedia,
            ClearProps,
            ClearAudio,
            ClearAll,
            TogglePresenterMode,
        ] {
            assert!(
                AppMode::Presenter.allows_command_with(command, &parts),
                "{command:?} stays on"
            );
        }
        for command in [
            Settings,
            NewShow,
            Import,
            EditMode,
            ThemeEditor,
            Remote,
            ToggleListening,
            SmartSettings,
        ] {
            assert!(
                !AppMode::Presenter.allows_command_with(command, &parts),
                "{command:?} follows its part"
            );
        }
    }

    #[test]
    fn turning_a_presenter_part_on_shows_it_and_its_commands() {
        use MenuCommand::*;
        let parts = VolunteerParts {
            library: true,
            editing: true,
            settings: true,
            visuals: false,
            smart: false,
            ..VolunteerParts::default()
        };
        assert!(AppMode::Presenter.shows_with(Panel::LibraryEditing, &parts));
        assert!(AppMode::Presenter.shows_with(Panel::SongEditor, &parts));
        assert!(AppMode::Presenter.shows_with(Panel::Settings, &parts));
        assert!(!AppMode::Presenter.shows_with(Panel::Visuals, &parts));
        assert!(!AppMode::Presenter.shows_with(Panel::Smart, &parts));
        assert!(AppMode::Presenter.allows_command_with(NewShow, &parts));
        assert!(AppMode::Presenter.allows_command_with(EditMode, &parts));
        assert!(AppMode::Presenter.allows_command_with(Settings, &parts));
        assert!(!AppMode::Presenter.allows_command_with(ToggleListening, &parts));
        assert!(AppMode::Setup.shows_with(Panel::Visuals, &parts));
        assert!(AppMode::Admin.allows_command_with(ToggleListening, &parts));
    }

    fn app(dir: &Scratch) -> super::super::CanticleApp {
        super::super::CanticleApp::with_config(Some(&dir.0), false)
    }

    #[test]
    fn switching_to_presenter_closes_setup_pages_and_back_keeps_them_closed() {
        let dir = scratch("switch");
        let mut app = app(&dir);
        assert_eq!(app.app_mode, AppMode::Setup);
        app.show_settings = true;
        app.show_remote = true;
        app.new_entry_open = true;
        app.set_app_mode(AppMode::Presenter);
        assert!(!app.show_settings && !app.show_remote && !app.new_entry_open);
        assert!(!app.edit_mode);
        app.toggle_presenter_mode();
        assert_eq!(app.app_mode, AppMode::Setup);
        app.toggle_presenter_mode();
        assert_eq!(app.app_mode, AppMode::Presenter);
    }

    #[test]
    fn presenter_menu_shortcuts_skip_settings_but_toggle_the_mode() {
        let dir = scratch("menu");
        let mut app = app(&dir);
        let ctx = eframe::egui::Context::default();
        app.set_app_mode(AppMode::Presenter);
        app.run_menu_command(&ctx, MenuCommand::Settings);
        assert!(!app.show_settings, "Cmd+, is ignored in Presenter");
        app.run_menu_command(&ctx, MenuCommand::Remote);
        assert!(!app.show_remote);
        app.run_menu_command(&ctx, MenuCommand::TogglePresenterMode);
        assert_eq!(app.app_mode, AppMode::Setup);
        app.run_menu_command(&ctx, MenuCommand::Settings);
        assert!(app.show_settings, "Setup opens Settings as before");
    }

    #[test]
    fn hidden_presenter_parts_block_menu_shortcuts_until_turned_on() {
        let dir = scratch("volunteer-menu");
        let mut app = app(&dir);
        let ctx = eframe::egui::Context::default();
        app.set_app_mode(AppMode::Presenter);
        app.volunteer_parts.smart = false;
        app.volunteer_parts.settings = true;
        app.run_menu_command(&ctx, MenuCommand::ToggleListening);
        assert!(
            app.smart.stt.listener.is_none(),
            "Smart stays off when the part is hidden"
        );
        app.run_menu_command(&ctx, MenuCommand::Settings);
        assert!(app.show_settings, "Settings opens when the admin allows it");
        app.run_menu_command(&ctx, MenuCommand::TogglePresenterMode);
        assert_eq!(app.app_mode, AppMode::Setup, "the way back always works");
    }

    #[test]
    fn volunteer_part_toggles_are_saved_with_the_mode() {
        let dir = scratch("volunteer-save");
        let mut app = app(&dir);
        app.volunteer_parts.visuals = false;
        app.volunteer_parts.library = true;
        app.set_app_mode(AppMode::Presenter);
        app.save_app_mode_if_changed();
        assert_eq!(AppMode::load(&dir.0, false), AppMode::Presenter);
        let parts = AppMode::load_volunteer(&dir.0);
        assert!(!parts.visuals && parts.library);
        assert!(parts.messages && parts.countdowns && parts.smart);
    }

    #[test]
    fn app_saves_the_mode_once_it_changes() {
        let dir = scratch("app-save");
        let mut app = app(&dir);
        app.save_app_mode_if_changed();
        assert!(!dir.0.join(MODES_FILE).exists(), "nothing to save yet");
        app.set_app_mode(AppMode::Admin);
        app.save_app_mode_if_changed();
        assert_eq!(AppMode::load(&dir.0, false), AppMode::Admin);
    }

    #[test]
    fn cmd_shift_p_returns_to_the_mode_presenter_was_entered_from() {
        let dir = scratch("toggle-admin");
        let mut app = app(&dir);
        let ctx = eframe::egui::Context::default();
        app.set_app_mode(AppMode::Admin);
        app.run_menu_command(&ctx, MenuCommand::TogglePresenterMode);
        assert_eq!(app.app_mode, AppMode::Presenter);
        app.run_menu_command(&ctx, MenuCommand::TogglePresenterMode);
        assert_eq!(app.app_mode, AppMode::Admin, "back to Admin, not Setup");
        app.set_app_mode(AppMode::Setup);
        app.toggle_presenter_mode();
        app.toggle_presenter_mode();
        assert_eq!(app.app_mode, AppMode::Setup);
    }

    #[test]
    fn presenter_greys_out_blocked_menu_commands() {
        use super::super::menu_bar::MenuState;
        use MenuCommand::*;
        let presenter = MenuState {
            presenter_mode: true,
            has_show: true,
            anything_on_screen: true,
            smart_enabled: true,
            ..Default::default()
        };
        let setup = MenuState {
            presenter_mode: false,
            ..presenter.clone()
        };
        for command in [
            Settings,
            NewShow,
            NewSermon,
            Import,
            RestoreFromBackup,
            EditMode,
            ConfigureScreens,
            SmartSettings,
            StageEditor,
            ThemeEditor,
            PlanningCenter,
            Remote,
        ] {
            assert!(
                !presenter.enabled(command),
                "{command:?} is off in Presenter"
            );
            assert!(setup.enabled(command), "{command:?} is on in Setup");
        }
        for command in [
            NextSlide,
            PreviousSlide,
            ClearAll,
            ToggleAudience,
            ToggleListening,
            TogglePresenterMode,
            BackUpNow,
        ] {
            assert!(
                presenter.enabled(command),
                "{command:?} stays on in Presenter"
            );
        }
        // Commands that need a show or output stay greyed out without one.
        let empty = MenuState {
            presenter_mode: true,
            ..Default::default()
        };
        assert!(!empty.enabled(NextSlide) && !empty.enabled(ClearAll));
    }

    #[test]
    fn presenter_switch_parks_a_theme_editor_that_cannot_be_saved() {
        let dir = scratch("theme-park");
        let mut app = app(&dir);
        // A folder where templates.json goes makes the theme save fail.
        std::fs::create_dir_all(dir.0.join("templates.json")).unwrap();
        app.theme_editor = Some(super::super::themes::ThemeEditor {
            id: "custom".into(),
            name: "Custom".into(),
            canvas: super::super::EditboxCanvas::from_items(&[]),
            dirty: true,
        });
        app.set_app_mode(AppMode::Presenter);
        assert!(
            app.theme_editor.is_none(),
            "Presenter is not held in the editor"
        );
        let notice = app.library_message.as_ref().map(|m| m.text.clone());
        assert!(
            notice
                .as_deref()
                .is_some_and(|t| t.contains("Could not save theme") && t.contains("set aside")),
            "{notice:?}"
        );
        // Per-frame enforcement does not retry the save or reopen the editor.
        app.library_message = None;
        for _ in 0..3 {
            app.enforce_app_mode();
        }
        assert!(app.theme_editor.is_none() && app.library_message.is_none());
        // Leaving Presenter brings the edits back.
        app.toggle_presenter_mode();
        let editor = app.theme_editor.as_ref().expect("theme editor reopens");
        assert!(editor.dirty && editor.name == "Custom");
    }

    #[test]
    fn presenter_saves_a_theme_editor_once_and_closes_it() {
        let dir = scratch("theme-save");
        let mut app = app(&dir);
        app.theme_editor = Some(super::super::themes::ThemeEditor {
            id: "custom".into(),
            name: "Custom".into(),
            canvas: super::super::EditboxCanvas::from_items(&[]),
            dirty: true,
        });
        app.set_app_mode(AppMode::Presenter);
        assert!(app.theme_editor.is_none() && app.parked_theme_editor.is_none());
        assert!(app.theme_list().iter().any(|(id, _)| id == "custom"));
    }

    #[test]
    fn presenter_hides_the_themes_tab() {
        let dir = scratch("themes-tab");
        let mut app = app(&dir);
        app.open_drawer_tab(super::super::DrawerTab::Templates);
        app.set_app_mode(AppMode::Presenter);
        assert!(app.drawer_tab == super::super::DrawerTab::Media);
        // Back/forward cannot land on it either: every Presenter frame moves off it.
        app.drawer_tab = super::super::DrawerTab::Templates;
        app.enforce_app_mode();
        assert!(app.drawer_tab == super::super::DrawerTab::Media);
    }

    /// Right-clicks a library row with real egui pointer events; true if a menu opened.
    fn right_click_library_row(app: &super::super::CanticleApp) -> bool {
        use eframe::egui;
        let ctx = egui::Context::default();
        let frame = |events| {
            let mut center = egui::Pos2::ZERO;
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(300.0, 300.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let row = super::super::item_row(ui, false, None, "Amazing Grace", "");
                    let mut delete_item = None;
                    app.library_row_languages_menu(
                        &row,
                        "amazing-grace",
                        "Amazing Grace",
                        &mut delete_item,
                    );
                    center = row.rect.center();
                },
            )
            .drop_without_applying_deltas();
            center
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Secondary,
            modifiers: egui::Modifiers::NONE,
        };
        let center = frame(vec![]);
        frame(vec![
            egui::Event::PointerMoved(center),
            button(center, true),
        ]);
        frame(vec![button(center, false)]);
        frame(vec![]);
        egui::Popup::is_any_open(&ctx)
    }

    #[test]
    fn presenter_library_rows_have_no_languages_menu() {
        let dir = scratch("languages");
        let mut app = app(&dir);
        assert!(right_click_library_row(&app), "Setup offers Languages…");
        app.set_app_mode(AppMode::Presenter);
        assert!(!right_click_library_row(&app), "Presenter offers no menu");
    }

    #[test]
    fn presenter_ignores_files_dropped_on_the_window() {
        use eframe::egui;
        let dir = scratch("drop");
        let mut app = app(&dir);
        app.set_app_mode(AppMode::Presenter);
        let song = dir.0.join("Amazing Grace.pro");
        std::fs::write(&song, "not really a song").unwrap();
        #[derive(Debug)]
        struct Dropped(std::path::PathBuf);
        impl egui::DroppedFile for Dropped {
            fn path(&self) -> &std::path::Path {
                &self.0
            }
            fn bytes(&self) -> Result<Vec<u8>, String> {
                std::fs::read(&self.0).map_err(|e| e.to_string())
            }
        }
        let ctx = egui::Context::default();
        ctx.run_ui(
            egui::RawInput {
                dropped_files: vec![std::sync::Arc::new(Dropped(song.clone()))],
                ..Default::default()
            },
            |ui| app.import_window_drop(ui.ctx()),
        )
        .drop_without_applying_deltas();
        assert!(!app.file_imports.active(), "no import starts");
        let notice = app.library_message.as_ref().map(|m| m.text.clone());
        assert!(
            notice.as_deref().is_some_and(|t| t.contains("Presenter")),
            "{notice:?}"
        );
    }

    #[test]
    fn presenter_back_up_now_and_listen_do_not_open_settings() {
        let dir = scratch("backup-listen");
        let mut app = app(&dir);
        let ctx = eframe::egui::Context::default();
        app.set_app_mode(AppMode::Presenter);
        app.run_menu_command(&ctx, MenuCommand::BackUpNow);
        assert!(!app.show_settings, "no flash of the Backups page");
        assert!(app.library_message.is_some());
        app.library_message = None;
        app.run_menu_command(&ctx, MenuCommand::ToggleListening);
        assert!(!app.show_settings, "no Smart settings in Presenter");
        let notice = app.library_message.as_ref().map(|m| m.text.clone());
        assert!(
            notice.as_deref().is_some_and(|t| t.contains("Listening")),
            "{notice:?}"
        );
        app.set_app_mode(AppMode::Setup);
        app.run_menu_command(&ctx, MenuCommand::ToggleListening);
        assert!(app.show_settings && app.settings_tab == SettingsTab::Smart);
    }

    #[test]
    fn only_the_clicked_admin_chip_is_highlighted() {
        let screens = Some(SettingsTab::Screens);
        let ndi = ADMIN_SHORTCUTS
            .iter()
            .position(|(label, _)| *label == "NDI / Syphon")
            .unwrap();
        assert_eq!(highlighted_admin_shortcut(screens, None), Some(0));
        assert_eq!(highlighted_admin_shortcut(screens, Some(0)), Some(0));
        assert_eq!(highlighted_admin_shortcut(screens, Some(ndi)), Some(ndi));
        // A stale click on another page falls back to the first chip for this page.
        assert_eq!(
            highlighted_admin_shortcut(Some(SettingsTab::Remote), Some(ndi)),
            Some(2)
        );
        assert_eq!(highlighted_admin_shortcut(None, Some(ndi)), None);
    }

    #[test]
    fn admin_shortcuts_cover_the_requested_settings() {
        let tabs: Vec<SettingsTab> = ADMIN_SHORTCUTS.iter().map(|(_, t)| *t).collect();
        for tab in [
            SettingsTab::Screens,
            SettingsTab::Remote,
            SettingsTab::Resolume,
            SettingsTab::Bible,
            SettingsTab::Backups,
        ] {
            assert!(tabs.contains(&tab), "{tab:?}");
        }
    }

    #[test]
    fn presenter_relink_is_blocked_unless_library_editing_is_on() {
        let dir = scratch("relink");
        let mut app = app(&dir);
        let ctx = eframe::egui::Context::default();
        app.set_app_mode(AppMode::Presenter);
        app.apply_media_banner_action(&ctx, crate::media_check::BannerAction::RelinkFolder);
        assert!(!app.media_check.relinking);
        let notice = app
            .library_message
            .as_ref()
            .map(|message| message.text.clone());
        assert!(
            notice
                .as_deref()
                .is_some_and(|text| text.contains("does not relink")),
            "{notice:?}"
        );

        app.library_message = None;
        app.volunteer_parts.library = true;
        app.apply_media_banner_action(&ctx, crate::media_check::BannerAction::RelinkFolder);
        assert!(
            !app.media_check.relinking,
            "no plan is open, so no worker starts"
        );
        let notice = app
            .library_message
            .as_ref()
            .map(|message| message.text.clone());
        assert!(
            notice
                .as_deref()
                .is_some_and(|text| text.contains("no plan is open")),
            "{notice:?}"
        );
    }

    fn play_a_visual(app: &mut super::super::CanticleApp) {
        app.visuals_deck = canticle_model::VisualsDeck::default();
        for layer in &mut app.visuals_deck.layers {
            layer.fade_ms = 0;
        }
        app.visuals_deck.clips.push(canticle_model::VisualClip {
            id: "clip-1".into(),
            layer_id: "layer-1".into(),
            column_id: "column-1".into(),
            path: "/first.png".into(),
            name: "first".into(),
            arena: None,
            effects: Vec::new(),
        });
        app.apply_visuals_action(super::super::visuals::VisualsAction::TriggerClip(
            "clip-1".into(),
        ));
        assert!(app.visuals_live.is_active());
    }

    #[test]
    fn presenter_without_visuals_can_stop_a_running_clip() {
        let dir = scratch("visuals-stop");
        let mut app = app(&dir);
        play_a_visual(&mut app);
        app.clear_everything();
        assert!(
            app.visuals_live.is_active(),
            "Setup Clear All leaves visual layers playing"
        );

        app.set_app_mode(AppMode::Presenter);
        app.volunteer_parts.visuals = false;
        app.enforce_app_mode();
        assert!(app.visuals_need_volunteer_stop());
        app.stop_all_visuals();
        assert!(!app.visuals_live.is_active());

        play_a_visual(&mut app);
        assert!(app.visuals_need_volunteer_stop());
        app.clear_everything();
        assert!(
            !app.visuals_live.is_active(),
            "Clear All stops visuals when the Visuals drawer is hidden"
        );
        assert!(!app.visuals_need_volunteer_stop());
    }

    #[test]
    fn settings_on_without_library_changes_blocks_import_restore_and_pco_import() {
        let dir = scratch("library-gate");
        let mut app = app(&dir);
        app.set_app_mode(AppMode::Presenter);
        app.volunteer_parts.settings = true;
        app.volunteer_parts.library = false;
        app.enforce_app_mode();

        app.open_settings(SettingsTab::Import);
        assert!(app.show_settings);
        assert_eq!(
            app.settings_tab,
            SettingsTab::General,
            "Import is not reachable when Library changes are off"
        );
        app.settings_tab = SettingsTab::Import;
        app.enforce_app_mode();
        assert_eq!(app.settings_tab, SettingsTab::General);

        let ctx = eframe::egui::Context::default();
        app.start_file_import(
            &ctx,
            super::super::library_import::ImportSource::Paths(vec![dir.0.join("song.txt")]),
        );
        assert!(!app.file_imports.active());
        assert!(app
            .library_message
            .as_ref()
            .is_some_and(|m| m.text.contains("Library changes")));

        let snapshot = canticle_store::backup::BackupInfo {
            path: dir.0.join("missing-backup"),
            created: 0,
            reason: canticle_store::backup::BackupReason::Manual,
            shows: 1,
            plans: 0,
            bytes: 0,
            skipped: Vec::new(),
        };
        assert!(app
            .restore_blocker()
            .is_some_and(|why| why.contains("Library changes")));
        app.restore_backup(None, &snapshot);
        assert!(app
            .restore_blocker()
            .is_some_and(|why| why.contains("Library changes")));

        app.import_pco_plan(
            canticle_cloud::pco::Plan {
                id: "1".into(),
                title: "Sunday".into(),
                series_title: None,
                sort_date: None,
                items_count: None,
                dates: None,
            },
            "service".into(),
        );
        assert!(
            app.pco_updates.is_empty(),
            "Planning Center import does not start"
        );
        assert!(app
            .library_message
            .as_ref()
            .is_some_and(|m| m.text.contains("Planning Center")));
    }
}

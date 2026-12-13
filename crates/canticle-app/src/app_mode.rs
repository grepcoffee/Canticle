//! Presenter, Setup and Admin: how much of Canticle this machine shows.
//!
//! - **Presenter** is run-only, for volunteers: the service plan, the slide grid, big
//!   go live / previous / next / clear buttons, stage messages and timers. Editing,
//!   Settings and integrations are out of sight.
//! - **Setup** is the full everyday UI (and the default).
//! - **Admin** is Setup plus a strip of shortcuts to the machine's settings and
//!   integrations (screens, remote PIN, NDI/Syphon, Resolume, YouVersion, backups).
//!
//! Modes only hide UI; nothing is removed, and there is no PIN or lock: anyone can switch
//! from the toolbar chip. The choice is per machine, in `proworship-modes.json` in the
//! config folder.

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
    pub(super) const ALL: [Panel; 11] = [
        Panel::PlanAndSlides,
        Panel::LiveControls,
        Panel::BigLiveControls,
        Panel::StageMessagesTimers,
        Panel::SongEditor,
        Panel::ShowLookEditing,
        Panel::PlanEditing,
        Panel::LibraryEditing,
        Panel::Settings,
        Panel::Integrations,
        Panel::AdminShortcuts,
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

#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct ModesFile {
    pub mode: AppMode,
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

    /// Whether this mode shows `panel`.
    pub(super) fn shows(self, panel: Panel) -> bool {
        use Panel::*;
        match self {
            AppMode::Presenter => matches!(
                panel,
                PlanAndSlides | LiveControls | BigLiveControls | StageMessagesTimers
            ),
            AppMode::Setup => !matches!(panel, BigLiveControls | AdminShortcuts),
            AppMode::Admin => panel != BigLiveControls,
        }
    }

    /// Whether a menu-bar command (and its keyboard shortcut) runs in this mode. Presenter
    /// ignores the ones that edit or open setup; live control keeps working. Undo/Redo
    /// still reach text fields (stage messages); plan undo is off via `PlanEditing`.
    pub(super) fn allows_command(self, command: MenuCommand) -> bool {
        use MenuCommand::*;
        if !self.is_presenter() {
            return true;
        }
        !matches!(
            command,
            Settings
                | NewShow
                | NewSermon
                | Import
                | RestoreFromBackup
                | EditMode
                | ConfigureScreens
                | SmartSettings
                | StageEditor
                | ThemeEditor
                | PlanningCenter
                | Remote
        )
    }

    /// Mode stored for this machine: `None` if there is no file yet; Setup if it is
    /// unreadable (after trying its backup).
    pub(super) fn load_stored(config_dir: &Path) -> Option<Self> {
        let path = config_dir.join(MODES_FILE);
        if !path.exists() && !path.with_extension("json.bak").exists() {
            return None;
        }
        let (file, warning) = canticle_store::load_with_backup::<ModesFile>(&path);
        if let Some(warning) = warning {
            eprintln!("{warning}");
        }
        Some(file.unwrap_or_default().mode)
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

    pub(super) fn save(self, config_dir: &Path) -> anyhow::Result<()> {
        canticle_store::save_prefs(&config_dir.join(MODES_FILE), &ModesFile { mode: self })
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
                Panel::StageMessagesTimers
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
}

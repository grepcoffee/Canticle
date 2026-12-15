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
}

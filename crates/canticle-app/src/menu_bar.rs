//! Native macOS menu bar (Apple HIG "The menu bar"): Canticle, File, Edit, View,
//! Presentation, Screens, Smart, Window, Help - every toolbar command is also here, with
//! keyboard shortcuts. Built with `muda`.
//!
//! - `MenuBar::install()` is called once from the eframe creation closure (main thread,
//!   after NSApp launched). Returns `None` off macOS or if installation fails.
//! - `MenuBar::poll()` returns the commands chosen since the last call (non-blocking).
//! - `MenuBar::sync(&MenuState)` updates check marks, enabled state and toggled titles
//!   ("Show Sidebar"/"Hide Sidebar"); called every frame, must be cheap when unchanged.
//! - Edit commands (Undo/Redo/Cut/Copy/Paste/Select All) can't reach egui as key
//!   presses once the menu owns their key equivalents, so `edit_events` turns them into
//!   `egui::Event`s that main.rs pushes into `RawInput` from `App::raw_input_hook`.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MenuCommand {
    // Canticle (app) menu
    About,
    Settings,
    /// Quit goes through the window's close request (not `NSApp terminate:`) so the
    /// restore and unsaved-edits guards run.
    Quit,
    // File
    NewShow,
    NewSermon,
    Import,
    Save,
    BackUpNow,
    RestoreFromBackup,
    ShowBackups,
    // Edit
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    Find,
    // View
    ShowMode,
    EditMode,
    TogglePresenterMode,
    ToggleSidebar,
    ToggleMediaBin,
    ToggleFullScreen,
    // Presentation
    NextSlide,
    PreviousSlide,
    ClearSlide,
    ClearMedia,
    ClearProps,
    ClearAudio,
    ClearAll,
    // Screens
    ToggleAudience,
    ToggleStage,
    ConfigureScreens,
    IdentifyScreens,
    // Smart
    ToggleListening,
    SmartSettings,
    // Window
    StageEditor,
    ThemeEditor,
    PlanningCenter,
    Remote,
    // Help (keep last for the menu coverage test)
    Troubleshoot,
    Help,
}

/// What the menus reflect (check marks, enabled state, toggled titles).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MenuState {
    pub edit_mode: bool,
    pub presenter_mode: bool,
    pub volunteer: super::app_mode::VolunteerParts,
    pub sidebar_visible: bool,
    pub media_bin_visible: bool,
    pub audience_on: bool,
    pub stage_on: bool,
    pub listening: bool,
    pub smart_enabled: bool,
    pub has_show: bool,
    pub anything_on_screen: bool,
}

impl MenuState {
    /// Whether `command` is enabled in the menu. Presenter greys out the commands it
    /// ignores (Settings, New Show, the editors and so on).
    #[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
    pub fn enabled(&self, command: MenuCommand) -> bool {
        use MenuCommand::*;
        let mode = if self.presenter_mode {
            super::app_mode::AppMode::Presenter
        } else {
            super::app_mode::AppMode::Setup
        };
        if !mode.allows_command_with(command, &self.volunteer) {
            return false;
        }
        match command {
            NextSlide | PreviousSlide => self.has_show,
            ClearSlide | ClearMedia | ClearProps | ClearAudio | ClearAll => self.anything_on_screen,
            ToggleListening => self.smart_enabled,
            _ => true,
        }
    }
}

#[cfg(target_os = "macos")]
pub use macos::MenuBar;

#[cfg(not(target_os = "macos"))]
pub struct MenuBar {}

#[cfg(not(target_os = "macos"))]
impl MenuBar {
    pub fn install() -> Option<Self> {
        None
    }

    pub fn poll(&self) -> Vec<MenuCommand> {
        Vec::new()
    }

    pub fn sync(&mut self, _state: &MenuState) {}
}

#[cfg(target_os = "macos")]
mod macos {
    use std::collections::HashMap;

    use muda::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;

    use super::{MenuCommand, MenuState};
    use MenuCommand::*;

    enum Entry {
        Action(MenuCommand, &'static str, Option<&'static str>),
        Native(fn(Option<&str>) -> PredefinedMenuItem, &'static str),
        Separator,
    }

    use Entry::{Action, Native, Separator};
    use PredefinedMenuItem as SystemItem;

    const SERVICES_TITLE: &str = "Services";

    const MENUS: &[(&str, &[Entry])] = &[
        (
            "Canticle",
            &[
                Action(About, "About Canticle", None),
                Separator,
                Action(Settings, "Settings…", Some("Cmd+Comma")),
                Separator,
                Native(SystemItem::services, SERVICES_TITLE),
                Separator,
                Native(SystemItem::hide, "Hide Canticle"),
                Native(SystemItem::hide_others, "Hide Others"),
                Native(SystemItem::show_all, "Show All"),
                Separator,
                Action(Quit, "Quit Canticle", Some("Cmd+Q")),
            ],
        ),
        (
            "File",
            &[
                Action(NewShow, "New Show", Some("Cmd+N")),
                Action(NewSermon, "New Sermon from Notes…", None),
                Action(Import, "Import…", None),
                Separator,
                Action(Save, "Save", Some("Cmd+S")),
                Separator,
                Action(BackUpNow, "Back Up Library Now", None),
                Action(RestoreFromBackup, "Restore from Backup…", None),
                Action(ShowBackups, "Show Backups in Finder", None),
            ],
        ),
        (
            "Edit",
            &[
                Action(Undo, "Undo", Some("Cmd+Z")),
                Action(Redo, "Redo", Some("Cmd+Shift+Z")),
                Separator,
                Action(Cut, "Cut", Some("Cmd+X")),
                Action(Copy, "Copy", Some("Cmd+C")),
                Action(Paste, "Paste", Some("Cmd+V")),
                Action(SelectAll, "Select All", Some("Cmd+A")),
                Separator,
                Action(Find, "Find…", Some("Cmd+F")),
            ],
        ),
        (
            "View",
            &[
                Action(ShowMode, "Show Mode", Some("Cmd+1")),
                Action(EditMode, "Edit Mode", Some("Cmd+2")),
                Action(TogglePresenterMode, "Presenter Mode", Some("Cmd+Shift+P")),
                Separator,
                Action(ToggleSidebar, "Show Sidebar", Some("Ctrl+Cmd+S")),
                Action(ToggleMediaBin, "Show Media Bin", Some("Alt+Cmd+B")),
                Separator,
                Action(ToggleFullScreen, "Enter Full Screen", Some("Ctrl+Cmd+F")),
            ],
        ),
        (
            "Presentation",
            &[
                Action(NextSlide, "Next Slide", None),
                Action(PreviousSlide, "Previous Slide", None),
                Separator,
                Action(ClearSlide, "Clear Slide", Some("Alt+Cmd+1")),
                Action(ClearMedia, "Clear Media", Some("Alt+Cmd+2")),
                Action(ClearProps, "Clear Props", Some("Alt+Cmd+3")),
                Action(ClearAudio, "Clear Audio", Some("Alt+Cmd+4")),
                Action(ClearAll, "Clear All", Some("Alt+Cmd+5")),
            ],
        ),
        (
            "Screens",
            &[
                Action(ToggleAudience, "Audience", Some("Cmd+3")),
                Action(ToggleStage, "Stage", Some("Cmd+4")),
                Separator,
                Action(ConfigureScreens, "Configure Screens…", Some("Alt+Cmd+C")),
                Action(IdentifyScreens, "Identify Screens", None),
            ],
        ),
        (
            "Smart",
            &[
                Action(ToggleListening, "Start Listening", Some("Cmd+L")),
                Separator,
                Action(SmartSettings, "Smart Settings…", None),
            ],
        ),
        (
            "Window",
            &[
                Native(SystemItem::minimize, "Minimize"),
                Native(SystemItem::zoom, "Zoom"),
                Separator,
                Action(StageEditor, "Stage Editor…", None),
                Action(ThemeEditor, "Theme Editor…", None),
                Action(PlanningCenter, "Planning Center…", None),
                Action(Remote, "Remote…", None),
                Separator,
                Native(SystemItem::bring_all_to_front, "Bring All to Front"),
            ],
        ),
        (
            "Help",
            &[
                Action(Troubleshoot, "Black Screen or No Sound…", None),
                Action(Help, "Canticle Help", None),
            ],
        ),
    ];

    /// "Alt+Cmd+1" as egui's key and (Command, Control, Option, Shift).
    fn parse_shortcut(shortcut: &str) -> Option<(egui::Key, [bool; 4])> {
        let mut held = [false; 4];
        let mut parts = shortcut.split('+').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                return Some((egui::Key::from_name(part)?, held));
            }
            held[match part {
                "Cmd" => 0,
                "Ctrl" => 1,
                "Alt" => 2,
                "Shift" => 3,
                _ => return None,
            }] = true;
        }
        None
    }

    pub(super) fn accelerator_command(
        key: egui::Key,
        modifiers: egui::Modifiers,
    ) -> Option<MenuCommand> {
        let pressed = (
            key,
            [
                modifiers.mac_cmd,
                modifiers.ctrl,
                modifiers.alt,
                modifiers.shift,
            ],
        );
        MENUS
            .iter()
            .flat_map(|(_, entries)| entries.iter())
            .find_map(|entry| match *entry {
                Action(command, _, Some(shortcut)) if parse_shortcut(shortcut) == Some(pressed) => {
                    Some(command)
                }
                _ => None,
            })
    }

    impl MenuState {
        fn checked(&self, command: MenuCommand) -> Option<bool> {
            match command {
                ShowMode => Some(!self.edit_mode),
                EditMode => Some(self.edit_mode),
                TogglePresenterMode => Some(self.presenter_mode),
                ToggleAudience => Some(self.audience_on),
                ToggleStage => Some(self.stage_on),
                _ => None,
            }
        }

        fn title(&self, command: MenuCommand, default: &'static str) -> &'static str {
            match command {
                ToggleSidebar if self.sidebar_visible => "Hide Sidebar",
                ToggleMediaBin if self.media_bin_visible => "Hide Media Bin",
                ToggleListening if self.listening => "Stop Listening",
                _ => default,
            }
        }
    }

    pub struct MenuBar {
        _menu: Menu,
        commands: HashMap<MenuId, MenuCommand>,
        items: HashMap<MenuCommand, (MenuItem, &'static str)>,
        check_items: HashMap<MenuCommand, CheckMenuItem>,
        last_state: MenuState,
    }

    impl MenuBar {
        pub fn install() -> Option<Self> {
            let app = NSApplication::sharedApplication(MainThreadMarker::new()?);
            let previous_app_menu = app
                .mainMenu()
                .and_then(|menu| menu.itemArray().firstObject()?.submenu());
            let menu = Menu::new();
            let last_state = MenuState::default();
            let mut commands = HashMap::new();
            let mut items = HashMap::new();
            let mut check_items = HashMap::new();
            let mut window_menu = None;
            let mut help_menu = None;

            for &(name, entries) in MENUS {
                let submenu = Submenu::new(name, true);
                // This lets muda register the displayed Services submenu with AppKit first.
                menu.append(&submenu).ok()?;
                for entry in entries {
                    match *entry {
                        Action(command, title, shortcut) => {
                            let accelerator = shortcut.map(str::parse).transpose().ok()?;
                            let enabled = last_state.enabled(command);
                            if let Some(checked) = last_state.checked(command) {
                                let item = CheckMenuItem::new(title, enabled, checked, accelerator);
                                submenu.append(&item).ok()?;
                                commands.insert(item.id().clone(), command);
                                check_items.insert(command, item);
                            } else {
                                let item = MenuItem::new(title, enabled, accelerator);
                                submenu.append(&item).ok()?;
                                commands.insert(item.id().clone(), command);
                                items.insert(command, (item, title));
                            }
                        }
                        Native(make, title) => submenu.append(&make(Some(title))).ok()?,
                        Separator => submenu.append(&SystemItem::separator()).ok()?,
                    }
                }

                match name {
                    "Window" => window_menu = Some(submenu),
                    "Help" => help_menu = Some(submenu),
                    _ => {}
                }
            }

            let window_menu = window_menu?;
            let help_menu = help_menu?;
            menu.init_for_nsapp();

            // AppKit can keep the Services submenu that winit registered at launch.
            // Move it to the visible menu item so the system still populates it.
            if let (Some(previous_app_menu), Some(services)) =
                (previous_app_menu, app.servicesMenu())
            {
                let index = previous_app_menu.indexOfItemWithSubmenu(Some(&services));
                if index >= 0 {
                    let previous_item = previous_app_menu.itemAtIndex(index)?;
                    let app_menu = app.mainMenu()?.itemAtIndex(0)?.submenu()?;
                    let services_item = app_menu
                        .itemArray()
                        .iter()
                        .find(|item| item.title().to_string() == SERVICES_TITLE)?;
                    previous_item.setSubmenu(None);
                    services_item.setSubmenu(Some(&services));
                }
            }

            window_menu.set_as_windows_menu_for_nsapp();
            help_menu.set_as_help_menu_for_nsapp();

            Some(Self {
                _menu: menu,
                commands,
                items,
                check_items,
                last_state,
            })
        }

        pub fn poll(&self) -> Vec<MenuCommand> {
            MenuEvent::receiver()
                .try_iter()
                .filter_map(|event| {
                    let command = *self.commands.get(event.id())?;
                    // muda toggles check items on click. The app may keep its previous state.
                    if let Some(checked) = self.last_state.checked(command) {
                        self.check_items[&command].set_checked(checked);
                    }
                    Some(command)
                })
                .collect()
        }

        pub fn sync(&mut self, state: &MenuState) {
            if self.last_state == *state {
                return;
            }

            for (&command, (item, default_title)) in &self.items {
                let title = state.title(command, default_title);
                if title != self.last_state.title(command, default_title) {
                    item.set_text(title);
                }
                let enabled = state.enabled(command);
                if enabled != self.last_state.enabled(command) {
                    item.set_enabled(enabled);
                }
            }
            for (&command, item) in &self.check_items {
                if let Some(checked) = state.checked(command) {
                    item.set_checked(checked);
                }
            }

            self.last_state = state.clone();
        }
    }

    #[cfg(test)]
    mod tests {
        use std::collections::HashSet;

        use muda::accelerator::Accelerator;

        use super::*;

        #[test]
        fn every_menu_shortcut_can_be_matched_from_a_forwarded_key() {
            for (_, entries) in MENUS {
                for entry in *entries {
                    if let Action(command, title, Some(shortcut)) = *entry {
                        let (key, [mac_cmd, ctrl, alt, shift]) =
                            parse_shortcut(shortcut).unwrap_or_else(|| panic!("{title}"));
                        let modifiers = egui::Modifiers {
                            alt,
                            ctrl,
                            shift,
                            mac_cmd,
                            command: mac_cmd,
                        };
                        assert_eq!(accelerator_command(key, modifiers), Some(command));
                    }
                }
            }
            assert_eq!(
                accelerator_command(egui::Key::V, egui::Modifiers::NONE),
                None
            );
        }

        #[test]
        fn commands_and_shortcuts_are_unique() {
            let mut commands = HashSet::new();
            // AppKit actions get these shortcuts from muda's predefined items.
            let mut shortcuts = HashSet::<Accelerator>::new();
            for shortcut in ["Cmd+H", "Alt+Cmd+H", "Cmd+M"] {
                assert!(shortcuts.insert(shortcut.parse().unwrap()));
            }

            for &(name, entries) in MENUS {
                for entry in entries {
                    if let Action(command, title, shortcut) = *entry {
                        assert!(commands.insert(command), "Duplicate command {command:?}");
                        if let Some(shortcut) = shortcut {
                            assert!(
                                shortcuts.insert(shortcut.parse().unwrap()),
                                "Duplicate shortcut {shortcut} on {name} > {title}"
                            );
                        }
                    }
                }
            }
            assert_eq!(commands.len(), Help as usize + 1);
        }
    }
}

/// The command whose menu shortcut this is, where only the native menu would act on
/// it: a key forwarded from an output window never reaches that menu. Edit commands
/// are left to egui, which handles their keys itself.
pub fn accelerator_command(key: egui::Key, modifiers: egui::Modifiers) -> Option<MenuCommand> {
    #[cfg(target_os = "macos")]
    {
        macos::accelerator_command(key, modifiers).filter(|&c| edit_events(c).is_empty())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (key, modifiers);
        None
    }
}

/// The egui input events for an Edit command (empty for any other command).
pub fn edit_events(command: MenuCommand) -> Vec<egui::Event> {
    use egui::{Event, Key, Modifiers};

    let (key, modifiers) = match command {
        MenuCommand::Copy => return vec![Event::Copy],
        MenuCommand::Cut => return vec![Event::Cut],
        #[cfg(not(target_os = "android"))]
        MenuCommand::Paste => {
            return arboard::Clipboard::new()
                .and_then(|mut clipboard| clipboard.get_text())
                .ok()
                .filter(|text| !text.is_empty())
                .map(Event::Paste)
                .into_iter()
                .collect();
        }
        MenuCommand::Undo => (Key::Z, Modifiers::COMMAND),
        MenuCommand::Redo => (Key::Z, Modifiers::COMMAND | Modifiers::SHIFT),
        MenuCommand::SelectAll => (Key::A, Modifiers::COMMAND),
        _ => return Vec::new(),
    };

    [true, false]
        .into_iter()
        .map(|pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        })
        .collect()
}

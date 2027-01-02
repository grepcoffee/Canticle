//! Phase 0 task #05 (show listing + read-only preview) + Phase 1 task #07 (Editbox:
//! drag/resize/snap), backed by the real canticle-store crate (task #06). Rich-text
//! editing (task #08) is next - the Editbox here moves/resizes real items' box styles
//! but doesn't yet let you edit their text content or run-level styling.

use eframe::egui;
mod app_mode;
mod auto_advance; // SERVICE
mod bible_find;
mod bible_import;
mod bundled_songs;
mod ccli_report; // CCLI
mod chord_charts; // CHORDS
mod chord_pdf; // CHORDS
mod copyright_display;
mod countdowns; // SERVICE
mod cue_pad;
mod demo_content;
mod draw;
mod editor_sidebar;
mod flight_log;
mod help_panel;
mod library_actions;
mod library_import;
mod library_search; // NUMBERS
mod live_commands;
mod lower_third;
mod lyric_layout; // LAYOUT
mod lyrics_feeds;
mod media_check;
mod menu_actions;
mod menu_bar;
mod messages; // SERVICE
mod midi_control; // MIDI
mod ndi_output; // NDI
mod next_slide;
mod notice;
mod output_host; // OUTPUT PROCESS
mod output_view;
mod pco_login;
mod pco_sidebar;
mod pdf_fonts; // CHORDS
mod phonetic_input; // MALAYALAM
mod plan_panel;
mod plan_view;
mod planner;
mod practice;
mod print_service; // SERVICE
mod remote_sessions;
mod right_panel;
mod screen_test;
mod screens;
mod secret_store;
mod sermon_artwork;
mod sermon_builder;
mod sermon_styles;
mod settings_window;
mod show_keys;
mod slide_grid;
mod smart;
mod smart_live;
mod song_follow;
mod song_languages;
mod song_numbers; // NUMBERS
mod split_verses;
mod stage_view;
mod startup;
mod update_check;
mod youversion;
use app_mode::{AppMode, Panel, VolunteerParts};
use notice::LibraryNotice;
use settings_window::SettingsTab;
mod ai_change_log;
mod ai_chat;
mod arena_controls;
mod backups;
mod category_icon;
mod cover_display;
mod crash_log;
mod display_sleep;
mod live_restore;
mod plan_undo;
mod resolume;
mod sidebar_rows;
mod stage_layouts;
mod team_messages;
mod themes;
mod visuals;
mod visuals_deck;
mod visuals_tempo;
mod watchdog;
use canticle_app::slide_editor::{
    apply_song_changes, ApplyScope, SlideEditor as EditboxCanvas, SongStyleChange,
};
use canticle_store::{DataPaths, TrimmedShows};
use sidebar_rows::{item_row, source_row, source_row_response};

struct ShowListing {
    id: String,
    name: String,
    category: Option<String>,
    /// The catalog's modified (else created) time, to notice a changed song file.
    stamp: i64,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
enum NewEntryKind {
    Show,
    Playlist,
    Category,
}

#[derive(Default)]
struct NewEntryDraft {
    name: String,
    error: Option<String>,
}

#[derive(Clone)]
enum PendingDelete {
    Item { id: String, name: String },
    Collection { id: String, name: String },
    Category { name: String, item_count: usize },
}

/// ProPresenter-style split: "Library" is every real show (what the old flat list
/// showed - fine for browsing, but not what you actually run through live); "Plans" is
/// the real `projects.json` data (task #11's `Project`/`ProjectShowRef` model) - an
/// ordered, curated running order, exactly the shape a Planning Center "Plan" import
/// would eventually populate.
#[derive(PartialEq, Clone, Copy)]
enum LibraryTab {
    Library,
    Plans,
}

/// Task #12: a real native OS window (an egui multi-viewport, which `eframe` backs with
/// an actual second `winit::Window` + GPU surface - not a panel embedded in the control
/// window) whose content is independently assigned from here. Slide text, the chosen
/// particle effect, the current slide's real background image, its real active overlays'
/// text, and real transitions between slide changes all render through the real wgpu
/// compositor pipeline (task #12's follow-ups, `canticle_compositor::output_paint`/
/// `effects_paint`/`background_paint`/`overlay_paint`/`transition_paint`) rather than
/// plain egui widgets. `output_view` shares that layer composition with the preview.
struct OutputWindow {
    id: egui::ViewportId,
    /// `ScreenConfig::id` of the screen this window shows, bound when it opens
    /// (`bind_output_screens`); empty until bound.
    screen: String,
    source: Option<String>,
    slide_index: Option<usize>,
    /// Slide id last presented on this output, kept across a text clear.
    slide_id: Option<String>,
    show_layout: Option<String>,
    needs_restore: bool,
    text: String,
    slide_items: Vec<canticle_model::Item>,
    /// The source is a song (not scripture or a cleared source): inline `[G]` chords are
    /// taken out of its lyrics on output. Kept in step with `source` every frame.
    slide_is_song: bool,
    bg: egui::Color32,
    /// Directly chosen per output window - **not** yet driven by the real app's
    /// `settings_synced.json` `effects` map / a `Layout`'s `SlideData.effects` (see
    /// `canticle_compositor::effects_paint`'s doc comment for why that's a separate,
    /// larger follow-up rather than being wired here).
    effect: canticle_compositor::effects_paint::EffectKind,
    /// Resolved from the current slide's real `ResolvedSlide::background` (a `Media` id)
    /// -> `Show.media[id].path` - a genuine per-slide background, not a UI choice like
    /// `effect` above. `None` when the slide has no background, the id doesn't resolve,
    /// or the referenced media has no `path` (e.g. a camera source).
    background_path: Option<String>,
    /// Resolved from the current slide's real `ResolvedSlide::overlays` -> the real
    /// `overlays.json`-backed `self.overlays` - genuine per-slide overlay data, same as
    /// `background_path` above. See `resolve_overlay_items`'s doc comment for what's
    /// covered (text + plain colored/bordered boxes) and what isn't (gradients, the
    /// dynamic clock item).
    overlay_text_items: Vec<canticle_compositor::overlay_paint::OverlayTextItem>,
    overlay_box_items: Vec<canticle_compositor::overlay_paint::OverlayBoxItem>,
    /// Set by `move_slide` when the newly-entered slide's real `Transition` starts a
    /// real animated transition; cleared once its duration has elapsed. `None` means
    /// render the four layers directly (the steady-state path) rather than through
    /// `transition_paint::TransitionOutputCallback`.
    transition: Option<ActiveTransition>,
    /// Props and the shown message (right panel): on every output, above the slide,
    /// and untouched by slide changes.
    global_text_items: Vec<canticle_compositor::overlay_paint::OverlayTextItem>,
    global_box_items: Vec<canticle_compositor::overlay_paint::OverlayBoxItem>,
    /// The shown message (right panel), kept apart from props so a Look can hide one
    /// and keep the other.
    message_text_items: Vec<canticle_compositor::overlay_paint::OverlayTextItem>,
    message_box_items: Vec<canticle_compositor::overlay_paint::OverlayBoxItem>,
    countdowns: Vec<countdowns::Countdown>, // SERVICE
    /// This screen's Look (Configure Screens): which layers it shows, an alternate
    /// theme, a line limit and a background color.
    look: screens::Look,
    /// The text boxes of `look.theme`, resolved when the look is applied.
    look_theme: Option<Vec<canticle_model::Item>>,
    /// The presentation theme used by native lyrics when the Look inherits it.
    native_lyrics_theme: Option<Vec<canticle_model::Item>>,
    /// Cached presentation theme id; avoids reparsing the show on every frame.
    source_theme_id: Option<String>,
    /// Song credits (copyright display) for the slide on this output.
    copyright_text_items: Vec<canticle_compositor::overlay_paint::OverlayTextItem>,
    /// Ordered lyric blocks for the native animated Look. Kept per output so two
    /// audiences can animate independently while sharing the same presentation data.
    native_lyrics_blocks: Vec<String>,
    /// Blocks intentionally suppressed by a title/blank/disabled slide. Empty lyric
    /// blocks without this marker must use the ordinary compositor text path.
    native_lyrics_suppressed: Vec<bool>,
    native_lyrics_index: Option<usize>,
    native_lyrics_previous: Option<usize>,
    native_lyrics_started: Option<std::time::Instant>,
    /// Optional effect supplied by the selected theme: none, column, space or tunnel.
    native_lyrics_effect: String,
    /// Last clear of this output's text, kept so a crash can restore the same clears.
    cleared_text: bool,
    cleared_background: bool,
    cleared_effect: bool,
    /// Slide index kept when Clear Text or Clear All blanks `slide_index`.
    cleared_slide_index: Option<usize>,
    /// Effect kept when Clear Effect or Clear All sets the live effect to none.
    cleared_effect_kind: Option<canticle_compositor::effects_paint::EffectKind>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClearLayer {
    Background,
    Effect,
    Text,
    All,
}

impl OutputWindow {
    fn live_show_id(&self) -> Option<&str> {
        self.slide_index.and(self.source.as_deref())
    }

    fn blank(id: egui::ViewportId) -> Self {
        OutputWindow {
            id,
            screen: String::new(),
            source: None,
            slide_index: None,
            slide_id: None,
            show_layout: None,
            needs_restore: false,
            text: String::new(),
            slide_items: Vec::new(),
            slide_is_song: false,
            bg: egui::Color32::BLACK,
            effect: canticle_compositor::effects_paint::EffectKind::None,
            background_path: None,
            overlay_text_items: Vec::new(),
            overlay_box_items: Vec::new(),
            transition: None,
            global_text_items: Vec::new(),
            global_box_items: Vec::new(),
            message_text_items: Vec::new(),
            message_box_items: Vec::new(),
            countdowns: Vec::new(), // SERVICE
            look: screens::Look::default(),
            look_theme: None,
            native_lyrics_theme: None,
            source_theme_id: None,
            copyright_text_items: Vec::new(),
            native_lyrics_blocks: Vec::new(),
            native_lyrics_suppressed: Vec::new(),
            native_lyrics_index: None,
            native_lyrics_previous: None,
            native_lyrics_started: None,
            native_lyrics_effect: "none".into(),
            cleared_text: false,
            cleared_background: false,
            cleared_effect: false,
            cleared_slide_index: None,
            cleared_effect_kind: None,
        }
    }

    fn clear(&mut self, layer: ClearLayer) {
        self.transition = None;
        self.needs_restore = true;
        if matches!(layer, ClearLayer::Text | ClearLayer::All) {
            if self.slide_index.is_some() {
                self.cleared_slide_index = self.slide_index;
            }
            self.slide_index = None;
        }
        match layer {
            ClearLayer::Background => {
                self.background_path = None;
                self.cleared_background = true;
            }
            ClearLayer::Effect => {
                if !self.cleared_effect {
                    self.cleared_effect_kind = Some(self.effect);
                }
                self.effect = canticle_compositor::effects_paint::EffectKind::None;
                self.cleared_effect = true;
            }
            ClearLayer::Text => {
                self.text.clear();
                self.slide_items.clear();
                self.native_lyrics_blocks.clear();
                self.native_lyrics_index = None;
                self.native_lyrics_previous = None;
                self.native_lyrics_started = None;
                self.cleared_text = true;
            }
            ClearLayer::All => {
                self.background_path = None;
                if !self.cleared_effect {
                    self.cleared_effect_kind = Some(self.effect);
                }
                self.effect = canticle_compositor::effects_paint::EffectKind::None;
                self.cleared_text = true;
                self.cleared_background = true;
                self.cleared_effect = true;
                self.text.clear();
                self.slide_items.clear();
                self.native_lyrics_blocks.clear();
                self.native_lyrics_index = None;
                self.native_lyrics_previous = None;
                self.native_lyrics_started = None;
                self.overlay_text_items.clear();
                self.overlay_box_items.clear();
                self.bg = egui::Color32::BLACK;
            }
        }
    }

    /// Choose a live effect. A newly picked effect is no longer a cleared layer,
    /// so Help restore must not put the old effect back.
    fn set_effect(&mut self, kind: canticle_compositor::effects_paint::EffectKind) {
        self.effect = kind;
        self.cleared_effect = false;
        self.cleared_effect_kind = None;
    }
}

/// A transition in progress for one output window - the "outgoing" slide's real content
/// (captured at the moment the slide changed) plus when it started and how long it runs,
/// read from the newly-entered slide's real `ResolvedSlide::transition` (falling back to
/// a sensible default when the slide has none set).
struct ActiveTransition {
    kind: canticle_compositor::transition_geometry::TransitionKind,
    easing: String,
    started: std::time::Instant,
    duration: std::time::Duration,
    outgoing: canticle_compositor::transition_paint::SlideSnapshot,
    outgoing_native_lyrics: Option<output_view::NativeLyricsTextSnapshot>,
}

struct PendingSongChanges {
    items: Vec<canticle_model::Item>,
    changes: Vec<SongStyleChange>,
}

/// Stable per-output key for both `output_paint::SlideOutputCallback`'s and
/// `effects_paint::EffectsOutputCallback`'s `resource_key` - each output window needs its
/// own GPU text/simulation resources (see those modules' doc comments for why), and
/// `egui::ViewportId`'s inner value is already a unique u64 hash, so it's reused directly
/// rather than inventing a second id scheme.
fn output_resource_key(id: egui::ViewportId) -> u64 {
    id.0.value()
}

struct CanticleApp {
    paths: anyhow::Result<DataPaths>,
    listings: Vec<ShowListing>,
    selected: Option<usize>,
    /// Set when `select`'s real `canticle_store::load_show` fails - shown by the center
    /// panel's slide grid in place of the grid itself (the old plain-text "Preview" view
    /// this field named is gone, replaced by the real slide grid - see `show_slide_grid`).
    load_error: Option<String>,
    editbox: Option<EditboxCanvas>,
    /// Background image of the slide being edited, painted under the editor canvas.
    editor_background: Option<String>,
    edit_mode: bool,
    outputs: Vec<OutputWindow>,
    next_output_id: u32,
    preview_output: Option<egui::ViewportId>,
    /// The operator turned the audience screens off on purpose; auto-open leaves them off
    /// until the operator turns them back on.
    audience_turned_off: bool,
    /// Arm-then-confirm state for turning the audience screens off from the toolbar light.
    audience_arm: show_keys::AudienceArm,
    /// Last frame's text focus and overlays, and the cooldown, for Shift+Esc Clear All.
    esc_state: show_keys::EscState,
    library_query: String,
    song_numbers: song_numbers::SongNumbers, // NUMBERS
    cue_pad: cue_pad::CuePad,
    /// Library source picked in the sidebar: `None` = all shows, `Some(category)` otherwise
    /// (`Some("")` = shows without a category).
    library_category: Option<String>,
    /// Switching forms leaves each unfinished draft intact.
    new_entry_open: bool,
    new_entry_kind: NewEntryKind,
    focus_new_entry: bool,
    item_draft: NewEntryDraft,
    category_draft: NewEntryDraft,
    collection_draft: NewEntryDraft,
    new_entry_lyrics: String,
    pending_delete: Option<PendingDelete>,
    /// User-created categories, including categories with no shows yet.
    library_categories: Vec<String>,
    capture: Option<startup::Capture>,
    /// `PROWORSHIP_SMOKE_QUIT_AFTER_SECS`: quit on a timer (CI launch smoke test).
    smoke_quit: Option<startup::SmokeQuit>,
    pending_resource_release: Vec<u64>,
    /// How many stage-screen preview keys were used last frame.
    stage_preview_slots: usize,
    editor_dirty: bool,
    editor_save_at: Option<std::time::Instant>,
    editor_error: Option<String>,
    editor_notes: String,
    editor_notes_dirty: bool,
    editor_apply_scope: ApplyScope,
    editor_song_changes: Vec<PendingSongChanges>,
    library_message: Option<LibraryNotice>,
    backups: backups::Backups,
    update_check: update_check::UpdateCheck,
    /// Set once from `eframe::CreationContext::wgpu_render_state` in `main()` - lets output
    /// viewports paint through the real compositor text pipeline (task #12's follow-up) via
    /// `canticle_compositor::output_paint::SlideOutputCallback` instead of a plain egui label.
    /// `None` in tests (`CanticleApp::new()` has no GPU context there) or if eframe somehow
    /// started on a non-wgpu backend - either way, output windows fall back to the label.
    output_target_format: Option<eframe::wgpu::TextureFormat>,
    settings: Option<canticle_store::Settings>,
    show_settings: bool,
    settings_search: String,
    settings_tab: SettingsTab,
    settings_error: Option<String>,
    drawer_tab: DrawerTab,
    /// FreeShow collapses the drawer to its tab row when the active tab is clicked again.
    drawer_collapsed: bool,
    /// Selected category in the Shows drawer's left category column (FreeShow's drawer
    /// `Navigation`). `None` = "All" (every show across every category).
    drawer_category: Option<String>,
    /// Media bin: name filter, hidden sidebar, back/forward history.
    drawer_query: String,
    drawer_sidebar_hidden: bool,
    /// The left Library/Plans column (View > Hide Sidebar).
    library_hidden: bool,
    /// The native macOS menu bar (not installed in screenshot runs).
    menu_bar: Option<menu_bar::MenuBar>,
    /// Set-aside edits whose recovery file could not be written yet: retried every
    /// [`PENDING_RECOVERY_RETRY`], and the window will not close while any are left.
    pending_recovery: Vec<(std::path::PathBuf, serde_json::Value)>,
    pending_recovery_tried: Option<std::time::Instant>,
    /// Edit commands chosen in the menu bar, fed to egui on the next frame.
    menu_edit_events: Vec<egui::Event>,
    show_about: bool,
    help: help_panel::HelpPanel,
    practice: practice::PracticeState,
    song_follow: song_follow::SongFollowState,
    drawer_back: Vec<DrawerTab>,
    drawer_forward: Vec<DrawerTab>,
    overlays: Option<canticle_model::Overlays>,
    templates: Option<canticle_model::Templates>,
    media_folder: String,
    media_entries: Vec<canticle_store::MediaEntry>,
    current_cursor: Option<canticle_model::LayoutCursor>,
    bible: Option<(String, canticle_model::Bible)>,
    split_verses: split_verses::SplitVerses,
    bible_message: Option<String>,
    /// (id, file) the local Bible was read from, to read it again before sending.
    bible_file: Option<bible_import::BibleFile>,
    bible_find: bible_find::BibleFind,
    scripture_book: String,
    scripture_chapter: i64,
    scripture_verse_start: i64,
    scripture_verse_end: i64,
    /// (book, chapter, last chapter) of a passage that runs over chapters.
    scripture_span: Option<(String, i64, i64)>,
    scripture_message: Option<String>,
    youversion: youversion::YouVersion,
    projects: Option<canticle_model::ProjectsFile>,
    calendar_selected_day: Option<(i64, i64, i64)>,
    timer_message: Option<String>,
    // task #21: kept alive for the app's whole lifetime - dropping the runtime would
    // shut down the spawned remote server's background worker threads.
    _remote_runtime: Option<tokio::runtime::Runtime>,
    /// The phone/tablet Remote server, while Settings › Remote Control has it on.
    remote_server: Option<RemoteServer>,
    remote_action_rx: Option<tokio::sync::mpsc::Receiver<canticle_remote_server::RemoteCommand>>,
    planner_edit_rx:
        Option<tokio::sync::mpsc::Receiver<canticle_remote_server::planner::PlannerRequest>>,
    remote_error: Option<String>,
    /// Remote on/off and PIN, from Canticle's own `proworship-remote.json`.
    remote_control: canticle_store::RemoteControlSettings,
    draw: draw::DrawState,
    /// `--no-remote`: the Remote server stays off this session whatever Settings says.
    remote_disabled_by_flag: bool,
    /// `--sample`: skip the GitHub update check; the library is a throwaway folder.
    sample_session: bool,
    show_remote: bool,
    library_tab: LibraryTab,
    selected_plan: Option<canticle_model::Id>,
    /// Selected header/item within the selected plan.
    selected_plan_entry: Option<usize>,
    plan_panel: plan_panel::PanelState,
    plan_undo: plan_undo::PlanUndo,
    /// ProPresenter "Continuous Playlist": with a plan open, the center shows the whole service.
    continuous_plan: bool,
    /// Plan entry to scroll the continuous view to on the next frame.
    plan_scroll_to: Option<usize>,
    /// (plan id, entry) whose slides are current/live in the continuous view.
    plan_live_entry: Option<(String, usize)>,
    /// Stable plan-row id for the live entry, so a speaker session survives reorder.
    plan_live_item_id: Option<String>,
    /// Show currently presented on output.
    plan_live_show: Option<String>,
    /// Visuals deck (visuals.json) and what is playing on its layers.
    visuals_deck: canticle_model::VisualsDeck,
    visuals_live: visuals::VisualsLive,
    /// Link to a hidden Resolume Arena, when switched on in Settings › Integrations.
    resolume: resolume::ResolumeLink,
    visuals_demo: bool,
    /// Parsed shows for the continuous view, keyed by name, valid while the file mtime matches.
    plan_show_cache:
        std::collections::HashMap<String, (Option<std::time::SystemTime>, canticle_model::Show)>,
    /// Last file dropped on a placeholder, so the left panel and center view (which can
    /// both see the same drop) import it only once.
    plan_last_drop: Option<(std::path::PathBuf, std::time::Instant)>,
    /// Planning Center update status per imported plan (checked once per session when
    /// the plan is opened, and on demand).
    pco_updates: std::collections::HashMap<String, PcoPlanStatus>,
    /// Open stage display window (confidence monitor), if any.
    /// Stage layouts, open stage screens, stage message and the stage editor.
    stage: stage_layouts::StageState,
    /// Theme editor (when open) and recently applied themes.
    theme_editor: Option<themes::ThemeEditor>,
    recent_themes: Vec<String>,
    /// Configure Screens / Looks.
    screens: screens::ScreensState,
    /// Projector / TV test patterns. Session-only; hiding restores the live picture.
    screen_test: screen_test::Session,
    /// Smart features: scripture detection from the transcript.
    smart: smart::SmartState,
    /// AI chat and the LLM fallback for detection.
    ai_chat: ai_chat::AiChat,
    /// Local log of AI-made library and live-screen changes.
    ai_log: ai_change_log::AiChangeLog,
    pending_ai_confirm: Option<ai_change_log::PendingAiConfirm>,
    pending_artwork_kinds: Vec<canticle_ai::artwork::ArtworkKind>,
    sermon: sermon_builder::SermonBuilder,
    song_languages: song_languages::SongLanguagesWindow,
    bundled_songs: bundled_songs::BundledSongs,
    /// Where each audience window was last placed, to move it when its screen changes.
    output_placements: std::collections::HashMap<egui::ViewportId, screens::Placement>,
    /// Audience windows in a separate process (off unless asked for).
    output_process: output_host::OutputProcess,
    screens_claim: output_host::ScreensClaim,
    displays: Vec<screens::Display>,
    displays_at: Option<std::time::Instant>,
    /// Paint the stage display in the main window (for `--capture-stage`).
    stage_in_main: bool,
    /// Last saved view preferences, to save only on change.
    saved_prefs: startup::UiPrefs,
    /// Presenter, Setup or Admin (`proworship-modes.json`).
    app_mode: AppMode,
    /// Last saved mode, to save only on change.
    saved_app_mode: AppMode,
    /// Which optional parts Presenter shows on this machine.
    volunteer_parts: VolunteerParts,
    /// Last saved volunteer parts, to save only on change.
    saved_volunteer_parts: VolunteerParts,
    /// The mode Presenter was entered from, so Cmd+Shift+P returns to it.
    mode_before_presenter: AppMode,
    /// The Admin strip chip last clicked (two chips can open the same Settings page).
    admin_shortcut: Option<usize>,
    /// A theme editor whose save failed when Presenter was entered: kept out of sight
    /// and reopened when the mode shows theme editing again.
    parked_theme_editor: Option<themes::ThemeEditor>,
    show_pco: bool,
    pco_client_id: String,
    /// Personal Access Token (application id + secret), the single-church login.
    pco_pat_id: String,
    pco_pat_secret: String,
    pco_client_secret: String,
    pco_redirect_port: u16,
    pco_status: PcoStatus,
    pco_token: Option<String>,
    /// The saved sign-in behind `pco_token` (refresh token, expiry).
    pco_login: Option<pco_login::SavedLogin>,
    /// Where the sign-in is kept between launches (the platform credential store, or nowhere in tests/captures).
    pco_store: pco_login::LoginStore,
    /// Invalidates OAuth callbacks and renewals from an older login/logout cycle.
    pco_auth_generation: u64,
    /// Last known persistence result for the current sign-in.
    pco_persistence: Option<pco_login::Persistence>,
    /// A token renewal is in flight.
    pco_renewing: bool,
    /// ProPresenter-style right column: tabs, timers, messages, props, macros, audio.
    rp: right_panel::RightPanel,
    auto_advance: auto_advance::AutoAdvance, // SERVICE
    /// Toolbar Search: focus the library filter next frame.
    focus_filter: bool,
    /// Width of the library column last frame (the media sidebar matches it).
    library_width: f32,
    pco_service_types: Vec<canticle_cloud::pco::ServiceType>,
    pco_selected_service_type: Option<String>,
    pco_plans: Vec<canticle_cloud::pco::Plan>,
    /// Planning Center section of the sidebar.
    pco_sidebar: pco_sidebar::PcoSidebar,
    copyright: copyright_display::CopyrightDisplay,
    ndi_output: ndi_output::NdiOutput, // NDI
    lyrics_feeds: lyrics_feeds::LyricsFeeds,
    lower_third: lower_third::LowerThird,
    midi: midi_control::MidiState, // MIDI
    ccli: ccli_report::CcliReport, // CCLI
    pco_selected_plan: Option<canticle_cloud::pco::Plan>,
    pco_message: Option<String>,
    pco_event_rx: Option<tokio::sync::mpsc::UnboundedReceiver<PcoEvent>>,
    pco_event_tx: Option<tokio::sync::mpsc::UnboundedSender<PcoEvent>>,
    file_imports: library_import::FileImports, // IMPORT
    media_check: media_check::MediaCheck,
    /// UI redesign, ProPresenter visual-fidelity pass: Grid/Easy/Outline center-panel view
    /// toggle, matching the real app's own view switcher.
    slide_view_mode: SlideViewMode,
    /// Thumbnail card width/height in the Grid view, adjustable via a slider matching the
    /// real app's slide-size control.
    slide_grid_size: f32,
    /// Crash-resume session: save live state, offer restore, never go live on its own.
    live_restore: live_restore::LiveRestore,
    /// Display-sleep / App Nap hold while any output is open.
    display_sleep: display_sleep::DisplaySleep,
}

/// Task: Planning Center login, ProPresenter-style (log in -> pick Service Type -> pick
/// Plan -> import) - see `canticle_cloud::pco` for the real OAuth2/Services-API client.
#[derive(PartialEq, Clone, Copy)]
enum PcoStatus {
    LoggedOut,
    WaitingForLogin,
    LoggedIn,
}

enum PcoEvent {
    /// Native credential-store read completed without blocking the UI thread.
    Restored(u64, Result<Option<pco_login::SavedLogin>, String>),
    LoggedIn(u64, Result<pco_login::SavedLogin, String>),
    /// Background token renewal finished.
    Renewed(u64, Result<pco_login::SavedLogin, String>),
    ServiceTypes(u64, Result<Vec<canticle_cloud::pco::ServiceType>, String>),
    /// `(service type id, plans)`.
    Plans(u64, String, Result<Vec<canticle_cloud::pco::Plan>, String>),
    Imported(u64, Result<Box<ImportedPlan>, String>),
    /// `(project id, update available)`.
    UpdateChecked(u64, String, Result<bool, String>),
}

struct ImportedPlan {
    id: String,
    project: canticle_model::Project,
    message: String,
}

/// Whether an imported Planning Center plan changed since import.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum PcoPlanStatus {
    Checking,
    UpToDate,
    UpdateAvailable,
    /// Not logged in, so it cannot be checked.
    LoggedOut,
    /// Imported by an older version: no fingerprint to compare.
    Unknown,
    Failed,
}

#[derive(PartialEq, Clone, Copy)]
enum DrawerTab {
    Shows,
    Media,
    Templates,
    Overlays,
    Scripture,
    Smart,
    Calendar,
    Functions,
    Timers,
    Visuals,
    Resolume,
}

/// ProPresenter's three center-panel view modes. `Grid` is the card layout this app
/// already had; `Easy` and `Outline` are new, added for visual/functional fidelity to the
/// real app's own view switcher.
#[derive(PartialEq, Clone, Copy)]
enum SlideViewMode {
    Grid,
    Easy,
    Outline,
}

/// The real `REMOTE` port.
const REMOTE_PORT: u16 = 5510;

/// Release always binds [`REMOTE_PORT`]. Tests bind port 0 so parallel cases do not
/// fight over 5510.
fn remote_bind_port() -> u16 {
    #[cfg(test)]
    {
        0
    }
    #[cfg(not(test))]
    {
        REMOTE_PORT
    }
}
/// Remote actions waiting for the egui thread; more than this and new ones are dropped.
const REMOTE_QUEUE_CAPACITY: usize = 16;
/// Remote actions applied per frame, so a burst can't stall a frame.
const REMOTE_ACTIONS_PER_FRAME: usize = 4;

/// A running phone/tablet Remote server.
struct RemoteServer {
    hub: std::sync::Arc<canticle_remote_server::Hub>,
    task: tokio::task::JoinHandle<()>,
    /// Port actually bound. Release is always [`REMOTE_PORT`]; tests use an ephemeral port.
    port: u16,
    /// The real spawned `dns-sd` child process advertising the Remote server over mDNS
    /// (`canticle_remote_server::mdns`) - stopped with the server (and on quit), matching
    /// the real app's own `unpublishPorts()` rather than leaving an orphaned process.
    mdns_child: Option<std::process::Child>,
}

impl CanticleApp {
    const LIBRARY_CATEGORIES_KEY: &'static str = "canticleLibraryCategories";

    #[cfg(test)]
    fn new() -> Self {
        Self::with_config(None, false)
    }

    /// `remote_allowed` is false for `--no-remote`; otherwise the Remote server starts
    /// only if Settings › Remote Control has it on.
    fn with_config(config_dir: Option<&std::path::Path>, remote_allowed: bool) -> Self {
        let paths = canticle_store::resolve(config_dir);
        let mut listings = Vec::new();
        let mut library_message: Option<LibraryNotice> = None;
        if let Ok(paths) = &paths {
            // Before anything reads the library: undo a restore that a crash interrupted.
            library_message =
                canticle_store::backup::recover_interrupted_restore(paths).map(LibraryNotice::warn);
            match canticle_store::list_shows(paths) {
                Ok(trimmed) => listings = Self::sorted_listings(trimmed),
                Err(error) if paths.config_dir.join("shows.json").exists() => {
                    library_message = Some(LibraryNotice::error(format!(
                        "Could not load library: {error}"
                    )))
                }
                Err(_) => (),
            }
        }

        let settings = paths
            .as_ref()
            .ok()
            .and_then(|p| canticle_store::load_settings(&p.config_dir).ok());
        let library_categories = settings
            .as_ref()
            .and_then(|settings| settings.extra.get(Self::LIBRARY_CATEGORIES_KEY))
            .and_then(|value| serde_json::from_value::<Vec<String>>(value.clone()).ok())
            .unwrap_or_default();
        let overlays = paths
            .as_ref()
            .ok()
            .and_then(|p| canticle_store::load_overlays(p).ok());
        let templates = paths
            .as_ref()
            .ok()
            .and_then(|p| canticle_store::load_templates(p).ok());
        let media_folder = paths
            .as_ref()
            .map(|p| p.data_dir.display().to_string())
            .unwrap_or_default();
        let first_bible = paths
            .as_ref()
            .ok()
            .and_then(|p| canticle_store::list_bibles(p).into_iter().next());
        let stamp = first_bible.as_deref().and_then(bible_import::file_stamp);
        let bible = first_bible
            .as_ref()
            .and_then(|path| canticle_store::load_bible(path).ok());
        let bible_file = bible
            .as_ref()
            .zip(first_bible)
            .map(|((id, _), path)| bible_import::BibleFile::new(id.clone(), path, stamp));
        let projects = paths.as_ref().ok().and_then(|p| {
            library_actions::ensure_loaded_plan_entry_ids(p)
                .ok()
                .or_else(|| canticle_store::load_projects(p).ok())
        });
        let visuals_deck = paths
            .as_ref()
            .ok()
            .map(|paths| {
                canticle_store::load_visuals(&paths.config_dir).unwrap_or_else(|error| {
                    eprintln!("Could not load visuals.json: {error}");
                    canticle_model::VisualsDeck::default()
                })
            })
            .unwrap_or_default();
        let ccli = paths
            .as_ref()
            .ok()
            .map(|p| ccli_report::CcliReport::load(&p.config_dir))
            .unwrap_or_default(); // CCLI

        // Planning Center sign-in and imports also run on this runtime, so it exists even
        // when the Remote server is turned off.
        let runtime = tokio::runtime::Runtime::new().ok();
        let (remote_control, remote_load_error) = paths
            .as_ref()
            .ok()
            .map(|p| canticle_store::load_remote_control(&p.config_dir))
            .unwrap_or_default();
        let start_remote = remote_allowed && remote_control.enabled;
        let youversion = paths
            .as_ref()
            .ok()
            .map(|p| youversion::YouVersion::load(&p.config_dir))
            .unwrap_or_default();

        let mut app = Self {
            song_numbers: song_numbers::SongNumbers::load(paths.as_ref().ok()), // NUMBERS
            split_verses: split_verses::SplitVerses::load(
                paths.as_ref().ok().map(|p| p.config_dir.as_path()),
            ),
            paths,
            listings,
            selected: None,
            load_error: None,
            editbox: None,
            editor_background: None,
            edit_mode: false,
            outputs: Vec::new(),
            next_output_id: 0,
            preview_output: None,
            audience_turned_off: false,
            audience_arm: Default::default(),
            esc_state: Default::default(),
            library_query: String::new(),
            cue_pad: cue_pad::CuePad::default(),
            library_category: None,
            new_entry_open: false,
            new_entry_kind: NewEntryKind::Show,
            focus_new_entry: false,
            item_draft: Default::default(),
            category_draft: Default::default(),
            collection_draft: Default::default(),
            new_entry_lyrics: String::new(),
            pending_delete: None,
            library_categories,
            capture: None,
            smoke_quit: startup::SmokeQuit::from_env(),
            pending_resource_release: Vec::new(),
            stage_preview_slots: 0,
            editor_dirty: false,
            editor_save_at: None,
            editor_error: None,
            editor_notes: String::new(),
            editor_notes_dirty: false,
            editor_apply_scope: ApplyScope::default(),
            editor_song_changes: Vec::new(),
            library_message,
            backups: Default::default(),
            update_check: Default::default(),
            output_target_format: None,
            settings,
            show_settings: false,
            settings_search: String::new(),
            settings_tab: SettingsTab::General,
            settings_error: None,
            // Shows are selected from the primary Library sidebar. The drawer starts
            // on Media so it does not duplicate that same show list below.
            drawer_tab: DrawerTab::Media,
            drawer_collapsed: false,
            drawer_category: None,
            drawer_query: String::new(),
            drawer_sidebar_hidden: false,
            library_hidden: false,
            menu_bar: None,
            pending_recovery: Vec::new(),
            pending_recovery_tried: None,
            menu_edit_events: Vec::new(),
            show_about: false,
            help: Default::default(),
            practice: Default::default(),
            song_follow: Default::default(),
            drawer_back: Vec::new(),
            drawer_forward: Vec::new(),
            overlays,
            templates,
            media_folder,
            media_entries: Vec::new(),
            current_cursor: None,
            bible,
            bible_message: None,
            bible_file,
            bible_find: Default::default(),
            scripture_book: "GEN".to_string(),
            scripture_chapter: 1,
            scripture_verse_start: 1,
            scripture_verse_end: 1,
            scripture_span: None,
            scripture_message: None,
            youversion,
            projects,
            calendar_selected_day: None,
            timer_message: None,
            _remote_runtime: runtime,
            remote_server: None,
            remote_action_rx: None,
            planner_edit_rx: None,
            draw: Default::default(),
            remote_error: remote_load_error,
            remote_control,
            remote_disabled_by_flag: !remote_allowed,
            sample_session: false,
            show_remote: false,
            library_tab: LibraryTab::Library,
            selected_plan: None,
            selected_plan_entry: None,
            plan_panel: Default::default(),
            plan_undo: Default::default(),
            continuous_plan: true,
            plan_scroll_to: None,
            plan_live_entry: None,
            plan_live_item_id: None,
            plan_live_show: None,
            visuals_live: visuals::VisualsLive::for_deck(&visuals_deck),
            visuals_deck,
            resolume: resolume::ResolumeLink::default(),
            visuals_demo: false,
            plan_show_cache: Default::default(),
            plan_last_drop: None,
            pco_updates: Default::default(),
            stage: stage_layouts::StageState::default(),
            theme_editor: None,
            recent_themes: Vec::new(),
            screens: screens::ScreensState::new(),
            screen_test: screen_test::Session::default(),
            smart: smart::SmartState::default(),
            ai_chat: ai_chat::AiChat::default(),
            ai_log: ai_change_log::AiChangeLog::default(),
            pending_ai_confirm: None,
            pending_artwork_kinds: Vec::new(),
            sermon: Default::default(),
            song_languages: Default::default(),
            bundled_songs: Default::default(),
            output_placements: Default::default(),
            output_process: Default::default(),
            screens_claim: Default::default(),
            displays: Vec::new(),
            displays_at: None,
            stage_in_main: false,
            saved_prefs: startup::UiPrefs::default(),
            app_mode: AppMode::Setup,
            saved_app_mode: AppMode::Setup,
            volunteer_parts: VolunteerParts::default(),
            saved_volunteer_parts: VolunteerParts::default(),
            mode_before_presenter: AppMode::Setup,
            admin_shortcut: None,
            parked_theme_editor: None,
            show_pco: false,
            pco_client_id: pco_login::PROWORSHIP_PCO_CLIENT_ID.to_string(),
            pco_pat_id: String::new(),
            pco_pat_secret: String::new(),
            pco_client_secret: String::new(),
            pco_redirect_port: 23945,
            pco_status: PcoStatus::LoggedOut,
            pco_token: None,
            pco_login: None,
            pco_store: pco_login::LoginStore::Disabled,
            pco_auth_generation: 0,
            pco_persistence: None,
            pco_renewing: false,
            rp: right_panel::RightPanel::default(),
            auto_advance: auto_advance::AutoAdvance::default(), // SERVICE
            focus_filter: false,
            library_width: 250.0,
            pco_service_types: Vec::new(),
            pco_selected_service_type: None,
            pco_plans: Vec::new(),
            pco_sidebar: Default::default(),
            copyright: Default::default(),
            ndi_output: Default::default(), // NDI
            lyrics_feeds: Default::default(),
            lower_third: Default::default(),
            midi: Default::default(), // MIDI
            ccli,                     // CCLI
            pco_selected_plan: None,
            pco_message: None,
            pco_event_rx: None,
            pco_event_tx: None,
            file_imports: Default::default(), // IMPORT
            media_check: Default::default(),
            slide_view_mode: SlideViewMode::Grid,
            slide_grid_size: 200.0,
            live_restore: live_restore::LiveRestore::default(),
            display_sleep: display_sleep::DisplaySleep::new(),
        };
        // TEMPORARY for a live Remote-control demo: auto-select the first real show so
        // there's something real to navigate immediately, instead of "(no show
        // selected)". Not a permanent default - revert if not wanted.
        if !app.listings.is_empty() {
            app.select(0);
        }

        let (pco_tx, pco_rx) = tokio::sync::mpsc::unbounded_channel();
        app.pco_event_tx = Some(pco_tx);
        app.pco_event_rx = Some(pco_rx);

        if start_remote {
            app.start_remote_server();
        }
        app
    }

    /// Task #21: spawns the real axum/WebSocket Remote server on the real `REMOTE` port
    /// (5510) on the app's tokio runtime, independent of egui's own event loop. The
    /// server's `on_action` handler doesn't touch show state directly (that logic lives
    /// here, on the main thread) - it queues the action on a bounded channel for `ui()`
    /// to drain a few per frame and apply via the same real `move_slide` the Functions
    /// tab (task #17) uses, then push the resulting state back out via `Hub::push_state`.
    /// Every route but the page needs the PIN from Settings › Remote Control.
    fn start_remote_server(&mut self) {
        self.stop_remote_server();
        self.remote_error = None;
        if self.remote_disabled_by_flag {
            return;
        }
        if !self.allow_output(practice::OutputPath::PhoneRemote) {
            return;
        }
        let Some(pin) = Some(self.remote_control.pin.clone())
            .filter(|p| canticle_remote_server::is_valid_pin(p))
        else {
            self.remote_error = Some("No PIN set. Click New PIN.".into());
            return;
        };
        if self._remote_runtime.is_none() {
            self.remote_error = Some("Could not start the background runtime.".into());
            return;
        }
        // Bound here, not in the task, so a port already in use shows up in Settings.
        let bind_port = remote_bind_port();
        let listener = {
            let runtime = self._remote_runtime.as_ref().expect("runtime checked");
            std::net::TcpListener::bind(("0.0.0.0", bind_port)).and_then(|l| {
                l.set_nonblocking(true)?;
                let port = l.local_addr()?.port();
                let _guard = runtime.enter();
                Ok((tokio::net::TcpListener::from_std(l)?, port))
            })
        };
        let (listener, port) = match listener {
            Ok(bound) => bound,
            Err(e) => {
                self.remote_error = Some(format!("Could not open port {bind_port}: {e}"));
                return;
            }
        };
        let (handler, rx) = canticle_remote_server::queued_actions(REMOTE_QUEUE_CAPACITY);
        let (planner_tx, planner_rx) = canticle_remote_server::planner::queued_planner();
        let hub = canticle_remote_server::Hub::new(self.remote_state_for_current(), pin, handler);
        hub.attach_planner_queue(planner_tx);
        hub.push_planner_state(self.planner_state_for_current());
        let serve = canticle_remote_server::serve_listener(listener, hub.clone());
        let task = self
            ._remote_runtime
            .as_ref()
            .expect("runtime checked")
            .spawn(async move {
                if let Err(e) = serve.await {
                    eprintln!("remote server stopped: {e}");
                }
            });

        // Real mDNS advertisement (`canticle_remote_server::mdns`, ported from the real
        // app's `bonjour.ts`) - best-effort, never fatal to starting the server itself
        // (a phone that already knows the LAN IP/URL still works without this).
        let mdns_child = canticle_remote_server::mdns::publish("REMOTE", port);

        self.remote_action_rx = Some(rx);
        self.planner_edit_rx = Some(planner_rx);
        self.remote_server = Some(RemoteServer {
            hub,
            task,
            port,
            mdns_child,
        });
    }

    /// Port phones should open. Release stays on [`REMOTE_PORT`].
    fn remote_listen_port(&self) -> u16 {
        self.remote_server
            .as_ref()
            .map(|server| server.port)
            .unwrap_or(REMOTE_PORT)
    }

    /// Stops the server and its Bonjour advertisement; open phones are disconnected.
    fn stop_remote_server(&mut self) {
        self.remote_action_rx = None;
        self.planner_edit_rx = None;
        let Some(server) = self.remote_server.take() else {
            return;
        };
        server.hub.shutdown();
        server.task.abort();
        if let Some(runtime) = &self._remote_runtime {
            // Waits for the listener to close, so turning it back on can bind the port again.
            let _ = runtime.block_on(server.task);
        }
        if let Some(child) = server.mdns_child {
            canticle_remote_server::mdns::unpublish(child);
        }
    }

    /// Settings › Remote Control's switch: saves it and starts or stops the server now.
    pub(crate) fn set_remote_enabled(&mut self, enabled: bool) {
        self.remote_control.enabled = enabled;
        if !enabled {
            // Off means off now, whether or not the setting can be saved.
            self.stop_remote_server();
            self.remote_error = None;
            if !self.save_remote_control() {
                if let Some(error) = &mut self.remote_error {
                    error.push_str(" The remote is off for now, but may turn on again next time Canticle opens.");
                }
            }
            return;
        }
        if !canticle_remote_server::is_valid_pin(&self.remote_control.pin) {
            self.remote_control.pin = canticle_remote_server::generate_pin();
        }
        if self.save_remote_control() {
            self.start_remote_server();
        } else {
            self.remote_control.enabled = false;
        }
    }

    /// Replaces the PIN; every paired phone and tablet has to enter the new one.
    pub(crate) fn new_remote_pin(&mut self) {
        let pin = canticle_remote_server::generate_pin();
        self.remote_control.pin = pin.clone();
        if !self.save_remote_control() {
            return;
        }
        match &self.remote_server {
            Some(server) => server.hub.set_pin(pin),
            None if self.remote_control.enabled => self.start_remote_server(),
            None => {}
        }
    }

    /// Writes `proworship-remote.json`; on failure shows why in Settings and returns false.
    fn save_remote_control(&mut self) -> bool {
        let Ok(paths) = &self.paths else { return true };
        match canticle_store::save_remote_control(&paths.config_dir, &self.remote_control) {
            Ok(()) => true,
            Err(e) => {
                self.remote_error = Some(format!("Could not save remote control settings: {e}"));
                false
            }
        }
    }

    /// Builds the live `RemoteState` for whatever show is currently selected - the exact
    /// same `LayoutCursor`-resolved text the Editbox and task #12's output windows show.
    fn remote_state_for_current(&self) -> canticle_remote_server::RemoteState {
        let (now, next, next_section) = self.plan_stage_text();
        let empty = || canticle_remote_server::RemoteState {
            slide_text: "(no item selected)".to_string(),
            now: now.clone(),
            next: next.clone(),
            next_section: next_section.clone(),
            item_id: self.remote_item_id(),
            item_title: self.remote_item_title(),
            at_item_start: true,
            at_item_end: true,
            ..Default::default()
        };
        let Some(show) = self.load_selected_show() else {
            return empty();
        };
        let Some(cursor) = &self.current_cursor else {
            return empty();
        };
        let Some(resolved) = cursor.current(&show) else {
            return empty();
        };

        let slide_text = resolved
            .slide
            .items
            .iter()
            .filter_map(|item| item.lines.as_ref())
            .flat_map(|lines| lines.iter())
            .map(|line| {
                line.text
                    .iter()
                    .map(|r| r.value.as_str())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");

        let (at_item_start, at_item_end) = self.remote_item_edges();
        canticle_remote_server::RemoteState {
            slide_text,
            slide_index: cursor.index,
            slide_count: cursor.len(&show),
            now,
            next,
            next_section,
            item_id: self.remote_item_id(),
            item_title: self.remote_item_title(),
            at_item_start,
            at_item_end,
        }
    }

    /// Current/next plan position for stage and remote text: ("Worship › Amazing Grace",
    /// next item, next section header). Empty until a plan item has been presented.
    fn plan_stage_text(&self) -> (Option<String>, Option<String>, Option<String>) {
        let Some((plan_id, stored)) = &self.plan_live_entry else {
            return (None, None, None);
        };
        let Some(plan) = self.projects.as_ref().and_then(|p| p.projects.get(plan_id)) else {
            return (None, None, None);
        };
        let entry = self.resolved_plan_live_index(plan_id).unwrap_or(*stored);
        let ctx = canticle_model::plan_context(plan, Some(entry));
        let now = match (ctx.current_header, ctx.current_item) {
            (Some(h), Some(i)) => Some(format!("{h} › {i}")),
            (h, i) => i.or(h),
        };
        (now, ctx.next_item, ctx.next_header)
    }

    /// Applies up to `REMOTE_ACTIONS_PER_FRAME` actions Remote clients have sent via the
    /// real `LayoutCursor` (which pushes the resulting state live to every connected
    /// client). Returns true when it hit the cap, so more may be waiting.
    fn poll_remote_actions(&mut self) -> bool {
        let restoring = self.restore_running();
        let practice_block = !self.allow_output(practice::OutputPath::PhoneRemote);
        let Some(rx) = &mut self.remote_action_rx else {
            return false;
        };
        if restoring {
            // A restore is swapping the library: phone taps are dropped, not queued.
            while rx.try_recv().is_ok() {}
            return false;
        }
        if practice_block {
            while rx.try_recv().is_ok() {}
            return false;
        }
        let mut actions = Vec::with_capacity(REMOTE_ACTIONS_PER_FRAME);
        while actions.len() < REMOTE_ACTIONS_PER_FRAME {
            let Ok(action) = rx.try_recv() else { break };
            actions.push(action);
        }
        let more = actions.len() == REMOTE_ACTIONS_PER_FRAME;
        #[cfg(test)]
        {
            self.practice.remote_applied += actions.len() as u32;
        }
        for action in actions {
            self.apply_remote_command(action);
        }
        more
    }

    /// Pushes the current live state to every connected Remote client - called both
    /// after a remote-triggered move (`poll_remote_actions`) and after a *local*
    /// Functions-tab move, so a phone watching Remote stays in sync with navigation
    /// happening at the control window too, not just the other way around.
    fn sync_remote_state(&self) {
        if !self.allow_output(practice::OutputPath::PhoneRemote) {
            return;
        }
        if let Some(server) = &self.remote_server {
            server.hub.push_state(self.remote_state_for_current());
        }
    }

    fn rescan_media(&mut self) {
        self.media_entries =
            canticle_store::scan_media_folder(std::path::Path::new(&self.media_folder), 2);
    }

    /// Persists `self.settings` back to the real `settings.json` immediately - matching
    /// the real app's reactive-store-triggers-write behavior, and satisfying task #16's
    /// acceptance criterion that a UI change actually lands on disk, not just in memory.
    fn save_settings(&mut self) {
        let Ok(paths) = &self.paths else { return };
        let Some(settings) = &self.settings else {
            return;
        };
        if let Err(e) = canticle_store::save_settings(&paths.config_dir, settings) {
            self.settings_error = Some(format!("Failed to save settings.json: {e}"));
        } else {
            self.settings_error = None;
        }
    }

    /// The text an output assigned to show `index` should currently display - its
    /// layout's current slide (via task #11's `LayoutCursor`), matching what the Editbox
    /// is editing when that show is selected for editing.
    fn output_text_for(&self, index: usize) -> String {
        let Ok(paths) = &self.paths else {
            return String::new();
        };
        let Some(listing) = self.listings.get(index) else {
            return String::new();
        };
        let Ok((_, show)) = canticle_store::load_show(&paths.shows_dir(), &listing.name) else {
            return String::new();
        };
        let Some(cursor) = self.cursor_for_show(index, &show) else {
            return String::new();
        };
        let Some(resolved) = cursor.current(&show) else {
            return String::new();
        };

        resolved
            .slide
            .items
            .iter()
            .filter_map(|item| item.lines.as_ref())
            .flat_map(|lines| lines.iter())
            .map(|line| {
                line.text
                    .iter()
                    .map(|r| r.value.as_str())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The current slide's real active overlays' text items for show `index`, resolved
    /// the same way `output_text_for` resolves the current slide's own text: task #11's
    /// `ResolvedSlide::overlays` (overlay ids from that slide's `SlideData.overlays`
    /// per-instance override) looked up in the real `overlays.json`-backed
    /// `self.overlays`. Only items with `lines` (real text) are included - plain colored/
    /// bordered boxes and dynamic items (e.g. a live clock) aren't rendered yet, see
    /// `canticle_compositor::overlay_paint`'s module doc comment. Each item's absolute-
    /// pixel `BoxStyle` box and its first run's color/font-size are converted to
    /// normalized fractions of FreeShow's 1920x1080 reference canvas - the same reference
    /// size `canticle-effects` already assumes throughout, not a new guess.
    fn output_overlay_items_for(
        &self,
        index: usize,
    ) -> (
        Vec<canticle_compositor::overlay_paint::OverlayTextItem>,
        Vec<canticle_compositor::overlay_paint::OverlayBoxItem>,
    ) {
        let Ok(paths) = &self.paths else {
            return Default::default();
        };
        let Some(listing) = self.listings.get(index) else {
            return Default::default();
        };
        let Ok((_, show)) = canticle_store::load_show(&paths.shows_dir(), &listing.name) else {
            return Default::default();
        };
        let Some(cursor) = self.cursor_for_show(index, &show) else {
            return Default::default();
        };
        let Some(resolved) = cursor.current(&show) else {
            return Default::default();
        };
        let Some(overlays) = &self.overlays else {
            return Default::default();
        };

        resolve_overlay_items(overlays, resolved.overlays)
    }

    /// The current slide's real background image path for show `index`, resolved the same
    /// way `output_text_for` resolves the current slide's text: task #11's
    /// `ResolvedSlide::background` (a `Media` id, from that slide's `SlideData.background`
    /// per-instance override) looked up in `Show.media` for a real file path. `None` for
    /// a video/camera source (`Media.path` only applies to files) or when nothing's set.
    fn output_background_for(&self, index: usize) -> Option<String> {
        let paths = self.paths.as_ref().ok()?;
        let listing = self.listings.get(index)?;
        let (_, show) = canticle_store::load_show(&paths.shows_dir(), &listing.name).ok()?;
        let cursor = self.cursor_for_show(index, &show)?;
        let resolved = cursor.current(&show)?;
        let media_id = resolved.background?;
        show.media.get(media_id)?.path.clone()
    }

    fn mark_editor_dirty(&mut self) {
        self.editor_dirty = true;
        self.editor_save_at =
            Some(std::time::Instant::now() + std::time::Duration::from_millis(400));
    }

    fn flush_editor(&mut self) -> bool {
        if !self.editor_dirty {
            return true;
        }
        if self.practice_active() {
            self.library_message = Some(LibraryNotice::warn(
                "Practice is on. Editing is off, and unsaved edits were not saved.",
            ));
            return false;
        }
        let result = (|| -> anyhow::Result<()> {
            let paths = self
                .paths
                .as_ref()
                .map_err(|e| anyhow::anyhow!(e.to_string()))?;
            let listing = self
                .selected
                .and_then(|i| self.listings.get(i))
                .ok_or_else(|| anyhow::anyhow!("No item selected"))?;
            let (id, mut show) = canticle_store::load_show(&paths.shows_dir(), &listing.name)?;
            anyhow::ensure!(
                id == listing.id,
                "The item changed on disk. Your edits haven’t been saved."
            );
            let cursor = self
                .current_cursor
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("No selected slide"))?;
            let slide_id = cursor
                .layout(&show)
                .and_then(|l| l.slides.get(cursor.index))
                .ok_or_else(|| anyhow::anyhow!("Selected slide no longer exists"))?
                .id
                .clone();
            let editor = self
                .editbox
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("Editor unavailable"))?;
            let slide = show
                .slides
                .get_mut(&slide_id)
                .ok_or_else(|| anyhow::anyhow!("Slide data no longer exists"))?;
            slide.items = editor.items().to_vec();
            if self.editor_notes_dirty {
                slide.notes.clone_from(&self.editor_notes);
            }

            let changes = editor.take_song_changes();
            if !changes.is_empty() {
                // Keep the matching items with each batch if the write has to be retried.
                self.editor_song_changes.push(PendingSongChanges {
                    items: slide.items.clone(),
                    changes,
                });
            }
            let update_song = !self.editor_song_changes.is_empty();
            for batch in &self.editor_song_changes {
                apply_song_changes(&mut show, &slide_id, &batch.items, &batch.changes);
            }
            show.timestamps.modified = Some(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_millis() as i64,
            );
            canticle_store::save_show(&paths.shows_dir(), &id, &listing.name, &show)?;

            self.plan_show_cache.remove(&listing.name);
            let look_themes = self.theme_list();
            for output in self
                .outputs
                .iter_mut()
                .filter(|output| output.source.as_deref() == Some(id.as_str()))
            {
                let layout = output.show_layout.as_deref().unwrap_or(&cursor.layout_id);
                let Some(output_cursor) =
                    canticle_model::LayoutCursor::for_layout(&show, Some(layout))
                else {
                    continue;
                };
                let resolved = output
                    .slide_index
                    .and_then(|index| output_cursor.resolve_at(&show, index));
                let current_changed = resolved.as_ref().is_some_and(|resolved| {
                    (update_song || resolved.slide_data.id == slide_id)
                        && output.slide_items != resolved.slide.items
                });
                if current_changed {
                    let resolved = resolved.expect("current_changed implies a resolved slide");
                    output.text = slide_preview_text(resolved.slide);
                    output.slide_items.clone_from(&resolved.slide.items);
                    output.transition = None;
                }
                let look_theme = Self::theme_for_show(&show, &output.look, &look_themes)
                    .map(|theme| theme.items.as_slice());
                if output.look.native_lyrics || output.native_lyrics_effect != "none" {
                    output.native_lyrics_blocks =
                        Self::native_lyrics_blocks(&show, &output_cursor, &output.look, look_theme);
                }
            }
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.editor_dirty = false;
                self.editor_notes_dirty = false;
                self.editor_save_at = None;
                self.editor_error = None;
                self.editor_song_changes.clear();
                self.sync_remote_state();
                true
            }
            Err(error) => {
                self.editor_error = Some(format!("Could not save edits: {error}"));
                false
            }
        }
    }

    /// Moving between slides and shows never waits on a failed save: the unsaved edits
    /// go to a recovery file and the operator moves on. Returns false only when the edits
    /// could be neither saved nor kept, and `keep_required` (closing the app) is set.
    fn flush_editor_or_set_aside(&mut self, keep_required: bool) -> bool {
        if self.flush_editor() {
            return true;
        }
        let save_error = self.editor_error.clone().unwrap_or_default();
        let (path, record) = match self.unsaved_edits_record() {
            Ok(found) => found,
            Err(error) => {
                if keep_required {
                    // Never a silent refusal to close: say why Canticle stays open.
                    self.editor_error = Some(format!("{save_error} The unsaved edits could not be prepared for a copy ({error}), so Canticle will not close."));
                    return false;
                }
                // Nothing can be written (no editor or no library folder), so there is
                // nothing to hold and retry; say so instead of queueing a record that can
                // never be saved and would block quitting forever.
                let message =
                    format!("{save_error} The unsaved edits could not be kept ({error}).");
                self.editor_dirty = false;
                self.editor_notes_dirty = false;
                self.editor_save_at = None;
                self.editor_song_changes.clear();
                self.editbox = None;
                self.edit_mode = false;
                self.editor_error = Some(message.clone());
                self.library_message = Some(LibraryNotice::error(message));
                return true;
            }
        };
        let message = match write_recovery(&path, &record) {
            Ok(()) => format!(
                "{save_error} A copy of the edits was kept in {}.",
                path.display()
            ),
            Err(error) => {
                // Held in memory and retried, so the edits are never silently dropped.
                self.pending_recovery.push((path, record));
                self.pending_recovery_tried = Some(std::time::Instant::now());
                if keep_required {
                    self.editor_error = Some(format!("{save_error} A copy could not be written either ({error}). Free some disk space; Canticle will not close until the copy is saved."));
                    self.editbox = None;
                    self.edit_mode = false;
                    self.editor_dirty = false;
                    self.editor_notes_dirty = false;
                    self.editor_save_at = None;
                    self.editor_song_changes.clear();
                    return false;
                }
                format!("{save_error} A copy could not be written yet ({error}); it is held and will be saved as soon as possible. Do not quit Canticle until this message goes away.")
            }
        };
        self.editor_dirty = false;
        self.editor_notes_dirty = false;
        self.editor_save_at = None;
        self.editor_song_changes.clear();
        // The editor no longer shows the set-aside edits as if they were saved; the next
        // slide or show loads what is on disk.
        self.editbox = None;
        self.edit_mode = false;
        self.editor_error = Some(message.clone());
        self.library_message = Some(LibraryNotice::warn(message));
        true
    }

    /// Retry writing set-aside edits that could not be written; true when none are left.
    fn retry_pending_recovery(&mut self, now: bool) -> bool {
        if self.pending_recovery.is_empty() {
            return true;
        }
        let due = now
            || self
                .pending_recovery_tried
                .is_none_or(|at| at.elapsed() >= PENDING_RECOVERY_RETRY);
        if !due {
            return false;
        }
        self.pending_recovery_tried = Some(std::time::Instant::now());
        let mut written = Vec::new();
        self.pending_recovery
            .retain(|(path, record)| match write_recovery(path, record) {
                Ok(()) => {
                    written.push(path.display().to_string());
                    false
                }
                Err(_) => true,
            });
        if !written.is_empty() {
            let message = format!(
                "The held copy of the unsaved edits was saved to {}.",
                written.join(", ")
            );
            self.editor_error = Some(message.clone());
            self.library_message = Some(LibraryNotice::ok(message));
        }
        self.pending_recovery.is_empty()
    }

    /// The slide editor's unsaved items and notes, and where they go:
    /// `<config>/proworship-unsaved-edits/<show> <time>.json`.
    fn unsaved_edits_record(&mut self) -> anyhow::Result<(std::path::PathBuf, serde_json::Value)> {
        let editor = self
            .editbox
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("editor unavailable"))?;
        let pending = editor.take_song_changes();
        let editor = self
            .editbox
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("editor unavailable"))?;
        let paths = self
            .paths
            .as_ref()
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        // "Apply to: Whole song" changes not yet written to the other slides.
        let song_wide: Vec<String> = self
            .editor_song_changes
            .iter()
            .flat_map(|b| b.changes.iter())
            .chain(&pending)
            .map(|c| format!("{c:?}"))
            .collect();
        let listing = self.selected.and_then(|i| self.listings.get(i));
        let show_name = listing
            .map(|l| l.name.clone())
            .unwrap_or_else(|| "Unknown item".into());
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis();
        let record = serde_json::json!({
            "show": show_name,
            "showId": listing.map(|l| l.id.clone()),
            "layout": self.current_cursor.as_ref().map(|c| c.layout_id.clone()),
            "slideIndex": self.current_cursor.as_ref().map(|c| c.index),
            "items": editor.items(),
            "notes": self.editor_notes_dirty.then(|| self.editor_notes.clone()),
            "songWideChanges": song_wide,
            "error": self.editor_error,
            "savedAt": stamp as u64,
        });
        let file_name: String = format!("{show_name} {stamp}.json")
            .chars()
            .map(|c| {
                if c == '/' || c == '\\' || c.is_control() {
                    '-'
                } else {
                    c
                }
            })
            .collect();
        let path = paths
            .config_dir
            .join("proworship-unsaved-edits")
            .join(file_name);
        Ok((path, record))
    }

    fn leave_slide_editor(&mut self) {
        if self.flush_editor() {
            self.edit_mode = false;
        }
    }

    fn initialize_library(&mut self) -> anyhow::Result<()> {
        let paths = self
            .paths
            .as_ref()
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        library_actions::initialize(paths)?;
        self.settings = Some(canticle_store::load_settings(&paths.config_dir)?);
        self.projects = Some(library_actions::ensure_loaded_plan_entry_ids(paths)?);
        self.overlays = Some(canticle_store::load_overlays(paths)?);
        self.templates = Some(canticle_store::load_templates(paths)?);
        self.refresh_listings()
    }

    fn save_library_categories(&mut self, categories: Vec<String>) -> anyhow::Result<()> {
        let paths = self
            .paths
            .as_ref()
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        let mut settings = self
            .settings
            .clone()
            .ok_or_else(|| anyhow::anyhow!("Canticle settings are not available"))?;
        settings.extra.insert(
            Self::LIBRARY_CATEGORIES_KEY.to_owned(),
            serde_json::to_value(&categories)?,
        );
        canticle_store::save_settings(&paths.config_dir, &settings)?;
        self.settings = Some(settings);
        self.library_categories = categories;
        Ok(())
    }

    fn open_new_entry(&mut self, kind: NewEntryKind) {
        self.library_hidden = false;
        self.edit_mode = false;
        if kind == NewEntryKind::Show {
            self.library_tab = LibraryTab::Library;
        }
        self.new_entry_kind = kind;
        self.new_entry_open = true;
        self.focus_new_entry = true;
    }

    fn entry_draft(&mut self) -> &mut NewEntryDraft {
        match self.new_entry_kind {
            NewEntryKind::Category => &mut self.category_draft,
            NewEntryKind::Playlist => &mut self.collection_draft,
            NewEntryKind::Show => &mut self.item_draft,
        }
    }

    fn close_new_entry(&mut self) {
        *self.entry_draft() = NewEntryDraft::default();
        if self.new_entry_kind == NewEntryKind::Show {
            self.new_entry_lyrics.clear();
        }
        self.new_entry_open = false;
        self.focus_new_entry = false;
    }

    fn request_delete_item(&mut self, id: &str, name: &str) {
        self.pending_delete = Some(PendingDelete::Item {
            id: id.to_owned(),
            name: name.to_owned(),
        });
    }

    fn request_delete_collection(&mut self, id: &str, name: &str) {
        self.pending_delete = Some(PendingDelete::Collection {
            id: id.to_owned(),
            name: name.to_owned(),
        });
    }

    fn request_delete_category(&mut self, name: &str, item_count: usize) {
        self.pending_delete = Some(PendingDelete::Category {
            name: name.to_owned(),
            item_count,
        });
    }

    fn execute_pending_delete(&mut self, target: PendingDelete) {
        let result = (|| -> anyhow::Result<String> {
            let paths = self
                .paths
                .as_ref()
                .map_err(|e| anyhow::anyhow!(e.to_string()))?;
            backups::backup_before(
                paths,
                canticle_store::backup::BackupReason::Manual,
                "deletion",
            )?;
            match target {
                PendingDelete::Item { id, name } => {
                    anyhow::ensure!(
                        !self
                            .outputs
                            .iter()
                            .any(|output| output.live_show_id() == Some(id.as_str())),
                        "This item is currently on screen. Clear the outputs before deleting it."
                    );
                    canticle_store::delete_show(paths, &name, &id)?;
                    if self
                        .selected
                        .and_then(|i| self.listings.get(i))
                        .is_some_and(|item| item.id == id)
                    {
                        self.edit_mode = false;
                        self.editbox = None;
                        self.current_cursor = None;
                    }
                    self.refresh_listings()?;
                    Ok(format!("Deleted item “{name}”."))
                }
                PendingDelete::Collection { id, name } => {
                    library_actions::delete_plan(paths, &id)?;
                    self.projects = Some(canticle_store::load_projects(paths)?);
                    self.sync_plan_live_index();
                    if self.selected_plan.as_deref() == Some(id.as_str()) {
                        self.selected_plan = None;
                        self.selected_plan_entry = None;
                    }
                    Ok(format!("Deleted collection “{name}”."))
                }
                PendingDelete::Category { name, item_count } => {
                    anyhow::ensure!(
                        !same_category(&name, ""),
                        "Unlabeled is built in and cannot be deleted."
                    );
                    anyhow::ensure!(
                        item_count == 0 || self.app_mode == AppMode::Admin,
                        "Only Admin mode can delete a category that still has items."
                    );
                    if item_count > 0 {
                        let items: Vec<(String, String)> = self
                            .listings
                            .iter()
                            .filter(|item| {
                                same_category(item.category.as_deref().unwrap_or_default(), &name)
                            })
                            .map(|item| (item.id.clone(), item.name.clone()))
                            .collect();
                        anyhow::ensure!(
                            !items.iter().any(|(id, _)| self.outputs.iter().any(|output| output.live_show_id() == Some(id.as_str()))),
                            "An item in this category is currently on screen. Clear the outputs before force-deleting it."
                        );
                        canticle_store::delete_shows(paths, &items)?;
                        if self
                            .selected
                            .and_then(|i| self.listings.get(i))
                            .is_some_and(|item| items.iter().any(|(id, _)| id == &item.id))
                        {
                            self.edit_mode = false;
                            self.editbox = None;
                            self.current_cursor = None;
                        }
                    }
                    let categories: Vec<String> = self
                        .library_categories
                        .iter()
                        .filter(|category| !same_category(category, &name))
                        .cloned()
                        .collect();
                    self.save_library_categories(categories)?;
                    self.library_category = None;
                    self.refresh_listings()?;
                    if item_count > 0 {
                        Ok(format!("Deleted category “{name}” and its items."))
                    } else {
                        Ok(format!("Deleted category “{name}”."))
                    }
                }
            }
        })();
        self.library_message = Some(match result {
            Ok(message) => LibraryNotice::ok(message),
            Err(error) => LibraryNotice::error(error.to_string()),
        });
    }

    fn show_pending_delete_dialog(&mut self, ctx: &egui::Context) {
        let Some(target) = self.pending_delete.clone() else {
            return;
        };
        let (title, body, confirm) = match &target {
            PendingDelete::Item { name, .. } => (
                "Delete item?",
                format!("Delete “{name}” and all of its slides? This cannot be undone except by restoring a backup."),
                "Delete item",
            ),
            PendingDelete::Collection { name, .. } => (
                "Delete collection?",
                format!("Delete the collection “{name}” and its service order? This cannot be undone except by restoring a backup."),
                "Delete collection",
            ),
            PendingDelete::Category { name, item_count } if *item_count == 0 => (
                "Delete category?",
                format!("Delete the empty category “{name}”?"),
                "Delete category",
            ),
            PendingDelete::Category { name, item_count } => (
                "Force-delete category?",
                format!("Delete “{name}” and all {item_count} items in it? This cannot be undone except by restoring a backup."),
                "Delete everything",
            ),
        };
        let mut confirmed = false;
        let mut cancelled = false;
        egui::Modal::new(egui::Id::unique("delete_library_object")).show(ctx, |ui| {
            ui.set_min_width(360.0);
            ui.heading(title);
            ui.add_space(6.0);
            ui.label(body);
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    cancelled = true;
                }
                if ui.button(confirm).clicked() {
                    confirmed = true;
                }
            });
        });
        if cancelled || confirmed {
            self.pending_delete = None;
        }
        if confirmed {
            self.execute_pending_delete(target);
        }
    }

    fn new_entry_form(&mut self, ui: &mut egui::Ui, kind: NewEntryKind) {
        if !self.new_entry_open || self.new_entry_kind != kind {
            return;
        }
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let label = ui.label(match kind {
                    NewEntryKind::Category => "New category name",
                    NewEntryKind::Playlist => "New collection name",
                    NewEntryKind::Show => "New item name",
                });
                let field = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.entry_draft().name)
                            .id_salt(("entry_name", kind))
                            .desired_width(ui.available_width()),
                    )
                    .labelled_by(label.id);
                if field.changed() {
                    self.entry_draft().error = None;
                }
                if std::mem::take(&mut self.focus_new_entry) {
                    field.request_focus();
                    field.scroll_to_me(None);
                }
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let valid = !self.entry_draft().name.trim().is_empty();
                ui.horizontal(|ui| {
                    let add = ui.add_enabled(valid, egui::Button::new("Add"));
                    if ui.button("Cancel").clicked() {
                        self.close_new_entry();
                    } else if add.clicked() || enter {
                        let created = valid && self.create_library_entry();
                        if !created {
                            field.request_focus();
                        }
                    }
                });
                if let Some(error) = &self.entry_draft().error {
                    ui.colored_label(theme::SYS_RED, error);
                }
                if self.new_entry_open && kind == NewEntryKind::Show {
                    self.new_show_lyrics_field(ui);
                }
            });
    }

    fn create_library_entry(&mut self) -> bool {
        if self.refuse_library_change("add to the library") {
            return false;
        }
        if !self.flush_editor() {
            self.entry_draft().error = self.editor_error.clone();
            return false;
        }
        let name = self.entry_draft().name.trim().to_owned();
        let result = (|| -> anyhow::Result<()> {
            self.initialize_library()?;
            let paths = self
                .paths
                .as_ref()
                .map_err(|e| anyhow::anyhow!(e.to_string()))?;
            anyhow::ensure!(!name.is_empty(), "Enter a name first.");
            match self.new_entry_kind {
                NewEntryKind::Category => {
                    anyhow::ensure!(
                        !self
                            .library_categories
                            .iter()
                            .any(|category| { same_category(category, &name) })
                            && !self.listings.iter().any(|listing| {
                                same_category(
                                    listing.category.as_deref().unwrap_or_default(),
                                    &name,
                                )
                            }),
                        "A category with that name already exists."
                    );
                    let mut categories = self.library_categories.clone();
                    categories.push(name.clone());
                    categories.sort_by_key(|category| category.to_lowercase());
                    self.save_library_categories(categories)?;
                    self.library_tab = LibraryTab::Library;
                    self.library_category = Some(name);
                }
                NewEntryKind::Show => {
                    let category = self.library_category.as_deref().filter(|c| !c.is_empty());
                    let (id, _) = self.create_native_show(paths, &name, category)?; // LAYOUT
                    self.refresh_listings()?;
                    if let Some(index) = self.listing_index_for_show_id(&id) {
                        self.select(index);
                    }
                    self.edit_mode = true;
                    self.show_settings = false;
                    self.show_remote = false;
                    self.show_pco = false;
                }
                NewEntryKind::Playlist => {
                    let id = library_actions::create_plan(paths, &name)?;
                    self.projects = Some(canticle_store::load_projects(paths)?);
                    self.library_tab = LibraryTab::Plans;
                    self.selected_plan = Some(id);
                    self.selected_plan_entry = None;
                }
            }
            Ok(())
        })();
        if let Err(error) = result {
            self.entry_draft().error = Some(error.to_string());
            return false;
        }
        self.close_new_entry();
        true
    }

    fn create_plan_from_template(&mut self, template_id: &str) {
        let naming_collection =
            self.new_entry_open && self.new_entry_kind == NewEntryKind::Playlist;
        let result = (|| -> anyhow::Result<()> {
            let paths = self
                .paths
                .as_ref()
                .map_err(|e| anyhow::anyhow!(e.to_string()))?;
            let projects = canticle_store::load_projects(paths)?;
            let template_name = projects
                .project_templates
                .get(template_id)
                .map(|t| t.name.clone())
                .unwrap_or_default();
            let name = if !naming_collection || self.collection_draft.name.trim().is_empty() {
                template_name
            } else {
                self.collection_draft.name.trim().to_string()
            };
            if self.practice_active() {
                anyhow::bail!("Practice is on. Leave Practice to add to the library.");
            }
            let id = library_actions::create_plan_from_template(paths, template_id, &name)?;
            self.projects = Some(canticle_store::load_projects(paths)?);
            self.library_tab = LibraryTab::Plans;
            self.selected_plan = Some(id);
            self.selected_plan_entry = None;
            if naming_collection {
                self.close_new_entry();
            }
            Ok(())
        })();
        if naming_collection {
            self.collection_draft.error = result.err().map(|e| e.to_string());
        } else {
            self.library_message = result.err().map(|e| LibraryNotice::error(e.to_string()));
        }
    }

    /// Applies a plan-panel action; returns a library show index to open, if any.
    fn apply_plan_action(
        &mut self,
        plan_id: &str,
        action: plan_panel::PlanAction,
    ) -> Option<usize> {
        use plan_panel::PlanAction;
        use plan_undo::{PlanEdit, Target};
        let mut open = None;
        let current_show = self
            .selected
            .and_then(|i| self.listings.get(i))
            .map(|l| l.id.clone());
        let after_selected = self.selected_plan_entry.map(|i| i + 1);
        let previous_selection = self
            .selected_plan_entry
            .filter(|_| self.selected_plan.as_deref() == Some(plan_id));
        if action.undo_label().is_some() && self.refuse_library_change("change a plan") {
            return None;
        }
        let result = (|| -> anyhow::Result<()> {
            let paths = &self
                .paths
                .as_ref()
                .map_err(|e| anyhow::anyhow!(e.to_string()))?
                .clone();
            let label = action.undo_label();
            let before = label
                .map(|_| canticle_store::load_projects(paths))
                .transpose()?;
            let mut target = Target::Plan(plan_id.to_owned());
            let mut refresh = false;
            let mut new_show = None;
            match action {
                PlanAction::PrintService => return self.print_service(plan_id), // SERVICE
                PlanAction::Select(i) => {
                    self.selected_plan_entry = Some(i);
                    self.plan_scroll_to = Some(i);
                    return Ok(());
                }
                PlanAction::OpenShow(i, show) => {
                    self.selected_plan_entry = Some(i);
                    // Continuous view: scroll to the item; presenting happens by clicking a slide.
                    if self.continuous_plan_id().is_some() {
                        self.plan_scroll_to = Some(i);
                    } else {
                        self.apply_entry_layout(plan_id, i, show);
                        open = Some(show);
                    }
                    return Ok(());
                }
                PlanAction::Move(from, to) => {
                    library_actions::move_plan_item(paths, plan_id, from, to)?;
                    self.selected_plan_entry = Some(to);
                }
                PlanAction::Remove(i) => {
                    library_actions::remove_plan_item(paths, plan_id, i)?;
                    self.selected_plan_entry = None;
                }
                PlanAction::MoveSection(header, up) => {
                    self.selected_plan_entry = Some(library_actions::move_plan_section(
                        paths, plan_id, header, up,
                    )?);
                }
                PlanAction::RemoveHeader(header, keep) => {
                    library_actions::remove_plan_header(paths, plan_id, header, keep)?;
                    self.selected_plan_entry = None;
                }
                PlanAction::AddHeader => {
                    let i = library_actions::add_plan_entry(
                        paths,
                        plan_id,
                        library_actions::NewPlanEntry::Header("New Header"),
                        after_selected,
                    )?;
                    self.selected_plan_entry = Some(i);
                }
                PlanAction::AddPlaceholder => {
                    let i = library_actions::add_plan_entry(
                        paths,
                        plan_id,
                        library_actions::NewPlanEntry::Placeholder("New Placeholder"),
                        after_selected,
                    )?;
                    self.selected_plan_entry = Some(i);
                }
                PlanAction::AddShow(show_index) => {
                    let show = self
                        .listings
                        .get(show_index)
                        .ok_or_else(|| anyhow::anyhow!("That item is no longer in Categories"))?;
                    let i = library_actions::add_show_to_plan_at(
                        paths,
                        plan_id,
                        &show.id,
                        after_selected,
                    )?;
                    self.selected_plan_entry = Some(i);
                }
                PlanAction::InsertShow { show, at } => {
                    let show = self
                        .listings
                        .get(show)
                        .ok_or_else(|| anyhow::anyhow!("That item is no longer in Categories"))?;
                    let index =
                        library_actions::add_show_to_plan_after(paths, plan_id, &show.id, at)?;
                    self.library_tab = LibraryTab::Plans;
                    self.selected_plan = Some(plan_id.to_owned());
                    self.selected_plan_entry = Some(index);
                    self.plan_panel.reveal_entry = Some(index);
                    self.plan_scroll_to = Some(index);
                }
                PlanAction::Link(i) => {
                    let show = current_show
                        .clone()
                        .ok_or_else(|| anyhow::anyhow!("Open an item first"))?;
                    library_actions::link_plan_item(paths, plan_id, i, &show)?;
                }
                PlanAction::LinkShow(i, show_index) => {
                    let show = self
                        .listings
                        .get(show_index)
                        .map(|l| l.id.clone())
                        .ok_or_else(|| anyhow::anyhow!("That item is no longer in Categories"))?;
                    library_actions::link_plan_item(paths, plan_id, i, &show)?;
                }
                PlanAction::NewShowFor(i) => {
                    new_show = Some(library_actions::create_show_for_placeholder(
                        paths, plan_id, i,
                    )?);
                    refresh = true;
                }
                PlanAction::ImportInto(i, path) => {
                    let repeat = self.plan_last_drop.as_ref().is_some_and(|(p, at)| {
                        *p == path && at.elapsed() < std::time::Duration::from_secs(2)
                    });
                    if repeat {
                        return Ok(());
                    }
                    self.plan_last_drop = Some((path.clone(), std::time::Instant::now()));
                    let (show_id, name, slides) = library_import::import_show(paths, &path)?; // IMPORT
                    library_actions::link_plan_item(paths, plan_id, i, &show_id)?;
                    refresh = true;
                    self.library_message = Some(LibraryNotice::ok(format!(
                        "Imported \"{name}\" ({slides} slides) into the plan."
                    )));
                    // IMPORT
                    if path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("pptx"))
                    {
                        if let Some(message) = &mut self.library_message {
                            message.text.push(' ');
                            message
                                .text
                                .push_str(canticle_import::POWERPOINT_IMPORT_NOTE);
                        }
                    }
                }
                PlanAction::SetColor(i, color) => {
                    library_actions::set_plan_item_color(paths, plan_id, i, color.as_deref())?
                }
                PlanAction::SetLayout(i, layout) => {
                    library_actions::set_plan_item_layout(paths, plan_id, i, layout.as_deref())?
                }
                PlanAction::Save {
                    index,
                    name,
                    notes,
                    duration,
                } => library_actions::update_plan_item(
                    paths, plan_id, index, &name, &notes, duration,
                )?,
                PlanAction::SaveAsTemplate => {
                    let name = self
                        .projects
                        .as_ref()
                        .and_then(|p| p.projects.get(plan_id))
                        .map(|p| format!("{} template", p.name))
                        .unwrap_or_else(|| "Plan template".into());
                    let projects = canticle_store::load_projects(paths)?;
                    if library_actions::template_named(&projects, &name).is_some() {
                        // ProPresenter asks: overwrite, or make a new version?
                        self.plan_panel.template_conflict = Some(name);
                        return Ok(());
                    }
                    let id = library_actions::save_plan_as_template(paths, plan_id, &name)?;
                    target = Target::Template(id);
                    self.library_message = Some(LibraryNotice::ok(format!(
                        "Saved “{name}”. Choose “New from template…” under Collections to use it."
                    )));
                }
                PlanAction::SaveTemplate { name, replace } => {
                    self.plan_panel.template_conflict = None;
                    let projects = canticle_store::load_projects(paths)?;
                    let existing = replace
                        .then(|| library_actions::template_named(&projects, &name))
                        .flatten();
                    let saved = if replace {
                        name
                    } else {
                        library_actions::next_template_version(&projects, &name)
                    };
                    let id = library_actions::save_plan_as_template_replacing(
                        paths,
                        plan_id,
                        &saved,
                        existing.as_deref(),
                    )?;
                    target = Target::Template(id);
                    self.library_message =
                        Some(LibraryNotice::ok(format!("Saved template \"{saved}\".")));
                }
                PlanAction::RenameTemplate(id, name) => {
                    library_actions::rename_template(paths, &id, &name)?;
                    target = Target::Template(id);
                    self.plan_panel.template_rename = None;
                }
                PlanAction::DeleteTemplate(id) => {
                    library_actions::delete_template(paths, &id)?;
                    target = Target::Template(id);
                }
                PlanAction::SetHidden(i, hidden) => {
                    library_actions::set_plan_item_hidden(paths, plan_id, i, hidden)?
                }
                PlanAction::CheckPcoUpdate => {
                    self.check_pco_update(plan_id);
                    return Ok(());
                }
                PlanAction::UpdateFromPco => {
                    self.update_pco_plan(plan_id);
                    return Ok(());
                }
            }
            // force the entry editor to reload from disk
            self.plan_panel.editor.for_entry = None;
            let after = canticle_store::load_projects(paths)?;
            if let (Some(label), Some(before)) = (label, before) {
                self.plan_undo.push(PlanEdit {
                    label,
                    before: target.get(&before).cloned(),
                    after: target.get(&after).cloned(),
                    target,
                    before_selection: previous_selection,
                    after_selection: self.selected_plan_entry,
                });
            }
            self.projects = Some(after);
            self.sync_plan_live_index();
            self.sync_planner_state();
            if refresh {
                self.refresh_listings()?;
            }
            // Open the new show in the editor so its lyrics can be typed right away.
            if let Some(index) = new_show
                .as_deref()
                .and_then(|id| self.listing_index_for_show_id(id))
            {
                open = Some(index);
                self.edit_mode = true;
            }
            Ok(())
        })();
        if let Err(e) = result {
            self.library_message = Some(LibraryNotice::error(e.to_string()));
        }
        open
    }

    /// Apply the keyboard or native Edit menu history action in the current workspace.
    fn apply_plan_history(&mut self, redo: bool) -> bool {
        if self.edit_mode {
            let changed =
                self.editbox.as_mut().is_some_and(
                    |editor| {
                        if redo {
                            editor.redo()
                        } else {
                            editor.undo()
                        }
                    },
                );
            if changed {
                self.mark_editor_dirty();
            }
            return changed;
        }
        let result = self.plan_undo.apply(redo, |edit| {
            let paths = self
                .paths
                .as_ref()
                .map_err(|e| anyhow::anyhow!(e.to_string()))?;
            let projects = library_actions::restore_plan_edit(paths, edit, redo)?;
            if let plan_undo::Target::Plan(id) = &edit.target {
                self.library_tab = LibraryTab::Plans;
                self.selected_plan = Some(id.clone());
                let selection = if redo {
                    edit.after_selection
                } else {
                    edit.before_selection
                };
                self.selected_plan_entry = selection.filter(|&i| {
                    projects
                        .projects
                        .get(id)
                        .is_some_and(|plan| i < plan.shows.len())
                });
                self.plan_panel.reveal_entry = self.selected_plan_entry;
                self.plan_scroll_to = self.selected_plan_entry;
                let before_pco = edit
                    .before
                    .as_ref()
                    .and_then(|plan| plan.extra.get(canticle_cloud::pco::FINGERPRINT_KEY));
                let after_pco = edit
                    .after
                    .as_ref()
                    .and_then(|plan| plan.extra.get(canticle_cloud::pco::FINGERPRINT_KEY));
                if before_pco != after_pco {
                    let status = if redo {
                        PcoPlanStatus::UpToDate
                    } else if before_pco.is_some() {
                        PcoPlanStatus::UpdateAvailable
                    } else {
                        PcoPlanStatus::Unknown
                    };
                    self.pco_updates.insert(id.clone(), status);
                }
            }
            self.projects = Some(projects);
            self.plan_panel.editor.for_entry = None;
            self.plan_panel.template_conflict = None;
            self.plan_panel.template_rename = None;
            Ok(edit.label)
        });
        if result.is_ok() {
            self.sync_plan_live_index();
            self.sync_planner_state();
        }
        self.library_message = match result {
            Ok(Some(label)) => Some(LibraryNotice::ok(format!(
                "{} “{label}”",
                if redo { "Redid" } else { "Undid" }
            ))),
            Ok(None) => return false,
            Err(e) => Some(LibraryNotice::error(e.to_string())),
        };
        true
    }

    fn current_prefs(&self) -> startup::UiPrefs {
        startup::UiPrefs {
            drawer_collapsed: self.drawer_collapsed,
            // Mirrored for older builds, which only know Presenter on/off.
            presenter_mode: self.presenter_mode(),
            continuous_plan: self.continuous_plan,
            slide_grid_size: self.slide_grid_size,
            settings_page: self.settings_tab.index(),
            first_run_done: self.practice.first_run_done,
        }
    }

    fn apply_prefs(&mut self, prefs: startup::UiPrefs) {
        self.drawer_collapsed = prefs.drawer_collapsed;
        self.continuous_plan = prefs.continuous_plan;
        self.slide_grid_size = prefs.slide_grid_size;
        self.settings_tab = SettingsTab::from_index(prefs.settings_page);
        self.practice.first_run_done = prefs.first_run_done;
        self.saved_prefs = prefs;
    }

    /// Persist view preferences when they change (not in capture runs, which must not
    /// alter the user's setup).
    fn save_prefs_if_changed(&mut self) {
        let prefs = self.current_prefs();
        if prefs == self.saved_prefs || self.capture.is_some() || self.practice_active() {
            return;
        }
        if let Ok(paths) = &self.paths {
            if let Err(e) = prefs.save(&paths.config_dir) {
                eprintln!("could not save view preferences: {e}");
            }
        }
        self.saved_prefs = prefs;
    }

    pub(crate) fn try_enter_edit_mode(&mut self) {
        if self.practice_active() {
            self.library_message = Some(LibraryNotice::warn(
                "Practice is on. Editing is off until you leave Practice.",
            ));
            return;
        }
        self.edit_mode = true;
    }

    fn presenter_mode(&self) -> bool {
        self.app_mode.is_presenter()
    }

    /// Whether the current mode shows `panel`.
    fn shows(&self, panel: Panel) -> bool {
        self.app_mode.shows_with(panel, &self.volunteer_parts)
    }

    /// Library writes (import, restore, Planning Center import) follow Library changes.
    fn library_editing_allowed(&self) -> bool {
        self.shows(Panel::LibraryEditing) && !self.practice_active()
    }

    /// Refuse a library write when Presenter has Library changes off. Returns true when
    /// the caller should stop.
    fn refuse_library_change(&mut self, action: &str) -> bool {
        if self.library_editing_allowed() {
            return false;
        }
        let message = if self.practice_active() {
            format!("Practice is on. Leave Practice to {action}.")
        } else {
            format!("Library changes are off in Presenter. Switch to Setup to {action}.")
        };
        self.library_message = Some(LibraryNotice::warn(message));
        true
    }

    /// Whether a menu command (and its shortcut) runs in the current mode.
    fn allows_command(&self, command: menu_bar::MenuCommand) -> bool {
        self.app_mode
            .allows_command_with(command, &self.volunteer_parts)
            && app_mode::practice_allows_command(self.practice_active(), command)
    }

    /// Switch modes (toolbar chip, View > Presenter Mode). Pages the new mode hides close;
    /// unsaved slide or theme edits are saved once, or set aside if that fails.
    fn set_app_mode(&mut self, mode: AppMode) {
        if mode.is_presenter() && !self.app_mode.is_presenter() {
            self.mode_before_presenter = self.app_mode;
        }
        self.app_mode = mode;
        if !self.shows(Panel::SongEditor) && self.edit_mode {
            // One try, like moving to another slide: a failed save goes to a recovery
            // file with a message, and the editor closes either way.
            if self.flush_editor_or_set_aside(false) {
                self.edit_mode = false;
            }
        }
        if !self.shows(Panel::ShowLookEditing) && self.theme_editor.is_some() {
            if !self.save_theme_editor() {
                let error = self.editor_error.clone().unwrap_or_default();
                self.library_message = Some(LibraryNotice::warn(format!(
                    "{error} The theme editor was set aside with its edits; it reopens when you leave Presenter."
                )));
                self.parked_theme_editor = self.theme_editor.take();
            }
            self.theme_editor = None;
        }
        if self.shows(Panel::ShowLookEditing) && self.theme_editor.is_none() {
            self.theme_editor = self.parked_theme_editor.take();
        }
        self.enforce_app_mode();
    }

    /// Presenter Mode on/off (View menu, Cmd+Shift+P, More menu): off returns to the mode
    /// Presenter was entered from (Setup or Admin).
    fn toggle_presenter_mode(&mut self) {
        self.set_app_mode(if self.presenter_mode() {
            self.mode_before_presenter
        } else {
            AppMode::Presenter
        });
    }

    /// Close whatever the current mode hides. Nothing is lost: the state stays, the
    /// page is just not shown. Cheap and never saves, so it runs every frame in
    /// Presenter; saving happens once, in `set_app_mode`.
    fn enforce_app_mode(&mut self) {
        if !self.shows(Panel::SongEditor) {
            // Unsaved slide edits stay pending for autosave or the next slide change.
            self.edit_mode = false;
        }
        if !self.shows(Panel::Settings) {
            self.show_settings = false;
        }
        if !self.shows(Panel::Integrations) {
            self.show_remote = false;
            self.show_pco = false;
        }
        if !self.shows(Panel::ShowLookEditing) {
            if let Some(editor) = self.theme_editor.take().filter(|e| e.dirty) {
                self.parked_theme_editor = Some(editor);
            }
            self.stage.editor = None;
            self.screens.open = false;
            if self.drawer_tab == DrawerTab::Templates {
                self.drawer_tab = DrawerTab::Media;
            }
        }
        if !self.shows(Panel::LibraryEditing) {
            self.new_entry_open = false;
            if self.settings_tab == settings_window::SettingsTab::Import {
                self.settings_tab = settings_window::SettingsTab::General;
            }
        }
        if !self.shows(Panel::Visuals)
            && matches!(self.drawer_tab, DrawerTab::Visuals | DrawerTab::Resolume)
        {
            self.drawer_tab = DrawerTab::Media;
        }
        if !self.shows(Panel::Smart) {
            if self.drawer_tab == DrawerTab::Smart {
                self.drawer_tab = DrawerTab::Media;
            }
            if self.smart.stt.listener.is_some() {
                self.smart_toggle_listening();
            }
        }
    }

    /// Persist the mode when it changes (not in capture runs).
    fn save_app_mode_if_changed(&mut self) {
        if (self.app_mode == self.saved_app_mode
            && self.volunteer_parts == self.saved_volunteer_parts)
            || self.capture.is_some()
            || self.practice_active()
        {
            return;
        }
        if let Ok(paths) = &self.paths {
            if let Err(e) = self
                .app_mode
                .save_with(self.volunteer_parts, &paths.config_dir)
            {
                eprintln!("could not save the app mode: {e}");
            }
        }
        self.saved_app_mode = self.app_mode;
        self.saved_volunteer_parts = self.volunteer_parts;
    }

    fn cursor_for_show(
        &self,
        index: usize,
        show: &canticle_model::Show,
    ) -> Option<canticle_model::LayoutCursor> {
        if self.selected == Some(index) {
            self.current_cursor
                .clone()
                .or_else(|| canticle_model::LayoutCursor::new(show))
        } else {
            canticle_model::LayoutCursor::new(show)
        }
    }

    fn preview_output_index(&self) -> Option<usize> {
        self.preview_output
            .and_then(|id| self.outputs.iter().position(|o| o.id == id))
            .or_else(|| (!self.outputs.is_empty()).then_some(0))
    }

    /// Reload persisted data and saved snapshots after Practice, keeping runtime state.
    fn reload_persisted_state(&mut self) {
        let Ok(paths) = self.paths.as_ref().cloned() else {
            return;
        };
        let dir = paths.config_dir.clone();
        let _ = self.refresh_listings();
        self.settings = canticle_store::load_settings(&dir).ok();
        self.library_categories = self
            .settings
            .as_ref()
            .and_then(|settings| settings.extra.get(Self::LIBRARY_CATEGORIES_KEY))
            .and_then(|value| serde_json::from_value::<Vec<String>>(value.clone()).ok())
            .unwrap_or_default();
        self.overlays = canticle_store::load_overlays(&paths).ok();
        self.templates = canticle_store::load_templates(&paths).ok();
        self.projects = library_actions::ensure_loaded_plan_entry_ids(&paths)
            .ok()
            .or_else(|| canticle_store::load_projects(&paths).ok());
        self.visuals_deck = canticle_store::load_visuals(&dir).unwrap_or_else(|error| {
            eprintln!("Could not load visuals.json: {error}");
            canticle_model::VisualsDeck::default()
        });
        self.visuals_live
            .restore_after_reload(&self.visuals_deck, std::time::Instant::now());
        self.ccli.reload_persisted(&dir);
        let (remote_control, remote_load_error) = canticle_store::load_remote_control(&dir);
        self.remote_control = remote_control;
        if remote_load_error.is_some() {
            self.remote_error = remote_load_error;
        }
        self.youversion.reload_persisted(&dir);
        self.song_numbers.reload_persisted(&paths);
        self.rp.reload_persisted(&dir);
        self.stage.reload_persisted(&dir);
        self.screens.reload_persisted(&dir);
        self.smart.reload_persisted(&dir);
        self.pco_sidebar.reload_persisted(&dir);
        self.copyright.reload_persisted(Some(&dir));
        self.ndi_output.reload_persisted(&dir);
        self.lower_third.reload_persisted(&dir);
        self.midi.reload_persisted(&dir);
        self.ai_chat.reload_persisted(&dir);
        self.ai_log.reload_persisted(&dir);
        self.resolume.reload_prefs(&dir);
        self.song_follow.reload_preferences(&dir);
        self.sermon.art.reload_settings(&dir);
        self.reload_draw_settings(&dir);
        let prefs = startup::UiPrefs::load(&dir);
        self.app_mode = AppMode::load(&dir, prefs.presenter_mode);
        self.saved_app_mode = self.app_mode;
        self.volunteer_parts = AppMode::load_volunteer(&dir);
        self.saved_volunteer_parts = self.volunteer_parts;
        self.apply_prefs(prefs);
        self.plan_show_cache.clear();
    }

    fn refresh_listings(&mut self) -> anyhow::Result<()> {
        let selected_id = self
            .selected
            .and_then(|i| self.listings.get(i))
            .map(|l| l.id.clone());
        let paths = self
            .paths
            .as_ref()
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        let listings = Self::sorted_listings(canticle_store::list_shows(paths)?);
        self.selected = selected_id.and_then(|id| listings.iter().position(|l| l.id == id));
        self.listings = listings;
        Ok(())
    }

    fn output_items_for(
        &self,
        index: usize,
    ) -> Option<(canticle_model::LayoutCursor, Vec<canticle_model::Item>)> {
        let listing = self.listings.get(index)?;
        let paths = self.paths.as_ref().ok()?;
        let (_, show) = canticle_store::load_show(&paths.shows_dir(), &listing.name).ok()?;
        let cursor = self.cursor_for_show(index, &show)?;
        let items = cursor
            .current(&show)
            .map(|r| r.slide.items.clone())
            .unwrap_or_default();
        Some((cursor, items))
    }

    /// Text in layout order for the native animated lyrics Look. Keeping the layout
    /// positions (including blanks and repeated slides) means the animation follows
    /// the same navigation the operator sees instead of guessing from slide text.
    fn native_lyrics_blocks(
        show: &canticle_model::Show,
        cursor: &canticle_model::LayoutCursor,
        look: &screens::Look,
        look_theme: Option<&[canticle_model::Item]>,
    ) -> Vec<String> {
        (0..cursor.len(show))
            .map(|index| {
                cursor
                    .resolve_at(show, index)
                    .map(|resolved| {
                        let hidden_group = slide_group_label(resolved.slide)
                            .map(|group| {
                                let group = group.trim().to_ascii_lowercase();
                                group == "title"
                                    || group == "blank"
                                    || group.starts_with("title ")
                                    || group.starts_with("blank ")
                            })
                            .unwrap_or(false);
                        if resolved.slide_data.disabled.unwrap_or(false) || hidden_group {
                            return String::new();
                        }
                        let mut items = match look_theme {
                            Some(theme) => themes::merge_with_theme(&resolved.slide.items, theme),
                            None => resolved.slide.items.clone(),
                        };
                        items =
                            canticle_model::languages::compose_for_output(&items, &look.languages);
                        canticle_model::chords::strip_items_inline_chords(&mut items);
                        screens::limit_lines(&mut items, look.max_lines);
                        items_preview_text(&items)
                    })
                    .unwrap_or_default()
            })
            .collect()
    }

    fn native_lyrics_suppressed(
        show: &canticle_model::Show,
        cursor: &canticle_model::LayoutCursor,
    ) -> Vec<bool> {
        (0..cursor.len(show))
            .map(|index| {
                cursor.resolve_at(show, index).is_some_and(|resolved| {
                    let group = slide_group_label(resolved.slide)
                        .map(|group| group.trim().to_ascii_lowercase());
                    resolved.slide_data.disabled.unwrap_or(false)
                        || group.is_some_and(|group| {
                            group == "title"
                                || group == "blank"
                                || group.starts_with("title ")
                                || group.starts_with("blank ")
                        })
                })
            })
            .collect()
    }

    fn theme_for_show<'a>(
        show: &canticle_model::Show,
        look: &screens::Look,
        themes: &'a [(String, canticle_model::Template)],
    ) -> Option<&'a canticle_model::Template> {
        let id = themes::theme_id_for_output(look, show)?;
        themes
            .iter()
            .find(|(theme_id, _)| theme_id == id)
            .map(|(_, theme)| theme)
    }

    fn rebuild_native_lyrics_blocks(&mut self, output_index: usize) {
        let Some(output) = self.outputs.get(output_index) else {
            return;
        };
        let Some(source) = output.source.clone() else {
            return;
        };
        let look = output.look.clone();
        let layout = output.show_layout.clone();
        let Some(listing) = self.listings.iter().find(|listing| listing.id == source) else {
            return;
        };
        let Ok(paths) = &self.paths else { return };
        let Ok((_, show)) = canticle_store::load_show(&paths.shows_dir(), &listing.name) else {
            return;
        };
        let Some(cursor) = canticle_model::LayoutCursor::for_layout(&show, layout.as_deref())
        else {
            return;
        };
        let themes = self.theme_list();
        let native_theme =
            Self::theme_for_show(&show, &look, &themes).map(|theme| theme.items.clone());
        let blocks = Self::native_lyrics_blocks(&show, &cursor, &look, native_theme.as_deref());
        if let Some(output) = self.outputs.get_mut(output_index) {
            output.native_lyrics_blocks = blocks;
            output.native_lyrics_suppressed = Self::native_lyrics_suppressed(&show, &cursor);
            output.native_lyrics_theme = native_theme;
            output.native_lyrics_effect = Self::theme_for_show(&show, &look, &themes)
                .map(themes::lyrics_effect)
                .unwrap_or("none")
                .to_owned();
        }
    }

    fn assign_output_source(&mut self, output_index: usize, source: Option<usize>) {
        if !self.allow_output(practice::OutputPath::AudienceWindow) {
            return;
        }
        self.smart
            .engine
            .note_manual_output(std::time::Instant::now());
        self.drop_pending_scripture();
        let text = source.map(|i| self.output_text_for(i)).unwrap_or_default();
        let (cursor, slide_items) = source.and_then(|i| self.output_items_for(i)).map_or_else(
            || (None, Vec::new()),
            |(cursor, items)| (Some(cursor), items),
        );
        let background_path = source.and_then(|i| self.output_background_for(i));
        let (overlay_text_items, overlay_box_items) = source
            .map(|i| self.output_overlay_items_for(i))
            .unwrap_or_default();
        let source_id = source
            .and_then(|i| self.listings.get(i))
            .map(|l| l.id.clone());
        let slide_index = source.map(|i| {
            if self.selected == Some(i) {
                self.current_cursor.as_ref().map_or(0, |c| c.index)
            } else {
                0
            }
        });
        let native_look = self
            .outputs
            .get(output_index)
            .map(|output| output.look.clone())
            .unwrap_or_default();
        let all_themes = self.theme_list();
        let native_theme = source
            .and_then(|i| self.listings.get(i))
            .and_then(|listing| {
                let paths = self.paths.as_ref().ok()?;
                let (_, show) =
                    canticle_store::load_show(&paths.shows_dir(), &listing.name).ok()?;
                Self::theme_for_show(&show, &native_look, &all_themes)
                    .map(|theme| theme.items.clone())
            });
        let native_blocks = source
            .and_then(|i| self.listings.get(i))
            .and_then(|listing| {
                let paths = self.paths.as_ref().ok()?;
                let (_, show) =
                    canticle_store::load_show(&paths.shows_dir(), &listing.name).ok()?;
                let cursor = self.output_items_for(source?)?.0;
                let theme = Self::theme_for_show(&show, &native_look, &all_themes);
                if !native_look.native_lyrics
                    && !theme.is_some_and(|theme| themes::lyrics_effect(theme) != "none")
                {
                    return None;
                }
                Some(Self::native_lyrics_blocks(
                    &show,
                    &cursor,
                    &native_look,
                    theme
                        .map(|theme| theme.items.as_slice())
                        .or(native_theme.as_deref()),
                ))
            })
            .unwrap_or_default();
        let native_effect = source
            .and_then(|i| self.listings.get(i))
            .and_then(|listing| {
                let paths = self.paths.as_ref().ok()?;
                let (_, show) =
                    canticle_store::load_show(&paths.shows_dir(), &listing.name).ok()?;
                let theme = Self::theme_for_show(&show, &native_look, &all_themes)?;
                let effect = themes::lyrics_effect(theme);
                (effect != "none").then_some(effect.to_owned())
            })
            .unwrap_or_else(|| "none".into());
        let source_theme_id = source
            .and_then(|i| self.listings.get(i))
            .and_then(|listing| {
                let paths = self.paths.as_ref().ok()?;
                let (_, show) =
                    canticle_store::load_show(&paths.shows_dir(), &listing.name).ok()?;
                show.settings.template
            });
        let native_suppressed = source
            .and_then(|i| self.listings.get(i))
            .and_then(|listing| {
                let paths = self.paths.as_ref().ok()?;
                let (_, show) =
                    canticle_store::load_show(&paths.shows_dir(), &listing.name).ok()?;
                let cursor = cursor.as_ref()?;
                Some(Self::native_lyrics_suppressed(&show, cursor))
            })
            .unwrap_or_default();
        let assigned_slide_id = slide_index.and_then(|index| {
            cursor
                .as_ref()
                .and_then(|cursor| self.slide_id_for_source(source, cursor, index))
        });
        let mut show_changed = false;
        if let Some(output) = self.outputs.get_mut(output_index) {
            show_changed = cursor.is_some() && output.live_show_id() != source_id.as_deref();
            output.source.clone_from(&source_id);
            output.slide_index = slide_index;
            output.slide_id = assigned_slide_id;
            output.show_layout = cursor.map(|c| c.layout_id);
            output.needs_restore = false;
            output.text = text;
            output.slide_items = slide_items;
            output.look_theme = native_theme.clone();
            output.native_lyrics_theme = native_theme.clone();
            output.source_theme_id = source_theme_id;
            output.native_lyrics_blocks = native_blocks;
            output.native_lyrics_suppressed = native_suppressed;
            output.native_lyrics_effect = native_effect;
            output.native_lyrics_index = output.slide_index;
            output.native_lyrics_previous = None;
            output.native_lyrics_started = None;
            output.background_path = background_path;
            output.overlay_text_items = overlay_text_items;
            output.overlay_box_items = overlay_box_items;
            // Reassigning an output's source is an instant cut, not an animated change -
            // any transition from whatever the output was previously showing no longer
            // applies to unrelated new content.
            output.transition = None;
            output.reset_clear_flags();
            if let Some(show_id) = output
                .source
                .clone()
                .filter(|_| output.look.slide && !output.text.trim().is_empty())
            {
                self.ccli_record_presented(&show_id);
            } // CCLI
        }
        if let Some(show_id) = source_id.as_deref().filter(|_| show_changed) {
            self.visuals_show_went_live(show_id);
        }
        self.refresh_plan_live_show(source_id.as_deref());
    }

    /// Keep the most recently presented show while it remains on at least one output.
    fn refresh_plan_live_show(&mut self, presented: Option<&str>) {
        let on_output = |id: &&str| {
            self.outputs
                .iter()
                .any(|output| output.live_show_id() == Some(*id))
        };
        let live = presented
            .filter(on_output)
            .or_else(|| self.plan_live_show.as_deref().filter(on_output))
            .or_else(|| {
                self.preview_output_index()
                    .and_then(|i| self.outputs[i].live_show_id())
            })
            .or_else(|| self.outputs.iter().find_map(OutputWindow::live_show_id));
        let no_live_show = live.is_none();
        if live != self.plan_live_show.as_deref() {
            self.plan_live_show = live.map(str::to_owned);
        }
        if no_live_show {
            self.visuals_no_live_show();
        }
    }

    /// Switch the media bin to `tab`, remembering where we were for Back.
    fn open_drawer_tab(&mut self, tab: DrawerTab) {
        if self.drawer_tab != tab {
            self.drawer_back.push(self.drawer_tab);
            self.drawer_forward.clear();
            self.drawer_tab = tab;
        }
        self.drawer_collapsed = false;
    }

    fn drawer_tab_label(&self, tab: DrawerTab) -> &'static str {
        match tab {
            DrawerTab::Shows => "Items",
            DrawerTab::Media => "Media",
            DrawerTab::Templates => "Themes",
            DrawerTab::Overlays => "Props",
            DrawerTab::Scripture => "Bible",
            DrawerTab::Calendar => "Calendar",
            DrawerTab::Functions => "Functions",
            DrawerTab::Timers => "Slide Timers",
            DrawerTab::Smart => "Smart",
            DrawerTab::Visuals => "Visuals",
            DrawerTab::Resolume => "Resolume",
        }
    }

    /// ProPresenter's media bin: a sidebar tree on the left, a dark header with back /
    /// forward and a breadcrumb, the content, and a Filter bar along the bottom.
    fn show_drawer_panel(&mut self, ui: &mut egui::Ui) {
        const HEADER_H: f32 = 27.0;
        let full = ui.max_rect();
        // The drawer paints into explicit child rectangles instead of allocating a
        // conventional widget tree. Keep the parent aware of the full panel extent
        // so egui's bottom resize handle remains active.
        ui.expand_to_include_rect(full);
        let sidebar_w = self.library_width.clamp(150.0, 420.0);
        let compact_smart = self.drawer_tab == DrawerTab::Smart && full.width() - sidebar_w < 520.0;
        let sidebar_w = if self.drawer_collapsed || self.drawer_sidebar_hidden || compact_smart {
            0.0
        } else {
            sidebar_w
        };
        let content =
            egui::Rect::from_min_max(egui::pos2(full.left() + sidebar_w, full.top()), full.max);
        ui.painter().hline(
            full.x_range(),
            full.top(),
            egui::Stroke::new(1.0, theme::PRIMARY_LIGHTER),
        );

        // --- header ---
        let header = egui::Rect::from_min_size(content.min, egui::vec2(content.width(), HEADER_H));
        ui.painter()
            .rect_filled(header, 0.0, theme::PRIMARY_DARKEST);
        let mut go_back = false;
        let mut go_forward = false;
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(header.shrink2(egui::vec2(10.0, 0.0))),
            |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    if bar_icon(
                        ui,
                        egui::include_image!("../assets/icons/fs_sidebar.svg"),
                        false,
                        "Show or hide the sidebar",
                    ) {
                        if self.drawer_collapsed {
                            self.drawer_collapsed = false;
                        } else {
                            self.drawer_sidebar_hidden = !self.drawer_sidebar_hidden;
                        }
                    }
                    go_back = bar_icon(
                        ui,
                        egui::include_image!("../assets/icons/fs_chev_left.svg"),
                        false,
                        "Back",
                    ) && !self.drawer_back.is_empty();
                    go_forward = bar_icon(
                        ui,
                        egui::include_image!("../assets/icons/fs_chev_right.svg"),
                        false,
                        "Forward",
                    ) && !self.drawer_forward.is_empty();
                    if !self.presenter_mode() || self.shows(Panel::ShowLookEditing) {
                        ui.add_space(4.0);
                        let section = match self.drawer_tab {
                            DrawerTab::Media => "Media",
                            DrawerTab::Shows
                            | DrawerTab::Templates
                            | DrawerTab::Overlays
                            | DrawerTab::Resolume => "Library",
                            _ => "Tools",
                        };
                        ui.label(
                            egui::RichText::new(section)
                                .size(13.0)
                                .color(theme::TEXT_PRIMARY),
                        );
                        ui.label(
                            egui::RichText::new("›")
                                .size(13.0)
                                .color(theme::TEXT_SECONDARY),
                        );
                        ui.label(
                            egui::RichText::new(self.drawer_tab_label(self.drawer_tab))
                                .size(13.0)
                                .color(theme::TEXT_PRIMARY),
                        );
                        if let (DrawerTab::Shows, Some(category)) =
                            (self.drawer_tab, &self.drawer_category)
                        {
                            ui.label(
                                egui::RichText::new("›")
                                    .size(13.0)
                                    .color(theme::TEXT_SECONDARY),
                            );
                            ui.label(
                                egui::RichText::new(category)
                                    .size(13.0)
                                    .color(theme::TEXT_PRIMARY),
                            );
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (r, resp) =
                            ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::click());
                        let c = r.center();
                        let col = if resp.hovered() {
                            egui::Color32::WHITE
                        } else {
                            theme::TEXT_SECONDARY
                        };
                        let (a, b2) = if self.drawer_collapsed {
                            (-4.0, 3.0)
                        } else {
                            (3.0, -4.0)
                        };
                        ui.painter().line_segment(
                            [c + egui::vec2(-5.0, b2), c + egui::vec2(0.0, a)],
                            egui::Stroke::new(1.5, col),
                        );
                        ui.painter().line_segment(
                            [c + egui::vec2(0.0, a), c + egui::vec2(5.0, b2)],
                            egui::Stroke::new(1.5, col),
                        );
                        if resp
                            .on_hover_text(if self.drawer_collapsed {
                                "Expand"
                            } else {
                                "Collapse"
                            })
                            .clicked()
                        {
                            self.drawer_collapsed = !self.drawer_collapsed;
                        }
                    });
                });
            },
        );
        if go_back {
            if let Some(tab) = self.drawer_back.pop() {
                self.drawer_forward.push(self.drawer_tab);
                self.drawer_tab = tab;
            }
        }
        if go_forward {
            if let Some(tab) = self.drawer_forward.pop() {
                self.drawer_back.push(self.drawer_tab);
                self.drawer_tab = tab;
            }
        }
        if self.drawer_collapsed {
            return;
        }

        // --- sidebar tree ---
        if sidebar_w > 0.0 {
            let side = egui::Rect::from_min_max(
                full.min,
                egui::pos2(full.left() + sidebar_w, full.bottom()),
            );
            ui.painter().rect_filled(side, 0.0, theme::SOURCE_BG);
            let mut pick: Option<(DrawerTab, Option<Option<String>>)> = None;
            ui.scope_builder(
                egui::UiBuilder::new().max_rect(side.shrink2(egui::vec2(0.0, 4.0))),
                |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("drawer_tree")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            let row = |ui: &mut egui::Ui,
                                       tab: DrawerTab,
                                       icon: egui::ImageSource<'_>,
                                       count: Option<usize>,
                                       this: &Self| {
                                tree_row(
                                    ui,
                                    this.drawer_tab == tab
                                        && (tab != DrawerTab::Shows
                                            || this.drawer_category.is_none()),
                                    Some(icon),
                                    this.drawer_tab_label(tab),
                                    0.0,
                                    count,
                                )
                            };
                            sidebar_heading(ui, "Media", None);
                            if row(
                                ui,
                                DrawerTab::Media,
                                egui::include_image!("../assets/icons/fs_media.svg"),
                                Some(self.media_entries.len()),
                                self,
                            ) {
                                pick = Some((DrawerTab::Media, None));
                            }
                            ui.add_space(4.0);
                            sidebar_heading(ui, "Library", None);
                            // Themes rewrite the show, so Presenter hides them.
                            if self.shows(Panel::ShowLookEditing)
                                && row(
                                    ui,
                                    DrawerTab::Templates,
                                    egui::include_image!("../assets/icons/fs_templates.svg"),
                                    Some(self.theme_list().len()),
                                    self,
                                )
                            {
                                pick = Some((DrawerTab::Templates, None));
                            }
                            if self.shows(Panel::Visuals)
                                && row(
                                    ui,
                                    DrawerTab::Visuals,
                                    egui::include_image!("../assets/icons/fs_effect.svg"),
                                    None,
                                    self,
                                )
                            {
                                pick = Some((DrawerTab::Visuals, None));
                            }
                            if self.shows(Panel::Visuals)
                                && row(
                                    ui,
                                    DrawerTab::Resolume,
                                    egui::include_image!("../assets/icons/fs_grid.svg"),
                                    None,
                                    self,
                                )
                            {
                                pick = Some((DrawerTab::Resolume, None));
                            }
                            if row(
                                ui,
                                DrawerTab::Overlays,
                                egui::include_image!("../assets/icons/fs_overlays.svg"),
                                Some(self.overlays.as_ref().map_or(0, |o| o.len())),
                                self,
                            ) {
                                pick = Some((DrawerTab::Overlays, None));
                            }
                            ui.add_space(4.0);
                            sidebar_heading(ui, "Tools", None);
                            if row(
                                ui,
                                DrawerTab::Scripture,
                                egui::include_image!("../assets/icons/fs_scripture.svg"),
                                None,
                                self,
                            ) {
                                pick = Some((DrawerTab::Scripture, None));
                            }
                            if self.shows(Panel::Smart)
                                && row(
                                    ui,
                                    DrawerTab::Smart,
                                    egui::include_image!("../assets/icons/fs_smart.svg"),
                                    None,
                                    self,
                                )
                            {
                                pick = Some((DrawerTab::Smart, None));
                            }
                            if row(
                                ui,
                                DrawerTab::Calendar,
                                egui::include_image!("../assets/icons/fs_calendar.svg"),
                                None,
                                self,
                            ) {
                                pick = Some((DrawerTab::Calendar, None));
                            }
                            if row(
                                ui,
                                DrawerTab::Functions,
                                egui::include_image!("../assets/icons/fs_functions.svg"),
                                None,
                                self,
                            ) {
                                pick = Some((DrawerTab::Functions, None));
                            }
                            if row(
                                ui,
                                DrawerTab::Timers,
                                egui::include_image!("../assets/icons/fs_clock.svg"),
                                None,
                                self,
                            ) {
                                pick = Some((DrawerTab::Timers, None));
                            }
                        });
                },
            );
            if let Some((tab, category)) = pick {
                self.open_drawer_tab(tab);
                if let Some(category) = category {
                    self.drawer_category = category;
                }
            }
        }

        if matches!(self.drawer_tab, DrawerTab::Smart | DrawerTab::Resolume) {
            ui.expand_to_include_rect(full);
            let body =
                egui::Rect::from_min_max(egui::pos2(content.left(), header.bottom()), content.max)
                    .shrink(10.0);
            let mut body_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(body)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            self.show_drawer_content(&mut body_ui);
            return;
        }

        // --- bottom bar: + and Filter ---
        let bottom = egui::Rect::from_min_max(
            egui::pos2(content.left(), content.bottom() - BOTTOM_BAR_H),
            content.max,
        );
        ui.painter().rect_filled(bottom, 0.0, theme::MAIN_BG);
        let mut scan = false;
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(bottom.shrink2(egui::vec2(10.0, 0.0))),
            |ui| {
                ui.horizontal_centered(|ui| {
                    if self.drawer_tab == DrawerTab::Media {
                        scan = bar_icon(
                            ui,
                            egui::include_image!("../assets/icons/fs_add.svg"),
                            false,
                            "Scan the folder for media",
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut self.media_folder)
                                .hint_text("Media folder")
                                .desired_width(180.0)
                                .font(egui::FontId::proportional(12.0)),
                        );
                    }
                });
            },
        );
        if scan {
            self.rescan_media();
        }
        let filter_w = (bottom.width() * 0.26).clamp(140.0, 320.0);
        let filter = egui::Rect::from_center_size(bottom.center(), egui::vec2(filter_w, 24.0));
        filter_field(ui, filter, &mut self.drawer_query, "drawer_filter", false);

        // --- content ---
        let body = egui::Rect::from_min_max(
            egui::pos2(content.left(), header.bottom()),
            egui::pos2(content.right(), bottom.top()),
        )
        .shrink(10.0);
        let mut body_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(body)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        // A short drawer must not paint cards over the header or the Filter bar.
        body_ui.set_clip_rect(body.expand(2.0).intersect(ui.clip_rect()));
        self.show_drawer_content(&mut body_ui);
    }

    fn show_drawer_content(&mut self, ui: &mut egui::Ui) {
        let query = self.drawer_query.to_lowercase();
        let matches = |name: &str| query.is_empty() || name.to_lowercase().contains(&query);
        match self.drawer_tab {
            DrawerTab::Shows => {
                let mut card_clicked: Option<usize> = None;
                egui::ScrollArea::vertical()
                    .id_salt("drawer_show_cards")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                        ui.horizontal_wrapped(|ui| {
                            for (i, listing) in self.listings.iter().enumerate() {
                                if let Some(sel) = &self.drawer_category {
                                    if listing.category.as_deref().unwrap_or("Unlabeled") != sel {
                                        continue;
                                    }
                                }
                                if !matches(&listing.name) {
                                    continue;
                                }
                                let strip = listing.category.as_deref().map(category_color);
                                let card =
                                    drawer_card(ui, self.selected == Some(i), &listing.name, strip);
                                card.dnd_set_drag_payload(plan_panel::ShowDrag(i));
                                if card.clicked() {
                                    card_clicked = Some(i);
                                }
                            }
                        });
                    });
                if let Some(i) = card_clicked {
                    if self.flush_editor_or_set_aside(false) {
                        self.edit_mode = false;
                        self.select(i);
                    }
                }
            }
            DrawerTab::Media => {
                egui::ScrollArea::vertical()
                    .id_salt("drawer_media_cards")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if self.media_entries.is_empty() {
                            ui.vertical_centered(|ui| {
                                ui.add_space(6.0);
                                let (tile, resp) = ui.allocate_exact_size(
                                    egui::vec2(96.0, 96.0),
                                    egui::Sense::click(),
                                );
                                ui.painter().rect_filled(
                                    tile,
                                    10.0,
                                    if resp.hovered() {
                                        egui::Color32::from_gray(0x42)
                                    } else {
                                        egui::Color32::from_gray(0x37)
                                    },
                                );
                                egui::Image::new(egui::include_image!(
                                    "../assets/icons/fs_download.svg"
                                ))
                                .tint(egui::Color32::WHITE)
                                .paint_at(
                                    ui,
                                    egui::Rect::from_center_size(
                                        tile.center(),
                                        egui::vec2(44.0, 44.0),
                                    ),
                                );
                                ui.label(egui::RichText::new("Import Media").size(13.5));
                                if resp
                                    .on_hover_text("Scan the media folder set below")
                                    .clicked()
                                {
                                    self.rescan_media();
                                }
                            });
                        }
                        ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                        ui.horizontal_wrapped(|ui| {
                            for entry in self.media_entries.iter().filter(|e| matches(&e.name)) {
                                let strip = match entry.kind {
                                    canticle_store::MediaKind::Image => {
                                        egui::Color32::from_rgb(0x3a, 0x9b, 0x6e)
                                    }
                                    canticle_store::MediaKind::Video => {
                                        egui::Color32::from_rgb(0x3a, 0x6e, 0x9b)
                                    }
                                    canticle_store::MediaKind::Audio => {
                                        egui::Color32::from_rgb(0x9b, 0x6e, 0x3a)
                                    }
                                };
                                let _ = drawer_card(ui, false, &entry.name, Some(strip));
                            }
                        });
                    });
            }
            DrawerTab::Templates => {
                let themes = self.theme_list();
                let current = self.current_show_theme();
                let format = self.output_target_format;
                let mut apply = None;
                let mut edit = None;
                egui::ScrollArea::vertical().id_salt("drawer_theme_cards").auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(10.0, 10.0);
                    ui.horizontal_wrapped(|ui| {
                        for (n, (id, t)) in themes.iter().enumerate().filter(|(_, (_, t))| matches(&t.name)) {
                            let (rect, resp) = ui.allocate_exact_size(egui::vec2(160.0, 108.0), egui::Sense::click());
                            let thumb = egui::Rect::from_min_size(rect.min, egui::vec2(160.0, 90.0));
                            themes::paint_theme_preview(ui, thumb, &t.items, format, 8000 + n); // LAYOUT
                            let stroke = if current.as_deref() == Some(id.as_str()) { egui::Stroke::new(2.0, theme::ACCENT) } else if resp.hovered() { egui::Stroke::new(1.5, egui::Color32::from_gray(0xa0)) } else { egui::Stroke::new(1.0, theme::PRIMARY_LIGHTER) };
                            ui.painter().rect_stroke(thumb, 3.0, stroke, egui::StrokeKind::Outside);
                            ui.painter().text(egui::pos2(rect.center().x, thumb.bottom() + 9.0), egui::Align2::CENTER_CENTER, &t.name, egui::FontId::proportional(12.0), theme::TEXT_PRIMARY);
                            if resp.double_clicked() { edit = Some(id.clone()); } else if resp.clicked() { apply = Some(id.clone()); }
                            resp.on_hover_text("Click to apply to the selected presentation · double-click to edit");
                        }
                    });
                });
                if !self.shows(Panel::ShowLookEditing) {
                    // Presenter never applies or edits themes (the tab is hidden too).
                } else if let Some(id) = edit {
                    self.open_theme_editor(&id);
                } else if let Some(id) = apply {
                    self.apply_theme_to_selected(&id);
                }
            }
            DrawerTab::Overlays => {
                egui::ScrollArea::vertical()
                    .id_salt("drawer_overlay_cards")
                    .show(ui, |ui| {
                        let Some(overlays) = &self.overlays else {
                            ui.weak("No overlays yet.");
                            return;
                        };
                        ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                        ui.horizontal_wrapped(|ui| {
                            for (_id, overlay) in overlays.iter().filter(|(_, o)| matches(&o.name))
                            {
                                let _ = drawer_card(ui, false, &overlay.name, Some(theme::ACCENT));
                            }
                        });
                    });
            }
            DrawerTab::Scripture => self.show_scripture_tab(ui),
            DrawerTab::Smart => self.show_smart_live(ui),
            DrawerTab::Calendar => self.show_calendar_tab(ui),
            DrawerTab::Functions => self.show_functions_tab(ui),
            DrawerTab::Timers => self.show_timers_tab(ui),
            DrawerTab::Visuals => self.show_visuals_tab(ui),
            DrawerTab::Resolume => self.show_resolume_tab(ui),
        }
    }

    /// Task #21: shows the real Remote server's LAN address and live state, confirming
    /// an actual phone browser pointed at this URL would see/control whatever show is
    /// The real "Preview"/output-assignment panel, moved to the right side to match
    /// FreeShow's actual layout (`MainLayout.svelte`'s `<Preview />` in the right
    /// `Resizeable`) - same task #12 functionality as before, just relocated.
    fn current_slide_count(&self) -> Option<usize> {
        let index = self.selected?;
        let paths = self.paths.as_ref().ok()?;
        let listing = self.listings.get(index)?;
        let (_, show) = canticle_store::load_show(&paths.shows_dir(), &listing.name).ok()?;
        let cursor = self.current_cursor.as_ref()?;
        Some(cursor.len(&show))
    }

    /// UI redesign (ProPresenter visual-fidelity pass): a transport bar above the Outputs
    /// list, matching the real app's prev/next + position scrubber under its live
    /// preview. `move_slide`/`goto_slide` were previously only reachable from the Remote
    /// server or a Functions-tab keyboard binding - this is the first place either is
    /// exposed as a direct, always-visible control window button.
    /// Slide transport in the right panel: where we are, a thin progress bar, and
    /// previous / next buttons (ProPresenter's transport layout).
    fn show_transport_bar(&mut self, ui: &mut egui::Ui) {
        let name = self
            .selected
            .and_then(|i| self.listings.get(i))
            .map(|l| l.name.clone());
        let (current, total) = match &self.current_cursor {
            Some(cursor) => (
                cursor.index,
                self.current_slide_count()
                    .unwrap_or(cursor.index + 1)
                    .max(1),
            ),
            None => (0, 0),
        };
        ui.horizontal(|ui| {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(name.as_deref().unwrap_or("No presentation"))
                        .size(12.0)
                        .color(theme::TEXT_SECONDARY),
                )
                .truncate(),
            );
            if total > 0 {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(format!("{} / {total}", current + 1))
                            .size(12.0)
                            .color(theme::TEXT_SECONDARY),
                    );
                });
            }
        });
        ui.add_space(4.0);
        let (bar, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 7.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(bar, 3.5, egui::Color32::from_gray(0x3f));
        if total > 0 {
            let f = (current as f32 + 1.0) / total as f32;
            ui.painter().rect_filled(
                egui::Rect::from_min_size(bar.min, egui::vec2(bar.width() * f, bar.height())),
                3.5,
                egui::Color32::from_gray(0x8a),
            );
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.add_space(((ui.available_width() - 2.0 * 40.0 - 12.0) / 2.0).max(0.0));
            ui.spacing_mut().item_spacing.x = 12.0;
            let icon = |ui: &mut egui::Ui, img: egui::ImageSource<'_>, tip: &str, enabled: bool| {
                let (r, resp) = ui.allocate_exact_size(
                    egui::vec2(40.0, 30.0),
                    if enabled {
                        egui::Sense::click()
                    } else {
                        egui::Sense::hover()
                    },
                );
                let tint = if !enabled {
                    egui::Color32::from_gray(0x55)
                } else if resp.hovered() {
                    egui::Color32::WHITE
                } else {
                    egui::Color32::from_gray(0xa8)
                };
                egui::Image::new(img).tint(tint).paint_at(
                    ui,
                    egui::Rect::from_center_size(r.center(), egui::vec2(24.0, 24.0)),
                );
                resp.on_hover_text(tip).clicked()
            };
            if icon(
                ui,
                egui::include_image!("../assets/icons/fs_skip_prev.svg"),
                "Previous slide (←)",
                self.transport_enabled(-1, total > 0 && current > 0),
            ) {
                self.apply_live_command(live_commands::LiveCommand::Previous);
            }
            if icon(
                ui,
                egui::include_image!("../assets/icons/fs_skip_next.svg"),
                "Next slide (→)",
                self.transport_enabled(1, total > 0 && current + 1 < total),
            ) {
                self.apply_live_command(live_commands::LiveCommand::Next);
            }
        });
    }

    /// Open a new output (audience) window for the first screen without one, and preview it.
    fn add_output_window(&mut self) {
        if !self.allow_output(practice::OutputPath::AudienceWindow) {
            return;
        }
        let id = egui::ViewportId::from_hash_of(("freeshow_output", self.next_output_id));
        self.next_output_id += 1;
        self.outputs.push(OutputWindow::blank(id));
        self.preview_output = Some(id);
        self.bind_output_screens();
    }

    /// Audience on/off from the menu, Cmd+3 or MIDI: open an output showing the current
    /// show, or close all, at once.
    fn toggle_audience(&mut self) {
        self.audience_arm.disarm();
        if self.outputs.is_empty() {
            if self.refuse_output(practice::OutputPath::AudienceWindow) {
                return;
            }
            self.open_all_screens();
        } else {
            self.turn_off_audience();
        }
    }

    fn turn_off_audience(&mut self) {
        self.drop_pending_scripture();
        self.outputs.clear();
        self.audience_turned_off = true;
        // The pattern is a setup overlay on open windows. Ending it here keeps a later
        // Audience-on from putting the pattern back in front of the room.
        self.screen_test.hide();
    }

    /// A click on the toolbar's Audience light: turns the screens on at once; turning
    /// them off takes a second click within a few seconds (not a double-click).
    fn audience_light_press(&mut self, now: std::time::Instant) {
        let on = !self.outputs.is_empty();
        match self.audience_arm.press(on, now) {
            show_keys::AudiencePress::TurnOn => self.open_all_screens(),
            show_keys::AudiencePress::Arm | show_keys::AudiencePress::Ignore => {}
            show_keys::AudiencePress::TurnOff => self.turn_off_audience(),
        }
    }

    fn show_remote_panel(&mut self, ui: &mut egui::Ui) {
        if let Some(err) = &self.remote_error {
            ui.colored_label(
                theme::SYS_RED,
                format!("Remote server failed to start: {err}"),
            );
        }
        let Some(server) = &self.remote_server else {
            if self.remote_disabled_by_flag {
                ui.weak("Phone/tablet remote control is off for this session (--no-remote).");
            } else {
                ui.weak("Phone/tablet remote control is off.");
                if ui.button("Remote Control Settings…").clicked() {
                    self.show_remote = false;
                    self.open_settings(settings_window::SettingsTab::Remote);
                }
            }
            return;
        };

        let port = self.remote_listen_port();
        ui.label(format!("Remote is on (port {port}). Open one of these on a phone or tablet on the same network:"));
        for url in remote_urls(port) {
            ui.monospace(url);
        }
        ui.label(format!("PIN: {}", self.remote_control.pin));

        ui.separator();
        let state = server.hub.current_state();
        ui.label(format!(
            "Remotes see slide {} of {} - \"{}\"",
            state.slide_index + 1,
            state.slide_count.max(1),
            state.slide_text.lines().next().unwrap_or("")
        ));
        ui.weak("Next and Previous on a paired remote move the live slide.");
    }

    /// Planning Center panel: log in with a Planning Center account (bundled OAuth Client
    /// ID + PKCE) → pick Service Type → pick Plan → import.
    fn show_pco_panel(&mut self, ui: &mut egui::Ui) {
        if self.pco_status == PcoStatus::LoggedOut {
            ui.label("Import a plan into Collections with its headers, items, lengths, notes, arrangements and keys. Songs link to items with the same title. You can link the remaining placeholders later.");
            ui.add_space(8.0);
            let can_login = !self.pco_client_id.trim().is_empty();
            if ui
                .add_enabled(
                    can_login,
                    egui::Button::image_and_text(
                        egui::Image::new(egui::include_image!("../assets/icons/fs_calendar.svg"))
                            .fit_to_exact_size(egui::vec2(14.0, 14.0))
                            .tint(theme::TEXT_PRIMARY),
                        egui::RichText::new("Log in with Planning Center").strong(),
                    )
                    .min_size(egui::vec2(240.0, 30.0)),
                )
                .clicked()
            {
                self.start_pco_login();
            }
            ui.weak("Sign in with your Planning Center username and password in the browser; Canticle never sees the password. You stay signed in on this computer until you log out.");
            if let Some(msg) = &self.pco_message {
                ui.colored_label(theme::SYS_RED, msg);
            }
            ui.add_space(8.0);
            egui::CollapsingHeader::new("Advanced")
                .id_salt("pco_advanced")
                .show(ui, |ui| {
                    ui.label(egui::RichText::new("Personal Access Token").strong());
                    ui.horizontal(|ui| {
                        ui.label("Create one at");
                        ui.hyperlink("https://api.planningcenteronline.com/oauth/applications");
                        ui.label("→ Personal Access Tokens");
                    });
                    ui.horizontal(|ui| {
                        ui.label("Application ID:");
                        ui.text_edit_singleline(&mut self.pco_pat_id);
                    });
                    ui.horizontal(|ui| {
                        ui.label("Secret:");
                        ui.add(egui::TextEdit::singleline(&mut self.pco_pat_secret).password(true));
                    });
                    let can_pat = !self.pco_pat_id.trim().is_empty()
                        && !self.pco_pat_secret.trim().is_empty();
                    if ui
                        .add_enabled(can_pat, egui::Button::new("Connect with token"))
                        .clicked()
                    {
                        let login = pco_login::SavedLogin::personal_access_token(
                            self.pco_pat_id.trim(),
                            self.pco_pat_secret.trim(),
                        );
                        self.pco_pat_secret.clear();
                        self.invalidate_pco_requests();
                        self.pco_renewing = false;
                        self.set_pco_login(login);
                        self.fetch_pco_service_types();
                    }
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new("Custom OAuth app").strong());
                    ui.label(format!(
                        "Redirect URI: http://127.0.0.1:{}/callback",
                        self.pco_redirect_port
                    ));
                    ui.horizontal(|ui| {
                        ui.label("Client ID:");
                        ui.text_edit_singleline(&mut self.pco_client_id);
                        if self.pco_client_id != pco_login::PROWORSHIP_PCO_CLIENT_ID
                            && ui.small_button("Reset").clicked()
                        {
                            self.pco_client_id = pco_login::PROWORSHIP_PCO_CLIENT_ID.to_string();
                            self.pco_client_secret.clear();
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Client Secret:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.pco_client_secret)
                                .password(true)
                                .hint_text("optional (PKCE)"),
                        );
                    });
                });
            return;
        }

        if self.pco_status == PcoStatus::WaitingForLogin {
            ui.label("Waiting for you to finish logging in and approving access in your browser…");
            if let Some(msg) = &self.pco_message {
                ui.colored_label(theme::SYS_RED, msg);
            }
        }

        // LoggedIn path is drawn by Settings › Planning Center (`pco_settings_page`).
    }

    /// Opens the user's system browser to the real PCO authorize URL and starts the
    /// local redirect listener on `self._remote_runtime` - the exact ProPresenter-style
    /// flow: click "Log in", approve in your browser, come back to the app already
    /// logged in.
    fn pco_oauth_config(&self) -> canticle_cloud::pco::OAuthConfig {
        canticle_cloud::pco::OAuthConfig {
            client_id: self.pco_client_id.trim().to_string(),
            client_secret: self.pco_client_secret.trim().to_string(),
            redirect_uri: format!("http://127.0.0.1:{}/callback", self.pco_redirect_port),
        }
    }

    /// Use `login` from now on and keep it for the next launch when the native
    /// credential store is available.
    fn clear_pco_login_warnings(&mut self) {
        let is_restore_warning = |text: &str| {
            text.starts_with("Couldn't read the saved Planning Center sign-in:")
                || text.starts_with("Login failed:")
        };
        if self.pco_message.as_deref().is_some_and(is_restore_warning) {
            self.pco_message = None;
        }
        if self
            .library_message
            .as_ref()
            .is_some_and(|notice| is_restore_warning(&notice.text))
        {
            self.library_message = None;
        }
    }

    fn clear_pco_established_warnings(&mut self) {
        self.clear_pco_login_warnings();
        if self.library_message.as_ref().is_some_and(|notice| {
            notice.text == pco_login::session_only_notice()
                || notice.text.starts_with("Signed out.")
                || notice.text.starts_with("Signed out,")
        }) {
            self.library_message = None;
        }
    }

    fn invalidate_pco_requests(&mut self) {
        self.pco_auth_generation = self.pco_auth_generation.wrapping_add(1);
        self.pco_sidebar.loading.clear();
        self.pco_updates
            .retain(|_, status| *status != PcoPlanStatus::Checking);
    }

    fn set_pco_login(&mut self, login: pco_login::SavedLogin) {
        self.clear_pco_login_warnings();
        // A renewal of a session-only sign-in retries the store. Tell the operator
        // if it becomes persistent so the storage behavior is never silent.
        let previous_persistence = self.pco_persistence;
        let mut message = None;
        let persistence = match self.pco_store.save(&login) {
            Ok(persistence @ pco_login::Persistence::Saved) => {
                self.clear_pco_established_warnings();
                if previous_persistence == Some(pco_login::Persistence::SessionOnly) {
                    message = Some(format!(
                        "Your Planning Center sign-in is now saved in {}.",
                        secret_store::CREDENTIAL_STORE_NAME
                    ));
                }
                persistence
            }
            Ok(persistence @ pco_login::Persistence::SessionOnly) => {
                let notice = pco_login::session_only_notice();
                self.library_message = Some(LibraryNotice::warn(notice.clone()));
                message = Some(notice);
                persistence
            }
            Err(e) => {
                if previous_persistence == Some(pco_login::Persistence::SessionOnly) {
                    let notice = pco_login::session_only_notice();
                    self.library_message = Some(LibraryNotice::warn(notice.clone()));
                    message = Some(format!(
                        "{notice} The latest sign-in could not be saved for next time: {e}"
                    ));
                } else {
                    self.library_message = Some(LibraryNotice::warn(format!(
                        "Signed in, but the sign-in could not be saved for next time: {e}"
                    )));
                }
                previous_persistence.unwrap_or(pco_login::Persistence::SessionOnly)
            }
        };
        self.pco_token = Some(login.access_token.clone());
        self.pco_login = Some(login);
        self.pco_persistence = Some(persistence);
        self.pco_status = PcoStatus::LoggedIn;
        self.pco_message = message;
    }

    /// Forget the sign-in here and in the platform credential store.
    fn log_out_pco(&mut self, message: Option<String>) {
        self.invalidate_pco_requests();
        self.clear_pco_established_warnings();
        match self.pco_store.clear() {
            Ok(pco_login::Persistence::Saved) => {}
            Ok(pco_login::Persistence::SessionOnly) => {
                self.library_message = Some(LibraryNotice::warn(format!(
                    "Signed out. {} was unavailable, so a sign-in saved there may return next launch. {}",
                    secret_store::CREDENTIAL_STORE_NAME,
                    secret_store::CREDENTIAL_STORE_NEEDED
                )));
            }
            Err(e) => {
                self.library_message = Some(LibraryNotice::warn(format!(
                    "Signed out, but the saved sign-in could not be removed: {e}"
                )));
            }
        }
        self.pco_login = None;
        self.pco_token = None;
        self.pco_persistence = None;
        self.pco_renewing = false;
        self.pco_status = PcoStatus::LoggedOut;
        self.pco_service_types.clear();
        self.pco_selected_service_type = None;
        self.pco_plans.clear();
        self.pco_selected_plan = None;
        self.pco_message = message;
    }

    /// Start renewing the access token with the saved refresh token. Returns false when
    /// there is nothing to renew with (Personal Access Token, or no refresh token).
    fn renew_pco_login(&mut self) -> bool {
        if self.pco_renewing {
            return true;
        }
        let Some(refresh) = self
            .pco_login
            .as_ref()
            .and_then(|l| l.refresh_token.clone())
        else {
            return false;
        };
        let (Some(runtime), Some(tx)) = (&self._remote_runtime, self.pco_event_tx.clone()) else {
            return false;
        };
        let config = self.pco_oauth_config();
        let generation = self.pco_auth_generation;
        self.pco_renewing = true;
        runtime.spawn(async move {
            let result = canticle_cloud::pco::refresh_access_token(&config, &refresh)
                .await
                .map(|token| {
                    pco_login::SavedLogin::from_token(token, Some(refresh), pco_login::now_secs())
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(PcoEvent::Renewed(generation, result));
        });
        true
    }

    /// Sign back in with the login saved by an earlier launch, renewing it first if it expired.
    fn restore_pco_login(&mut self) {
        let (Some(runtime), Some(tx)) = (&self._remote_runtime, self.pco_event_tx.clone()) else {
            return;
        };
        let store = self.pco_store;
        let generation = self.pco_auth_generation;
        runtime.spawn(async move {
            let result = tokio::task::spawn_blocking(move || store.load())
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result);
            let _ = tx.send(PcoEvent::Restored(generation, result));
        });
    }

    fn start_pco_login(&mut self) {
        self.invalidate_pco_requests();
        let Some(runtime) = &self._remote_runtime else {
            self.pco_message = Some("background runtime not available".to_string());
            return;
        };
        let Some(tx) = self.pco_event_tx.clone() else {
            return;
        };

        let config = self.pco_oauth_config();
        let port = self.pco_redirect_port;
        self.pco_renewing = false;
        let generation = self.pco_auth_generation;
        let state_token = uid();
        let pkce = canticle_cloud::pco::Pkce::new();
        let url = canticle_cloud::pco::authorize_url(&config, &state_token, &pkce);

        if open_command().arg(&url).spawn().is_err() {
            self.pco_message = Some(format!(
                "couldn't open a browser automatically - open this URL yourself: {url}"
            ));
        }

        self.pco_status = PcoStatus::WaitingForLogin;
        self.pco_message = None;

        runtime.spawn(async move {
            let result = async {
                let callback = canticle_cloud::oauth_callback::wait_for_callback(
                    port,
                    std::time::Duration::from_secs(180),
                )
                .await
                .map_err(|e| e.to_string())?;
                // Reject a callback that this login did not start (CSRF protection).
                if callback.state != state_token {
                    return Err(
                        "Login response did not match this login attempt; please try again."
                            .to_string(),
                    );
                }
                let token = canticle_cloud::pco::exchange_code(&config, &callback.code, &pkce)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(pco_login::SavedLogin::from_token(
                    token,
                    None,
                    pco_login::now_secs(),
                ))
            }
            .await;
            let _ = tx.send(PcoEvent::LoggedIn(generation, result));
        });
    }

    fn fetch_pco_plans(&mut self, service_type_id: &str) {
        let (Some(runtime), Some(tx), Some(token)) = (
            &self._remote_runtime,
            self.pco_event_tx.clone(),
            self.pco_token.clone(),
        ) else {
            return;
        };
        let generation = self.pco_auth_generation;
        let service_type_id = service_type_id.to_string();
        self.pco_sidebar.loading.insert(service_type_id.clone());
        runtime.spawn(async move {
            let result = canticle_cloud::pco::list_plans(&token, &service_type_id)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(PcoEvent::Plans(generation, service_type_id, result));
        });
    }

    /// Download a plan's items and write it into `projects.json` as `pco-plan-{id}`,
    /// keeping links/colors/arrangements made by hand in a previous import. Also used by
    /// "Update" when a plan changed in Planning Center.
    fn import_pco_plan(&mut self, plan: canticle_cloud::pco::Plan, service_type_id: String) {
        if self.refuse_library_change("import a Planning Center plan") {
            return;
        }
        let (Some(runtime), Some(tx), Some(token)) = (
            &self._remote_runtime,
            self.pco_event_tx.clone(),
            self.pco_token.clone(),
        ) else {
            self.library_message = Some(LibraryNotice::warn(
                "Log in to Planning Center first (Planning Center tab).",
            ));
            return;
        };
        let Ok(paths) = &self.paths else { return };
        let data_paths = paths.clone();
        let generation = self.pco_auth_generation;
        let pco_settings = self.pco_sidebar.settings.clone();
        // Songs link to library shows with the same (punctuation/case-insensitive) title.
        let mut library: Vec<(String, String, String)> = self
            .listings
            .iter()
            .map(|l| {
                (
                    canticle_cloud::pco::song_match_key(&l.name),
                    l.id.clone(),
                    l.name.clone(),
                )
            })
            .collect();
        let project_id = format!("pco-plan-{}", plan.id);
        // Updating a plan that is already in the library: back the library up first.
        let updating = self
            .projects
            .as_ref()
            .is_some_and(|p| p.projects.contains_key(&project_id));
        self.pco_updates
            .insert(project_id.clone(), PcoPlanStatus::Checking);

        runtime.spawn(async move {
            let result = async {
                if updating {
                    let paths = data_paths.clone();
                    tokio::task::spawn_blocking(move || {
                        backups::backup_before(
                            &paths,
                            canticle_store::backup::BackupReason::BeforePlanningCenterUpdate,
                            "Planning Center update",
                        )
                    })
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?;
                }
                let items =
                    canticle_cloud::pco::list_plan_items(&token, &service_type_id, &plan.id)
                        .await
                        .map_err(|e| e.to_string())?;
                // Songs missing from the library are built automatically: from the
                // arrangement's lyrics or chord chart, else from lyrics downloaded the
                // way FreeShow does (Genius, Ultimate Guitar, Letras, Hymnary). Two lines
                // per slide. A song that fails is left unlinked; the import goes on.
                use canticle_cloud::pco_songs::song_to_show_split;
                let lines_per_slide = pco_settings.lines_per_slide;
                let mut built = 0usize;
                let mut downloaded: Vec<&'static str> = Vec::new();
                for item in items.iter().filter(|i| i.item_type == "song") {
                    let title = item.title.clone().unwrap_or_default();
                    let key = canticle_cloud::pco::song_match_key(&title);
                    if key.is_empty() || library.iter().any(|(k, _, _)| *k == key) {
                        continue;
                    }
                    let source = canticle_cloud::pco_songs::fetch_song_source(
                        &token,
                        &service_type_id,
                        &plan.id,
                        item,
                    )
                    .await
                    .ok()
                    .flatten();
                    let mut show = source
                        .as_ref()
                        .and_then(|s| song_to_show_split(s, "Planning Center", lines_per_slide));
                    if show.is_none() && pco_settings.download_lyrics {
                        let song_title = source
                            .as_ref()
                            .map(|s| s.title.clone())
                            .filter(|t| !t.trim().is_empty())
                            .unwrap_or_else(|| title.clone());
                        let author = source.as_ref().and_then(|s| s.author.clone());
                        if let Some((found, lyrics)) = canticle_cloud::lyric_search::find_lyrics(
                            &song_title,
                            author.as_deref(),
                        )
                        .await
                        {
                            // The site's own section order; Planning Center's sequence
                            // labels may not match its headings.
                            let web = canticle_cloud::pco_songs::SongSource {
                                title: song_title,
                                lyrics: Some(lyrics),
                                chord_chart: None,
                                sequence: Vec::new(),
                                ..source.clone().unwrap_or_default()
                            };
                            show = song_to_show_split(&web, "Planning Center", lines_per_slide);
                            if let Some(show) = show.as_mut() {
                                show.extra.insert(
                                    "lyricsSource".into(),
                                    serde_json::Value::String(found.source.into()),
                                );
                                downloaded.push(found.source);
                            }
                        }
                    }
                    let Some(mut show) = show else { continue };
                    show.name = show
                        .name
                        .replace(['/', '\\'], "-")
                        .chars()
                        .filter(|c| !c.is_control())
                        .collect();
                    let id = uid();
                    show.id = Some(id.clone());
                    canticle_model::lyric_style::apply_default_lyric_style(&mut show);
                    if let Ok(name) = canticle_store::register_new_show(
                        &data_paths,
                        &id,
                        &show,
                        Some("Planning Center"),
                    ) {
                        library.push((key, id, name));
                        built += 1;
                    }
                }
                let find_show = |title: &str| {
                    let key = canticle_cloud::pco::song_match_key(title);
                    library
                        .iter()
                        .find(|(k, _, _)| !k.is_empty() && *k == key)
                        .map(|(_, id, name)| (id.clone(), name.clone()))
                };
                let mut project =
                    canticle_cloud::pco::plan_to_project(&plan, &items, "/", &find_show);
                // What "Check for updates" needs to fetch this plan again later.
                project.extra.insert(
                    "pcoServiceTypeId".into(),
                    serde_json::Value::String(service_type_id.clone()),
                );
                project.extra.insert(
                    "pcoPlan".into(),
                    serde_json::to_value(&plan).map_err(|e| e.to_string())?,
                );

                let project_name = project.name.clone();

                let mut songs = match built {
                    0 => String::new(),
                    1 => " Built 1 new song.".into(),
                    n => format!(" Built {n} new songs."),
                };
                if !downloaded.is_empty() {
                    let mut sites = downloaded.clone();
                    sites.sort();
                    sites.dedup();
                    songs.push_str(&format!(
                        " {} used lyrics downloaded from {}, so check them before the service.",
                        downloaded.len(),
                        sites.join(", ")
                    ));
                }
                Ok(Box::new(ImportedPlan {
                    id: project_id,
                    project,
                    message: format!("Imported \"{project_name}\".{songs}"),
                }))
            }
            .await;
            let _ = tx.send(PcoEvent::Imported(generation, result));
        });
    }

    /// ProPresenter's "Update Available": fetch a Planning Center plan's items again and
    /// compare them with the fingerprint stored at import.
    pub(crate) fn check_pco_update(&mut self, project_id: &str) {
        let Some(project) = self
            .projects
            .as_ref()
            .and_then(|p| p.projects.get(project_id))
        else {
            return;
        };
        let stored = project
            .extra
            .get(canticle_cloud::pco::FINGERPRINT_KEY)
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let service_type = project
            .extra
            .get("pcoServiceTypeId")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let plan_id = project
            .extra
            .get("pcoPlan")
            .and_then(|v| v.get("id"))
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let (Some(stored), Some(service_type), Some(plan_id)) = (stored, service_type, plan_id)
        else {
            self.pco_updates
                .insert(project_id.to_string(), PcoPlanStatus::Unknown);
            return;
        };
        let (Some(runtime), Some(tx), Some(token)) = (
            &self._remote_runtime,
            self.pco_event_tx.clone(),
            self.pco_token.clone(),
        ) else {
            self.pco_updates
                .insert(project_id.to_string(), PcoPlanStatus::LoggedOut);
            return;
        };
        self.pco_updates
            .insert(project_id.to_string(), PcoPlanStatus::Checking);
        let project_id = project_id.to_string();
        let generation = self.pco_auth_generation;
        runtime.spawn(async move {
            let result = canticle_cloud::pco::list_plan_items(&token, &service_type, &plan_id)
                .await
                .map(|items| canticle_cloud::pco::plan_fingerprint(&items) != stored)
                .map_err(|e| e.to_string());
            let _ = tx.send(PcoEvent::UpdateChecked(generation, project_id, result));
        });
    }

    /// Re-import a Planning Center plan from what was stored at its first import.
    pub(crate) fn update_pco_plan(&mut self, project_id: &str) {
        if self.refuse_library_change("update a Planning Center plan") {
            return;
        }
        let Some(project) = self
            .projects
            .as_ref()
            .and_then(|p| p.projects.get(project_id))
        else {
            return;
        };
        let plan = project
            .extra
            .get("pcoPlan")
            .cloned()
            .and_then(|v| serde_json::from_value::<canticle_cloud::pco::Plan>(v).ok());
        let service_type = project
            .extra
            .get("pcoServiceTypeId")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        match (plan, service_type) {
            (Some(plan), Some(service_type)) => self.import_pco_plan(plan, service_type),
            _ => self.library_message = Some(LibraryNotice::warn("This plan was imported before update checks existed; import it again from the Planning Center tab.")),
        }
    }

    fn save_imported_plan(&mut self, imported: ImportedPlan) -> anyhow::Result<()> {
        let ImportedPlan {
            id,
            project,
            message,
        } = imported;
        let paths = self
            .paths
            .as_ref()
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        let (projects, previous) = library_actions::save_pco_plan(paths, &id, project)?;
        if self.selected_plan.as_deref() != Some(&id) {
            self.selected_plan_entry = None;
        }
        if let Some(previous) = previous {
            self.plan_undo.push(plan_undo::PlanEdit {
                label: "Update Planning Center plan",
                target: plan_undo::Target::Plan(id.clone()),
                before: Some(previous),
                after: projects.projects.get(&id).cloned(),
                before_selection: self.selected_plan_entry,
                after_selection: self.selected_plan_entry,
            });
        }
        self.projects = Some(projects);
        self.sync_plan_live_index();
        self.sync_planner_state();
        self.pco_updates.insert(id.clone(), PcoPlanStatus::UpToDate);
        self.selected_plan = Some(id);
        self.library_tab = LibraryTab::Plans;
        self.plan_panel.editor.for_entry = None;
        self.pco_message = Some(message.clone());
        self.library_message = Some(LibraryNotice::ok(message));
        let _ = self.refresh_listings();
        Ok(())
    }

    fn poll_pco_events(&mut self) {
        if self
            .pco_login
            .as_ref()
            .is_some_and(|l| l.needs_renewal(pco_login::now_secs()))
        {
            self.renew_pco_login();
        }
        let Some(rx) = &mut self.pco_event_rx else {
            return;
        };
        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }

        for event in events {
            match event {
                PcoEvent::Restored(generation, Ok(Some(login)))
                    if generation == self.pco_auth_generation
                        && self.pco_login.is_none()
                        && self.pco_status == PcoStatus::LoggedOut =>
                {
                    let stale = login.needs_renewal(pco_login::now_secs());
                    self.pco_token = Some(login.access_token.clone());
                    self.pco_login = Some(login);
                    self.pco_persistence = Some(pco_login::Persistence::Saved);
                    self.pco_status = PcoStatus::LoggedIn;
                    self.clear_pco_established_warnings();
                    if !(stale && self.renew_pco_login()) {
                        self.fetch_pco_service_types();
                    }
                }
                PcoEvent::Restored(generation, Ok(None))
                    if generation == self.pco_auth_generation =>
                {
                    // A restore retry after a failed login found no saved login;
                    // keep the login failure visible.
                }
                PcoEvent::Restored(generation, Err(e))
                    if generation == self.pco_auth_generation =>
                {
                    // Not the same as "never signed in": say why the sign-in didn't come back.
                    let message = format!(
                        "Couldn't read the saved Planning Center sign-in: {e} Log in again to use Planning Center this session."
                    );
                    self.library_message = Some(LibraryNotice::warn(message.clone()));
                    self.pco_message = Some(message);
                }
                PcoEvent::Restored(_, _) => {
                    // A restore from before logout or a new login is stale.
                }
                PcoEvent::LoggedIn(generation, Ok(login))
                    if generation == self.pco_auth_generation =>
                {
                    self.set_pco_login(login);
                    self.fetch_pco_service_types();
                }
                PcoEvent::Renewed(generation, Ok(login))
                    if generation == self.pco_auth_generation =>
                {
                    self.pco_renewing = false;
                    self.set_pco_login(login);
                    if self.pco_service_types.is_empty() {
                        self.fetch_pco_service_types();
                    }
                }
                PcoEvent::Renewed(generation, Err(e)) if generation == self.pco_auth_generation => {
                    self.pco_renewing = false;
                    // Only a refused refresh token means signing in again; a network blip keeps the login.
                    if pco_login::is_auth_error(&e) || e.contains("invalid_grant") {
                        self.log_out_pco(Some(format!(
                            "Your Planning Center sign-in expired. Please log in again. ({e})"
                        )));
                    } else {
                        self.pco_message =
                            Some(format!("Could not renew the Planning Center sign-in: {e}"));
                    }
                }
                PcoEvent::LoggedIn(generation, Err(e))
                    if generation == self.pco_auth_generation =>
                {
                    self.pco_status = PcoStatus::LoggedOut;
                    self.pco_message = Some(format!("Login failed: {e}"));
                    if self.pco_login.is_none() {
                        self.restore_pco_login();
                    }
                }
                PcoEvent::LoggedIn(_, _) | PcoEvent::Renewed(_, _) => {
                    // A callback from a prior login/logout cycle must not alter
                    // the current account or recreate a deleted credential.
                }
                PcoEvent::ServiceTypes(generation, Ok(list))
                    if generation == self.pco_auth_generation =>
                {
                    self.pco_service_types = list;
                    self.fetch_all_pco_plans();
                }
                PcoEvent::ServiceTypes(generation, Err(e))
                    if generation == self.pco_auth_generation =>
                {
                    if pco_login::is_auth_error(&e) && self.renew_pco_login() {
                        // Renewed token fetches the service types again.
                    } else if pco_login::is_auth_error(&e) {
                        // A rejected token returns to the login form instead of an empty picker.
                        self.log_out_pco(Some(format!(
                            "Could not connect to Planning Center: {e}"
                        )));
                    } else {
                        self.pco_message = Some(format!("Could not reach Planning Center: {e}"));
                    }
                }
                PcoEvent::Plans(generation, id, Ok(list))
                    if generation == self.pco_auth_generation =>
                {
                    self.pco_sidebar.loading.remove(&id);
                    if self.pco_selected_service_type.as_deref() == Some(id.as_str()) {
                        self.pco_plans = list.clone();
                    }
                    self.pco_sidebar.plans.insert(id, list);
                }
                PcoEvent::Plans(generation, id, Err(e))
                    if generation == self.pco_auth_generation =>
                {
                    self.pco_sidebar.loading.remove(&id);
                    if pco_login::is_auth_error(&e) {
                        self.renew_pco_login();
                    }
                    self.pco_message = Some(format!("Failed to load plans: {e}"));
                }
                PcoEvent::Imported(generation, result)
                    if generation == self.pco_auth_generation =>
                {
                    if let Err(e) = result
                        .and_then(|plan| self.save_imported_plan(*plan).map_err(|e| e.to_string()))
                    {
                        self.pco_message = Some(format!("Import failed: {e}"));
                        self.library_message = Some(LibraryNotice::error(format!(
                            "Planning Center import failed: {e}"
                        )));
                        self.pco_updates
                            .retain(|_, s| *s != PcoPlanStatus::Checking);
                    }
                }
                PcoEvent::UpdateChecked(generation, project_id, result)
                    if generation == self.pco_auth_generation =>
                {
                    let status = match result {
                        Ok(true) => PcoPlanStatus::UpdateAvailable,
                        Ok(false) => PcoPlanStatus::UpToDate,
                        Err(_) => PcoPlanStatus::Failed,
                    };
                    self.pco_updates.insert(project_id, status);
                }
                PcoEvent::ServiceTypes(_, _)
                | PcoEvent::Plans(_, _, _)
                | PcoEvent::Imported(_, _)
                | PcoEvent::UpdateChecked(_, _, _) => {
                    // Results from a prior account or logout cycle are stale.
                }
            }
        }
    }

    fn fetch_pco_service_types(&mut self) {
        let (Some(runtime), Some(tx), Some(token)) = (
            &self._remote_runtime,
            self.pco_event_tx.clone(),
            self.pco_token.clone(),
        ) else {
            return;
        };
        let generation = self.pco_auth_generation;
        runtime.spawn(async move {
            let result = canticle_cloud::pco::list_service_types(&token)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(PcoEvent::ServiceTypes(generation, result));
        });
    }

    /// Task #17 Scripture tab: browse a real loaded `.fsb` Bible, pick a book/chapter/
    /// verse range, and "insert as show" - the task's literal core action. Writes a real
    /// `.show` file via `canticle_store::save_show`, into a scratch directory rather than
    /// the live `Shows/` folder (same "never silently mutate the user's real library"
    /// posture used by every real-data test this session), with the saved path shown so
    /// the result is concretely checkable.
    fn show_scripture_tab(&mut self, ui: &mut egui::Ui) {
        self.bible_picker_row(ui);
        self.split_verses_checkbox(ui);
        if self.youversion.selected.is_some() {
            self.show_online_scripture(ui);
            return;
        }
        let searching = self.bible.is_some() && self.show_bible_find(ui);
        let Some((_, bible)) = &self.bible else {
            ui.weak("No Bible installed. Import a Zefania, OSIS, OpenSong or Beblia XML Bible, or add a FreeShow .fsb file.");
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.weak("Or enable YouVersion online in");
                if ui.link("Settings › Bible").clicked() {
                    self.settings_tab = SettingsTab::Bible;
                    self.show_settings = true;
                }
                ui.weak(".");
            });
            return;
        };

        if !searching {
            egui::ScrollArea::vertical()
                .max_height(120.0)
                .id_salt("scripture_books")
                .show(ui, |ui| {
                    egui::Grid::new("scripture_books_grid")
                        .num_columns(6)
                        .show(ui, |ui| {
                            for (i, book) in bible.books.iter().enumerate() {
                                if ui
                                    .selectable_label(self.scripture_book == book.id, &book.name)
                                    .clicked()
                                {
                                    self.scripture_book = book.id.clone();
                                }
                                if (i + 1) % 6 == 0 {
                                    ui.end_row();
                                }
                            }
                        });
                });
        }

        ui.horizontal(|ui| {
            self.scripture_range_row(ui);
            let waiting = self.scripture_waiting();
            let mut insert = ui.add_enabled(waiting.is_none(), egui::Button::new("Insert as item"));
            if let Some(why) = &waiting {
                insert = insert.on_disabled_hover_text(why);
            }
            if insert.clicked() {
                self.scripture_message = Some(self.insert_scripture_show());
            }
        });

        if let Some(why) = self.scripture_waiting() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(why);
            });
        }

        if let Some(msg) = &self.scripture_message {
            ui.label(msg);
        }
    }

    fn insert_scripture_show(&mut self) -> String {
        if let Some(why) = self.scripture_waiting() {
            return why;
        }
        if let Err(why) = self.reread_bible() {
            return why;
        }
        let Some((_, bible)) = &self.bible else {
            return "No Bible loaded".to_string();
        };
        let chapter = self.scripture_chapter;
        let last_chapter = self.scripture_last_chapter();
        let (mut start, mut end) = (self.scripture_verse_start, self.scripture_verse_end);
        // Over chapters the verses belong to different ones, so their order is free.
        if last_chapter == chapter && start > end {
            std::mem::swap(&mut start, &mut end);
        }
        let Some(mut show) = canticle_model::build_passage_show_with(
            bible,
            &self.scripture_book,
            (chapter, start),
            (last_chapter, end),
            self.split_verses.budget(),
        ) else {
            let to = if last_chapter == chapter {
                end.to_string()
            } else {
                format!("{last_chapter}:{end}")
            };
            return format!(
                "No verses found for {} {chapter}:{start}-{to}",
                self.scripture_book
            );
        };

        show.name = cue_pad::portable_show_name(&show.name);
        let Ok(paths) = &self.paths else {
            return "No library location is available".into();
        };
        let id = uid();
        let slide_count = show.slides.len();
        show.name = cue_pad::portable_show_name(&show.name);
        match canticle_store::register_new_show(paths, &id, &show, Some("scripture")) {
            Ok(name) => {
                if let Err(error) = self.refresh_listings() {
                    return format!("Saved scripture, but library refresh failed: {error}");
                }
                if let Some(index) = self.listing_index_for_show_id(&id) {
                    self.select(index);
                }
                format!("Added {name} ({slide_count} slides) to your library.")
            }
            Err(error) => format!("Could not insert scripture: {error}"),
        }
    }

    /// Task #17 Calendar tab: groups real `Project.created` timestamps by day - exactly
    /// what the real Calendar tab's data actually is (projects scheduled on a given day),
    /// not an external calendar integration. Core action: pick a day to see its projects.
    fn show_calendar_tab(&mut self, ui: &mut egui::Ui) {
        let Some(projects_file) = &self.projects else {
            ui.weak("No plans yet.");
            return;
        };

        let mut by_day: std::collections::BTreeMap<(i64, i64, i64), Vec<&str>> =
            std::collections::BTreeMap::new();
        for project in projects_file.projects.values() {
            by_day
                .entry(ms_to_ymd(project.created))
                .or_default()
                .push(&project.name);
        }

        ui.horizontal_wrapped(|ui| {
            for day in by_day.keys() {
                let label = format!("{:04}-{:02}-{:02}", day.0, day.1, day.2);
                if ui
                    .selectable_label(self.calendar_selected_day == Some(*day), label)
                    .clicked()
                {
                    self.calendar_selected_day = Some(*day);
                }
            }
        });

        if by_day.is_empty() {
            ui.weak("No dated plans yet.");
            return;
        }

        let selected_day = self
            .calendar_selected_day
            .get_or_insert(*by_day.keys().next().unwrap());
        if let Some(names) = by_day.get(selected_day) {
            for name in names {
                ui.label(format!("• {name}"));
            }
        }
    }

    /// Task #17 Functions tab: a real (if partial) action catalog ported from the real
    /// app's `actionData.ts`. `next_slide`/`previous_slide` are wired to the real
    /// `LayoutCursor` (and propagate to any assigned output window); the `clear_*`
    /// entries are shown as real data but intentionally inert - there's no live
    /// output/overlay/audio state machine yet for them to act on.
    fn show_functions_tab(&mut self, ui: &mut egui::Ui) {
        ui.label(self.current_slide_label());
        ui.separator();
        // Only the actions that do something are listed; the clear actions live in the
        // right column's clear strip.
        for action in canticle_model::CORE_ACTIONS
            .iter()
            .filter(|a| a.id == "next_slide" || a.id == "previous_slide")
        {
            // `action.name` is a translation key; show plain words.
            let label = if action.id == "next_slide" {
                "Next slide"
            } else {
                "Previous slide"
            };
            if ui
                .add_enabled(self.selected.is_some(), egui::Button::new(label))
                .clicked()
            {
                match action.id {
                    "next_slide" => self.apply_live_command(live_commands::LiveCommand::Next),
                    "previous_slide" => {
                        self.apply_live_command(live_commands::LiveCommand::Previous)
                    }
                    _ => {}
                }
            }
        }
    }

    /// Task #17 Timers tab: lists real timer items on the selected show's current slide
    /// (via `Item::timer_id`/`canticle_model::find_timers`) and can add a new one - the
    /// tab's core action - saved back to the real show file (same direct-write posture as
    /// task #16's Settings tabs: an explicit, visible, user-triggered action).
    fn show_timers_tab(&mut self, ui: &mut egui::Ui) {
        let Some(show) = self.load_selected_show() else {
            ui.weak("Select an item to see or add its timers.");
            return;
        };
        let Some(cursor) = &self.current_cursor else {
            return;
        };
        let Some(resolved) = cursor.current(&show) else {
            return;
        };

        let timers = canticle_model::find_timers(&resolved.slide.items);
        if timers.is_empty() {
            ui.weak("No timers on this slide.");
        }
        for timer in &timers {
            ui.label(format!(
                "{} - {}s [{}]",
                timer.name, timer.seconds, timer.id
            ));
        }

        if ui.button("Add 5-minute timer to current slide").clicked() {
            self.timer_message = Some(self.add_timer_to_current_slide());
        }
        if let Some(msg) = &self.timer_message {
            ui.label(msg);
        }
    }

    fn load_selected_show(&self) -> Option<canticle_model::Show> {
        let paths = self.paths.as_ref().ok()?;
        let listing = self.listings.get(self.selected?)?;
        canticle_store::load_show(&paths.shows_dir(), &listing.name)
            .ok()
            .map(|(_, show)| show)
    }

    /// Slide id at `index` from a show already loaded for this listing, if possible.
    fn slide_id_for_source(
        &self,
        source: Option<usize>,
        cursor: &canticle_model::LayoutCursor,
        index: usize,
    ) -> Option<String> {
        let listing = self.listings.get(source?)?;
        if let Some((_, show)) = self.plan_show_cache.get(&listing.name) {
            return live_restore::slide_id_at(show, cursor, index);
        }
        if self.selected == source {
            let show = self.load_selected_show()?;
            return live_restore::slide_id_at(&show, cursor, index);
        }
        let paths = self.paths.as_ref().ok()?;
        let (_, show) = canticle_store::load_show(&paths.shows_dir(), &listing.name).ok()?;
        live_restore::slide_id_at(&show, cursor, index)
    }

    fn slide_thumbnail_snapshot(
        &self,
        show: &canticle_model::Show,
        slide: &canticle_model::ResolvedSlide<'_>,
    ) -> canticle_compositor::transition_paint::SlideSnapshot {
        let (overlay_text_items, overlay_box_items) = self
            .overlays
            .as_ref()
            .map(|overlays| resolve_overlay_items(overlays, slide.overlays))
            .unwrap_or_default();
        canticle_compositor::transition_paint::SlideSnapshot {
            text: slide_preview_text(slide.slide),
            items: slide.slide.items.clone(),
            background_path: slide
                .background
                .and_then(|id| show.media.get(id))
                .and_then(|m| m.path.clone()),
            overlay_text_items,
            overlay_box_items,
        }
    }

    fn new_slide_editor(&self, items: &[canticle_model::Item]) -> EditboxCanvas {
        let mut editor = EditboxCanvas::from_items(items);
        editor.set_apply_scope(self.editor_apply_scope);
        editor
    }

    fn add_timer_to_current_slide(&mut self) -> String {
        if !self.flush_editor() {
            return "Save the current edits before adding a timer.".into();
        }
        let Some(index) = self.selected else {
            return "No item selected".to_string();
        };
        let Ok(paths) = &self.paths else {
            return "No data directory".to_string();
        };
        let Some(listing) = self.listings.get(index) else {
            return "No item selected".to_string();
        };
        let Ok((id, mut show)) = canticle_store::load_show(&paths.shows_dir(), &listing.name)
        else {
            return "Couldn’t reload the item".to_string();
        };
        let Some(cursor) = &self.current_cursor else {
            return "No current slide".to_string();
        };
        let Some(slide_data) = cursor
            .layout(&show)
            .and_then(|l| l.slides.get(cursor.index))
        else {
            return "No current slide".to_string();
        };
        let slide_id = slide_data.id.clone();

        let Some(slide) = show.slides.get_mut(&slide_id) else {
            return "Slide not found".to_string();
        };
        slide
            .items
            .push(canticle_model::make_timer_item(&uid(), "Countdown", 300));

        match canticle_store::save_show(&paths.shows_dir(), &id, &listing.name, &show) {
            Ok(()) => {
                let editing = cursor.current(&show);
                self.editor_background = editing
                    .as_ref()
                    .and_then(|resolved| resolved.background)
                    .and_then(|id| show.media.get(id))
                    .and_then(|m| m.path.clone());
                self.editbox = editing.map(|resolved| self.new_slide_editor(&resolved.slide.items));
                "Added a 5-minute timer and saved the item.".to_string()
            }
            Err(e) => format!("Failed to save: {e}"),
        }
    }

    fn sorted_listings(trimmed: TrimmedShows) -> Vec<ShowListing> {
        let mut listings: Vec<ShowListing> = trimmed
            .into_iter()
            .map(|(id, t)| ShowListing {
                id,
                name: t.name,
                category: t.category,
                stamp: t.timestamps.modified.unwrap_or(t.timestamps.created),
            })
            .collect();
        listings.sort_by(|a, b| a.name.cmp(&b.name));
        listings
    }

    /// Mark which outputs show a song, from each output's source listing.
    fn sync_output_song_flags(&mut self) {
        for output in &mut self.outputs {
            output.slide_is_song = output.source.as_deref().is_some_and(|id| {
                self.listings
                    .iter()
                    .any(|l| l.id == id && is_song_category(l.category.as_deref()))
            });
        }
    }

    fn listing_index_for_show_id(&self, id: &str) -> Option<usize> {
        self.listings.iter().position(|l| l.id == id)
    }

    fn select(&mut self, index: usize) {
        if !self.flush_editor_or_set_aside(false) {
            return;
        }
        if self.selected == Some(index)
            && self.current_cursor.is_some()
            && self.load_error.is_none()
        {
            return;
        }
        self.selected = Some(index);
        self.editbox = None;
        self.editor_background = None;
        self.editor_notes.clear();
        self.current_cursor = None;
        let Ok(paths) = &self.paths else { return };
        let Some(listing) = self.listings.get(index) else {
            return;
        };

        // canticle_store::load_show looks files up by name, not the shows.json key -
        // the real app's full id-indexed lookup is a small follow-up once this needs
        // to handle duplicate show names.
        match canticle_store::load_show(&paths.shows_dir(), &listing.name) {
            Ok((_, show)) => {
                self.load_error = None;
                // task #11's LayoutCursor gives us the real "current slide" concept -
                // the Editbox always edits whatever slide is currently navigated to, and
                // (task #17) the Functions tab's next/previous-slide actions move it.
                let live_position = self
                    .preview_output_index()
                    .and_then(|i| self.outputs.get(i))
                    .filter(|output| output.source.as_deref() == Some(listing.id.as_str()))
                    .and_then(|output| output.slide_index)
                    .or_else(|| {
                        self.outputs
                            .iter()
                            .find(|output| output.source.as_deref() == Some(listing.id.as_str()))
                            .and_then(|output| output.slide_index)
                    });
                self.current_cursor = canticle_model::LayoutCursor::new(&show);
                if let (Some(cursor), Some(position)) = (&mut self.current_cursor, live_position) {
                    if cursor.resolve_at(&show, position).is_some() {
                        cursor.index = position;
                    }
                }
                let editing = self
                    .current_cursor
                    .as_ref()
                    .and_then(|cursor| cursor.current(&show));
                self.editor_background = editing
                    .as_ref()
                    .and_then(|resolved| resolved.background)
                    .and_then(|id| show.media.get(id))
                    .and_then(|m| m.path.clone());
                if let Some(resolved) = &editing {
                    self.editor_notes.clone_from(&resolved.slide.notes);
                }
                self.editbox = editing.map(|resolved| self.new_slide_editor(&resolved.slide.items));
            }
            Err(e) => self.load_error = Some(format!("Couldn’t load the item. {e}")),
        }
        self.sync_remote_state();
    }

    /// Task #17 Functions tab core action: moves the selected show's real `LayoutCursor`
    /// forward/back, refreshes the Editbox to the new current slide, and propagates the
    /// new text live to any task #12 output window assigned to this same show.
    fn move_slide(&mut self, delta: i64) {
        if delta > 0 && self.record_next_slide() {
            return;
        } // SERVICE
        match self.advance_target(delta) {
            Some(next_slide::AdvanceTarget::Plan {
                entry,
                show_index,
                position,
            }) => {
                self.plan_scroll_to = Some(entry);
                self.present_plan_slide(entry, show_index, position);
            }
            Some(next_slide::AdvanceTarget::Slide { position }) => self.goto_slide(position),
            None => {}
        }
    }

    /// Jumps the selected show's real `LayoutCursor` to an arbitrary layout position -
    /// `move_slide` (next/prev) and the center slide-grid view (click any card) both go
    /// through this one real refresh path, rather than each duplicating the per-output
    /// text/background/overlay/transition resolution. A no-op (e.g. `index` already
    /// current, or out of range) does **not** touch `self.editbox`/`self.outputs` at all
    /// - in particular, it must not start a new transition from a slide to itself.
    fn goto_slide(&mut self, slide_index: usize) {
        if !self.flush_editor_or_set_aside(false) {
            return;
        }
        let Some(show_index) = self.selected else {
            return;
        };
        let Ok(paths) = &self.paths else { return };
        let Some(listing) = self.listings.get(show_index) else {
            return;
        };
        let Ok((_, show)) = canticle_store::load_show(&paths.shows_dir(), &listing.name) else {
            return;
        };
        let Some(cursor) = self.current_cursor.clone() else {
            return;
        };
        let show_id = listing.id.clone();
        self.present_show_slide(&show_id, &show, &cursor, slide_index, true);
    }

    /// Shared presentation path for the selected show and automatic changes to a live show.
    fn present_show_slide(
        &mut self,
        show_id: &str,
        show: &canticle_model::Show,
        cursor: &canticle_model::LayoutCursor,
        slide_index: usize,
        manual: bool,
    ) -> bool {
        // A no-op target (already there, or out of range) must not refresh anything -
        // in particular, it must not start a new transition from a slide to itself (the
        // real boundary case `prev()` at slide 0 used to guard against explicitly, and
        // the grid view re-clicking the already-live slide will hit too).
        let selected = self
            .selected
            .and_then(|i| self.listings.get(i))
            .is_some_and(|l| l.id == show_id);
        // Presenting by hand with the screens off opens them when the setting asks to;
        // the new windows then take this slide like any other output following the show.
        if manual
            && selected
            && self.allow_output(practice::OutputPath::AudienceWindow)
            && self.open_screens_for_presenting()
        {
            for output in &mut self.outputs {
                if output.source.as_deref() == Some(show_id) {
                    output.slide_index = None;
                    output.needs_restore = true;
                }
            }
        }
        let needs_present = self.outputs.iter().any(|output| {
            output.source.as_deref() == Some(show_id)
                && (output.slide_index != Some(slide_index)
                    || output.needs_restore
                    || output
                        .show_layout
                        .as_ref()
                        .is_some_and(|layout| *layout != cursor.layout_id))
        });
        if !needs_present && (!selected || !manual || slide_index == cursor.index) {
            return false;
        }
        let Some(resolved) = cursor.resolve_at(show, slide_index) else {
            return false;
        };
        if manual {
            self.manual_slide_interrupts_replay(show_id);
        } // SERVICE
        if manual {
            self.note_manual_live();
        }

        let new_background_path = resolved
            .background
            .and_then(|id| show.media.get(id))
            .and_then(|m| m.path.clone());
        if selected
            && (manual
                || (!self.editor_dirty
                    && self
                        .current_cursor
                        .as_ref()
                        .is_none_or(|c| c.layout_id == cursor.layout_id)))
        {
            self.current_cursor = Some(canticle_model::LayoutCursor {
                index: slide_index,
                ..cursor.clone()
            });
            self.editor_background = new_background_path.clone();
            self.editor_notes.clone_from(&resolved.slide.notes);
            self.editbox = Some(self.new_slide_editor(&resolved.slide.items));
        }

        // Same real per-slide overlay resolution as `output_overlay_items_for` - computed
        // once here since it doesn't vary per output, only per show.
        let (overlay_text_items, overlay_box_items) = self
            .overlays
            .as_ref()
            .map(|overlays| resolve_overlay_items(overlays, resolved.overlays))
            .unwrap_or_default();

        // The real transition to animate into this newly-entered slide: its own
        // `ResolvedSlide::transition` override when set, falling back to a sensible
        // default (crossfade, 400ms, cubic) when it isn't - `delay`/`fade_in_offset`/
        // the separate `in`/`out`/`between` overrides aren't read, see
        // `transition_paint`'s module doc comment.
        let (transition_kind, transition_easing, transition_duration) = resolved
            .transition
            .map(|t| {
                (
                    canticle_compositor::transition_geometry::TransitionKind::from_model(
                        t.transition_type.clone(),
                    ),
                    t.easing.clone(),
                    std::time::Duration::try_from_secs_f64(t.duration / 1000.0).unwrap_or_default(),
                )
            })
            .unwrap_or((
                canticle_compositor::transition_geometry::TransitionKind::Crossfade,
                "cubic".to_string(),
                std::time::Duration::from_millis(400),
            ));

        let new_text = slide_preview_text(resolved.slide);
        let new_items = &resolved.slide.items;
        let copyright_items = copyright_display::items_for_slide(
            &show.meta,
            &show.name,
            slide_index,
            cursor.len(show),
            &self.copyright_settings(),
        );
        let look_themes = self.theme_list();

        let mut show_changed = false;
        for output in &mut self.outputs {
            if output.source.as_deref() == Some(show_id) {
                // Plan navigation assigns the new source before presenting its first slide.
                show_changed |= output.live_show_id().is_none();
                let outgoing = output_view::snapshot(output); // LAYOUT
                let outgoing_native_lyrics = output_view::native_lyrics_text_snapshot(output);
                output.slide_index = Some(slide_index);
                output.slide_id = Some(resolved.slide_data.id.clone());
                output.show_layout = Some(cursor.layout_id.clone());
                output.needs_restore = false;
                output.source_theme_id = show.settings.template.clone();
                let native_theme = Self::theme_for_show(show, &output.look, &look_themes);
                output.look_theme = native_theme.map(|theme| theme.items.clone());
                output.native_lyrics_theme = native_theme.map(|theme| theme.items.clone());
                output.native_lyrics_effect = native_theme
                    .map(themes::lyrics_effect)
                    .unwrap_or("none")
                    .to_owned();
                if output.look.native_lyrics || output.native_lyrics_effect != "none" {
                    output.native_lyrics_blocks = Self::native_lyrics_blocks(
                        show,
                        cursor,
                        &output.look,
                        output.native_lyrics_theme.as_deref(),
                    );
                    output.native_lyrics_suppressed = Self::native_lyrics_suppressed(show, cursor);
                }
                output.native_lyrics_previous = output.native_lyrics_index;
                output.native_lyrics_index = Some(slide_index);
                output.native_lyrics_started = Some(std::time::Instant::now());
                output.transition = Some(ActiveTransition {
                    kind: transition_kind,
                    easing: transition_easing.clone(),
                    started: std::time::Instant::now(),
                    duration: transition_duration,
                    outgoing,
                    outgoing_native_lyrics,
                });
                output.text = new_text.clone();
                output.slide_items = new_items.clone();
                output.background_path = new_background_path.clone();
                output.overlay_text_items = overlay_text_items.clone();
                output.overlay_box_items = overlay_box_items.clone();
                output.copyright_text_items = copyright_items.clone();
                output.reset_clear_flags();
            }
        }

        if show_changed {
            self.visuals_show_went_live(show_id);
        }
        self.refresh_plan_live_show(Some(show_id));
        if !new_text.trim().is_empty()
            && self
                .outputs
                .iter()
                .any(|output| output.look.slide && output.source.as_deref() == Some(show_id))
        {
            self.ccli_record_presented(show_id);
        } // CCLI
        self.sync_remote_state();
        self.screen_test.end_for_live_or_clear();
        true
    }

    /// UI redesign (ProPresenter visual-fidelity pass): the real app's Grid/Easy/Outline
    /// view switcher sits above whichever view is active. All three share the same real
    /// `LayoutCursor::resolve_all` data (task #11) and the same `goto_slide` click-to-go-
    /// live path `move_slide` uses, so a transition still animates regardless of which
    /// view was clicked - only the rendering differs.
    fn show_center_panel(&mut self, ui: &mut egui::Ui) {
        if let Some(err) = &self.load_error {
            ui.colored_label(theme::SYS_RED, err);
            return;
        }
        let Some(index) = self.selected else { return };
        let Ok(paths) = &self.paths else { return };
        let Some(listing) = self.listings.get(index) else {
            return;
        };
        let listing_id = listing.id.clone();
        let listing_name = listing.name.clone();
        let Ok((_, show)) = canticle_store::load_show(&paths.shows_dir(), &listing_name) else {
            return;
        };
        let Some(cursor) = self.current_cursor.clone() else {
            return;
        };
        let layout_positions: Vec<usize> = (0..cursor.len(&show))
            .filter(|&i| cursor.resolve_at(&show, i).is_some())
            .collect();
        let resolved: Vec<_> = layout_positions
            .iter()
            .filter_map(|&i| cursor.resolve_at(&show, i))
            .collect();
        let current_index = layout_positions
            .iter()
            .position(|&i| i == cursor.index)
            .unwrap_or(usize::MAX);
        let live_position = self
            .preview_output_index()
            .and_then(|i| self.outputs.get(i))
            .filter(|output| output.source.as_deref() == Some(listing_id.as_str()))
            .and_then(|output| output.slide_index);
        let live_index =
            live_position.and_then(|position| layout_positions.iter().position(|&i| i == position));
        let mut timing = None; // SERVICE
        ui.horizontal(|ui| {
            ui.heading(&listing_name);
            ui.weak(match resolved.len() {
                1 => "1 slide".to_owned(),
                n => format!("{n} slides"),
            });
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.spacing_mut().item_spacing.y = 4.0;
            self.lines_per_slide_button(ui, &show, &listing_id, &cursor.layout_id); // LAYOUT
            self.chord_chart_button(ui, &show, &listing_id, &cursor.layout_id); // CHORDS
            self.song_language_buttons(ui, &show, &listing_id); // LANGUAGES
            song_numbers::number_button(
                ui,
                &self.song_numbers,
                &listing_id,
                &listing_name,
                &show.meta,
            ); // NUMBERS
            if ui.small_button("Auto-Advance…").clicked() {
                timing = Some((listing_id.clone(), cursor.clone()));
            } // SERVICE
        });
        ui.weak(
            if self
                .outputs
                .iter()
                .any(|o| o.source.as_deref() == Some(listing_id.as_str()))
            {
                "Click a slide to present to its assigned outputs"
            } else {
                "Preview only · assign this item to an output to present"
            },
        );
        ui.add_space(10.0);

        // UI redesign (ProPresenter visual-fidelity pass): the view-mode toggle + size
        // slider sit in a toolbar strip along the *bottom* of the center panel (real
        // screenshot). An earlier `bottom_up` layout attempt reversed child order and
        // pushed the whole slide grid down to the bottom edge - wrong. The reliable idiom:
        // render the grid in a top-filling ScrollArea capped at (available height - one
        // toolbar row), then draw the toolbar row after it, so the grid fills from the top
        // and the toolbar pins to the bottom without any nested panel or reversed layout.
        let mut clicked_slide: Option<usize> = None;
        const TOOLBAR_HEIGHT: f32 = 34.0;
        let grid_height = (ui.available_height() - TOOLBAR_HEIGHT).max(0.0);
        let next_index = self.grid_next_index(&listing_id, &layout_positions, None);
        ui.allocate_ui(egui::vec2(ui.available_width(), grid_height), |ui| {
            match self.slide_view_mode {
                SlideViewMode::Grid => {
                    let labels: Vec<_> = resolved
                        .iter()
                        .map(|r| {
                            let group = slide_group_label(r.slide).map(str::to_owned);
                            let color = r
                                .slide_data
                                .color
                                .as_ref()
                                .or(r.slide.color.as_ref())
                                .and_then(|color| egui::Color32::from_hex(color).ok())
                                .unwrap_or_else(|| {
                                    group
                                        .as_deref()
                                        .map(category_color)
                                        .unwrap_or(theme::PRIMARY_LIGHTER)
                                });
                            slide_grid::SlideLabel {
                                title: slide_preview_text(r.slide),
                                group,
                                group_color: color,
                            }
                        })
                        .collect();
                    clicked_slide = ui
                        .push_id(&listing_id, |ui| {
                            slide_grid::show(
                                ui,
                                &labels,
                                current_index,
                                live_index,
                                next_index,
                                self.slide_grid_size,
                                |ui, rect, i| {
                                    let snapshot =
                                        self.slide_thumbnail_snapshot(&show, &resolved[i]);
                                    output_view::paint_thumbnail(
                                        ui,
                                        rect,
                                        &snapshot,
                                        self.output_target_format,
                                        i,
                                    );
                                    auto_advance::paint_progress(
                                        ui,
                                        rect,
                                        self.timing_progress(
                                            &listing_id,
                                            &cursor.layout_id,
                                            layout_positions[i],
                                        ),
                                    ); // SERVICE
                                },
                            )
                        })
                        .inner;
                }
                SlideViewMode::Easy => {
                    show_slide_easy_view(ui, &resolved, current_index, &mut clicked_slide)
                }
                SlideViewMode::Outline => {
                    show_slide_outline_view(ui, &resolved, current_index, &mut clicked_slide)
                }
            }
        });
        self.center_bottom_bar(ui);
        self.lines_per_slide_dialog(ui.ctx(), index, &show); // LAYOUT
        self.chord_chart_dialog(ui.ctx(), index, &show); // CHORDS
        if let Some((id, cursor)) = timing {
            self.open_timing_editor(id, &cursor);
        } // SERVICE

        if let Some(i) = clicked_slide.and_then(|i| layout_positions.get(i).copied()) {
            self.apply_live_command(live_commands::LiveCommand::Cue(i));
        }
    }

    fn show_editor_error(&mut self, ui: &mut egui::Ui) {
        let Some(error) = &self.editor_error else {
            return;
        };
        if self.editor_dirty {
            let retry = ui
                .horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("Could not save edits")
                            .small()
                            .color(theme::SYS_RED),
                    )
                    .on_hover_text(error);
                    ui.small_button("Retry").clicked()
                })
                .inner;
            if retry {
                self.flush_editor();
            }
        } else {
            ui.colored_label(theme::SYS_RED, error);
        }
    }

    fn show_slide_editor(&mut self, ui: &mut egui::Ui) {
        self.show_editor_error(ui);
        let mut available = ui.available_rect_before_wrap();
        let mut notes_rect = available;
        notes_rect.min.y = (notes_rect.bottom() - 60.0).max(notes_rect.top());
        available.max.y = (notes_rect.top() - 6.0).max(available.top());

        let Some(editor) = &mut self.editbox else {
            return;
        };
        if editor.apply_scope() != self.editor_apply_scope {
            editor.set_apply_scope(self.editor_apply_scope);
        }
        // Paint with the output compositor under the editor's interactive canvas.
        let painted = match (
            EditboxCanvas::canvas_rect(available),
            self.output_target_format,
        ) {
            (Some(canvas), Some(format)) => {
                let snapshot = canticle_compositor::transition_paint::SlideSnapshot {
                    text: String::new(),
                    items: editor.items().to_vec(),
                    background_path: self.editor_background.clone(),
                    overlay_text_items: Vec::new(),
                    overlay_box_items: Vec::new(),
                };
                output_view::paint_thumbnail(ui, canvas, &snapshot, Some(format), usize::MAX);
                true
            }
            _ => false,
        };
        editor.set_compositor_content(painted);
        let items_changed = editor.show(ui, available);
        self.editor_apply_scope = editor.apply_scope();

        let slide = self
            .current_cursor
            .as_ref()
            .map(|cursor| (&cursor.layout_id, cursor.index));
        let notes_id = ui.make_persistent_id(("slide_notes", self.selected, slide));
        let notes_changed = ui
            .scope_builder(egui::UiBuilder::new().max_rect(notes_rect), |ui| {
                ui.set_clip_rect(ui.clip_rect().intersect(notes_rect));
                ui.horizontal_top(|ui| {
                    ui.weak("Notes");
                    ui.add_sized(
                        [ui.available_width(), notes_rect.height() - 4.0],
                        egui::TextEdit::multiline(&mut self.editor_notes)
                            .id(notes_id)
                            .hint_text("Notes for this slide (shown on the stage display)")
                            .background_color(theme::FIELD_BG),
                    )
                    .changed()
                })
                .inner
            })
            .inner;
        self.editor_notes_dirty |= notes_changed;
        if items_changed || notes_changed {
            self.mark_editor_dirty();
        }
    }

    /// The bar along the bottom of the center: + (new item), the continuous-plan toggle,
    /// and on the right the view modes (grid, text, list) and the thumbnail size slider.
    fn center_bottom_bar(&mut self, ui: &mut egui::Ui) {
        let (bar, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), BOTTOM_BAR_H),
            egui::Sense::hover(),
        );
        ui.painter()
            .rect_filled(bar.expand2(egui::vec2(12.0, 0.0)), 0.0, theme::MAIN_BG);
        let on_plan = self.selected_plan.is_some() && self.library_tab == LibraryTab::Plans;
        let in_plan_view = self.continuous_plan_id().is_some();
        ui.scope_builder(egui::UiBuilder::new().max_rect(bar), |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                if self.shows(Panel::LibraryEditing)
                    && bar_icon(
                        ui,
                        egui::include_image!("../assets/icons/fs_add.svg"),
                        false,
                        "New item",
                    )
                {
                    self.open_new_entry(NewEntryKind::Show);
                }
                if bar_icon(
                    ui,
                    egui::include_image!("../assets/icons/cue_pad.svg"),
                    self.cue_pad.open || self.cue_pad.plan_return.is_some(),
                    "Cue a song or verse",
                ) {
                    self.toggle_cue_pad();
                }
                if self.cue_pad.plan_return.is_some()
                    && ui
                        .button(egui::RichText::new("Return to plan").size(12.0))
                        .clicked()
                {
                    self.apply_live_command(live_commands::LiveCommand::ReturnToPlan);
                }
                if !self.presenter_mode() || self.shows(Panel::PlanEditing) {
                    ui.add(egui::Separator::default().vertical().spacing(4.0));
                    if on_plan {
                        ui.checkbox(
                            &mut self.continuous_plan,
                            egui::RichText::new("Continuous").size(12.0),
                        )
                        .on_hover_text(
                            "Show the whole service here. Turn off to show one item at a time.",
                        );
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.spacing_mut().slider_width = 90.0;
                    ui.add(
                        egui::Slider::new(&mut self.slide_grid_size, 120.0..=320.0)
                            .show_value(false),
                    )
                    .on_hover_text("Slide size");
                    if self.presenter_mode() && !self.shows(Panel::PlanEditing) {
                        return;
                    }
                    let mode = if in_plan_view {
                        SlideViewMode::Grid
                    } else {
                        self.slide_view_mode
                    };
                    let mut pick = None;
                    if bar_icon(
                        ui,
                        egui::include_image!("../assets/icons/fs_list.svg"),
                        mode == SlideViewMode::Outline,
                        "Outline",
                    ) {
                        pick = Some(SlideViewMode::Outline);
                    }
                    if bar_icon(
                        ui,
                        egui::include_image!("../assets/icons/fs_text.svg"),
                        mode == SlideViewMode::Easy,
                        "Text",
                    ) {
                        pick = Some(SlideViewMode::Easy);
                    }
                    if bar_icon(
                        ui,
                        egui::include_image!("../assets/icons/fs_grid.svg"),
                        mode == SlideViewMode::Grid,
                        "Grid",
                    ) {
                        pick = Some(SlideViewMode::Grid);
                    }
                    if let Some(m) = pick {
                        self.slide_view_mode = m;
                        if m != SlideViewMode::Grid {
                            self.continuous_plan = false;
                        }
                    }
                });
            });
        });
    }

    /// Admin mode: the machine's settings and integrations one click away, under the
    /// toolbar.
    fn admin_strip(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("admin_strip")
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(theme::HEADER_BG)
                    .inner_margin(egui::Margin::symmetric(12, 6)),
            )
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(egui::RichText::new("ADMIN").size(11.0).color(theme::ACCENT));
                    ui.add_space(6.0);
                    let open_tab = self.show_settings.then_some(self.settings_tab);
                    let highlighted =
                        app_mode::highlighted_admin_shortcut(open_tab, self.admin_shortcut);
                    for (i, (label, tab)) in app_mode::ADMIN_SHORTCUTS.into_iter().enumerate() {
                        let current = highlighted == Some(i);
                        if ui
                            .add(egui::Button::selectable(
                                current,
                                egui::RichText::new(label).size(12.0),
                            ))
                            .clicked()
                        {
                            self.admin_shortcut = Some(i);
                            if tab == SettingsTab::Backups {
                                self.open_backups_settings();
                            } else {
                                self.leave_pages();
                                self.open_settings(tab);
                            }
                        }
                    }
                });
            });
    }

    /// Presenter mode: large, plainly labelled controls for volunteers, across the
    /// bottom of the window.
    fn presenter_controls(&mut self, ui: &mut egui::Ui) {
        let live = !self.outputs.is_empty();
        let has_show = self.selected.is_some();
        let can_go_back = self.transport_enabled(-1, has_show);
        let can_go_on = self.transport_enabled(1, has_show);
        let label = self.current_slide_label();
        let mut action = None;
        egui::Panel::bottom("presenter_controls")
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(theme::HEADER_BG)
                    .inner_margin(egui::Margin::symmetric(16, 10)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let big = |text: &str, fill: egui::Color32| {
                        egui::Button::new(
                            egui::RichText::new(text)
                                .size(18.0)
                                .color(egui::Color32::WHITE),
                        )
                        .fill(fill)
                        .corner_radius(10)
                        .min_size(egui::vec2(150.0, 52.0))
                    };
                    let (go_text, go_fill) = if live {
                        ("End Live", theme::SYS_RED)
                    } else {
                        ("Go Live", egui::Color32::from_gray(0x3a))
                    };
                    if ui
                        .add(big(go_text, go_fill))
                        .on_hover_text("Turn the audience screens on or off (⌘3)")
                        .clicked()
                    {
                        action = Some(PresenterAction::ToggleLive);
                    }
                    let plain = egui::Color32::from_gray(0x2c);
                    if ui
                        .add_enabled(can_go_back, big("Previous", plain))
                        .on_hover_text("Previous slide (←)")
                        .clicked()
                    {
                        action = Some(PresenterAction::Previous);
                    }
                    if ui
                        .add_enabled(can_go_on, big("Next", plain))
                        .on_hover_text("Next slide (→)")
                        .clicked()
                    {
                        action = Some(PresenterAction::Next);
                    }
                    if ui
                        .add_enabled(live, big("Clear Slide", plain))
                        .on_hover_text("Take the words off the screen (⌥⌘1)")
                        .clicked()
                    {
                        action = Some(PresenterAction::ClearSlide);
                    }
                    if ui
                        .add_enabled(live, big("Clear All", plain))
                        .on_hover_text("Clear everything on the screens (⌥⌘5)")
                        .clicked()
                    {
                        action = Some(PresenterAction::ClearAll);
                    }
                    if ui
                        .add(big("Cue", plain))
                        .on_hover_text("Cue a song or verse without changing the screens")
                        .clicked()
                    {
                        action = Some(PresenterAction::Cue);
                    }
                    if self.cue_pad.plan_return.is_some()
                        && ui
                            .add(big("Return", theme::ACCENT))
                            .on_hover_text("Return to the plan slide you left")
                            .clicked()
                    {
                        action = Some(PresenterAction::ReturnToPlan);
                    }
                    if self.visuals_need_volunteer_stop()
                        && ui
                            .add(big("Stop Visuals", theme::SYS_RED))
                            .on_hover_text("Stop the visual that is playing on the screens")
                            .clicked()
                    {
                        action = Some(PresenterAction::StopVisuals);
                    }
                    ui.add_space(8.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(label)
                                .size(15.0)
                                .color(theme::TEXT_PRIMARY),
                        )
                        .truncate(),
                    );
                });
            });
        match action {
            Some(PresenterAction::ToggleLive) => self.toggle_audience(),
            Some(PresenterAction::Previous) => {
                self.apply_live_command(live_commands::LiveCommand::Previous)
            }
            Some(PresenterAction::Next) => {
                self.apply_live_command(live_commands::LiveCommand::Next)
            }
            Some(PresenterAction::ClearSlide) => {
                self.apply_live_command(live_commands::LiveCommand::Clear(ClearLayer::Text))
            }
            Some(PresenterAction::ClearAll) => {
                self.apply_live_command(live_commands::LiveCommand::ClearAll)
            }
            Some(PresenterAction::StopVisuals) => self.stop_all_visuals(),
            Some(PresenterAction::Cue) => self.toggle_cue_pad(),
            Some(PresenterAction::ReturnToPlan) => {
                self.apply_live_command(live_commands::LiveCommand::ReturnToPlan)
            }
            None => {}
        }
    }

    fn current_slide_label(&self) -> String {
        let Some(index) = self.selected else {
            return "(no item selected)".to_string();
        };
        let Some(listing) = self.listings.get(index) else {
            return String::new();
        };
        let Some(cursor) = &self.current_cursor else {
            return String::new();
        };
        format!("{}: slide {}", listing.name, cursor.index + 1)
    }
}

/// A button on Presenter mode's control bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PresenterAction {
    ToggleLive,
    Previous,
    Next,
    ClearSlide,
    ClearAll,
    StopVisuals,
    Cue,
    ReturnToPlan,
}

/// One button in a toolbar pill group.
/// Toolbar buttons after the Show | Edit group, left to right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolbarSlot {
    Theme,
    Plan,
    More,
}

/// Presenter mode hides Theme, Plan and More unless those parts are on; the mode chip
/// on the right of the toolbar is the way back out.
fn toolbar_left_slots(
    presenter_mode: bool,
    editing: bool,
    settings: bool,
) -> &'static [ToolbarSlot] {
    if !presenter_mode || (editing && settings) {
        &[ToolbarSlot::Theme, ToolbarSlot::Plan, ToolbarSlot::More]
    } else if editing {
        &[ToolbarSlot::Theme]
    } else if settings {
        &[ToolbarSlot::Plan, ToolbarSlot::More]
    } else {
        &[]
    }
}

struct ToolItem<'a> {
    icon: egui::ImageSource<'a>,
    label: &'a str,
    selected: bool,
    enabled: bool,
}

impl<'a> ToolItem<'a> {
    fn new(icon: egui::ImageSource<'a>, label: &'a str, selected: bool) -> Self {
        ToolItem {
            icon,
            label,
            selected,
            enabled: true,
        }
    }
    fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

const PILL_TOP: f32 = 8.0;
const PILL_H: f32 = 34.0;
const PILL_SEGMENT_W: f32 = 48.0;

/// ProPresenter's toolbar: buttons sit in rounded pills (several share one pill, split by
/// thin dividers) with their labels underneath.
fn toolbar_group(ui: &mut egui::Ui, items: &[ToolItem<'_>]) -> Vec<egui::Response> {
    let font = egui::FontId::proportional(11.5);
    let widths: Vec<f32> = items
        .iter()
        .map(|item| {
            let w = ui
                .painter()
                .layout_no_wrap(item.label.to_owned(), font.clone(), theme::TEXT_SECONDARY)
                .size()
                .x;
            if items.len() == 1 {
                (w + 14.0).max(PILL_SEGMENT_W)
            } else {
                (w + 10.0).max(PILL_SEGMENT_W - 6.0)
            }
        })
        .collect();
    let total: f32 = widths.iter().sum();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(total, 64.0), egui::Sense::hover());
    let pill = egui::Rect::from_min_size(
        egui::pos2(rect.left(), rect.top() + PILL_TOP),
        egui::vec2(total, PILL_H),
    );
    ui.painter().rect_filled(pill, PILL_H / 2.0, theme::PILL);
    let mut x = rect.left();
    let mut out = Vec::new();
    for (n, (item, w)) in items.iter().zip(&widths).enumerate() {
        let seg = egui::Rect::from_min_size(egui::pos2(x, pill.top()), egui::vec2(*w, PILL_H));
        let hit =
            egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(*w, rect.height()));
        let sense = if item.enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        };
        let resp = ui.interact(hit, ui.scope_id().with(("toolbar", item.label)), sense);
        let corner = |first: bool, last: bool| egui::CornerRadius {
            nw: if first { 17 } else { 0 },
            sw: if first { 17 } else { 0 },
            ne: if last { 17 } else { 0 },
            se: if last { 17 } else { 0 },
        };
        let shape = corner(n == 0, n + 1 == items.len());
        if item.selected {
            ui.painter()
                .rect_filled(seg, shape, egui::Color32::from_rgb(0x5a, 0x59, 0x57));
        } else if item.enabled && resp.hovered() {
            ui.painter()
                .rect_filled(seg, shape, egui::Color32::from_rgb(0x4e, 0x4d, 0x4b));
        }
        if n > 0 {
            ui.painter().vline(
                x,
                egui::Rangef::new(pill.top() + 8.0, pill.bottom() - 8.0),
                egui::Stroke::new(1.0, egui::Color32::from_rgb(0x5c, 0x5b, 0x59)),
            );
        }
        let tint = if !item.enabled {
            egui::Color32::from_gray(0x6a)
        } else if item.selected {
            egui::Color32::WHITE
        } else {
            egui::Color32::from_gray(0xc8)
        };
        egui::Image::new(item.icon.clone()).tint(tint).paint_at(
            ui,
            egui::Rect::from_center_size(seg.center(), egui::vec2(18.0, 18.0)),
        );
        let label_c = if item.enabled {
            egui::Color32::from_gray(0xa6)
        } else {
            egui::Color32::from_gray(0x66)
        };
        ui.painter().text(
            egui::pos2(seg.center().x, pill.bottom() + 11.0),
            egui::Align2::CENTER_CENTER,
            item.label,
            font.clone(),
            label_c,
        );
        out.push(resp.on_hover_cursor(egui::CursorIcon::PointingHand));
        x += w;
    }
    out
}

/// Audience / Stage: a pill with a ring that fills in when that screen is on.
/// The toolbar's mode chip: a graphite pill naming the current mode; click to pick
/// Presenter, Setup or Admin. Open to anyone (no PIN). Returns the mode picked.
fn mode_chip(ui: &mut egui::Ui, current: AppMode) -> Option<AppMode> {
    let font = egui::FontId::proportional(12.5);
    let text_w = ui
        .painter()
        .layout_no_wrap(
            current.label().to_owned(),
            font.clone(),
            theme::TEXT_PRIMARY,
        )
        .size()
        .x;
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2((text_w + 42.0).max(92.0), 64.0),
        egui::Sense::hover(),
    );
    let pill = egui::Rect::from_min_size(
        egui::pos2(rect.left(), rect.top() + PILL_TOP),
        egui::vec2(rect.width(), PILL_H),
    );
    let resp = ui.interact(pill, ui.scope_id().with("app_mode"), egui::Sense::click());
    let painter = ui.painter();
    painter.rect_filled(
        pill,
        PILL_H / 2.0,
        if resp.hovered() {
            egui::Color32::from_rgb(0x4e, 0x4d, 0x4b)
        } else {
            theme::PILL
        },
    );
    painter.rect_stroke(
        pill,
        PILL_H / 2.0,
        egui::Stroke::new(1.0, theme::ACCENT),
        egui::StrokeKind::Inside,
    );
    painter.text(
        pill.center() - egui::vec2(6.0, 0.0),
        egui::Align2::CENTER_CENTER,
        current.label(),
        font,
        theme::TEXT_PRIMARY,
    );
    let chevron = egui::pos2(pill.right() - 13.0, pill.center().y);
    painter.add(egui::Shape::convex_polygon(
        vec![
            chevron + egui::vec2(-3.5, -2.0),
            chevron + egui::vec2(3.5, -2.0),
            chevron + egui::vec2(0.0, 2.5),
        ],
        theme::ACCENT,
        egui::Stroke::NONE,
    ));
    painter.text(
        egui::pos2(pill.center().x, pill.bottom() + 11.0),
        egui::Align2::CENTER_CENTER,
        "Mode",
        egui::FontId::proportional(11.5),
        egui::Color32::from_gray(0xa6),
    );

    let mut picked = None;
    egui::Popup::menu(&resp)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
        .show(|ui| {
            ui.set_min_width(260.0);
            for mode in AppMode::ALL {
                let title = if mode == current {
                    format!("✓ {}", mode.label())
                } else {
                    format!("   {}", mode.label())
                };
                let r = ui
                    .add_sized(
                        [ui.available_width(), 26.0],
                        egui::Button::new(
                            egui::RichText::new(title)
                                .size(13.0)
                                .color(theme::TEXT_PRIMARY),
                        )
                        .frame(false),
                    )
                    .on_hover_text(mode.description());
                if r.clicked() {
                    picked = Some(mode);
                }
                ui.add_space(2.0);
            }
        });
    picked.filter(|m| *m != current)
}

fn toolbar_light(ui: &mut egui::Ui, on: bool, label: &str) -> bool {
    toolbar_light_colored(ui, on, label, theme::ACCENT)
}

/// A toolbar light whose lit colour is `lit` (Listen uses system orange, the macOS
/// colour for "the microphone is in use").
fn toolbar_light_colored(ui: &mut egui::Ui, on: bool, label: &str, lit: egui::Color32) -> bool {
    let resp = paint_toolbar_light(ui, on, label, lit, false, PILL_SEGMENT_W + 12.0);
    resp.on_hover_text(if on {
        format!("{label}: on (click to turn off)")
    } else {
        format!("{label}: off (click to turn on)")
    })
    .clicked()
}

/// The Audience light: says On or Off in words, and turning it off takes a second
/// click within a few seconds, so a stray click cannot blank the room.
fn audience_light(ui: &mut egui::Ui, on: bool, armed: bool) -> bool {
    let label = match (on, armed) {
        (true, true) => "Confirm off",
        (true, false) => "Audience On",
        (false, _) => "Audience Off",
    };
    let resp = paint_toolbar_light(ui, on, label, theme::ACCENT, armed, PILL_SEGMENT_W + 36.0);
    resp.on_hover_text(if armed {
        "Click again to turn the audience screens off"
    } else if on {
        "Audience screens are on. Click, then click again to turn them off (⌘3 turns them off at once)"
    } else {
        "Audience screens are off. Click to turn them on (⌘3)"
    })
    .clicked()
}

fn paint_toolbar_light(
    ui: &mut egui::Ui,
    on: bool,
    label: &str,
    lit: egui::Color32,
    armed: bool,
    width: f32,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 64.0), egui::Sense::click());
    let pill = egui::Rect::from_min_size(
        egui::pos2(rect.left(), rect.top() + PILL_TOP),
        egui::vec2(rect.width(), PILL_H),
    );
    ui.painter().rect_filled(
        pill,
        PILL_H / 2.0,
        if resp.hovered() {
            egui::Color32::from_rgb(0x4e, 0x4d, 0x4b)
        } else {
            theme::PILL
        },
    );
    if on {
        ui.painter().circle_filled(pill.center(), 8.0, lit);
        ui.painter().circle_stroke(
            pill.center(),
            8.0,
            egui::Stroke::new(1.5, egui::Color32::WHITE),
        );
    } else {
        ui.painter().circle_stroke(
            pill.center(),
            7.0,
            egui::Stroke::new(2.0, egui::Color32::from_gray(0x8a)),
        );
    }
    if armed {
        ui.painter().rect_stroke(
            pill,
            PILL_H / 2.0,
            egui::Stroke::new(1.5, theme::SYS_ORANGE),
            egui::StrokeKind::Inside,
        );
    }
    ui.painter().text(
        egui::pos2(pill.center().x, pill.bottom() + 11.0),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(11.5),
        if armed {
            theme::SYS_ORANGE
        } else {
            egui::Color32::from_gray(0xa6)
        },
    );
    resp
}

/// Give a custom-painted button the same role and name as a text button.
fn named_button(ui: &egui::Ui, response: egui::Response, label: &str) -> egui::Response {
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, response.enabled(), label));
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect,
            4.0,
            egui::Stroke::new(1.0, theme::TEXT_PRIMARY),
            egui::StrokeKind::Inside,
        );
    }
    response.on_hover_text(label)
}

/// A small flat icon button for the bottom bars; white when `selected`.
fn bar_icon(ui: &mut egui::Ui, icon: egui::ImageSource<'_>, selected: bool, tip: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::click());
    let tint = if selected {
        egui::Color32::WHITE
    } else if resp.hovered() {
        egui::Color32::from_gray(0xd0)
    } else {
        egui::Color32::from_gray(0x9a)
    };
    egui::Image::new(icon)
        .tint(tint)
        .paint_at(ui, rect.shrink(2.0));
    named_button(ui, resp, tip).clicked()
}

/// Height of the bar along the bottom of the library, the center and the media bin.
const BOTTOM_BAR_H: f32 = 34.0;

/// Sidebar section title ("CATEGORIES", "COLLECTIONS") with an optional + on the right.
fn sidebar_heading(ui: &mut egui::Ui, text: &str, add: Option<&str>) -> bool {
    let (bar, heading_response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), egui::Sense::hover());
    let explanation = match text {
        "Categories" => "Group saved items such as songs, scripture readings and sermons.",
        "Collections" => "Organize items and placeholders into service plans.",
        _ => "",
    };
    if !explanation.is_empty() {
        heading_response.on_hover_text(explanation);
    }
    ui.painter().text(
        bar.left_center() + egui::vec2(8.0, 0.0),
        egui::Align2::LEFT_CENTER,
        text.to_uppercase(),
        egui::FontId::new(11.5, egui::FontFamily::Name("bold".into())),
        egui::Color32::from_gray(0xc8),
    );
    let Some(tip) = add else { return false };
    let r = egui::Rect::from_center_size(
        bar.right_center() - egui::vec2(14.0, 0.0),
        egui::vec2(22.0, 22.0),
    );
    let resp = ui.interact(
        r,
        ui.scope_id().with(("heading_add", text)),
        egui::Sense::click(),
    );
    let resp = named_button(ui, resp, tip);
    plus_glyph(
        ui,
        r.center(),
        5.5,
        if resp.hovered() {
            egui::Color32::WHITE
        } else {
            egui::Color32::from_gray(0xc8)
        },
    );
    resp.clicked()
}

/// A thin "+" drawn with lines (crisper than the font's glyph at small sizes).
fn plus_glyph(ui: &egui::Ui, c: egui::Pos2, r: f32, color: egui::Color32) {
    let stroke = egui::Stroke::new(1.4, color);
    ui.painter()
        .line_segment([c - egui::vec2(r, 0.0), c + egui::vec2(r, 0.0)], stroke);
    ui.painter()
        .line_segment([c - egui::vec2(0.0, r), c + egui::vec2(0.0, r)], stroke);
}

/// Rounded search field with a filter icon, ProPresenter's "Filter" box.
fn filter_field(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    text: &mut String,
    id: &str,
    focus: bool,
) -> egui::Response {
    ui.painter()
        .rect_filled(rect, rect.height() / 2.0, theme::FIELD_BG);
    let icon = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 14.0, rect.center().y),
        egui::vec2(14.0, 14.0),
    );
    egui::Image::new(egui::include_image!("../assets/icons/fs_filter.svg"))
        .tint(egui::Color32::from_gray(0x9a))
        .paint_at(ui, icon);
    let edit_rect = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 26.0, rect.top()),
        egui::pos2(rect.right() - 8.0, rect.bottom()),
    );
    let resp = ui.put(
        edit_rect,
        egui::TextEdit::singleline(text)
            .id_salt(id)
            .hint_text("Filter")
            .frame(egui::Frame::NONE)
            .align(egui::Align2::LEFT_CENTER),
    );
    if focus {
        resp.request_focus();
    }
    resp
}

/// A row in the media bin's sidebar tree: grey outline icon, name, optional count.
fn tree_row(
    ui: &mut egui::Ui,
    selected: bool,
    icon: Option<egui::ImageSource<'_>>,
    text: &str,
    indent: f32,
    count: Option<usize>,
) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 23.0), egui::Sense::click());
    let row = rect.shrink2(egui::vec2(3.0, 1.0));
    if selected {
        ui.painter().rect_filled(row, 3.0, theme::SOURCE_SELECTED);
        ui.painter().rect_stroke(
            row,
            3.0,
            egui::Stroke::new(1.0, egui::Color32::from_gray(0x70)),
            egui::StrokeKind::Inside,
        );
    } else if resp.hovered() {
        ui.painter()
            .rect_filled(row, 3.0, egui::Color32::from_white_alpha(10));
    }
    let mut x = row.left() + 10.0 + indent;
    if let Some(icon) = icon {
        egui::Image::new(icon)
            .tint(egui::Color32::from_gray(0xd0))
            .paint_at(
                ui,
                egui::Rect::from_center_size(
                    egui::pos2(x + 8.0, row.center().y),
                    egui::vec2(15.0, 15.0),
                ),
            );
        x += 23.0;
    }
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat::simple(egui::FontId::proportional(13.0), theme::TEXT_PRIMARY),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width((row.right() - x - 34.0).max(10.0));
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        egui::pos2(x, row.center().y - galley.size().y / 2.0),
        galley,
        theme::TEXT_PRIMARY,
    );
    if let Some(n) = count {
        ui.painter().text(
            row.right_center() - egui::vec2(8.0, 0.0),
            egui::Align2::RIGHT_CENTER,
            n.to_string(),
            egui::FontId::proportional(11.0),
            egui::Color32::from_gray(0xb0),
        );
    }
    resp.clicked()
}

/// A sidebar source (library or playlist): icon, name, optional count.
/// One card in a FreeShow drawer grid (`components/drawer/Card.svelte`): a fixed-size ~16:9
/// panel on the `primary` surface with the item's name, a thin category/kind color strip
/// along the top, and an accent outline when it's the selected item. FreeShow renders the
/// item's actual slide/media thumbnail here; we can't (no show-content access in this env,
/// and it's out of scope for the layout pass), so the name over the dark panel stands in -
/// the point of this pass is the grid-of-cards *structure*, which a flat text list lacked.
fn drawer_card(
    ui: &mut egui::Ui,
    selected: bool,
    title: &str,
    strip: Option<egui::Color32>,
) -> egui::Response {
    const W: f32 = 148.0;
    // Full height normally; a short drawer gets shorter cards so their titles stay
    // readable instead of being cut off by the Filter bar.
    let h = ui.clip_rect().height().clamp(44.0, 92.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(W, h), egui::Sense::click_and_drag());
    ui.painter().rect_filled(rect, 4.0, theme::HEADER_BG);
    if let Some(color) = strip {
        let strip_rect = egui::Rect::from_min_size(rect.min, egui::vec2(W, 4.0));
        ui.painter().rect_filled(
            strip_rect,
            egui::CornerRadius {
                nw: 4,
                ne: 4,
                sw: 0,
                se: 0,
            },
            color,
        );
    }
    let stroke = if selected {
        egui::Stroke::new(2.0, theme::ACCENT)
    } else if resp.hovered() {
        egui::Stroke::new(1.0, theme::TEXT_SECONDARY)
    } else {
        egui::Stroke::new(1.0, theme::PRIMARY_LIGHTER)
    };
    ui.painter()
        .rect_stroke(rect, 4.0, stroke, egui::StrokeKind::Inside);
    let galley = ui.painter().layout(
        title.to_owned(),
        egui::FontId::proportional(12.5),
        theme::TEXT_PRIMARY,
        W - 16.0,
    );
    let text_pos = egui::pos2(
        rect.center().x - galley.size().x / 2.0,
        rect.center().y - galley.size().y / 2.0 + 2.0,
    );
    ui.painter().galley(text_pos, galley, theme::TEXT_PRIMARY);
    resp
}

/// How a show category reads in the sidebar and drawer. Stored ids stay as they are
/// (`sermon` is what New Sermon writes); only the label is tidied: empty reads
/// "Unlabeled", the sermon category reads "Sermons", and an all-lowercase name gets a
/// capital first letter.
fn category_display_label(category: &str) -> std::borrow::Cow<'_, str> {
    if category.is_empty() {
        return "Unlabeled".into();
    }
    if category.eq_ignore_ascii_case(sermon_builder::CATEGORY) {
        return "Sermons".into();
    }
    let mut chars = category.chars();
    match chars.next() {
        Some(first) if first.is_lowercase() && !category.chars().any(char::is_uppercase) => {
            format!("{}{}", first.to_uppercase(), chars.as_str()).into()
        }
        _ => category.into(),
    }
}

fn same_category(left: &str, right: &str) -> bool {
    category_display_label(left)
        .as_ref()
        .eq_ignore_ascii_case(category_display_label(right).as_ref())
}

#[cfg(test)]
mod category_label_tests {
    use super::{category_display_label, same_category};

    #[test]
    fn tidies_labels_without_touching_ids() {
        assert_eq!(category_display_label(""), "Unlabeled");
        assert_eq!(category_display_label("sermon"), "Sermons");
        assert_eq!(category_display_label("worship"), "Worship");
        assert_eq!(category_display_label("Hymns"), "Hymns");
        assert_eq!(category_display_label("iPad songs"), "iPad songs");
        assert!(same_category("sermon", "Sermons"));
        assert!(same_category("Songs", "songs"));
        assert!(same_category("", "Unlabeled"));
        assert!(!same_category("Songs", "Scripture"));
    }
}

/// A stable per-category color for a show card's top strip. FreeShow stores an explicit
/// per-category color in its data; we don't load that here, so this derives a deterministic,
/// pleasant hue from the category name (same name -> same color every launch) purely for the
/// card-grid's visual category grouping.
fn category_color(name: &str) -> egui::Color32 {
    const PALETTE: [egui::Color32; 8] = [
        egui::Color32::from_rgb(0xc8, 0xb4, 0x5a),
        egui::Color32::from_rgb(0x9a, 0x9a, 0xa0),
        egui::Color32::from_rgb(0x5a, 0xc0, 0x8a),
        egui::Color32::from_rgb(0xe0, 0xa5, 0x4a),
        egui::Color32::from_rgb(0x9b, 0x7a, 0xe0),
        egui::Color32::from_rgb(0x4a, 0xc0, 0xc0),
        egui::Color32::from_rgb(0xe0, 0x7a, 0x4a),
        egui::Color32::from_rgb(0x8a, 0xc0, 0x5a),
    ];
    let mut hash: u32 = 2166136261;
    for b in name.bytes() {
        hash ^= b as u32;
        hash = hash.wrapping_mul(16777619);
    }
    PALETTE[(hash as usize) % PALETTE.len()]
}

/// Shared by all three `SlideViewMode`s: the same concatenated-lines text every view shows,
/// so a slide reads identically regardless of which view it's clicked from.
fn slide_preview_text(slide: &canticle_model::Slide) -> String {
    items_preview_text(&slide.items)
}

fn is_song_category(category: Option<&str>) -> bool {
    !matches!(
        category
            .map(|value| value.trim().to_ascii_lowercase())
            .as_deref(),
        Some("scripture")
            | Some("scriptures")
            | Some("bible")
            | Some("verse")
            | Some("verses")
            | Some("reading")
            | Some("readings")
            | Some("sermon")
            | Some("sermons")
            | Some("message")
            | Some("messages")
            | Some("preaching")
            | Some("announcement")
            | Some("announcements")
            | Some("welcome")
    )
}

fn items_preview_text(items: &[canticle_model::Item]) -> String {
    items
        .iter()
        .filter_map(|item| item.lines.as_ref())
        .flat_map(|lines| lines.iter())
        .map(|line| {
            let text = line
                .text
                .iter()
                .map(|r| r.value.as_str())
                .collect::<String>();
            // CHORDS: the plain-text fallback output never shows typed [G] chords.
            canticle_model::chords::strip_inline_chords(&text).into_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn slide_group_label(slide: &canticle_model::Slide) -> Option<&str> {
    slide.group.as_deref().or(slide.global_group.as_deref())
}

/// ProPresenter's "Easy" view: one slide per row, full width, larger text - a reading-list
/// layout rather than a grid of small cards, for when you want to read upcoming content
/// more than scan a wall of thumbnails.
fn show_slide_easy_view(
    ui: &mut egui::Ui,
    resolved: &[canticle_model::ResolvedSlide<'_>],
    current_index: usize,
    clicked_slide: &mut Option<usize>,
) {
    egui::ScrollArea::vertical()
        .id_salt("slide_easy")
        .show(ui, |ui| {
            for (i, resolved_slide) in resolved.iter().enumerate() {
                let text = slide_preview_text(resolved_slide.slide);
                let group_label = slide_group_label(resolved_slide.slide);
                let is_current = i == current_index;

                let frame = egui::Frame::new()
                    .fill(if is_current {
                        theme::PRIMARY_LIGHTER
                    } else {
                        theme::MAIN_BG
                    })
                    .inner_margin(egui::Margin::symmetric(14, 10))
                    .stroke(egui::Stroke::new(
                        if is_current { 2.0 } else { 1.0 },
                        if is_current {
                            theme::ACCENT
                        } else {
                            theme::CUE_STROKE_DARK
                        },
                    ));
                let response = frame
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.weak(format!("#{}", i + 1));
                            if let Some(g) = group_label {
                                ui.weak(g);
                            }
                        });
                        ui.label(
                            egui::RichText::new(if text.is_empty() {
                                "(empty)"
                            } else {
                                text.as_str()
                            })
                            .size(18.0),
                        );
                    })
                    .response
                    .interact(egui::Sense::click());
                if response.clicked() {
                    *clicked_slide = Some(i);
                }
                ui.add_space(4.0);
            }
        });
}

/// ProPresenter's "Outline" view: slides grouped by their real consecutive group label
/// (Verse/Chorus/etc.) into collapsible sections, a compact text-first navigator rather
/// than either card layout above.
fn show_slide_outline_view(
    ui: &mut egui::Ui,
    resolved: &[canticle_model::ResolvedSlide<'_>],
    current_index: usize,
    clicked_slide: &mut Option<usize>,
) {
    egui::ScrollArea::vertical()
        .id_salt("slide_outline")
        .show(ui, |ui| {
            let mut i = 0;
            while i < resolved.len() {
                let group_label = slide_group_label(resolved[i].slide).map(str::to_string);
                let group_start = i;
                while i < resolved.len()
                    && slide_group_label(resolved[i].slide).map(str::to_string) == group_label
                {
                    i += 1;
                }
                let heading = group_label
                    .clone()
                    .unwrap_or_else(|| "(ungrouped)".to_string());
                egui::CollapsingHeader::new(heading)
                    .default_open(true)
                    .id_salt(("slide_outline_group", group_start))
                    .show(ui, |ui| {
                        for (offset, resolved_slide) in resolved[group_start..i].iter().enumerate()
                        {
                            let slide_index = group_start + offset;
                            let text = slide_preview_text(resolved_slide.slide);
                            let is_current = slide_index == current_index;
                            let label = if text.is_empty() {
                                format!("#{}  (empty)", slide_index + 1)
                            } else {
                                format!(
                                    "#{}  {}",
                                    slide_index + 1,
                                    text.lines().next().unwrap_or("")
                                )
                            };
                            let response = ui.selectable_label(is_current, label);
                            if response.clicked() {
                                *clicked_slide = Some(slide_index);
                            }
                        }
                    });
            }
        });
}

/// Parses the real settings.json output color format (`"#RRGGBB"`); defaults to white on
/// anything unparseable rather than failing the whole settings panel over one bad value.
/// A fresh-enough unique id for newly created shows/items - no `uuid` dependency needed
/// for this; a nanosecond timestamp plus a process-local counter is unique enough for
/// data this app itself creates (never parsed back out and compared against an external
/// id space).
/// The platform's "open with the default app" command: `open` on macOS, `explorer` on
/// Windows, `xdg-open` elsewhere. Add the file, folder or URL as its argument.
/// Button text for showing a folder in the system file manager.
#[cfg(target_os = "macos")]
const SHOW_IN_FILE_MANAGER: &str = "Show in Finder";
#[cfg(windows)]
const SHOW_IN_FILE_MANAGER: &str = "Show in File Explorer";
#[cfg(not(any(target_os = "macos", windows)))]
const SHOW_IN_FILE_MANAGER: &str = "Open Folder";

fn open_command() -> std::process::Command {
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(windows)]
    let program = "explorer";
    #[cfg(not(any(target_os = "macos", windows)))]
    let program = "xdg-open";
    std::process::Command::new(program)
}

fn uid() -> String {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{nanos:x}-{n:x}")
}

/// Converts a real-world millisecond epoch timestamp (e.g. `Project.created`) to a
/// `(year, month, day)` civil date, for grouping by calendar day - Howard Hinnant's
/// well-known `civil_from_days` algorithm, chosen specifically to avoid pulling in a date
/// crate for one small piece of UI-display formatting.
fn ms_to_ymd(ms: i64) -> (i64, i64, i64) {
    let days = ms.div_euclid(86_400_000);
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m, d)
}

/// The LAN-facing IP address a phone on the same network would actually use to reach
/// this machine - found via the standard "UDP connect to a public address, then read
/// back the local socket address the OS picked" trick (no packet is actually sent; UDP
/// `connect` just resolves the outbound route through the kernel's routing table).
/// Resolves a slide's active overlays (by id, from `ResolvedSlide::overlays`) against the
/// real `overlays.json`-backed `Overlays` map into plain `canticle_compositor` data -
/// shared by `output_overlay_items_for` and `goto_slide` so this real-data resolution
/// (text items -> `OverlayTextItem`, plain colored/bordered boxes -> `OverlayBoxItem`,
/// anything else - gradients, the dynamic clock item - silently skipped) exists in one
/// place rather than being duplicated per call site. Box/text are mutually exclusive per
/// real `Item` (an item either has `lines` or it doesn't), matching the real model.
fn resolve_overlay_items(
    overlays: &canticle_model::Overlays,
    overlay_ids: &[String],
) -> (
    Vec<canticle_compositor::overlay_paint::OverlayTextItem>,
    Vec<canticle_compositor::overlay_paint::OverlayBoxItem>,
) {
    const REFERENCE_WIDTH: f32 = 1920.0;
    const REFERENCE_HEIGHT: f32 = 1080.0;

    let mut text_items = Vec::new();
    let mut box_items = Vec::new();

    for item in overlay_ids
        .iter()
        .filter_map(|id| overlays.get(id))
        .flat_map(|overlay| overlay.items.iter())
    {
        let box_style = canticle_styles::BoxStyle::parse(&item.style);
        let box_fraction = (
            (box_style.left / REFERENCE_WIDTH as f64) as f32,
            (box_style.top / REFERENCE_HEIGHT as f64) as f32,
            (box_style.width / REFERENCE_WIDTH as f64) as f32,
            (box_style.height / REFERENCE_HEIGHT as f64) as f32,
        );

        if let Some(lines) = &item.lines {
            let text = lines
                .iter()
                .map(|line| {
                    line.text
                        .iter()
                        .map(|r| r.value.as_str())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n");
            if !text.is_empty() {
                let run_style = lines
                    .first()
                    .and_then(|l| l.text.first())
                    .map(|r| r.style.as_str())
                    .unwrap_or("");
                text_items.push(canticle_compositor::overlay_paint::OverlayTextItem {
                    text,
                    box_fraction,
                    color: canticle_styles::parse_hex_color(run_style).unwrap_or([255, 255, 255]),
                    font_size_fraction: (canticle_styles::parse_font_size_px(run_style)
                        .unwrap_or(40.0)
                        / REFERENCE_HEIGHT as f64) as f32,
                    align: Default::default(),
                });
            }
            continue;
        }

        let fill = canticle_styles::parse_background_color(&item.style);
        let border = canticle_styles::parse_border(&item.style)
            .map(|(width_px, color)| (color, (width_px / REFERENCE_HEIGHT as f64) as f32));
        if fill.is_some() || border.is_some() {
            box_items.push(canticle_compositor::overlay_paint::OverlayBoxItem {
                box_fraction,
                fill,
                border,
                is_circle: canticle_styles::is_circle(&item.style),
            });
        }
    }

    (text_items, box_items)
}

/// Addresses a phone opens for the Remote page: the LAN address(es), then this computer only.
fn remote_urls(port: u16) -> Vec<String> {
    let mut urls: Vec<String> = local_lan_addresses()
        .into_iter()
        .map(|ip| format!("http://{ip}:{port}"))
        .collect();
    urls.push(format!("http://127.0.0.1:{port}  (this computer only)"));
    urls
}

fn local_lan_addresses() -> Vec<std::net::IpAddr> {
    // Listed from the network interfaces, so this works without an internet route.
    canticle_remote_server::lan::lan_addresses()
}

fn hex_to_rgb(hex: &str) -> [u8; 3] {
    let hex = hex.trim_start_matches('#');
    if hex.len() != 6 || !hex.is_ascii() {
        return [255, 255, 255];
    }
    let parse = |s: &str| u8::from_str_radix(s, 16).unwrap_or(255);
    [parse(&hex[0..2]), parse(&hex[2..4]), parse(&hex[4..6])]
}

fn rgb_to_hex(rgb: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

impl Drop for CanticleApp {
    /// Stops advertising the Remote server over mDNS on the way out - matching the real
    /// app's own `unpublishPorts()` on quit, rather than leaving an orphaned `dns-sd`
    /// process advertising a server that's no longer running (exactly the kind of stray
    /// process this session already found littering `ps aux` from past real-app runs).
    fn drop(&mut self) {
        if self.practice.active {
            canticle_store::set_library_writes_blocked(false);
        }
        self.finish_live_session_clean();
        self.stop_remote_server();
        self.lower_third_shutdown();
        self.output_process.shutdown();
        self.display_sleep.release();
    }
}

impl CanticleApp {
    /// Audience or stage screens (including virtual ones), a live Syphon publisher,
    /// or a running livestream lower-third server. Saved NDI/Syphon/stream toggles
    /// alone do not count: NDI only sends while an audience output is open.
    fn any_output_open(&self) -> bool {
        display_sleep::OutputPresence {
            audience: !self.outputs.is_empty(),
            stage: !self.stage.screens.is_empty(),
            syphon: self.lyrics_feeds.syphon_running(),
            stream: self.lower_third.server_running(),
        }
        .any_open()
    }

    /// Window title of an audience output.
    fn output_title(&self, output: &OutputWindow, screen: &str) -> String {
        let show = output
            .source
            .as_ref()
            .and_then(|id| self.listings.iter().find(|l| &l.id == id))
            .map(|l| l.name.as_str())
            .unwrap_or("(blank)");
        format!("Canticle {screen} - {show}")
    }

    fn sync_display_sleep(&mut self) {
        self.display_sleep.set_wanted(self.any_output_open());
    }

    /// Open and paint the stage windows here, unless the output host has them.
    fn show_stage_windows(
        &mut self,
        output_ctx: &egui::Context,
        frame: &stage_view::StageFrame,
        hosted: bool,
        target_format: Option<eframe::wgpu::TextureFormat>,
        shown: &mut Vec<(String, screens::Placement)>,
    ) {
        let preview = self
            .preview_output_index()
            .and_then(|i| self.outputs.get(i));
        let mut closed_stage = Vec::new();
        for (n, window) in frame.windows.iter().enumerate() {
            match self.output_placements.get(&window.id) {
                Some(old) if *old != window.placement => {
                    if !hosted {
                        for cmd in window.placement.commands_from(old) {
                            output_ctx.send_viewport_cmd_to(window.id, cmd);
                        }
                    }
                    self.output_placements
                        .insert(window.id, window.placement.clone());
                }
                Some(_) => {}
                None => {
                    self.output_placements
                        .insert(window.id, window.placement.clone());
                }
            }
            if hosted {
                continue;
            }
            let key = egui::Id::unique(("stage_screen_preview", n)).value();
            shown.push((window.title.clone(), window.placement.clone()));
            let builder = window.placement.builder(window.title.clone());
            let closed = output_ctx.show_viewport_immediate(window.id, builder, |ui, _class| {
                stage_layouts::paint_layout(
                    ui,
                    ui.max_rect(),
                    &window.layout,
                    &frame.snapshot,
                    |ui, r| {
                        if let Some(o) = preview {
                            output_view::paint(ui, r, o, target_format, key);
                        }
                    },
                );
                ui.input(|i| i.viewport().close_requested())
            });
            if closed {
                closed_stage.push(window.id);
            }
        }
        for id in closed_stage {
            self.close_stage_window(id);
        }
        // keep the clock ticking and message flashing
        output_ctx.request_repaint_after(std::time::Duration::from_millis(400));
    }

    /// The operator closed a stage window.
    fn close_stage_window(&mut self, id: egui::ViewportId) {
        if let Some(n) = self.stage.screens.iter().position(|s| s.id == id) {
            self.stage.close_screen(n);
        }
    }

    /// Snapshot for the freeze watchdog: live flags only, no song names or paths.
    fn watchdog_frame_info(&self, minimized: bool) -> watchdog::FrameInfo {
        let video = self.outputs.iter().any(|output| {
            output
                .background_path
                .as_deref()
                .is_some_and(canticle_compositor::background_paint::is_video_path)
        });
        let audience = self.outputs.len();
        let stage = self.stage.screens.len();
        let visuals = self.visuals_live.is_active();
        let remote = self.remote_server.is_some();
        let expect_progress = audience > 0 || stage > 0 || visuals || remote || video;
        let live = format!(
            "audience windows: {audience}; stage windows: {stage}; video background: {}; visuals playing: {}; remote: {}",
            if video { "yes" } else { "no" },
            if visuals { "yes" } else { "no" },
            if remote { "on" } else { "off" },
        );
        let activity = if self.stage_in_main {
            "drawing the stage view in the main window"
        } else if self.edit_mode {
            "drawing the slide editor"
        } else {
            "drawing the control window"
        };
        watchdog::FrameInfo {
            expect_progress,
            minimized,
            live,
            activity: activity.into(),
        }
    }
}

impl eframe::App for CanticleApp {
    /// Real FreeShow's actual layout (confirmed against `MainLayout.svelte`): a top
    /// bar, a persistent resizable bottom Drawer, a left panel (`Projects` in the real
    /// app - here, Library/Plans), a right `Preview` panel, and whatever the active
    /// "page" is in the center. This replaces the previous everything-stacked-
    /// vertically layout with that real structure - a visual pass only, no new
    /// functionality (per explicit instruction: polish first, then keep adding
    /// features).
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        raw_input.events.append(&mut self.menu_edit_events);
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // eframe 0.38 skips `ui` when the control window is minimised or covered
        // and no output viewport is visible. `logic` still runs, and viewport
        // flags stay current, so the freeze watchdog can heartbeat and pause.
        let hidden = ctx.input(|i| {
            let viewport = i.viewport();
            watchdog::control_window_hidden(viewport.minimized, viewport.occluded)
        });
        watchdog::note_logic(self.watchdog_frame_info(hidden));
        self.hold_close_while_live(ctx);
        // With no output viewports of our own, a covered control window would stop
        // running `ui`, and with it remote control, auto-advance and countdowns.
        if hidden && self.output_process.running() {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
        }
        if hidden {
            ctx.request_repaint_after(watchdog::POLL_EVERY);
        }
        // eframe 0.38 skips `ui` while the control window is hidden; keep the
        // display-sleep hold in step with outputs from `logic`.
        self.sync_display_sleep();
        self.sync_screens_claim(ctx);
        // ui() is skipped while the window is hidden; keep the batched AI log moving.
        self.flush_ai_log_if_due(false);
        if let Some(wait) = self.ai_log.save_wait() {
            ctx.request_repaint_after(wait);
        }
        self.note_live_state_if_changed();
    }

    fn on_exit(&mut self) {
        self.finish_live_session_clean();
        self.output_process.shutdown();
        self.display_sleep.release();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let hidden = ui.input(|i| {
            let viewport = i.viewport();
            watchdog::control_window_hidden(viewport.minimized, viewport.occluded)
        });
        let _watchdog = watchdog::begin_frame(self.watchdog_frame_info(hidden));
        if let Some(notice) = watchdog::take_recovery_notice() {
            self.library_message = Some(LibraryNotice::warn(notice));
        }
        #[cfg(not(target_os = "macos"))]
        self.refresh_window_displays(_frame);
        self.sync_output_song_flags(); // CHORDS
        output_host::test_block_ui(ui.ctx());
        if let Some(smoke_quit) = &mut self.smoke_quit {
            smoke_quit.update(ui.ctx());
        }
        if self.restore_running() {
            // Shortcuts would edit or go live mid-restore; the modal blocks the mouse.
            ui.input_mut(|i| {
                i.events.retain(|e| {
                    !matches!(
                        e,
                        egui::Event::Key { .. }
                            | egui::Event::Text(_)
                            | egui::Event::Paste(_)
                            | egui::Event::Copy
                            | egui::Event::Cut
                    )
                })
            });
            if ui.input(|i| i.viewport().close_requested()) {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }
        // Taken before anything that closes on Esc runs this frame, and combined with
        // the end of last frame: egui has already dropped a text field's focus on Esc.
        let esc_pressed = ui.input(|i| i.key_pressed(show_keys::CLEAR_ALL_KEY));
        let esc_guard = self.esc_state.guard(
            self.edit_mode,
            self.show_settings
                || self.show_remote
                || self.show_pco
                || self.show_about
                || self.help.open
                || self.stage_in_main
                || self.screens.open
                || self.theme_editor.is_some()
                || self.stage.editor.is_some(),
            ui.ctx().text_edit_focused(),
            show_keys::overlay_open(ui.ctx()),
        );
        self.poll_file_import(ui.ctx()); // IMPORT
        self.media_check_tick(ui.ctx());
        self.poll_bundled_songs();
        self.poll_youversion(ui.ctx());
        let was_editing = self.edit_mode;
        self.menu_bar_tick(&ui.ctx().clone());
        self.refresh_plan_live_show(None);
        self.refresh_plan_entry_layouts();
        self.save_prefs_if_changed();
        self.save_app_mode_if_changed();
        self.note_live_state_if_changed();
        if self.presenter_mode() {
            self.enforce_app_mode();
        }
        let stage_dir = self.paths.as_ref().ok().map(|p| p.config_dir.clone());
        self.stage.save_if_changed(stage_dir.as_deref());
        // A close held to ask "Quit while live?" is not a close.
        let closing =
            ui.input(|i| i.viewport().close_requested()) && !self.output_process.close_held();
        if closing {
            self.stage.team.save_now(stage_dir.as_deref());
            self.flush_ai_log_if_due(true);
        } else if let Some(due) = self.stage.team.save_due_in() {
            ui.ctx().request_repaint_after(due);
        }
        self.flush_ai_log_if_due(false);
        if let Some(wait) = self.ai_log.save_wait() {
            ui.ctx().request_repaint_after(wait);
        }
        self.screens.save_if_changed(stage_dir.as_deref());
        self.pco_sidebar.save_if_changed(stage_dir.as_deref());
        if std::mem::take(&mut self.show_pco) {
            self.open_settings(SettingsTab::PlanningCenter);
        }
        self.apply_screen_configs(&ui.ctx().clone());
        self.song_follow_page_keys(ui);
        self.bible_file_tick(ui.ctx());
        self.smart_tick(&ui.ctx().clone());
        self.song_follow_tick();
        self.ai_chat_tick(&ui.ctx().clone());
        self.pco_sidebar_tick();
        self.backups_tick(ui.ctx());
        if let Ok(paths) = &self.paths {
            self.update_check.load_snooze(&paths.config_dir);
        }
        // Launch check still runs. UI captures skip it, and a snoozed version does not
        // raise the banner (About and Settings keep the status either way).
        self.update_check
            .start_at_launch(ui.ctx(), self.capture.is_some() || self.sample_session);
        self.update_check.tick();
        self.ndi_tick(ui.ctx()); // NDI
        self.midi_tick(ui.ctx()); // MIDI
        self.team_messages_tick(ui.ctx());
        if was_editing && !self.edit_mode && !self.flush_editor() {
            self.edit_mode = true;
        }
        if self.stage_in_main {
            let snap = self.stage_snapshot();
            let rect = ui.max_rect();
            if let Some(layout) = self.stage.layouts.first().cloned() {
                stage_layouts::paint_layout(ui, rect, &layout, &snap, |_, _| {});
            }
            if let Some(capture) = &mut self.capture {
                capture.update(ui.ctx());
            }
            // The menu's Quit asks here too, and ignores a repeat until answered.
            self.show_quit_confirm_dialog(ui.ctx());
            // clock tick (also delivers a requested screenshot on the next frame)
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(500));
            self.esc_state.end_frame(
                ui.ctx().text_edit_focused(),
                show_keys::overlay_open(ui.ctx()),
            );
            self.sync_display_sleep();
            return;
        }
        // egui only repaints on input by default; a Remote action arriving with nobody
        // touching the control window's mouse/keyboard still needs to be picked up
        // promptly, not just whenever the user next happens to interact with it.
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(200));
        self.lyrics_feeds_tick(_frame);
        self.lower_third_tick();
        self.arena_controls_tick(ui.ctx());
        if let Some(render_state) = _frame.wgpu_render_state() {
            let mut renderer = render_state.renderer.write();
            for key in self.pending_resource_release.drain(..) {
                canticle_compositor::release_surface_resources(
                    &mut renderer.callback_resources,
                    key,
                );
            }
            for output in &self.outputs {
                if output.transition.is_none() {
                    for key in [
                        output_resource_key(output.id),
                        egui::Id::unique(("output_preview", output.id)).value(),
                    ] {
                        canticle_compositor::release_transition_resources(
                            &mut renderer.callback_resources,
                            key,
                        );
                    }
                }
            }
        }
        let previous_output_ids: Vec<_> = self.outputs.iter().map(|o| o.id).collect();
        let previous_preview = self.preview_output_index().map(|i| self.outputs[i].id);
        if self.poll_remote_actions() {
            ui.ctx().request_repaint();
        }
        if self.poll_planner_edits() {
            ui.ctx().request_repaint();
        }
        if self.remote_server.is_some() {
            self.sync_planner_state();
        }
        self.draw_tick(ui.ctx());
        self.poll_pco_events();
        // Mid-restore key events are stripped above; still gate writes so a stray
        // consume cannot save into the library while Shows is being swapped.
        if !self.restore_running() {
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::S)) {
                self.flush_editor();
            }
            if closing
                && (!self.flush_editor_or_set_aside(true) || !self.retry_pending_recovery(true))
            {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::CancelClose);
            } else if !closing && !self.retry_pending_recovery(false) {
                ui.ctx().request_repaint_after(PENDING_RECOVERY_RETRY);
            }
            if closing && self.flush_editor_or_set_aside(true) && self.retry_pending_recovery(true)
            {
                self.finish_live_session_clean();
            }
        }
        self.handle_show_slide_keys(ui);
        self.handle_show_group_keys(ui);

        // Toolbar (doubles as the title bar): Show | Edit, Theme, Plan and More on the
        // left; the Audience / Stage output lights and Settings on the right. Find,
        // the Bible and Media live in the media bin's sidebar and the menu bar.
        let top_frame = egui::Frame::new()
            .fill(theme::HEADER_BG)
            .inner_margin(egui::Margin {
                left: 12,
                right: 12,
                top: 0,
                bottom: 0,
            });
        let mut audience_light_clicked = false;
        egui::Panel::top("top_bar_v4")
            .resizable(false)
            .frame(top_frame)
            .show(ui, |ui| {
                ui.set_height(64.0);
                // The toolbar doubles as the title bar: drag to move, double-click to zoom.
                let drag = ui.interact(
                    ui.max_rect(),
                    ui.scope_id().with("toolbar_drag"),
                    egui::Sense::click_and_drag(),
                );
                if drag.drag_started() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                if drag.double_clicked() {
                    let maximized = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    // room for the macOS close / minimize / zoom buttons
                    ui.add_space(
                        if ui.ctx().input(|i| i.viewport().fullscreen.unwrap_or(false)) {
                            0.0
                        } else {
                            70.0
                        },
                    );
                    let on_show = !self.show_settings && !self.show_remote && !self.show_pco;
                    let mut items = vec![ToolItem::new(
                        egui::include_image!("../assets/icons/fs_play.svg"),
                        "Show",
                        on_show && !self.edit_mode,
                    )];
                    if self.shows(Panel::SongEditor) {
                        items.push(
                            ToolItem::new(
                                egui::include_image!("../assets/icons/fs_edit.svg"),
                                "Edit",
                                on_show && self.edit_mode,
                            )
                            .enabled(self.selected.is_some() && !self.practice_active()),
                        );
                    }
                    let r = toolbar_group(ui, &items);
                    if r[0].clicked() {
                        self.leave_pages();
                        self.leave_slide_editor();
                    }
                    if r.get(1).is_some_and(egui::Response::clicked) {
                        self.leave_pages();
                        self.try_enter_edit_mode();
                    }
                    for slot in toolbar_left_slots(
                        self.presenter_mode(),
                        self.shows(Panel::ShowLookEditing),
                        self.shows(Panel::Settings),
                    ) {
                        match slot {
                            ToolbarSlot::Theme => {
                                let r = toolbar_group(
                                    ui,
                                    &[ToolItem::new(
                                        egui::include_image!("../assets/icons/fs_templates.svg"),
                                        "Theme",
                                        self.theme_editor.is_some(),
                                    )],
                                );
                                egui::Popup::menu(&r[0])
                                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                                    .show(|ui| self.theme_popover(ui));
                            }
                            ToolbarSlot::Plan => {
                                let pco_plans_open = self.pco_status == PcoStatus::LoggedIn
                                    && !self.library_hidden
                                    && !self.pco_sidebar.section_collapsed
                                    && !self.show_settings;
                                let pco_settings_open = self.pco_status != PcoStatus::LoggedIn
                                    && self.show_settings
                                    && self.settings_tab == SettingsTab::PlanningCenter;
                                let r = toolbar_group(
                                    ui,
                                    &[ToolItem::new(
                                        egui::include_image!("../assets/icons/fs_calendar.svg"),
                                        "Plan",
                                        pco_plans_open || pco_settings_open,
                                    )],
                                );
                                if r[0].clicked() {
                                    self.open_planning_center();
                                }
                            }
                            ToolbarSlot::More => {
                                let r = toolbar_group(
                                    ui,
                                    &[ToolItem::new(
                                        egui::include_image!("../assets/icons/fs_more.svg"),
                                        "More",
                                        false,
                                    )],
                                );
                                egui::Popup::menu(&r[0])
                                    .style(mac_menu_style)
                                    .show(|ui| self.more_menu(ui));
                            }
                        }
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if self.shows(Panel::Settings) {
                            let r = toolbar_group(
                                ui,
                                &[ToolItem::new(
                                    egui::include_image!("../assets/icons/fs_settings.svg"),
                                    "Settings",
                                    self.show_settings,
                                )],
                            );
                            if r[0].clicked() {
                                self.show_settings = !self.show_settings;
                            }
                        }
                        if let Some(mode) = mode_chip(ui, self.app_mode) {
                            self.set_app_mode(mode);
                        }
                        if toolbar_light(ui, !self.stage.screens.is_empty(), "Stage") {
                            if self.stage.screens.is_empty() {
                                self.try_open_stage();
                            } else {
                                self.stage.close_all();
                            }
                        }
                        if toolbar_light(ui, self.practice_active(), "Practice") {
                            self.toggle_practice();
                        }
                        let now = std::time::Instant::now();
                        let audience_on = !self.outputs.is_empty();
                        if !audience_on {
                            self.audience_arm.disarm();
                        }
                        let armed = self.audience_arm.is_armed(now);
                        if let Some(left) = self.audience_arm.remaining(now) {
                            ui.ctx().request_repaint_after(left);
                        }
                        if audience_light(ui, audience_on, armed) {
                            audience_light_clicked = true;
                        }
                        // Live Smart control stays in the toolbar; its setup lives in Settings.
                        if self.shows(Panel::Smart) && self.smart.engine.settings.enabled {
                            let listening = self.smart.stt.listener.is_some();
                            if toolbar_light_colored(ui, listening, "Listen", theme::SYS_ORANGE) {
                                self.smart_live_toggle_listening();
                            }
                        }
                    });
                });
            });
        self.update_available_banner(ui);
        self.live_video_failure_banner(ui);
        if audience_light_clicked {
            self.audience_light_press(std::time::Instant::now());
        }
        if self.shows(Panel::AdminShortcuts) {
            self.admin_strip(ui);
        }
        if self.shows(Panel::BigLiveControls) && !self.edit_mode {
            self.presenter_controls(ui);
        }

        // Right column (preview, transport, outputs) runs the full height, like
        // ProPresenter's; the media drawer below spans only the left and center columns.
        if !self.edit_mode {
            let right_panel_frame = egui::Frame::new().fill(theme::DETAIL_BG);
            egui::Panel::right("preview_panel_v5")
                .resizable(true)
                .default_size(330.0)
                .min_size(260.0)
                .max_size(460.0)
                .frame(right_panel_frame)
                .show(ui, |ui| {
                    self.show_right_panel(ui);
                });
        }
        self.refresh_plan_live_show(None);

        // FreeShow's real layout (`MainLayout.svelte`): the Media/Shows drawer is a
        // full-width panel across the *bottom* of the window (`Drawer.svelte`), not nested
        // in the left sidebar. Declared here, after the top bar and before the left/right
        // side panels, so egui reserves its height from the bottom and the side panels fill
        // the space above it.
        // Default to ~30% of the window so compact windows keep room for the slide
        // grid; collapsed, only the tab row remains.
        let drawer_default = (ui.available_height() * 0.3).clamp(130.0, 260.0);
        let drawer = if self.drawer_collapsed {
            egui::Panel::bottom("drawer_collapsed")
                .resizable(false)
                .exact_size(28.0)
        } else if self.drawer_tab == DrawerTab::Visuals {
            egui::Panel::bottom("drawer_visuals")
                .resizable(true)
                .default_size(drawer_default.max(370.0))
                .min_size(260.0)
                .max_size((ui.available_height() * 0.6).max(220.0))
        } else if self.drawer_tab == DrawerTab::Resolume {
            egui::Panel::bottom("drawer_resolume")
                .resizable(true)
                .default_size(330.0)
                .min_size(220.0)
                .max_size((ui.available_height() * 0.6).max(220.0))
        } else if self.drawer_tab == DrawerTab::Smart {
            egui::Panel::bottom("drawer_smart")
                .resizable(true)
                .default_size(drawer_default.max(224.0))
                .min_size(210.0)
                .max_size((ui.available_height() * 0.5).max(210.0))
        } else {
            egui::Panel::bottom("drawer_v2")
                .resizable(true)
                // Tall enough for one row of show cards above the Filter bar.
                .default_size(drawer_default.max(190.0))
                .min_size(100.0)
                .max_size((ui.available_height() * 0.5).max(100.0))
        };
        if self.stage.editor.is_none() && self.theme_editor.is_none() && !self.screens.open {
            drawer
                .frame(egui::Frame::new().fill(theme::MAIN_BG))
                .show(ui, |ui| {
                    self.show_drawer_panel(ui);
                });
        }

        let mut clicked: Option<usize> = None;
        let mut plan_action: Option<(String, plan_panel::PlanAction)> = None;
        let mut media_banner_action: Option<media_check::BannerAction> = None;
        let mut pco_check: Option<String> = None;
        let mut template_to_use: Option<String> = None;
        // Left panel = FreeShow's Projects/Library outline (the `<Projects />` in its
        // left `Resizeable`), filling the full height of the column.
        if self.edit_mode {
            egui::Panel::left("editor_sidebar")
                .resizable(true)
                .default_size(224.0)
                .min_size(175.0)
                .max_size(340.0)
                .frame(egui::Frame::new().fill(theme::DETAIL_BG).inner_margin(8.0))
                .show(ui, |ui| self.editor_sidebar(ui));
        } else if !self.library_hidden {
            egui::Panel::left("library_v5").resizable(true).default_size(250.0).min_size(190.0).max_size(420.0)
            .frame(egui::Frame::new().fill(theme::SOURCE_BG).inner_margin(egui::Margin { left: 0, right: 0, top: 4, bottom: 0 })).show(ui, |ui| {
            self.library_width = ui.max_rect().width();
            if self.paths.is_err() {
                ui.weak("The library folder is not available.");
                return;
            }
            // --- sources: LIBRARY (show categories) and PLAYLIST (plans) ---
            let sources_h = (ui.available_height() * 0.45).max(140.0);
            egui::ScrollArea::vertical().id_salt("sidebar_sources").max_height(sources_h).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let library_add = self.shows(Panel::LibraryEditing).then_some("New category");
                if sidebar_heading(ui, "Categories", library_add) {
                    self.open_new_entry(NewEntryKind::Category);
                }
                self.new_entry_form(ui, NewEntryKind::Category);
                let mut categories: Vec<String> = self
                    .listings
                    .iter()
                    .map(|listing| listing.category.clone().unwrap_or_default())
                    .collect();
                categories.extend(self.library_categories.clone());
                categories.sort_by_key(|category| category_display_label(category).to_lowercase());
                categories.dedup_by(|a, b| same_category(a, b));
                let on_library = self.library_tab == LibraryTab::Library;
                if source_row(ui, on_library && self.library_category.is_none(), egui::include_image!("../assets/icons/fs_show.svg"), "Default", Some(self.listings.len())) {
                    self.library_tab = LibraryTab::Library;
                    self.library_category = None;
                }
                for category in &categories {
                    let count = self
                        .listings
                        .iter()
                        .filter(|listing| {
                            same_category(
                                listing.category.as_deref().unwrap_or_default(),
                                category,
                            )
                        })
                        .count();
                    let label = category_display_label(category);
                    let selected_response = source_row_response(ui, on_library && self.library_category.as_deref().is_some_and(|selected| same_category(selected, category)), egui::include_image!("../assets/icons/fs_project.svg"), &label, Some(count));
                    let category_name = category.clone();
                    let is_admin = self.app_mode == AppMode::Admin;
                    if self.shows(Panel::LibraryEditing) {
                        selected_response.context_menu(|ui| {
                            if same_category(&category_name, "") {
                                ui.label("Unlabeled is built in and cannot be deleted.");
                            } else if count == 0 {
                                if ui.button("Delete category…").clicked() {
                                    self.request_delete_category(&category_name, 0);
                                    ui.close();
                                }
                            } else if is_admin {
                                if ui.button(format!("Delete category and {count} items…")).clicked() {
                                    self.request_delete_category(&category_name, count);
                                    ui.close();
                                }
                            } else {
                                ui.add_enabled(false, egui::Button::new("Category must be empty to delete"));
                                ui.label("Switch to Admin mode to force-delete its items.");
                            }
                        });
                    }
                    if selected_response.clicked() {
                        self.library_tab = LibraryTab::Library;
                        self.library_category = Some(category.clone());
                    }
                }
                ui.add_space(6.0);
                if self.projects.is_none() { return; } // SERVICE
                ui.add_space(2.0);
                let collection_add = self.shows(Panel::LibraryEditing).then_some("New collection");
                if sidebar_heading(ui, "Collections", collection_add) {
                    self.open_new_entry(NewEntryKind::Playlist);
                }
                self.new_entry_form(ui, NewEntryKind::Playlist);
                if let Some(drop) = self.show_plan_groups(ui) { plan_action = Some(drop); }
                let Some(projects_file) = &self.projects else { return }; // SERVICE
                // ProPresenter "New Collection from Template"
                if !projects_file.project_templates.is_empty() && self.shows(Panel::PlanEditing) {
                    let mut templates: Vec<(&String, &canticle_model::Project)> = projects_file.project_templates.iter().collect();
                    templates.sort_by(|a, b| a.1.name.cmp(&b.1.name));
                    let listed: Vec<(String, String)> = templates.iter().map(|(id, t)| ((*id).clone(), t.name.clone())).collect();
                    ui.horizontal(|ui| {
                        ui.add_space(10.0);
                        egui::ComboBox::from_id_salt("plan_from_template").selected_text("New from template…").width(ui.available_width() - 10.0).show_ui(ui, |ui| {
                            for (id, template) in templates {
                                if ui.selectable_label(false, &template.name).on_hover_text("Uses the name typed in the new collection field, or the template name").clicked() {
                                    plan_action = Some((String::new(), plan_panel::PlanAction::Select(usize::MAX)));
                                    template_to_use = Some(id.clone());
                                }
                            }
                        });
                    });
                    if let Some(action) = plan_panel::template_manager(ui, &listed, &mut self.plan_panel) {
                        plan_action = Some((String::new(), action));
                    }
                }
                self.pco_sidebar(ui);
            });

            // --- items header bar: "N ITEMS" + new ---
            let search = library_search::LibrarySearch::new(&self.library_query, &self.song_numbers.index); // NUMBERS
            let on_plans = self.library_tab == LibraryTab::Plans && self.selected_plan.is_some();
            let plan = if on_plans { self.selected_plan.as_ref().and_then(|id| self.projects.as_ref()?.projects.get(id).map(|p| (id.clone(), p.clone()))) } else { None };
            let category_filter = (self.library_tab == LibraryTab::Library)
                .then(|| self.library_category.clone())
                .flatten();
            let show_matches = move |l: &ShowListing| (category_filter.as_deref().is_none_or(|category| same_category(category, l.category.as_deref().unwrap_or_default())))
                && (search.is_empty() || search.matches(&l.id, &l.name));
            let count = match &plan {
                Some((_, p)) => p.shows.iter().filter(|e| !e.is_header()).count(),
                None => self.listings.iter().filter(|l| show_matches(l)).count(),
            };
            let (bar, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 27.0), egui::Sense::hover());
            ui.painter().rect_filled(bar, 0.0, theme::BAR_BG);
            ui.painter().text(bar.left_center() + egui::vec2(8.0, 0.0), egui::Align2::LEFT_CENTER, plan_panel::item_count(count).to_uppercase(), egui::FontId::new(10.5, egui::FontFamily::Name("bold".into())), egui::Color32::from_gray(0xd8));
            let plus = egui::Rect::from_center_size(bar.right_center() - egui::vec2(16.0, 0.0), egui::vec2(22.0, 22.0));
            // The plan editor has its own Add item action.
            if self.shows(Panel::LibraryEditing) && plan.is_none() {
                let plus_resp = ui.interact(plus, ui.scope_id().with("sidebar_new"), egui::Sense::click());
                let plus_resp = named_button(ui, plus_resp, "New item");
                plus_glyph(ui, plus.center(), 5.5, if plus_resp.hovered() { theme::TEXT_PRIMARY } else { theme::TEXT_SECONDARY });
                if plus_resp.clicked() {
                    self.open_new_entry(NewEntryKind::Show);
                }
                self.new_entry_form(ui, NewEntryKind::Show);
            }
            if let Some(message) = &self.library_message {
                ui.horizontal_wrapped(|ui| { ui.add_space(8.0); ui.colored_label(message.color(), &message.text); });
            }

            // --- items list ---
            let list_h = (ui.available_height() - BOTTOM_BAR_H).max(60.0);
            let list_rect = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), list_h));
            ui.painter().rect_filled(list_rect, 0.0, theme::DETAIL_BG);
            // Pre-service warnings sit above the order in their own capped scroll area.
            if plan.is_some() {
                egui::Frame::new().inner_margin(egui::Margin::symmetric(6, 0)).show(ui, |ui| {
                    if let Some(action) = media_check::sidebar_banner(ui, &self.media_check, self.shows(Panel::LibraryEditing), list_h) {
                        media_banner_action = Some(action);
                    }
                });
            }
            let order_h = (list_rect.bottom() - ui.cursor().top()).max(0.0);
            egui::ScrollArea::vertical().id_salt("sidebar_items").max_height(order_h).min_scrolled_height(0.0).auto_shrink([false, false]).show(ui, |ui| {
                match &plan {
                    Some((plan_id, project)) => {
                        self.plan_panel.pco_status = self.pco_updates.get(plan_id.as_str()).copied();
                        let logged_in = self.pco_token.is_some();
                        if project.origin.as_deref() == Some("pco") && (self.plan_panel.pco_status.is_none() || (logged_in && self.plan_panel.pco_status == Some(PcoPlanStatus::LoggedOut))) {
                            pco_check = Some(plan_id.clone());
                        }
                        let plan_editing = self.shows(Panel::PlanEditing);
                        egui::Frame::new().inner_margin(egui::Margin::symmetric(6, 0)).show(ui, |ui| {
                            let live_entry = self.validated_live_plan_entry(plan_id);
                            let next_entry = self.next_plan_entry();
                            if let Some(action) = plan_panel::show(ui, plan_id, project, self.selected_plan_entry, &mut self.plan_panel, &self.listings, self.selected, self.plan_live_show.as_deref(), live_entry, next_entry, plan_editing) {
                                plan_action = Some((plan_id.clone(), action));
                            }
                        });
                    }
                    None => {
                        if self.listings.is_empty() {
                            ui.horizontal_wrapped(|ui| { ui.add_space(10.0); ui.weak(if self.shows(Panel::LibraryEditing) { "No items yet. Use + above, or import from Settings." } else { "No items yet." }); });
                        }
                        let mut delete_item: Option<(String, String)> = None;
                        for (i, listing) in self.listings.iter().enumerate() {
                            if !show_matches(listing) { continue; }
                            let row = item_row(ui, self.selected == Some(i), Some(category_icon::category_icon(listing.category.as_deref())), &self.song_numbers.label(&listing.id, &listing.name), &listing.category.as_deref().filter(|c| !c.is_empty()).map(category_display_label).unwrap_or_default());
                            row.dnd_set_drag_payload(plan_panel::ShowDrag(i));
                            self.library_row_languages_menu(&row, &listing.id, &listing.name, &mut delete_item); // LANGUAGES
                            if row.clicked() {
                                clicked = Some(i);
                            }
                        }
                        if let Some((id, name)) = delete_item {
                            self.request_delete_item(&id, &name);
                        }
                    }
                }
            });

            // --- filter ---
            let (row, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), BOTTOM_BAR_H), egui::Sense::hover());
            ui.painter().rect_filled(row, 0.0, theme::MAIN_BG);
            let focus = std::mem::take(&mut self.focus_filter);
            let filter = filter_field(ui, row.shrink2(egui::vec2(4.0, 4.0)), &mut self.library_query, "library_filter", focus);
            if let Some(i) = self.song_number_enter(&filter) { clicked = Some(i); } // NUMBERS
        });
        }

        if let Some(plan) = pco_check {
            self.check_pco_update(&plan);
        }
        if let Some(template) = template_to_use {
            self.create_plan_from_template(&template);
        } else if let Some((plan, action)) = plan_action.filter(|(_, action)| {
            // Presenter runs the plan but never changes it, even from a stray drop.
            self.shows(Panel::PlanEditing)
                || (action.undo_label().is_none()
                    && !matches!(action, plan_panel::PlanAction::UpdateFromPco))
        }) {
            if let Some(show) = self.apply_plan_action(&plan, action) {
                clicked = Some(show);
            }
        }
        if let Some(action) = media_banner_action {
            self.apply_media_banner_action(ui.ctx(), action);
        }

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme::MAIN_BG)
                    .inner_margin(egui::Margin {
                        left: 12,
                        right: 12,
                        top: 12,
                        bottom: 0,
                    }),
            )
            .show(ui, |ui| {
                if !self.edit_mode {
                    self.show_editor_error(ui);
                }
                if let Err(e) = &self.paths {
                    ui.colored_label(
                        theme::SYS_RED,
                        format!("Could not find the Canticle library folders: {e}"),
                    );
                } else if self.theme_editor.is_some() {
                    self.show_theme_editor(ui);
                } else if self.stage.editor.is_some() {
                    self.show_stage_editor(ui);
                } else if self.screens.open {
                    self.show_configure_screens(ui);
                } else if self.show_remote {
                    self.show_remote_panel(ui);
                } else if let Some(plan_id) = self.continuous_plan_id() {
                    self.show_plan_center(ui, &plan_id);
                } else if self.selected.is_none() {
                    let area = ui.available_rect_before_wrap();
                    if self.shows(Panel::LibraryEditing) {
                        let tile = egui::Rect::from_center_size(
                            area.center() - egui::vec2(0.0, 30.0),
                            egui::vec2(100.0, 100.0),
                        );
                        let resp = ui.interact(
                            tile,
                            ui.scope_id().with("new_presentation"),
                            egui::Sense::click(),
                        );
                        ui.painter().rect_filled(
                            tile,
                            10.0,
                            if resp.hovered() {
                                egui::Color32::from_gray(0x42)
                            } else {
                                egui::Color32::from_gray(0x37)
                            },
                        );
                        plus_glyph(ui, tile.center(), 16.0, egui::Color32::WHITE);
                        ui.painter().text(
                            egui::pos2(tile.center().x, tile.bottom() + 14.0),
                            egui::Align2::CENTER_CENTER,
                            "New item",
                            egui::FontId::proportional(13.5),
                            theme::TEXT_PRIMARY,
                        );
                        if self.listings.is_empty() {
                            ui.painter().text(
                                egui::pos2(tile.center().x, tile.bottom() + 36.0),
                                egui::Align2::CENTER_CENTER,
                                "or import items from Settings",
                                egui::FontId::proportional(12.0),
                                theme::TEXT_SECONDARY,
                            );
                        }
                        if named_button(ui, resp, "New item").clicked() {
                            self.open_new_entry(NewEntryKind::Show);
                        }
                    } else {
                        // Presenter has no item creation controls.
                        ui.painter().text(
                            area.center() - egui::vec2(0.0, 30.0),
                            egui::Align2::CENTER_CENTER,
                            "Choose an item or a service plan to present",
                            egui::FontId::proportional(13.5),
                            theme::TEXT_SECONDARY,
                        );
                    }
                    ui.allocate_rect(
                        egui::Rect::from_min_max(
                            area.min,
                            egui::pos2(area.max.x, area.max.y - BOTTOM_BAR_H),
                        ),
                        egui::Sense::hover(),
                    );
                    self.center_bottom_bar(ui);
                } else {
                    if self.edit_mode && self.editbox.is_some() {
                        self.show_slide_editor(ui);
                    } else {
                        self.show_center_panel(ui);
                    }
                }
                let area = ui.max_rect();
                self.smart_action_pill(ui, area);
            });
        self.import_window_drop(ui.ctx()); // IMPORT
        self.show_timing_window(ui.ctx()); // SERVICE
        self.sermon_window(ui.ctx());
        self.song_languages_window(ui.ctx());
        self.show_cue_window(ui.ctx());
        self.song_numbers_tick(ui.ctx()); // NUMBERS
        self.settings_window(&ui.ctx().clone());
        self.about_window(&ui.ctx().clone());
        self.help_panel_tick(&ui.ctx().clone());
        self.help_window(&ui.ctx().clone());
        self.practice_windows(ui);

        if let Some(i) = clicked {
            if self.flush_editor_or_set_aside(false) {
                self.edit_mode = false;
                self.select(i);
            }
        }

        self.plan_history_shortcuts(ui.ctx());
        self.handle_show_clear_all(ui, esc_pressed, esc_guard);
        self.tick_countdowns(ui.ctx()); // SERVICE
        self.tick_auto_advance(ui.ctx()); // SERVICE
        plan_panel::paint_drag_pill(ui.ctx(), &self.listings);

        // real native viewports (actual OS windows via eframe/winit, not embedded panels)
        // - each independently shows whatever the Preview panel assigned it
        let output_ctx = ui.ctx().clone();
        let target_format = self.output_target_format;
        let visuals = &self.visuals_tick(&output_ctx);
        let override_slide_backgrounds = self.visuals_deck.override_slide_backgrounds;
        let now = std::time::Instant::now();
        let mut expired_transitions: Vec<usize> = Vec::new();
        let mut closed_outputs = Vec::new();
        let identifying = self.screens.identifying();
        if identifying {
            output_ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        let test_overlay = self.screen_test.clone();
        let ndi_viewport = self.ndi_output_viewport(); // NDI
        let stage_frame = self.stage_frame();
        let hosted = self.sync_output_process(&output_ctx, visuals, stage_frame.as_ref());
        // macOS: windows that may need holding over their whole display.
        let mut shown = Vec::new();
        for (output_index, output) in self.outputs.iter().enumerate() {
            if !self.allow_output(practice::OutputPath::AudienceWindow) {
                break;
            }
            let viewport_id = output.id;
            if output
                .transition
                .as_ref()
                .is_some_and(|t| now.duration_since(t.started) >= t.duration)
            {
                expired_transitions.push(output_index);
            }
            let screen_index = self.screens.index_of(&output.screen);
            let config = screen_index
                .map(|n| self.screens.screens[n].clone())
                .unwrap_or_default();
            // Virtual: logical output only — painted in the operator preview.
            if hosted || config.is_virtual() {
                continue;
            }
            let screen_index = screen_index.unwrap_or(output_index);
            let title = self.output_title(output, &config.name);
            let builder = match self.output_placements.get(&viewport_id) {
                Some(p) => {
                    shown.push((title.clone(), p.clone()));
                    p.builder(title)
                }
                None => egui::ViewportBuilder::default()
                    .with_title(title)
                    .with_inner_size([960.0, 540.0]),
            };
            let ndi = &mut self.ndi_output; // NDI
            let test_overlay = test_overlay.clone();
            let closed =
                output_ctx.show_viewport_immediate(viewport_id, builder, move |ui, class| {
                    // NDI
                    output_view::paint_live(
                        ui,
                        ui.max_rect(),
                        output,
                        target_format,
                        output_resource_key(viewport_id),
                        visuals,
                        override_slide_backgrounds,
                    );
                    screen_test::paint_on_output(
                        &test_overlay,
                        ui,
                        ui.max_rect(),
                        &config.id,
                        &config.name,
                    );
                    if identifying {
                        screens::paint_identify(ui, ui.max_rect(), screen_index, &config);
                    }
                    let closed = ui.input(|i| i.viewport().close_requested()); // NDI
                    if ndi_viewport == Some(viewport_id)
                        && class == egui::ViewportClass::Immediate
                        && !closed
                    {
                        ndi.capture_viewport(
                            ui.ctx(),
                            output,
                            visuals,
                            override_slide_backgrounds,
                            identifying,
                            screen_index,
                            &config,
                            test_overlay.pattern_on(&config.id),
                        );
                    } // NDI
                    closed // NDI
                });
            if closed {
                closed_outputs.push(output_index);
            }
        }
        for i in expired_transitions {
            self.outputs[i].transition = None;
        }
        if let Some(frame) = stage_frame {
            self.show_stage_windows(&output_ctx, &frame, hosted, target_format, &mut shown);
        }
        if !hosted {
            cover_display::apply(&shown, cover_display::operator_position(&output_ctx));
        }
        for index in closed_outputs.into_iter().rev() {
            self.outputs.remove(index);
        }
        self.refresh_plan_live_show(None);
        let next_preview = self.preview_output_index().map(|i| self.outputs[i].id);
        // Release next frame, after callbacks queued by this frame have finished.
        if previous_preview != next_preview {
            self.pending_resource_release
                .push(output_view::preview_resource_key(previous_preview));
        }
        for id in previous_output_ids {
            if !self.outputs.iter().any(|o| o.id == id) {
                self.pending_resource_release.push(output_resource_key(id));
            }
        }
        if !self.screens.open {
            self.pending_resource_release
                .push(egui::Id::unique("look_preview").value());
        }
        let live_stage_previews = self.stage.screens.len();
        for n in live_stage_previews..self.stage_preview_slots {
            self.pending_resource_release
                .push(egui::Id::unique(("stage_screen_preview", n)).value());
        }
        self.stage_preview_slots = live_stage_previews;
        if self.editor_dirty
            && self.editor_error.is_none()
            && self
                .editor_save_at
                .is_some_and(|deadline| std::time::Instant::now() >= deadline)
        {
            self.flush_editor();
        }
        if let Some(capture) = &mut self.capture {
            capture.update(ui.ctx());
        }
        self.show_pending_delete_dialog(ui.ctx());
        self.show_ai_confirm_dialog(ui.ctx());
        self.show_live_resume_dialog(ui.ctx());
        self.show_quit_confirm_dialog(ui.ctx()); // OUTPUT PROCESS
                                                 // For next frame's Esc guard (see `show_keys::EscState`).
        self.esc_state.end_frame(
            ui.ctx().text_edit_focused(),
            show_keys::overlay_open(ui.ctx()),
        );
        self.sync_display_sleep();
        self.sync_screens_claim(ui.ctx());
    }
}

mod theme {
    //! Canticle neutral-dark tokens (CEO-approved mockup).
    //!
    //! Neutral-dark control palette: macOS 27 kit structure (label hierarchy, translucent
    //! fills) with graphite chrome. Color is reserved for status (LIVE, Audience on).
    use eframe::egui::Color32;

    /// Toolbar.
    pub const HEADER_BG: Color32 = Color32::from_rgb(0x1c, 0x1c, 0x1e);
    /// Toolbar button pills (white @ ~7%, premultiplied).
    pub const PILL: Color32 = Color32::from_rgba_premultiplied(18, 18, 18, 18);
    /// Sidebar source lists (LIBRARY / PLAYLIST, the media sidebar).
    pub const SOURCE_BG: Color32 = Color32::from_rgb(0x1c, 0x1c, 0x1e);
    /// A selected sidebar source (white @ ~10%).
    pub const SOURCE_SELECTED: Color32 = Color32::from_rgba_premultiplied(26, 26, 26, 26);
    /// The item list and the right column.
    pub const DETAIL_BG: Color32 = Color32::from_rgb(0x1c, 0x1c, 0x1e);
    /// "N ITEMS" header and the transport mode bar.
    pub const BAR_BG: Color32 = Color32::from_rgb(0x16, 0x16, 0x17);
    /// Center area and the media bin.
    pub const MAIN_BG: Color32 = Color32::from_rgb(0x16, 0x16, 0x17);
    /// Separators and raised fills (white @ ~7%).
    pub const PRIMARY_LIGHTER: Color32 = Color32::from_rgba_premultiplied(18, 18, 18, 18);
    /// Deepest surface: the clear strip, the Screen bar, the media bin header.
    pub const PRIMARY_DARKEST: Color32 = Color32::from_rgb(0x10, 0x10, 0x11);
    /// Search/filter fields.
    pub const FIELD_BG: Color32 = Color32::from_rgb(0x10, 0x10, 0x11);
    /// Right-panel tab bar and its dividers.
    pub const TAB_BAR: Color32 = Color32::from_rgba_premultiplied(18, 18, 18, 18);
    pub const TAB_DIVIDER: Color32 = Color32::from_rgba_premultiplied(20, 20, 20, 20);
    /// Big square "+" tiles (New item, Add Macro).
    pub const TILE: Color32 = Color32::from_rgba_premultiplied(18, 18, 18, 18);
    pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xd8, 0xd8, 0xdc);
    /// Secondary label ≈ white @ 55% (macOS 27 secondaryLabel).
    pub const TEXT_SECONDARY: Color32 = Color32::from_rgba_premultiplied(140, 140, 140, 140);
    /// Section labels and footnotes ≈ white @ 25% (tertiaryLabel).
    pub const TEXT_TERTIARY: Color32 = Color32::from_rgba_premultiplied(64, 64, 64, 64);
    /// Placeholder / disabled glyphs ≈ white @ 10% (quaternaryLabel).
    #[allow(dead_code)]
    pub const TEXT_QUATERNARY: Color32 = Color32::from_rgba_premultiplied(26, 26, 26, 26);
    /// Graphite chrome accent (not Apple blue).
    pub const ACCENT: Color32 = Color32::from_rgb(0xa1, 0xa1, 0xa6);
    /// Selected list rows and slides (white @ ~10%).
    pub const SELECTION: Color32 = Color32::from_rgba_premultiplied(26, 26, 26, 26);
    /// Stronger fill ≈ white @ 12%.
    pub const FILL_STRONG: Color32 = Color32::from_rgba_premultiplied(31, 31, 31, 31);
    pub const CUE_STROKE_DARK: Color32 = Color32::from_rgba_premultiplied(20, 20, 20, 20);
    // Apple system colors, dark appearance — status only.
    pub const SYS_GREEN: Color32 = Color32::from_rgb(48, 209, 88);
    pub const SYS_RED: Color32 = Color32::from_rgb(255, 66, 69);
    pub const SYS_ORANGE: Color32 = Color32::from_rgb(255, 146, 48);
    pub const SYS_YELLOW: Color32 = Color32::from_rgb(255, 214, 0);
    /// Menus and popovers: a raised dark surface with a hairline edge, like AppKit menus.
    pub const MENU_BG: Color32 = Color32::from_rgb(0x23, 0x23, 0x25);
    pub const MENU_EDGE: Color32 = Color32::from_rgba_premultiplied(26, 26, 26, 26);
    /// Hairline separators ≈ white @ 8%.
    pub const SEPARATOR: Color32 = Color32::from_rgba_premultiplied(20, 20, 20, 20);
    /// System Settings-style grouped form box.
    pub const GROUP_BG: Color32 = Color32::from_rgb(0x1c, 0x1c, 0x1e);
    /// Quiet hover wash ≈ white @ 6%.
    pub const HOVER: Color32 = Color32::from_rgba_premultiplied(15, 15, 15, 15);
}

/// Use the macOS system font (what ProPresenter uses) at regular and bold weights, and
/// register the "bold" family the UI asks for. Falls back to egui's font when SF is missing.
fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let fallback = fonts
        .families
        .get(&egui::FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let mut bold = fallback.clone();
    if let Ok(bytes) = std::fs::read("/System/Library/Fonts/SFNS.ttf") {
        let blob: std::sync::Arc<dyn AsRef<[u8]> + Send + Sync> = std::sync::Arc::new(bytes);
        let weight = |w: f32| egui::FontTweak {
            coords: egui::epaint::text::VariationCoords::new([(b"wght", w)]),
            ..Default::default()
        };
        fonts.font_data.insert(
            "sf".into(),
            std::sync::Arc::new(egui::FontData::from_blob(blob.clone(), 0).tweak(weight(400.0))),
        );
        fonts.font_data.insert(
            "sf-bold".into(),
            std::sync::Arc::new(egui::FontData::from_blob(blob, 0).tweak(weight(650.0))),
        );
        if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
            family.insert(0, "sf".into());
        }
        bold.insert(0, "sf-bold".into());
    }
    fonts
        .families
        .insert(egui::FontFamily::Name("bold".into()), bold);
    ctx.set_fonts(fonts);
    canticle_app::slide_fonts::install(ctx);
}

fn freeshow_visuals() -> egui::Visuals {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = theme::MAIN_BG;
    visuals.window_fill = theme::HEADER_BG;
    visuals.extreme_bg_color = theme::PRIMARY_DARKEST;
    visuals.faint_bg_color = theme::PRIMARY_LIGHTER;
    visuals.override_text_color = Some(theme::TEXT_PRIMARY);
    visuals.hyperlink_color = egui::Color32::from_rgb(0xc7, 0xc7, 0xcc);
    visuals.selection.bg_fill = theme::SELECTION;
    visuals.selection.stroke.color = theme::TEXT_PRIMARY;
    visuals.widgets.noninteractive.bg_fill = theme::HEADER_BG;
    visuals.widgets.noninteractive.weak_bg_fill = theme::HEADER_BG;
    visuals.widgets.inactive.bg_fill = theme::PRIMARY_LIGHTER;
    visuals.widgets.inactive.weak_bg_fill = theme::PRIMARY_LIGHTER;
    visuals.widgets.hovered.bg_fill = theme::HOVER;
    visuals.widgets.hovered.weak_bg_fill = theme::HOVER;
    visuals.widgets.active.bg_fill = theme::FILL_STRONG;
    visuals.widgets.active.weak_bg_fill = theme::FILL_STRONG;
    visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(5);
    visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(5);
    visuals.widgets.active.corner_radius = egui::CornerRadius::same(5);
    // macOS rounds floating windows and menus generously (HIG window/menu art).
    visuals.window_corner_radius = egui::CornerRadius::same(12);
    visuals.menu_corner_radius = egui::CornerRadius::same(10);
    visuals.window_stroke = egui::Stroke::new(1.0, theme::MENU_EDGE);
    visuals.window_shadow = egui::Shadow {
        offset: [0, 12],
        blur: 36,
        spread: 0,
        color: egui::Color32::from_black_alpha(110),
    };
    visuals.popup_shadow = egui::Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: egui::Color32::from_black_alpha(90),
    };
    visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, theme::SEPARATOR);
    visuals
}

/// macOS text styles (HIG "Typography": Body 13, Callout 12, Subheadline 11, Title 2 17).
fn mac_text_styles(ctx: &egui::Context) {
    ctx.global_style_mut(|style| {
        use egui::{FontFamily, FontId, TextStyle};
        style.text_styles = [
            (
                TextStyle::Small,
                FontId::new(11.0, FontFamily::Proportional),
            ),
            (TextStyle::Body, FontId::new(13.0, FontFamily::Proportional)),
            (
                TextStyle::Button,
                FontId::new(13.0, FontFamily::Proportional),
            ),
            (
                TextStyle::Heading,
                FontId::new(17.0, FontFamily::Name("bold".into())),
            ),
            (
                TextStyle::Monospace,
                FontId::new(12.0, FontFamily::Monospace),
            ),
        ]
        .into();
        style.spacing.menu_margin = egui::Margin::same(5);
    });
}

/// AppKit-style menus: 22pt rows inset in a rounded panel, the hovered row filled with
/// a translucent wash and primary text, hairline separators, shortcuts right-aligned.
pub(crate) fn mac_menu_style(style: &mut egui::Style) {
    egui::containers::menu::menu_style(style);
    style.spacing.button_padding = egui::vec2(9.0, 3.0);
    style.spacing.interact_size.y = 22.0;
    style.spacing.item_spacing.y = 0.0;
    style.spacing.menu_margin = egui::Margin::same(5);
    let v = &mut style.visuals;
    v.window_fill = theme::MENU_BG;
    v.window_stroke = egui::Stroke::new(1.0, theme::MENU_EDGE);
    v.menu_corner_radius = egui::CornerRadius::same(10);
    v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, theme::SEPARATOR);
    for w in [
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = egui::CornerRadius::same(5);
        w.expansion = 0.0;
    }
    v.widgets.hovered.weak_bg_fill = theme::HOVER;
    v.widgets.hovered.bg_fill = theme::HOVER;
    v.widgets.hovered.fg_stroke.color = theme::TEXT_PRIMARY;
    v.widgets.active.weak_bg_fill = theme::SELECTION;
    v.widgets.open.weak_bg_fill = theme::SELECTION;
    v.widgets.open.fg_stroke.color = theme::TEXT_PRIMARY;
    v.override_text_color = None;
    v.widgets.inactive.fg_stroke.color = theme::TEXT_PRIMARY;
}

/// A top-level menu button whose menu uses [`mac_menu_style`].
pub(crate) fn mac_menu_button<'a, R>(
    ui: &mut egui::Ui,
    title: impl egui::IntoAtoms<'a>,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::Response {
    egui::containers::menu::MenuButton::new(title)
        .config(egui::containers::menu::MenuConfig::new().style(mac_menu_style))
        .ui(ui, add)
        .0
}

/// How often held set-aside edits are retried.
const PENDING_RECOVERY_RETRY: std::time::Duration = std::time::Duration::from_secs(30);

fn write_recovery(path: &std::path::Path, record: &serde_json::Value) -> anyhow::Result<()> {
    anyhow::ensure!(
        !path.as_os_str().is_empty(),
        "no library folder to keep it in"
    );
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    canticle_store::save_json(path, record)
}

fn main() -> eframe::Result<()> {
    crash_log::install();
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|a| a == output_host::SUBCOMMAND) {
        let config_dir = args.next().map(std::path::PathBuf::from);
        return output_host::run_host(config_dir.as_deref());
    }
    let options = match startup::Options::parse() {
        Ok(Some(options)) => options,
        Ok(None) => return Ok(()),
        Err(error) => {
            eprintln!("{error}. Use --help for options.");
            std::process::exit(2);
        }
    };
    if options.sample {
        if let Some(dir) = options.config_dir.as_deref() {
            crash_log::redirect_sample_crash_dir(dir);
            flight_log::redirect_sample_dir(dir);
            smart::use_sample_model_dir(dir);
        }
    }
    flight_log::install();
    let size = options.size;
    /// The window and Dock icon when running outside the .app bundle (the bundle uses its .icns).
    const LEGACY_STORAGE_NAME: &str = "ProWorship";
    fn app_icon() -> std::sync::Arc<egui::IconData> {
        let icon = eframe::icon_data::from_png_bytes(include_bytes!(
            "../../../assets/icon/canticle-256.png"
        ))
        .expect("the bundled icon is a valid PNG");
        std::sync::Arc::new(icon)
    }
    // Reopen where the window was last left (HIG "Windows"); screenshot runs keep the size they ask for.
    let persist_window = options.capture_path.is_none() && !options.sample;
    let result = eframe::run_native(
        // eframe keys its window-state file to this name (`~/Library/Application Support/<name>/`),
        // which is also the data folder; keep the pre-rename name so saved window state survives.
        LEGACY_STORAGE_NAME,
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size(size)
                .with_min_inner_size([1000.0, 650.0])
                // ProPresenter-style: no title bar; the close/minimize/zoom buttons sit in the toolbar.
                .with_title("Canticle")
                .with_icon(app_icon())
                .with_fullsize_content_view(true)
                .with_titlebar_shown(false)
                .with_title_shown(false),
            persist_window,
            // persist_window only skips window geometry; egui memory still uses app.ron.
            persistence_path: options.sample.then(|| {
                options
                    .config_dir
                    .as_ref()
                    .expect("sample sets a config dir")
                    .join("app.ron")
            }),
            ..Default::default()
        },
        Box::new(move |cc| {
            cc.egui_ctx.set_visuals(freeshow_visuals());
            mac_text_styles(&cc.egui_ctx);
            // Enables `egui::Image` to render the bundled SVG icons (Material Design icons,
            // Apache-2.0, the set FreeShow uses) - without this, `include_image!` of an .svg
            // has no loader registered and shows nothing.
            egui_extras::install_image_loaders(&cc.egui_ctx);
            install_fonts(&cc.egui_ctx);
            let mut app =
                CanticleApp::with_config(options.config_dir.as_deref(), options.remote_enabled);
            app.sample_session = options.sample;
            app.output_process.enabled = options.output_process;
            // Whatever this run's settings, an earlier run's windows must not stay up.
            if let Ok(paths) = &app.paths {
                output_host::retire_orphans(&paths.config_dir);
            }
            app.capture = options.capture_path.map(startup::Capture::new);
            if app.capture.is_some() && std::env::var_os("PROWORSHIP_CAPTURE_RESTORING").is_some() {
                app.force_restoring_for_capture();
            }
            app.start_bundled_songs(&cc.egui_ctx);
            if app.capture.is_none() {
                if let Some(report) =
                    crash_log::crash_dir().and_then(|dir| crash_log::take_new_report(&dir))
                {
                    let what = if report.fatal {
                        "Canticle closed unexpectedly last time"
                    } else {
                        "Canticle ran into an error last time"
                    };
                    app.library_message = Some(LibraryNotice::error(format!("{what}. A report was saved to {}; please attach it if you report the problem.", report.path.display())));
                } else if let Some(notice) =
                    crash_log::crash_dir().and_then(|dir| watchdog::take_launch_notice(&dir))
                {
                    app.library_message = Some(LibraryNotice::warn(notice));
                }
                watchdog::start(&cc.egui_ctx);
            }
            // The menu bar is per-process, so screenshot runs leave it alone.
            if app.capture.is_none() {
                app.menu_bar = menu_bar::MenuBar::install();
                if app.menu_bar.is_none() && cfg!(target_os = "macos") {
                    eprintln!("could not install the menu bar");
                } else if std::env::var_os("PROWORSHIP_DEBUG_MENU").is_some() {
                    eprintln!("menu bar installed");
                }
            }
            // Screenshot runs never read or write the user's real Planning Center sign-in.
            // Sample sessions stay offline: no Keychain restore and no Planning Center fetch.
            if app.capture.is_none() {
                if !options.sample {
                    app.pco_store = pco_login::LoginStore::Keychain;
                    app.restore_pco_login();
                }
                if let Some(dir) = app.paths.as_ref().ok().map(|p| p.config_dir.clone()) {
                    app.rp = right_panel::RightPanel::load(&dir);
                    app.stage = stage_layouts::StageState::load(&dir);
                    app.screens = screens::ScreensState::load(&dir);
                    app.smart = smart::SmartState::load(&dir);
                    app.pco_sidebar = pco_sidebar::PcoSidebar::load(&dir);
                    app.copyright = copyright_display::CopyrightDisplay::load(Some(&dir));
                    app.ndi_output = ndi_output::NdiOutput::load(&dir); // NDI
                    app.lower_third = lower_third::LowerThird::load(&dir);
                    app.midi = midi_control::MidiState::load(&dir); // MIDI
                    app.ai_chat = ai_chat::AiChat::load(&dir);
                    app.ai_log = ai_change_log::AiChangeLog::load(&dir);
                }
            }
            // Captures normally ignore saved screens; this loads them from the capture's own config folder.
            if app.capture.is_some() && std::env::var_os("PROWORSHIP_CAPTURE_SCREENS").is_some() {
                if let Some(dir) = app.paths.as_ref().ok().map(|p| p.config_dir.clone()) {
                    app.screens = screens::ScreensState::load(&dir);
                }
            }
            if let Some(tab) = options.panel_tab.as_deref() {
                app.rp.set_tab_by_name(tab);
            }
            if let Some(dir) = app.paths.as_ref().ok().map(|p| p.config_dir.clone()) {
                let prefs = startup::UiPrefs::load(&dir);
                app.app_mode = AppMode::load(&dir, prefs.presenter_mode);
                app.saved_app_mode = app.app_mode;
                app.volunteer_parts = AppMode::load_volunteer(&dir);
                app.saved_volunteer_parts = app.volunteer_parts;
                app.apply_prefs(prefs);
                app.apply_first_run_prefs(prefs.first_run_done);
            }
            app.start_live_session();
            if let Some(tab) = options.settings_tab.as_deref() {
                app.show_settings = true;
                app.settings_tab = settings_window::tab_by_name(tab);
            }
            app.edit_mode = options.edit;
            if options.plans {
                app.library_tab = LibraryTab::Plans;
                app.selected_plan = app.projects.as_ref().and_then(|p| {
                    p.projects
                        .iter()
                        .min_by(|a, b| a.1.name.cmp(&b.1.name))
                        .map(|(id, _)| id.clone())
                });
                app.selected_plan_entry = options.plan_entry;
                app.plan_scroll_to = options.plan_entry;
            }
            if options.stage {
                app.stage.add_screen();
            }
            if options.stage_editor {
                app.stage.editor = Some((0, Some(3)));
            }
            if options.screens {
                app.open_configure_screens();
                if app.outputs.is_empty() {
                    app.screens.selected = Some(screens::Selection::Look(1));
                }
                if !options.look_languages.is_empty() {
                    if let Some(screens::Selection::Look(n)) = app.screens.selected {
                        if let Some(look) = app.screens.looks.get_mut(n) {
                            look.languages.clone_from(&options.look_languages);
                        }
                    }
                }
            }
            if options.theme_editor {
                app.open_initial_theme_editor();
            } // LAYOUT
            if options.auto_advance {
                let target = app
                    .selected
                    .and_then(|i| app.listings.get(i))
                    .map(|l| l.id.clone())
                    .zip(app.current_cursor.clone());
                if let Some((id, cursor)) = target {
                    app.open_timing_editor(id, &cursor);
                }
            }
            if !options.song_languages.is_empty() {
                let files: Vec<_> = options
                    .song_languages
                    .iter()
                    .map(|(code, path)| (code.clone(), path.as_path()))
                    .collect();
                app.open_song_languages_from(&files);
            }
            if let Some(notes) = &options.sermon_notes {
                app.open_sermon_builder_from(notes, options.sermon_slides.as_deref());
                if let Some(motion) = &options.sermon_motion {
                    app.sermon.art.choose_motion(motion.clone());
                }
            }
            if options.capture_stage {
                app.stage_in_main = true;
                app.plan_live_entry = app.selected_plan.clone().zip(options.plan_entry);
                app.plan_live_item_id = app
                    .plan_live_entry
                    .clone()
                    .and_then(|(plan, entry)| app.ensure_plan_entry_id(&plan, entry));
            }
            if options.collapse_drawer {
                app.drawer_collapsed = true;
            }
            if options.presenter_mode {
                app.app_mode = AppMode::Presenter;
            }
            if options.smart_drawer || options.smart_say.is_some() {
                app.open_drawer_tab(DrawerTab::Smart);
            }
            if options.visuals_drawer {
                app.open_drawer_tab(DrawerTab::Visuals);
            }
            if options.resolume_drawer {
                app.open_drawer_tab(DrawerTab::Resolume);
            }
            app.resolume.initialize(
                app.paths
                    .as_ref()
                    .ok()
                    .map(|paths| paths.config_dir.as_path()),
                &cc.egui_ctx,
                options.resolume_demo,
            );
            if options.resolume_demo {
                app.open_drawer_tab(DrawerTab::Resolume);
            }
            if options.resolume_demo_remote {
                app.resolume.use_demo_remote("192.168.1.20");
            }
            if options.resolume_demo_controls {
                app.resolume.use_demo_controls();
            }
            if let Some(text) = options.smart_say.as_deref() {
                app.smart.engine.settings.enabled = true;
                if options.smart_auto {
                    app.smart.engine.settings.scripture = smart::Confidence::High;
                    app.smart.engine.settings.scripture_live = smart::ScriptureLive::Automatic;
                    app.smart.keep_session_settings();
                }
                app.smart_hear(text);
            }
            if options.pco {
                app.show_pco = true;
            }
            if options.edit {
                if let Some(editor) = &mut app.editbox {
                    editor.select_item(0);
                }
            }
            if options.open_output {
                let id = egui::ViewportId::from_hash_of(("freeshow_output", app.next_output_id));
                app.next_output_id += 1;
                app.outputs.push(OutputWindow::blank(id));
                if !app.outputs_held_for_resume() {
                    app.assign_output_source(0, app.selected);
                }
            }
            if let Some(dir) = &options.visuals_demo {
                if let Err(error) = app.load_visuals_demo(dir) {
                    eprintln!(
                        "Could not load visuals demo from {}: {error}",
                        dir.display()
                    );
                }
            }
            app.output_target_format = cc.wgpu_render_state.as_ref().map(|rs| rs.target_format);
            Ok(Box::new(app))
        }),
    );
    flight_log::shutdown();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The stage windows this process opens with the output process off. A test context
    /// embeds them, so a close asked of the root viewport reaches each of them.
    #[test]
    fn stage_windows_are_opened_and_closed_here_unless_the_host_has_them() {
        let dir =
            std::env::temp_dir().join(format!("canticle-stage-windows-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = CanticleApp::with_config(Some(&dir), false);
        app.stage.add_screen();
        let id = app.stage.screens[0].id;
        let ctx = egui::Context::default();
        let mut shown = Vec::new();
        let mut run = |app: &mut CanticleApp, hosted: bool, close: bool| {
            shown.clear();
            let mut input = egui::RawInput::default();
            if close {
                let root = input.viewports.entry(egui::ViewportId::ROOT).or_default();
                root.events.push(egui::ViewportEvent::Close);
            }
            let frame = app.stage_frame().expect("stage is on");
            let mut output = ctx.run_ui(input, |ui| {
                app.show_stage_windows(ui.ctx(), &frame, hosted, None, &mut shown);
            });
            output.textures_delta.clear();
            (output.shapes.len(), shown.len())
        };
        run(&mut app, false, false);
        let (painted, covered) = run(&mut app, false, false);
        assert!(painted > 0, "the layout is painted here");
        assert_eq!(covered, 1, "and the window is held over its display");
        assert!(app.output_placements.contains_key(&id));
        assert_eq!(run(&mut app, true, true).1, 0, "the host covers its own");
        assert_eq!(app.stage.screens.len(), 1, "the host has the window");
        run(&mut app, false, true);
        assert!(app.stage.screens.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ndi_enabled_without_outputs_does_not_keep_the_display_awake() {
        let mut app = CanticleApp::new();
        app.ndi_output.set_enabled(true);
        assert!(app.outputs.is_empty());
        assert!(
            !app.any_output_open(),
            "a saved NDI toggle is not an open output"
        );
    }

    #[test]
    fn presenter_mode_hides_the_setup_toolbar_buttons() {
        assert_eq!(
            toolbar_left_slots(false, false, false),
            &[ToolbarSlot::Theme, ToolbarSlot::Plan, ToolbarSlot::More]
        );
        assert!(toolbar_left_slots(true, false, false).is_empty());
        assert_eq!(toolbar_left_slots(true, true, false), &[ToolbarSlot::Theme]);
        assert_eq!(
            toolbar_left_slots(true, false, true),
            &[ToolbarSlot::Plan, ToolbarSlot::More]
        );
    }

    #[test]
    fn editor_notes_survive_failed_save_and_retry() {
        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let scratch =
            Scratch(std::env::temp_dir().join(format!("canticle-editor-notes-{}", uid())));
        let paths = DataPaths {
            config_dir: scratch.0.clone(),
            data_dir: scratch.0.clone(),
        };
        library_actions::initialize(&paths).unwrap();
        let (id, name) = library_actions::create_show(&paths, "Notes").unwrap();
        let mut app = CanticleApp::with_config(Some(&paths.config_dir), false);
        app.select(app.listing_index_for_show_id(&id).unwrap());
        app.edit_mode = true;

        let ctx = egui::Context::default();
        ctx.run_ui(egui::RawInput::default(), |ui| {
            let slide = app
                .current_cursor
                .as_ref()
                .map(|cursor| (&cursor.layout_id, cursor.index));
            let notes_id = ui.make_persistent_id(("slide_notes", app.selected, slide));
            ui.memory_mut(|memory| memory.request_focus(notes_id));
            app.show_slide_editor(ui);
        })
        .drop_without_applying_deltas();
        let notes = "Hold for prayer\nFade after the amen";
        let input = egui::RawInput {
            events: vec![egui::Event::Paste(notes.into())],
            ..Default::default()
        };
        ctx.run_ui(input, |ui| app.show_slide_editor(ui))
            .drop_without_applying_deltas();
        assert_eq!(app.editor_notes, notes);
        assert!(app.editor_dirty && app.editor_save_at.is_some());

        let file = paths.shows_dir().join(format!("{name}.show"));
        let previous = std::fs::read(&file).unwrap();
        std::fs::write(&file, "broken JSON").unwrap();
        app.leave_slide_editor();
        assert!(app.edit_mode);
        assert!(app.editor_error.is_some());
        assert_eq!(app.editor_notes, notes);

        std::fs::write(&file, previous).unwrap();
        assert!(app.flush_editor());
        let show = app.load_selected_show().unwrap();
        assert_eq!(
            app.current_cursor
                .as_ref()
                .unwrap()
                .current(&show)
                .unwrap()
                .slide
                .notes,
            notes
        );
        assert!(app.editor_error.is_none());
        assert!(!app.editor_dirty);
    }

    #[test]
    fn failed_save_never_blocks_moving_to_another_show() {
        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let scratch = Scratch(std::env::temp_dir().join(format!("canticle-set-aside-{}", uid())));
        let paths = DataPaths {
            config_dir: scratch.0.clone(),
            data_dir: scratch.0.clone(),
        };
        library_actions::initialize(&paths).unwrap();
        let (first, name) = library_actions::create_show(&paths, "First").unwrap();
        let (second, _) = library_actions::create_show(&paths, "Second").unwrap();
        let mut app = CanticleApp::with_config(Some(&paths.config_dir), false);
        app.select(app.listing_index_for_show_id(&first).unwrap());
        app.edit_mode = true;
        app.editor_notes = "Key change before the bridge".into();
        app.editor_notes_dirty = true;
        app.mark_editor_dirty();
        std::fs::write(
            paths.shows_dir().join(format!("{name}.show")),
            "broken JSON",
        )
        .unwrap();

        let next = app.listing_index_for_show_id(&second).unwrap();
        app.select(next);
        assert_eq!(app.selected, Some(next), "moved on despite the failed save");
        assert!(!app.editor_dirty);
        let kept: Vec<_> = std::fs::read_dir(paths.config_dir.join("proworship-unsaved-edits"))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(kept.len(), 1);
        let record: serde_json::Value =
            serde_json::from_slice(&std::fs::read(kept[0].path()).unwrap()).unwrap();
        assert_eq!(record["notes"], "Key change before the bridge");
        assert_eq!(record["showId"], first.as_str());
        assert!(app
            .library_message
            .as_ref()
            .is_some_and(|m| m.text.contains("proworship-unsaved-edits")));
    }

    #[test]
    fn dropped_show_is_selected_and_undo_shortcuts_respect_text_focus() {
        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let scratch = Scratch(std::env::temp_dir().join(format!("canticle-show-drop-{}", uid())));
        let paths = DataPaths {
            config_dir: scratch.0.clone(),
            data_dir: scratch.0.clone(),
        };
        library_actions::initialize(&paths).unwrap();
        let plan = library_actions::create_plan(&paths, "Sunday").unwrap();
        let (show, _) = library_actions::create_show(&paths, "Amazing Grace").unwrap();
        let mut app = CanticleApp::with_config(Some(&paths.config_dir), false);
        let show_index = app.listing_index_for_show_id(&show).unwrap();
        app.apply_plan_action(
            &plan,
            plan_panel::PlanAction::InsertShow {
                show: show_index,
                at: None,
            },
        );
        assert_eq!(app.selected_plan.as_deref(), Some(plan.as_str()));
        assert_eq!(app.selected_plan_entry, Some(0));

        let ctx = egui::Context::default();
        let mut text = String::from("Welcome");
        let field_id = egui::Id::unique("test_plan_name");
        ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.add(egui::TextEdit::singleline(&mut text).id(field_id))
                .request_focus();
        })
        .drop_without_applying_deltas();
        let shortcut = |command| egui::RawInput {
            events: menu_bar::edit_events(command),
            ..Default::default()
        };
        ctx.run_ui(shortcut(menu_bar::MenuCommand::Undo), |ui| {
            ui.add(egui::TextEdit::singleline(&mut text).id(field_id));
            app.plan_history_shortcuts(ui.ctx());
        })
        .drop_without_applying_deltas();
        assert_eq!(
            app.selected_plan_entry,
            Some(0),
            "the focused field received undo"
        );
        ctx.memory_mut(|memory| memory.surrender_focus(field_id));

        app.edit_mode = true;
        ctx.run_ui(shortcut(menu_bar::MenuCommand::Undo), |ui| {
            app.plan_history_shortcuts(ui.ctx())
        })
        .drop_without_applying_deltas();
        assert_eq!(
            canticle_store::load_projects(&paths).unwrap().projects[&plan]
                .shows
                .len(),
            1
        );
        app.edit_mode = false;

        ctx.run_ui(shortcut(menu_bar::MenuCommand::Undo), |ui| {
            app.plan_history_shortcuts(ui.ctx())
        })
        .drop_without_applying_deltas();
        assert!(
            canticle_store::load_projects(&paths).unwrap().projects[&plan]
                .shows
                .is_empty()
        );
        assert_eq!(app.selected_plan_entry, None);
        ctx.run_ui(shortcut(menu_bar::MenuCommand::Redo), |ui| {
            app.plan_history_shortcuts(ui.ctx())
        })
        .drop_without_applying_deltas();
        assert_eq!(
            canticle_store::load_projects(&paths).unwrap().projects[&plan].shows[0]
                .show_ref
                .id,
            show
        );
        assert_eq!(app.selected_plan_entry, Some(0));

        app.outputs
            .push(OutputWindow::blank(egui::ViewportId::from_hash_of(
                "test-audience",
            )));
        app.assign_output_source(0, Some(show_index));
        assert_eq!(app.plan_live_show.as_deref(), Some(show.as_str()));
        app.clear_outputs(ClearLayer::Text);
        app.refresh_plan_live_show(None);
        assert!(app.plan_live_show.is_none());
    }

    #[test]
    fn ms_to_ymd_matches_a_known_real_project_timestamp() {
        // the real projects.json sample's "Example" project: created 1640995200000 ->
        // 2022-01-01T00:00:00 UTC (confirmed independently via Python's datetime)
        assert_eq!(ms_to_ymd(1640995200000), (2022, 1, 1));
    }

    #[test]
    fn ms_to_ymd_handles_epoch_zero_and_a_leap_day() {
        assert_eq!(ms_to_ymd(0), (1970, 1, 1));
        assert_eq!(ms_to_ymd(951_782_400_000), (2000, 2, 29));
    }

    #[test]
    fn hex_rgb_round_trips() {
        assert_eq!(rgb_to_hex(hex_to_rgb("#F0008C")), "#F0008C");
    }

    /// Task #26's real end-to-end import proof, against a real `.pro6` sample from this
    /// machine's real ProPresenter library - but written to a scratch `shows_dir`/
    /// `config_dir`, never the real `self.paths`, so running this test can never
    /// silently mutate the user's actual FreeShow library.
    #[test]
    fn importing_a_real_pro6_file_writes_a_real_show_and_registers_it_in_shows_json() {
        let home = std::env::var("HOME").unwrap();
        let sample = format!("{home}/Downloads/PPSongs/VV Hindi 2021/Aa Yeshu aa.pro6");
        if !std::path::Path::new(&sample).is_file() {
            eprintln!("skipping: real sample .pro6 file not present in this environment");
            return;
        }

        let scratch = std::env::temp_dir().join("canticle-app-pro6-import-test-scratch");
        let shows_dir = scratch.join("Shows");
        let config_dir = scratch.join("Config");
        std::fs::create_dir_all(&shows_dir).unwrap();
        std::fs::create_dir_all(&config_dir).unwrap();

        // IMPORT
        let paths = DataPaths {
            config_dir: config_dir.clone(),
            data_dir: scratch.clone(),
        };
        let (_, name, slide_count) =
            library_import::import_show(&paths, std::path::Path::new(&sample))
                .expect("import a real file");
        assert_eq!(name, "Aa Yeshu aa");
        assert_eq!(slide_count, 7);

        let (_, reloaded) =
            canticle_store::load_show(&shows_dir, &name).expect("reload the saved show");
        assert_eq!(reloaded.name, "Aa Yeshu aa");
        assert_eq!(reloaded.origin.as_deref(), Some("propresenter"));

        let shows_json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(config_dir.join("shows.json")).unwrap())
                .unwrap();
        let entries: Vec<_> = shows_json.as_object().unwrap().values().collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["name"], "Aa Yeshu aa");
        assert_eq!(entries[0]["category"], "propresenter");

        std::fs::remove_dir_all(&scratch).ok();
    }

    /// Task #21's integration proof: an action queued by the Remote server's handler
    /// (exactly what a paired phone's POST /action does) moves the real `LayoutCursor`
    /// on a real show from this machine's FreeShow library, as the Functions tab would.
    #[test]
    fn a_remote_action_advances_the_real_selected_shows_cursor() {
        let mut app = CanticleApp::new();
        let Some(index) = app
            .listings
            .iter()
            .position(|l| l.name == "Here I Am to Worship")
        else {
            eprintln!("skipping: real show 'Here I Am to Worship' not found in this environment's FreeShow library");
            return;
        };
        app.select(index);
        assert_eq!(
            app.current_cursor
                .as_ref()
                .expect("a real multi-slide show should have a cursor")
                .index,
            0
        );

        let (handler, rx) = canticle_remote_server::queued_actions(REMOTE_QUEUE_CAPACITY);
        app.remote_action_rx = Some(rx);
        handler(
            canticle_remote_server::RemoteCommand {
                action: canticle_remote_server::RemoteAction::Next,
                item_scope: None,
            },
            &Default::default(),
        );
        app.poll_remote_actions();

        assert_eq!(
            app.current_cursor.as_ref().unwrap().index,
            1,
            "a queued remote Next should have advanced the real LayoutCursor from 0 to 1"
        );
    }

    fn remote_scratch(name: &str, remote: serde_json::Value) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("canticle-remote-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(canticle_store::REMOTE_CONTROL_FILE),
            remote.to_string(),
        )
        .unwrap();
        dir
    }

    #[test]
    fn the_remote_server_stays_off_unless_settings_turn_it_on() {
        let dir = remote_scratch("off", serde_json::json!({}));
        let app = CanticleApp::with_config(Some(&dir), true);
        assert!(!app.remote_control.enabled);
        assert!(
            app.remote_server.is_none() && app.remote_action_rx.is_none(),
            "no server or Bonjour advert by default"
        );
        drop(app);

        // --no-remote wins over Settings.
        std::fs::write(
            dir.join(canticle_store::REMOTE_CONTROL_FILE),
            serde_json::json!({ "enabled": true, "pin": "123456" }).to_string(),
        )
        .unwrap();
        let mut app = CanticleApp::with_config(Some(&dir), false);
        assert!(app.remote_server.is_none());
        app.start_remote_server();
        assert!(
            app.remote_server.is_none(),
            "--no-remote keeps it off for the session"
        );
        drop(app);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn switching_the_remote_off_stops_it_even_when_the_setting_cannot_be_saved() {
        let dir = remote_scratch(
            "off-unsaved",
            serde_json::json!({ "enabled": true, "pin": "123456" }),
        );
        let mut app = CanticleApp::with_config(Some(&dir), true);
        // Saving can no longer replace the file: a folder now sits where it goes.
        std::fs::remove_file(dir.join(canticle_store::REMOTE_CONTROL_FILE)).unwrap();
        std::fs::create_dir_all(
            dir.join(canticle_store::REMOTE_CONTROL_FILE)
                .join("blocked"),
        )
        .unwrap();
        app.set_remote_enabled(false);
        assert!(
            app.remote_server.is_none() && app.remote_action_rx.is_none(),
            "off now"
        );
        assert!(
            app.remote_error
                .as_deref()
                .is_some_and(|e| e.contains("may turn on again")),
            "{:?}",
            app.remote_error
        );
        drop(app);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn two_remote_servers_can_start_together_in_tests() {
        let first = remote_scratch(
            "parallel-a",
            serde_json::json!({ "enabled": true, "pin": "123456" }),
        );
        let second = remote_scratch(
            "parallel-b",
            serde_json::json!({ "enabled": true, "pin": "654321" }),
        );
        let app_a = CanticleApp::with_config(Some(&first), true);
        let app_b = CanticleApp::with_config(Some(&second), true);
        assert!(
            app_a.remote_server.is_some(),
            "first remote starts: {:?}",
            app_a.remote_error
        );
        assert!(
            app_b.remote_server.is_some(),
            "second remote starts: {:?}",
            app_b.remote_error
        );
        assert_ne!(
            app_a.remote_listen_port(),
            app_b.remote_listen_port(),
            "parallel tests must not share one fixed port"
        );
        drop(app_a);
        drop(app_b);
        std::fs::remove_dir_all(&first).ok();
        std::fs::remove_dir_all(&second).ok();
    }

    #[test]
    fn turning_remote_on_never_writes_freeshows_settings_file() {
        let dir = remote_scratch("settings-untouched", serde_json::json!({}));
        std::fs::remove_file(dir.join(canticle_store::REMOTE_CONTROL_FILE)).unwrap();
        // A settings.json this build can't parse (e.g. a newer FreeShow's output fields).
        let original = br#"{"outputs":{"o1":{"name":"Main","bounds":{"x":1.5}}},"language":"en"}"#;
        std::fs::write(dir.join("settings.json"), original).unwrap();
        let mut app = CanticleApp::with_config(Some(&dir), false);
        assert!(app.settings.is_none(), "fixture must fail to parse");
        app.set_remote_enabled(true);
        app.new_remote_pin();
        assert_eq!(
            std::fs::read(dir.join("settings.json")).unwrap(),
            original,
            "settings.json left byte-identical"
        );
        let (saved, _) = canticle_store::load_remote_control(&dir);
        assert!(saved.enabled && canticle_remote_server::is_valid_pin(&saved.pin));
        drop(app);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn restore_running_drops_remote_actions_and_menu_quit_asks_for_a_close() {
        let dir = remote_scratch("restoring", serde_json::json!({}));
        let mut app = CanticleApp::with_config(Some(&dir), false);
        assert!(!app.restore_running());
        app.set_restoring_for_test(true);
        assert!(app.restore_running());

        // Phone taps during a restore are dropped, not applied and not queued for later.
        let (handler, rx) = canticle_remote_server::queued_actions(REMOTE_QUEUE_CAPACITY);
        app.remote_action_rx = Some(rx);
        handler(
            canticle_remote_server::RemoteCommand {
                action: canticle_remote_server::RemoteAction::Next,
                item_scope: None,
            },
            &Default::default(),
        );
        assert!(!app.poll_remote_actions());
        app.set_restoring_for_test(false);
        assert!(
            app.remote_action_rx.as_mut().unwrap().try_recv().is_err(),
            "dropped, not queued"
        );

        // Quit is a window close request, which `ui()` cancels while restoring and
        // otherwise runs through the unsaved-edits guards.
        let ctx = egui::Context::default();
        app.run_menu_command(&ctx, menu_bar::MenuCommand::Quit);
        drop(app);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn remote_actions_are_bounded_and_applied_a_few_per_frame() {
        let dir = remote_scratch("queue", serde_json::json!({}));
        let mut app = CanticleApp::with_config(Some(&dir), false);
        let (handler, rx) = canticle_remote_server::queued_actions(REMOTE_QUEUE_CAPACITY);
        app.remote_action_rx = Some(rx);
        for _ in 0..REMOTE_QUEUE_CAPACITY * 10 {
            handler(
                canticle_remote_server::RemoteCommand {
                    action: canticle_remote_server::RemoteAction::Next,
                    item_scope: None,
                },
                &Default::default(),
            );
        }
        let mut frames = 0;
        while app.poll_remote_actions() {
            frames += 1;
            assert!(frames <= REMOTE_QUEUE_CAPACITY, "the queue must drain");
        }
        // A full queue holds REMOTE_QUEUE_CAPACITY actions; the rest were dropped.
        assert_eq!(frames, REMOTE_QUEUE_CAPACITY / REMOTE_ACTIONS_PER_FRAME);
        assert!(app.remote_action_rx.as_mut().unwrap().try_recv().is_err());
        drop(app);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Covers the exact regression the `goto_slide` refactor (sharing one real refresh
    /// path between `move_slide` and the future slide-grid click handler) had to avoid:
    /// a no-op jump - re-selecting the already-current slide, or hitting a layout
    /// boundary - must not start a fresh transition from a slide to itself.
    #[test]
    fn goto_slide_is_a_true_no_op_when_the_target_is_already_current() {
        let mut app = CanticleApp::new();
        let Some(index) = app
            .listings
            .iter()
            .position(|l| l.name == "Here I Am to Worship")
        else {
            eprintln!("skipping: real show 'Here I Am to Worship' not found in this environment's FreeShow library");
            return;
        };
        app.select(index);
        let id = egui::ViewportId::from_hash_of(("test_output", 0u32));
        app.outputs.push(OutputWindow {
            source: Some(app.listings[index].id.clone()),
            slide_index: Some(0),
            ..OutputWindow::blank(id)
        });

        // Jumping to the slide we're already on must not touch `self.editbox`/outputs.
        app.goto_slide(0);
        assert!(
            app.outputs[0].transition.is_none(),
            "re-selecting the already-current slide must not start a transition"
        );

        // A real move does start one.
        app.goto_slide(1);
        assert_eq!(app.current_cursor.as_ref().unwrap().index, 1);
        assert!(
            app.outputs[0].transition.is_some(),
            "an actual slide change must start a real transition"
        );
    }
}

#[cfg(test)]
mod forward_compat_tests;
#[cfg(test)]
mod workflow_tests;

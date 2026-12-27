//! Stage layouts: what the people on stage see, built from movable items.
//!
//! This combines ProPresenter's Stage Editor (layouts made of linked objects - current /
//! next slide text, notes, clock, timers, stage message, playlist item, screen preview -
//! assigned per stage screen, plus a Stage Message the operator can show) with FreeShow's
//! stage shows (labels over each item, slide offset items, item background, text that
//! shrinks to fit, any number of stage outputs).
//!
//! Layouts live in `proworship-stage.json` in the config folder. Items are positioned in
//! fractions of the screen so a layout fits any stage display.

use super::{stage_view::StageSnapshot, theme, CanticleApp};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::time::Instant;

const STAGE_FILE: &str = "proworship-stage.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum ItemKind {
    Clock,
    CurrentSlide,
    NextSlide,
    CurrentKey,
    NextKey,
    CurrentNotes,
    SlideCounter,
    GroupLabel,
    Timer,
    StageMessage,
    PresentationName,
    CurrentPlanItem,
    NextPlanItem,
    ScreenPreview,
    Text,
    /// The live section and the next one, chords above lyrics, for the band.
    ChordChart,
}

impl ItemKind {
    pub const ALL: [ItemKind; 16] = [
        ItemKind::CurrentSlide,
        ItemKind::ChordChart,
        ItemKind::NextSlide,
        ItemKind::CurrentKey,
        ItemKind::NextKey,
        ItemKind::CurrentNotes,
        ItemKind::GroupLabel,
        ItemKind::SlideCounter,
        ItemKind::Clock,
        ItemKind::Timer,
        ItemKind::StageMessage,
        ItemKind::PresentationName,
        ItemKind::CurrentPlanItem,
        ItemKind::NextPlanItem,
        ItemKind::ScreenPreview,
        ItemKind::Text,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ItemKind::Clock => "Clock",
            ItemKind::CurrentSlide => "Current Slide Text",
            ItemKind::NextSlide => "Next Slide Text",
            ItemKind::CurrentKey => "Current Song Key",
            ItemKind::NextKey => "Next Song Key",
            ItemKind::CurrentNotes => "Current Slide Notes",
            ItemKind::SlideCounter => "Slide Count",
            ItemKind::GroupLabel => "Group / Slide Label",
            ItemKind::Timer => "Timer",
            ItemKind::StageMessage => "Stage Message",
            ItemKind::PresentationName => "Presentation Name",
            ItemKind::CurrentPlanItem => "Current Collection Item",
            ItemKind::NextPlanItem => "Next Collection Item",
            ItemKind::ScreenPreview => "Audience Screen Preview",
            ItemKind::Text => "Text",
            ItemKind::ChordChart => "Chord Chart (band)",
        }
    }

    /// Caption shown over the item when labels are on (FreeShow's stage labels).
    fn caption(self) -> &'static str {
        match self {
            ItemKind::CurrentSlide => "CURRENT",
            ItemKind::NextSlide => "NEXT",
            ItemKind::CurrentKey => "CURRENT KEY",
            ItemKind::NextKey => "NEXT KEY",
            ItemKind::CurrentNotes => "NOTES",
            ItemKind::Timer => "TIMER",
            ItemKind::StageMessage => "MESSAGE",
            ItemKind::CurrentPlanItem => "NOW",
            ItemKind::NextPlanItem => "UP NEXT",
            ItemKind::Clock => "TIME",
            ItemKind::SlideCounter => "SLIDE",
            ItemKind::GroupLabel => "SECTION",
            ItemKind::PresentationName => "PRESENTATION",
            ItemKind::ScreenPreview => "AUDIENCE",
            ItemKind::Text => "",
            ItemKind::ChordChart => "CHORDS",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Align {
    Left,
    #[default]
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct StageItem {
    pub kind: ItemKind,
    /// x, y, width, height as fractions of the screen.
    pub rect: [f32; 4],
    /// Largest text size, as a fraction of screen height; text shrinks to fit the box.
    pub font_size: f32,
    pub color: [u8; 3],
    pub align: Align,
    pub background: Option<[u8; 3]>,
    pub show_label: bool,
    /// Text for `Text` items.
    pub text: String,
    /// Flash the box when a stage message is shown (ProPresenter).
    pub flash: bool,
}

impl Default for StageItem {
    fn default() -> Self {
        StageItem {
            kind: ItemKind::Text,
            rect: [0.3, 0.4, 0.4, 0.2],
            font_size: 0.08,
            color: [255, 255, 255],
            align: Align::Center,
            background: None,
            show_label: false,
            text: String::new(),
            flash: false,
        }
    }
}

impl StageItem {
    fn new(kind: ItemKind, rect: [f32; 4], font_size: f32, color: [u8; 3]) -> Self {
        StageItem {
            kind,
            rect,
            font_size,
            color,
            show_label: !matches!(kind, ItemKind::Clock | ItemKind::Text),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct StageLayout {
    pub id: String,
    pub name: String,
    pub background: [u8; 3],
    pub label_color: [u8; 3],
    pub items: Vec<StageItem>,
}

impl Default for StageLayout {
    fn default() -> Self {
        StageLayout {
            id: super::uid(),
            name: "Layout".into(),
            background: [0, 0, 0],
            label_color: [0xf1, 0xc4, 0x0f],
            items: Vec::new(),
        }
    }
}

const YELLOW: [u8; 3] = [0xf1, 0xc4, 0x0f];
const WHITE: [u8; 3] = [255, 255, 255];
const GREY: [u8; 3] = [0xa0, 0xa0, 0xa0];

/// The layouts a new install starts with.
pub(super) fn starter_layouts() -> Vec<StageLayout> {
    let mut clock = StageItem::new(ItemKind::Clock, [0.03, 0.03, 0.25, 0.09], 0.07, WHITE);
    clock.align = Align::Left;
    let mut counter = StageItem::new(ItemKind::SlideCounter, [0.75, 0.03, 0.22, 0.09], 0.05, GREY);
    counter.align = Align::Right;
    counter.show_label = false;
    let mut message = StageItem::new(
        ItemKind::StageMessage,
        [0.03, 0.78, 0.94, 0.08],
        0.05,
        WHITE,
    );
    message.show_label = false;
    message.flash = true;
    let default = StageLayout {
        id: "default".into(),
        name: "Current / Next".into(),
        items: vec![
            clock.clone(),
            StageItem::new(
                ItemKind::Timer,
                [0.33, 0.03, 0.34, 0.09],
                0.06,
                [0xff, 0xc1, 0x4d],
            ),
            counter.clone(),
            StageItem::new(
                ItemKind::CurrentKey,
                [0.81, 0.15, 0.16, 0.10],
                0.06,
                [0xd8, 0xe8, 0xff],
            ),
            StageItem::new(
                ItemKind::CurrentSlide,
                [0.03, 0.15, 0.76, 0.38],
                0.11,
                WHITE,
            ),
            StageItem::new(
                ItemKind::NextKey,
                [0.81, 0.56, 0.16, 0.10],
                0.06,
                [0xd8, 0xe8, 0xff],
            ),
            StageItem::new(ItemKind::NextSlide, [0.03, 0.56, 0.76, 0.2], 0.07, YELLOW),
            message.clone(),
            StageItem::new(
                ItemKind::CurrentPlanItem,
                [0.03, 0.88, 0.45, 0.09],
                0.04,
                WHITE,
            ),
            StageItem::new(
                ItemKind::NextPlanItem,
                [0.52, 0.88, 0.45, 0.09],
                0.04,
                [0x6f, 0xa3, 0xff],
            ),
        ],
        ..Default::default()
    };
    let lyrics = StageLayout {
        id: "lyrics".into(),
        name: "Lyrics Only".into(),
        items: vec![
            StageItem {
                show_label: false,
                ..StageItem::new(ItemKind::CurrentSlide, [0.03, 0.04, 0.94, 0.6], 0.14, WHITE)
            },
            StageItem::new(ItemKind::NextSlide, [0.03, 0.68, 0.94, 0.28], 0.08, YELLOW),
        ],
        ..Default::default()
    };
    let notes = StageLayout {
        id: "notes".into(),
        name: "Speaker Notes".into(),
        items: vec![
            clock.clone(),
            StageItem::new(
                ItemKind::Timer,
                [0.6, 0.03, 0.37, 0.09],
                0.06,
                [0xff, 0xc1, 0x4d],
            ),
            StageItem::new(ItemKind::CurrentSlide, [0.03, 0.15, 0.45, 0.6], 0.06, WHITE),
            StageItem::new(
                ItemKind::CurrentNotes,
                [0.52, 0.15, 0.45, 0.6],
                0.05,
                [0xd8, 0xe8, 0xff],
            ),
            message,
        ],
        ..Default::default()
    };
    let countdown = StageLayout {
        id: "countdown".into(),
        name: "Countdown".into(),
        items: vec![
            StageItem {
                show_label: false,
                ..StageItem::new(ItemKind::Timer, [0.05, 0.2, 0.9, 0.45], 0.3, WHITE)
            },
            StageItem {
                align: Align::Center,
                ..clock
            },
            StageItem::new(ItemKind::NextPlanItem, [0.1, 0.75, 0.8, 0.15], 0.06, YELLOW),
        ],
        ..Default::default()
    };
    let preview = StageLayout {
        id: "preview".into(),
        name: "Screen Preview".into(),
        items: vec![
            StageItem::new(ItemKind::ScreenPreview, [0.03, 0.06, 0.6, 0.6], 0.04, WHITE),
            StageItem::new(ItemKind::NextSlide, [0.66, 0.06, 0.31, 0.6], 0.06, YELLOW),
            StageItem {
                align: Align::Left,
                ..counter
            },
            StageItem::new(
                ItemKind::CurrentNotes,
                [0.03, 0.72, 0.94, 0.25],
                0.045,
                [0xd8, 0xe8, 0xff],
            ),
        ],
        ..Default::default()
    };
    let band = StageLayout {
        id: "chords".into(),
        name: "Band Chords".into(),
        items: vec![
            StageItem {
                align: Align::Left,
                show_label: false,
                ..StageItem::new(ItemKind::ChordChart, [0.03, 0.04, 0.94, 0.8], 0.09, WHITE)
            },
            StageItem {
                align: Align::Left,
                ..StageItem::new(ItemKind::Clock, [0.03, 0.87, 0.25, 0.1], 0.06, GREY)
            },
            StageItem {
                show_label: false,
                ..StageItem::new(ItemKind::StageMessage, [0.3, 0.87, 0.67, 0.1], 0.05, WHITE)
            },
        ],
        ..Default::default()
    };
    vec![default, lyrics, notes, countdown, preview, band]
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct StageFile {
    layouts: Vec<StageLayout>,
    /// The stage screens the operator set up, in order, so turning Stage on after a
    /// restart reopens them on the same displays. Missing in older files.
    screens: Vec<StageScreenSetup>,
}

/// What Canticle remembers about stage screen `n` between launches.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct StageScreenSetup {
    pub layout: String,
    /// CoreGraphics display id when last saved; ids can change between launches, so
    /// `display_key` is matched first.
    pub display: Option<u32>,
    pub display_key: Option<super::screens::DisplayKey>,
    pub fill_display: bool,
    pub always_on_top: bool,
    pub virtual_screen: bool,
}

impl Default for StageScreenSetup {
    fn default() -> Self {
        StageScreenSetup {
            layout: String::new(),
            display: None,
            display_key: None,
            fill_display: true,
            always_on_top: false,
            virtual_screen: false,
        }
    }
}

/// One open stage screen and the layout / destination it shows.
#[derive(Debug, Clone)]
pub(super) struct StageScreen {
    pub id: egui::ViewportId,
    pub layout: String,
    /// CoreGraphics display id; `None` is a floating window (unless virtual).
    pub display: Option<u32>,
    pub fill_display: bool,
    pub always_on_top: bool,
    /// No OS window — stage content in the Stage tab / editor so a helper can set up
    /// without covering the presenter's Mac.
    pub virtual_screen: bool,
}

impl StageScreen {
    pub fn is_virtual(&self) -> bool {
        self.virtual_screen
    }
}

pub(super) struct StageState {
    pub layouts: Vec<StageLayout>,
    saved: Vec<StageLayout>,
    pub screens: Vec<StageScreen>,
    /// Setup of each stage screen slot, kept while Stage is off and across launches.
    pub remembered: Vec<StageScreenSetup>,
    saved_remembered: Vec<StageScreenSetup>,
    next_screen: u64,
    /// ProPresenter's Stage Message.
    pub message: String,
    pub message_shown: bool,
    message_shown_at: Option<Instant>,
    /// Stage editor open (layout index, selected item).
    pub editor: Option<(usize, Option<usize>)>,
    pub error: Option<String>,
    pub persist: bool,
    /// Quick messages, flash / auto-hide and phone messages (`team_messages`).
    pub team: super::team_messages::TeamMessenger,
}

impl Default for StageState {
    fn default() -> Self {
        let layouts = starter_layouts();
        StageState {
            saved: layouts.clone(),
            layouts,
            screens: Vec::new(),
            remembered: Vec::new(),
            saved_remembered: Vec::new(),
            next_screen: 0,
            message: String::new(),
            message_shown: false,
            message_shown_at: None,
            editor: None,
            error: None,
            persist: false,
            team: Default::default(),
        }
    }
}

impl StageState {
    pub fn load(config_dir: &std::path::Path) -> Self {
        let (file, error) =
            canticle_store::load_with_backup::<StageFile>(&config_dir.join(STAGE_FILE));
        let (layouts, remembered) =
            file.map_or((Vec::new(), Vec::new()), |f| (f.layouts, f.screens));
        let layouts = Some(layouts)
            .filter(|l| !l.is_empty())
            .unwrap_or_else(starter_layouts);
        StageState {
            saved: layouts.clone(),
            layouts,
            saved_remembered: remembered.clone(),
            remembered,
            error,
            persist: true,
            team: super::team_messages::TeamMessenger::load(config_dir),
            ..Default::default()
        }
    }

    /// Reload saved layouts without dropping the stage message or open screens.
    pub fn reload_persisted(&mut self, config_dir: &std::path::Path) {
        let persist = self.persist;
        let (file, error) =
            canticle_store::load_with_backup::<StageFile>(&config_dir.join(STAGE_FILE));
        let (layouts, remembered) =
            file.map_or((Vec::new(), Vec::new()), |f| (f.layouts, f.screens));
        let layouts = Some(layouts)
            .filter(|l| !l.is_empty())
            .unwrap_or_else(starter_layouts);
        self.saved = layouts.clone();
        self.layouts = layouts;
        self.saved_remembered = remembered.clone();
        self.remembered = remembered;
        self.error = error;
        self.persist = persist;
        if self
            .editor
            .is_some_and(|(layout, _)| layout >= self.layouts.len())
        {
            self.editor = None;
        }
        self.team.reload_persisted(config_dir);
    }

    pub fn save_if_changed(&mut self, config_dir: Option<&std::path::Path>) {
        self.team.save_if_changed(config_dir);
        if !self.persist || (self.layouts == self.saved && self.remembered == self.saved_remembered)
        {
            return;
        }
        if let Some(dir) = config_dir {
            let file = StageFile {
                layouts: self.layouts.clone(),
                screens: self.remembered.clone(),
            };
            let result = canticle_store::save_prefs(&dir.join(STAGE_FILE), &file);
            if let Err(e) = result {
                self.error = Some(format!("Could not save stage layouts: {e}"));
                return;
            }
        }
        self.saved = self.layouts.clone();
        self.saved_remembered = self.remembered.clone();
    }

    /// Open the next stage screen with the setup remembered for its slot (layout,
    /// display, fill, on top, virtual), or the first layout in a window.
    pub fn add_screen(&mut self) {
        let setup = self
            .remembered
            .get(self.screens.len())
            .cloned()
            .unwrap_or_default();
        let layout = Some(setup.layout)
            .filter(|id| self.layouts.iter().any(|l| l.id == *id))
            .or_else(|| self.layouts.first().map(|l| l.id.clone()))
            .unwrap_or_default();
        let id = egui::ViewportId::from_hash_of(("canticle_stage", self.next_screen));
        self.next_screen += 1;
        self.screens.push(StageScreen {
            id,
            layout,
            display: if setup.virtual_screen {
                None
            } else {
                setup.display
            },
            fill_display: setup.fill_display,
            always_on_top: setup.always_on_top,
            virtual_screen: setup.virtual_screen,
        });
    }

    /// The Stage light / ⌘4: reopen every remembered stage screen (at least one).
    pub fn open_all(&mut self) {
        if !self.screens.is_empty() {
            return;
        }
        for _ in 0..self.remembered.len().max(1) {
            self.add_screen();
        }
    }

    /// Turn Stage off: close the windows but keep their setup for next time.
    pub fn close_all(&mut self) {
        self.screens.clear();
    }

    /// Close stage screen `n`. Closing one of several forgets its slot; closing the
    /// last one is the same as turning Stage off, so its setup is kept.
    pub fn close_screen(&mut self, n: usize) {
        if n >= self.screens.len() {
            return;
        }
        if self.screens.len() > 1 && n < self.remembered.len() {
            self.remembered.remove(n);
        }
        self.screens.remove(n);
    }

    /// Point open screens whose saved display id isn't connected (ids can change after
    /// a restart or replugging) at the same monitor, then remember each screen's setup.
    /// Called every frame with the current displays.
    pub fn sync_screens(&mut self, displays: &[super::screens::Display]) {
        use super::screens::resolve_display;
        let connected = |id: u32| {
            displays
                .iter()
                .any(|d| d.id == id && !d.is_control_display())
        };
        for (n, screen) in self.screens.iter_mut().enumerate() {
            let memory = self.remembered.get(n);
            if !screen.virtual_screen {
                if let Some(id) = screen.display.filter(|id| !connected(*id)) {
                    let key = memory
                        .filter(|m| m.display == Some(id))
                        .and_then(|m| m.display_key.as_ref());
                    if let Some(found) = resolve_display(Some(id), key, displays) {
                        screen.display = Some(found);
                    }
                }
            }
            let display_key = match screen.display {
                _ if screen.virtual_screen => None,
                Some(id) => displays
                    .iter()
                    .find(|d| d.id == id)
                    .map(|d| d.key)
                    // Disconnected right now: keep what we knew about it.
                    .or_else(|| {
                        memory
                            .filter(|m| m.display == Some(id))
                            .and_then(|m| m.display_key)
                    }),
                None => None,
            };
            let setup = StageScreenSetup {
                layout: screen.layout.clone(),
                display: if screen.virtual_screen {
                    None
                } else {
                    screen.display
                },
                display_key,
                fill_display: screen.fill_display,
                always_on_top: screen.always_on_top,
                virtual_screen: screen.virtual_screen,
            };
            match self.remembered.get_mut(n) {
                Some(slot) => {
                    if *slot != setup {
                        *slot = setup;
                    }
                }
                None => self.remembered.push(setup),
            }
        }
    }

    pub fn layout(&self, id: &str) -> Option<&StageLayout> {
        self.layouts
            .iter()
            .find(|l| l.id == id)
            .or_else(|| self.layouts.first())
    }

    pub fn show_message(&mut self, shown: bool) {
        self.message_shown = shown;
        self.message_shown_at = shown.then(Instant::now);
    }

    /// The stage message while it is shown, and whether it is in a flash phase.
    pub fn message_state(&self) -> (Option<String>, bool) {
        if !self.message_shown || self.message.trim().is_empty() {
            return (None, false);
        }
        let flash = self.message_shown_at.is_some_and(|t| {
            let ms = t.elapsed().as_millis();
            ms < 3000 && (ms / 400) % 2 == 0
        });
        (Some(self.message.clone()), flash)
    }
}

fn color(c: [u8; 3]) -> egui::Color32 {
    egui::Color32::from_rgb(c[0], c[1], c[2])
}

/// Paint `layout` into `rect`. `preview` paints the audience screen for ScreenPreview items.
pub(super) fn paint_layout(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    layout: &StageLayout,
    snap: &StageSnapshot,
    mut preview: impl FnMut(&mut egui::Ui, egui::Rect),
) {
    ui.painter()
        .rect_filled(rect, 0.0, color(layout.background));
    for item in &layout.items {
        if matches!(
            item.kind,
            ItemKind::CurrentKey | ItemKind::NextKey | ItemKind::StageMessage | ItemKind::Timer
        ) && item_text(item, snap).is_empty()
        {
            continue;
        }
        let r = item_rect(rect, item.rect);
        let flash = item.flash && snap.message_flash;
        if let Some(bg) = item.background {
            ui.painter().rect_filled(r, rect.height() * 0.01, color(bg));
        }
        if flash {
            ui.painter().rect_filled(
                r,
                rect.height() * 0.01,
                egui::Color32::from_rgb(0xd9, 0x2d, 0x3b),
            );
        }
        let mut body = r.shrink(rect.height() * 0.006);
        if item.show_label && !item.kind.caption().is_empty() {
            let size = rect.height() * 0.028;
            ui.painter().with_clip_rect(r).text(
                body.left_top(),
                egui::Align2::LEFT_TOP,
                item.kind.caption(),
                egui::FontId::new(size, egui::FontFamily::Name("bold".into())),
                color(layout.label_color),
            );
            body.min.y += size * 1.25;
        }
        if item.kind == ItemKind::ChordChart {
            if let Some(current) = &snap.chords_current {
                let rows = super::chord_charts::stage_rows(
                    current,
                    snap.chords_next.as_ref(),
                    snap.chords_key.as_deref(),
                );
                super::chord_charts::paint_stage_chords(
                    ui,
                    body,
                    &rows,
                    item.font_size * rect.height(),
                    color(item.color),
                    color(layout.label_color),
                    color(GREY),
                );
            }
            continue;
        }
        if item.kind == ItemKind::ScreenPreview {
            let w = body.width().min(body.height() * 16.0 / 9.0);
            let screen = egui::Rect::from_center_size(body.center(), egui::vec2(w, w * 9.0 / 16.0));
            ui.painter().rect_filled(screen, 0.0, egui::Color32::BLACK);
            preview(ui, screen);
            continue;
        }
        let text = item_text(item, snap);
        if text.is_empty() {
            continue;
        }
        let mono = matches!(
            item.kind,
            ItemKind::Clock | ItemKind::Timer | ItemKind::SlideCounter
        );
        fitted_text(
            ui,
            body,
            &text,
            item.font_size * rect.height(),
            color(item.color),
            item.align,
            mono,
        );
    }
    let mut banner_top = None;
    if let Some(message) = &snap.message {
        if !layout
            .items
            .iter()
            .any(|i| i.kind == ItemKind::StageMessage)
        {
            super::team_messages::paint_banner(ui, rect, message, snap.message_flash);
            banner_top = Some(super::team_messages::BANNER_TOP);
        }
    }
    super::countdowns::paint(ui, rect, &snap.countdowns, banner_top);
}

fn item_rect(canvas: egui::Rect, f: [f32; 4]) -> egui::Rect {
    egui::Rect::from_min_size(
        canvas.min + egui::vec2(f[0] * canvas.width(), f[1] * canvas.height()),
        egui::vec2(f[2] * canvas.width(), f[3] * canvas.height()),
    )
}

fn item_text(item: &StageItem, snap: &StageSnapshot) -> String {
    match item.kind {
        ItemKind::Clock => super::stage_view::clock_text(),
        ItemKind::CurrentSlide => snap.current.clone(),
        ItemKind::NextSlide => snap.next.clone().unwrap_or_default(),
        ItemKind::CurrentKey => snap.current_key.clone().unwrap_or_default(),
        ItemKind::NextKey => snap.next_key.clone().unwrap_or_default(),
        ItemKind::CurrentNotes => snap.notes.clone(),
        ItemKind::SlideCounter => snap.counter.clone().unwrap_or_default(),
        ItemKind::GroupLabel => snap.group.clone().unwrap_or_default(),
        ItemKind::Timer => snap
            .timer
            .as_ref()
            .map(|(_, v)| v.clone())
            .unwrap_or_default(),
        ItemKind::StageMessage => snap.message.clone().unwrap_or_default(),
        ItemKind::PresentationName => snap.show.clone().unwrap_or_default(),
        ItemKind::CurrentPlanItem => snap.plan_now.clone().unwrap_or_default(),
        ItemKind::NextPlanItem => snap.plan_next.clone().unwrap_or_default(),
        ItemKind::Text => item.text.clone(),
        ItemKind::ScreenPreview | ItemKind::ChordChart => String::new(),
    }
}

/// Wrapped text at the largest size up to `max_size` that fits `rect`.
pub(super) fn fitted_text(
    ui: &egui::Ui,
    rect: egui::Rect,
    text: &str,
    max_size: f32,
    color: egui::Color32,
    align: Align,
    mono: bool,
) {
    if text.is_empty() || rect.width() < 4.0 || rect.height() < 4.0 {
        return;
    }
    let mut size = max_size.max(6.0);
    let halign = match align {
        Align::Left => egui::Align::LEFT,
        Align::Center => egui::Align::Center,
        Align::Right => egui::Align::RIGHT,
    };
    let galley = loop {
        let font = if mono {
            egui::FontId::monospace(size)
        } else {
            egui::FontId::proportional(size)
        };
        let mut job = egui::text::LayoutJob::single_section(
            text.to_string(),
            egui::TextFormat::simple(font, color),
        );
        job.wrap.max_width = rect.width();
        job.halign = halign;
        let galley = ui.fonts_mut(|f| f.layout_job(job));
        if (galley.size().y <= rect.height() && galley.size().x <= rect.width() + 1.0)
            || size <= 6.0
        {
            break galley;
        }
        size *= 0.92;
    };
    let x = match align {
        Align::Left => rect.left(),
        Align::Center => rect.center().x,
        Align::Right => rect.right(),
    };
    let y = rect.center().y - galley.size().y / 2.0;
    ui.painter()
        .with_clip_rect(rect.expand(2.0))
        .galley(egui::pos2(x, y), galley, color);
}

/// Sample content so layouts can be designed without a live show.
fn sample_snapshot(snap: &StageSnapshot) -> StageSnapshot {
    let mut s = snap.clone();
    if s.current.is_empty() {
        s.current = "Amazing grace, how sweet the sound\nThat saved a wretch like me".into();
    }
    if s.next.is_none() {
        s.next = Some("I once was lost, but now am found\nWas blind, but now I see".into());
    }
    if s.current_key.is_none() {
        s.current_key = Some("D".into());
    }
    if s.next_key.is_none() {
        s.next_key = Some("G".into());
    }
    if s.notes.is_empty() {
        s.notes = "Pause after the chorus. Band drops out on verse 3.".into();
    }
    if s.counter.is_none() {
        s.counter = Some("2 / 6".into());
    }
    if s.group.is_none() {
        s.group = Some("Verse 1".into());
    }
    if s.timer.is_none() {
        s.timer = Some(("Sermon".into(), "00:12:30".into()));
    }
    if s.message.is_none() {
        s.message = Some("Stage message appears here".into());
    }
    if s.show.is_none() {
        s.show = Some("Amazing Grace".into());
    }
    if s.plan_now.is_none() {
        s.plan_now = Some("Worship › Amazing Grace".into());
    }
    if s.plan_next.is_none() {
        s.plan_next = Some("Announcements".into());
    }
    if s.chords_current.is_none() {
        let section = |label: &str, lines: &[&str]| canticle_model::chord_sheet::SheetSection {
            label: label.into(),
            lines: lines
                .iter()
                .map(|line| canticle_model::chords::line_from_chordpro(line, ""))
                .collect(),
            repeat: false,
        };
        s.chords_current = Some(section(
            "Verse 1",
            &[
                "A[D]mazing [D7]grace, how [G]sweet the [D]sound",
                "That [D]saved a wretch like [A]me",
            ],
        ));
        s.chords_next = Some(section(
            "Verse 2",
            &["'Twas [D]grace that taught my [G]heart to [D]fear"],
        ));
        s.chords_key = Some("Key: D".into());
    }
    s
}

impl CanticleApp {
    /// The Stage Editor (ProPresenter's): layouts list, canvas, inspector.
    pub(super) fn show_stage_editor(&mut self, ui: &mut egui::Ui) {
        let Some((mut layout_index, mut selected)) = self.stage.editor else {
            return;
        };
        if self.stage.layouts.is_empty() {
            self.stage.layouts = starter_layouts();
        }
        layout_index = layout_index.min(self.stage.layouts.len() - 1);
        let snap = sample_snapshot(&self.stage_snapshot());
        let full = ui.available_rect_before_wrap();

        // --- header ---
        ui.horizontal(|ui| {
            ui.heading("Stage Editor");
            ui.add_space(12.0);
            super::mac_menu_button(ui, "+ Add Item", |ui| {
                for kind in ItemKind::ALL {
                    if ui.button(kind.label()).clicked() {
                        let mut item = StageItem::new(kind, [0.3, 0.4, 0.4, 0.2], 0.08, WHITE);
                        if kind == ItemKind::Text {
                            item.text = "Text".into();
                        }
                        self.stage.layouts[layout_index].items.push(item);
                        selected = Some(self.stage.layouts[layout_index].items.len() - 1);
                        ui.close();
                    }
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Done").clicked() {
                    self.stage.editor = None;
                }
            });
        });
        if self.stage.editor.is_none() {
            return;
        }
        ui.add_space(6.0);

        let body = egui::Rect::from_min_max(ui.cursor().min, full.max);
        let list = egui::Rect::from_min_size(body.min, egui::vec2(190.0, body.height()));
        let inspector =
            egui::Rect::from_min_max(egui::pos2(body.right() - 250.0, body.top()), body.max);
        let stage_area = egui::Rect::from_min_max(
            egui::pos2(list.right() + 12.0, body.top()),
            egui::pos2(inspector.left() - 12.0, body.bottom()),
        );

        // --- layouts list ---
        ui.painter().rect_filled(list, 4.0, theme::DETAIL_BG);
        let mut list_ui = ui.new_child(egui::UiBuilder::new().max_rect(list.shrink(6.0)));
        list_ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("LAYOUTS")
                    .size(11.0)
                    .color(theme::TEXT_SECONDARY),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("+").on_hover_text("New layout").clicked() {
                    self.stage.layouts.push(StageLayout {
                        name: format!("Layout {}", self.stage.layouts.len() + 1),
                        ..Default::default()
                    });
                    layout_index = self.stage.layouts.len() - 1;
                    selected = None;
                }
            });
        });
        let mut duplicate = None;
        let mut delete = None;
        egui::ScrollArea::vertical()
            .id_salt("stage_layouts_list")
            .show(&mut list_ui, |ui| {
                for (i, layout) in self.stage.layouts.iter().enumerate() {
                    let on = i == layout_index;
                    let resp = ui.add_sized(
                        [ui.available_width(), 24.0],
                        egui::Button::selectable(on, &layout.name),
                    );
                    if resp.clicked() {
                        layout_index = i;
                        selected = None;
                    }
                    egui::Popup::context_menu(&resp)
                        .style(super::mac_menu_style)
                        .show(|ui| {
                            if ui.button("Duplicate").clicked() {
                                duplicate = Some(i);
                                ui.close();
                            }
                            if ui
                                .add_enabled(
                                    self.stage.layouts.len() > 1,
                                    egui::Button::new("Delete"),
                                )
                                .clicked()
                            {
                                delete = Some(i);
                                ui.close();
                            }
                        });
                }
            });
        if let Some(i) = duplicate {
            let mut copy = self.stage.layouts[i].clone();
            copy.id = super::uid();
            copy.name = format!("{} copy", copy.name);
            self.stage.layouts.insert(i + 1, copy);
            layout_index = i + 1;
        }
        if let Some(i) = delete {
            self.stage.layouts.remove(i);
            layout_index = layout_index.min(self.stage.layouts.len() - 1);
            selected = None;
        }

        // --- canvas ---
        let w = stage_area.width().min(stage_area.height() * 16.0 / 9.0);
        let canvas = egui::Rect::from_center_size(
            egui::pos2(stage_area.center().x, stage_area.top() + w * 9.0 / 32.0),
            egui::vec2(w, w * 9.0 / 16.0),
        );
        let preview_output = self
            .preview_output_index()
            .and_then(|i| self.outputs.get(i));
        let format = self.output_target_format;
        {
            let layout = &self.stage.layouts[layout_index];
            let mut canvas_ui = ui.new_child(egui::UiBuilder::new().max_rect(canvas));
            paint_layout(&mut canvas_ui, canvas, layout, &snap, |ui, r| {
                if let Some(o) = preview_output {
                    super::output_view::paint(
                        ui,
                        r,
                        o,
                        format,
                        egui::Id::unique("stage_editor_preview").value(),
                    );
                }
            });
        }
        ui.painter().rect_stroke(
            canvas,
            0.0,
            egui::Stroke::new(1.0, theme::PRIMARY_LIGHTER),
            egui::StrokeKind::Outside,
        );
        let bg_click = ui.interact(
            canvas,
            ui.scope_id().with("stage_canvas_bg"),
            egui::Sense::click(),
        );
        if bg_click.clicked() {
            selected = None;
        }
        let snap_to = |v: f32| (v * 200.0).round() / 200.0;
        let count = self.stage.layouts[layout_index].items.len();
        // Indexing (not iterating) keeps `self` free for the mutable borrows in the body.
        #[allow(clippy::needless_range_loop)]
        for i in 0..count {
            let item_r = item_rect(canvas, self.stage.layouts[layout_index].items[i].rect);
            let resp = ui.interact(
                item_r,
                ui.scope_id().with(("stage_item", layout_index, i)),
                egui::Sense::click_and_drag(),
            );
            if resp.clicked() || resp.drag_started() {
                selected = Some(i);
            }
            if resp.dragged() {
                let d = resp.drag_delta();
                let r = &mut self.stage.layouts[layout_index].items[i].rect;
                r[0] = (r[0] + d.x / canvas.width()).clamp(0.0, 1.0 - r[2]);
                r[1] = (r[1] + d.y / canvas.height()).clamp(0.0, 1.0 - r[3]);
            }
            if resp.drag_stopped() {
                let r = &mut self.stage.layouts[layout_index].items[i].rect;
                r[0] = snap_to(r[0]);
                r[1] = snap_to(r[1]);
            }
            let stroke = if selected == Some(i) {
                egui::Stroke::new(2.0, theme::ACCENT)
            } else if resp.hovered() {
                egui::Stroke::new(1.0, egui::Color32::from_white_alpha(120))
            } else {
                egui::Stroke::new(1.0, egui::Color32::from_white_alpha(40))
            };
            ui.painter()
                .rect_stroke(item_r, 0.0, stroke, egui::StrokeKind::Inside);
        }
        // resize handle on the selected item (drawn and hit-tested last so it wins)
        if let Some(i) = selected.filter(|&i| i < count) {
            let item_r = item_rect(canvas, self.stage.layouts[layout_index].items[i].rect);
            let handle =
                egui::Rect::from_center_size(item_r.right_bottom(), egui::vec2(12.0, 12.0));
            let resp = ui
                .interact(
                    handle,
                    ui.scope_id().with(("stage_handle", layout_index, i)),
                    egui::Sense::drag(),
                )
                .on_hover_cursor(egui::CursorIcon::ResizeNwSe);
            ui.painter().rect_filled(handle, 2.0, theme::ACCENT);
            ui.painter().rect_stroke(
                handle,
                2.0,
                egui::Stroke::new(1.0, egui::Color32::WHITE),
                egui::StrokeKind::Inside,
            );
            if resp.dragged() {
                let d = resp.drag_delta();
                let r = &mut self.stage.layouts[layout_index].items[i].rect;
                r[2] = (r[2] + d.x / canvas.width()).clamp(0.03, 1.0 - r[0]);
                r[3] = (r[3] + d.y / canvas.height()).clamp(0.03, 1.0 - r[1]);
            }
            if resp.drag_stopped() {
                let r = &mut self.stage.layouts[layout_index].items[i].rect;
                r[2] = snap_to(r[2]);
                r[3] = snap_to(r[3]);
            }
        }
        // keyboard: delete / nudge
        if let Some(i) = selected.filter(|&i| i < count) {
            if !ui.ctx().text_edit_focused() {
                let (del, dx, dy) = ui.input(|inp| {
                    (
                        inp.key_pressed(egui::Key::Delete) || inp.key_pressed(egui::Key::Backspace),
                        (inp.key_pressed(egui::Key::ArrowRight) as i32
                            - inp.key_pressed(egui::Key::ArrowLeft) as i32)
                            as f32,
                        (inp.key_pressed(egui::Key::ArrowDown) as i32
                            - inp.key_pressed(egui::Key::ArrowUp) as i32)
                            as f32,
                    )
                });
                if del {
                    self.stage.layouts[layout_index].items.remove(i);
                    selected = None;
                } else if dx != 0.0 || dy != 0.0 {
                    let r = &mut self.stage.layouts[layout_index].items[i].rect;
                    r[0] = (r[0] + dx * 0.005).clamp(0.0, 1.0 - r[2]);
                    r[1] = (r[1] + dy * 0.005).clamp(0.0, 1.0 - r[3]);
                }
            }
        }
        let hint_pos = egui::pos2(canvas.left(), canvas.bottom() + 10.0);
        ui.painter().text(
            hint_pos,
            egui::Align2::LEFT_TOP,
            "Drag to move · blue corner resizes · arrows nudge · Delete removes",
            egui::FontId::proportional(12.0),
            theme::TEXT_SECONDARY,
        );

        // --- inspector ---
        ui.painter().rect_filled(inspector, 4.0, theme::DETAIL_BG);
        let mut insp = ui.new_child(egui::UiBuilder::new().max_rect(inspector.shrink(10.0)));
        egui::ScrollArea::vertical()
            .id_salt("stage_inspector")
            .show(&mut insp, |ui| {
                let layout = &mut self.stage.layouts[layout_index];
                ui.label(
                    egui::RichText::new("LAYOUT")
                        .size(11.0)
                        .color(theme::TEXT_SECONDARY),
                );
                ui.horizontal(|ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(&mut layout.name);
                });
                ui.horizontal(|ui| {
                    ui.label("Background");
                    ui.color_edit_button_srgb(&mut layout.background);
                });
                ui.horizontal(|ui| {
                    ui.label("Label color");
                    ui.color_edit_button_srgb(&mut layout.label_color);
                });
                ui.separator();
                let Some(i) = selected.filter(|&i| i < layout.items.len()) else {
                    ui.weak("Select an item on the canvas to edit it, or use + Add Item.");
                    return;
                };
                let mut remove = false;
                let mut order: i32 = 0;
                let item = &mut layout.items[i];
                ui.label(
                    egui::RichText::new("ITEM")
                        .size(11.0)
                        .color(theme::TEXT_SECONDARY),
                );
                egui::ComboBox::from_id_salt("stage_item_kind")
                    .selected_text(item.kind.label())
                    .width(200.0)
                    .show_ui(ui, |ui| {
                        for kind in ItemKind::ALL {
                            ui.selectable_value(&mut item.kind, kind, kind.label());
                        }
                    });
                if item.kind == ItemKind::Text {
                    ui.add(
                        egui::TextEdit::multiline(&mut item.text)
                            .desired_rows(2)
                            .desired_width(f32::INFINITY),
                    );
                }
                ui.horizontal(|ui| {
                    ui.label("Size");
                    let mut pct = item.font_size * 100.0;
                    if ui
                        .add(
                            egui::DragValue::new(&mut pct)
                                .range(1.0..=40.0)
                                .speed(0.2)
                                .suffix("%"),
                        )
                        .changed()
                    {
                        item.font_size = pct / 100.0;
                    }
                    ui.label("Color");
                    ui.color_edit_button_srgb(&mut item.color);
                });
                ui.horizontal(|ui| {
                    ui.label("Align");
                    ui.selectable_value(&mut item.align, Align::Left, "Left");
                    ui.selectable_value(&mut item.align, Align::Center, "Center");
                    ui.selectable_value(&mut item.align, Align::Right, "Right");
                });
                ui.horizontal(|ui| {
                    let mut has_bg = item.background.is_some();
                    if ui.checkbox(&mut has_bg, "Background").changed() {
                        item.background = has_bg.then_some([0x22, 0x22, 0x22]);
                    }
                    if let Some(bg) = &mut item.background {
                        ui.color_edit_button_srgb(bg);
                    }
                });
                ui.checkbox(
                    &mut item.show_label,
                    format!("Show label ({})", item.kind.caption()),
                );
                ui.checkbox(&mut item.flash, "Flash when stage message is shown");
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new("POSITION (% of screen)")
                        .size(11.0)
                        .color(theme::TEXT_SECONDARY),
                );
                let mut pct = item.rect.map(|v| v * 100.0);
                let mut changed = false;
                egui::Grid::new("stage_item_pos")
                    .num_columns(4)
                    .show(ui, |ui| {
                        ui.label("X");
                        changed |= ui
                            .add(
                                egui::DragValue::new(&mut pct[0])
                                    .range(0.0..=100.0)
                                    .speed(0.2),
                            )
                            .changed();
                        ui.label("Y");
                        changed |= ui
                            .add(
                                egui::DragValue::new(&mut pct[1])
                                    .range(0.0..=100.0)
                                    .speed(0.2),
                            )
                            .changed();
                        ui.end_row();
                        ui.label("W");
                        changed |= ui
                            .add(
                                egui::DragValue::new(&mut pct[2])
                                    .range(3.0..=100.0)
                                    .speed(0.2),
                            )
                            .changed();
                        ui.label("H");
                        changed |= ui
                            .add(
                                egui::DragValue::new(&mut pct[3])
                                    .range(3.0..=100.0)
                                    .speed(0.2),
                            )
                            .changed();
                        ui.end_row();
                    });
                if changed {
                    item.rect = pct.map(|v| v / 100.0);
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("Bring forward").clicked() {
                        order = 1;
                    }
                    if ui.button("Send back").clicked() {
                        order = -1;
                    }
                });
                ui.horizontal(|ui| {
                    if ui.button("Duplicate").clicked() {
                        order = 2;
                    }
                    if ui.button("Delete").clicked() {
                        remove = true;
                    }
                });
                if remove {
                    layout.items.remove(i);
                    selected = None;
                } else if order == 1 && i + 1 < layout.items.len() {
                    layout.items.swap(i, i + 1);
                    selected = Some(i + 1);
                } else if order == -1 && i > 0 {
                    layout.items.swap(i, i - 1);
                    selected = Some(i - 1);
                } else if order == 2 {
                    let mut copy = layout.items[i].clone();
                    copy.rect[0] = (copy.rect[0] + 0.02).min(1.0 - copy.rect[2]);
                    copy.rect[1] = (copy.rect[1] + 0.02).min(1.0 - copy.rect[3]);
                    layout.items.push(copy);
                    selected = Some(layout.items.len() - 1);
                }
            });
        if self.stage.editor.is_some() {
            self.stage.editor = Some((layout_index, selected));
        }
    }

    /// Right panel Stage tab: stage screens with their layouts, plus the stage message.
    pub(super) fn stage_screens_tab(&mut self, ui: &mut egui::Ui) {
        let names: Vec<(String, String)> = self
            .stage
            .layouts
            .iter()
            .map(|l| (l.id.clone(), l.name.clone()))
            .collect();
        let displays = self.display_cache();
        let mut close = None;
        for (n, screen) in self.stage.screens.iter_mut().enumerate() {
            egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(format!("Stage Screen {}", n + 1)).size(13.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Close").clicked() { close = Some(n); }
                    });
                });
                let current = names.iter().find(|(id, _)| *id == screen.layout).map(|(_, n)| n.as_str()).unwrap_or("Layout");
                egui::ComboBox::from_id_salt(("stage_screen_layout", n)).selected_text(current).width(ui.available_width()).show_ui(ui, |ui| {
                    for (id, name) in &names { ui.selectable_value(&mut screen.layout, id.clone(), name); }
                });
                ui.add_space(4.0);
                // Never offer the presenter's control display — keep it free for operating.
                // Off macOS the control monitor follows the control window, so keep the
                // assignment; Placement never covers the control monitor anyway.
                if cfg!(target_os = "macos") && screen.display.is_some_and(|id| displays.iter().any(|d| d.id == id && d.is_control_display())) {
                    screen.display = None;
                    screen.fill_display = false;
                }
                let assignable = super::screens::output_displays(&displays);
                let dest = if screen.virtual_screen {
                    "Virtual (setup / preview)".into()
                } else {
                    match screen.display.and_then(|id| assignable.iter().find(|(_, d)| d.id == id).map(|(i, _)| *i)) {
                        Some(i) => displays[i].label(i),
                        None if screen.display.is_some() => "Disconnected display".into(),
                        None => "Window".into(),
                    }
                };
                egui::ComboBox::from_id_salt(("stage_screen_display", n)).selected_text(dest).width(ui.available_width()).show_ui(ui, |ui| {
                    if ui.selectable_label(!screen.virtual_screen && screen.display.is_none(), "Window").clicked() {
                        screen.virtual_screen = false;
                        screen.display = None;
                    }
                    if ui.selectable_label(screen.virtual_screen, "Virtual (setup / preview)").clicked() {
                        screen.virtual_screen = true;
                        screen.display = None;
                    }
                    for &(i, d) in &assignable {
                        let selected = !screen.virtual_screen && screen.display == Some(d.id);
                        if ui.selectable_label(selected, d.label(i)).clicked() {
                            screen.virtual_screen = false;
                            screen.display = Some(d.id);
                        }
                    }
                });
                if !screen.virtual_screen {
                    ui.checkbox(&mut screen.fill_display, "Fill the display");
                    ui.checkbox(&mut screen.always_on_top, "Always on top");
                    ui.label(egui::RichText::new("Presenter's main computer stays free; use Virtual to set up without a stage monitor.").size(11.0).color(theme::TEXT_SECONDARY));
                } else {
                    ui.label(egui::RichText::new("Shown in Stage layouts / editor for setup — no stage window covers the presenter.").size(11.0).color(theme::TEXT_SECONDARY));
                }
            });
            ui.painter().hline(
                ui.max_rect().x_range(),
                ui.cursor().top(),
                egui::Stroke::new(1.0, egui::Color32::from_black_alpha(120)),
            );
        }
        if let Some(n) = close {
            self.stage.close_screen(n);
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_space(10.0);
            if ui.button("+ Add Stage Screen").clicked() {
                self.stage.add_screen();
            }
            // Presenter hides the layout editor (it is setup, not live control).
            if self.shows(super::app_mode::Panel::ShowLookEditing)
                && ui.button("Edit Layouts…").clicked()
            {
                self.stage.editor = Some((0, None));
            }
        });

        ui.add_space(14.0);
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(10, 0))
            .show(ui, |ui| self.stage_message_panel(ui));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starter_layouts_round_trip_and_fit_on_screen() {
        let layouts = starter_layouts();
        assert!(layouts.len() >= 4);
        for layout in &layouts {
            for item in &layout.items {
                assert!(
                    item.rect[0] + item.rect[2] <= 1.0001 && item.rect[1] + item.rect[3] <= 1.0001,
                    "{} {:?}",
                    layout.name,
                    item.kind
                );
            }
        }
        let json = serde_json::to_string(&StageFile {
            layouts: layouts.clone(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            serde_json::from_str::<StageFile>(&json).unwrap().layouts,
            layouts
        );
        let dir = std::env::temp_dir().join(format!("canticle-stage-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut state = StageState::load(&dir);
        assert_eq!(state.layouts, layouts);
        state.layouts[0].name = "Band".into();
        state.save_if_changed(Some(&dir));
        assert_eq!(StageState::load(&dir).layouts[0].name, "Band");
        state.layouts[0].name = "Choir".into();
        state.save_if_changed(Some(&dir));
        std::fs::write(dir.join(STAGE_FILE), b"").unwrap();
        let recovered = StageState::load(&dir);
        assert_eq!(
            recovered.layouts[0].name, "Band",
            "restored from the backup"
        );
        assert!(recovered.error.is_some());
        let _ = std::fs::remove_dir_all(&dir);
        state.message = "Wrap up".into();
        state.show_message(true);
        assert_eq!(state.message_state().0.as_deref(), Some("Wrap up"));
        state.show_message(false);
        assert_eq!(state.message_state().0, None);
    }

    fn display(id: u32, serial: u32) -> crate::screens::Display {
        crate::screens::Display {
            id,
            main: false,
            rect: egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1920.0, 1080.0)),
            key: crate::screens::DisplayKey {
                vendor: 0x4c2d,
                model: 0x1234,
                serial,
                width: 1920,
                height: 1080,
                origin: None,
            },
            monitor: None,
            name: None,
        }
    }

    fn stage_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("canticle-stage-{name}-{}", crate::uid()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn stage_screens_reopen_on_their_display_after_a_restart() {
        let dir = stage_dir("restore");
        let mut state = StageState::load(&dir);
        state.open_all();
        assert_eq!(state.screens.len(), 1, "first time: one screen");
        state.screens[0].display = Some(3);
        state.screens[0].layout = state.layouts[1].id.clone();
        state.screens[0].always_on_top = true;
        state.add_screen();
        state.screens[1].virtual_screen = true;
        state.sync_screens(&[display(3, 111)]);
        state.save_if_changed(Some(&dir));

        // Relaunch: the monitor is back with a new CoreGraphics id.
        let mut state = StageState::load(&dir);
        assert!(
            state.screens.is_empty(),
            "nothing opens until Stage is turned on"
        );
        state.open_all();
        assert_eq!(state.screens.len(), 2);
        state.sync_screens(&[display(8, 222), display(6, 111)]);
        assert_eq!(state.screens[0].display, Some(6));
        assert_eq!(state.screens[0].layout, state.layouts[1].id);
        assert!(state.screens[0].always_on_top);
        assert!(state.screens[1].virtual_screen);

        // Turning Stage off and on keeps the setup.
        state.close_all();
        state.open_all();
        assert_eq!(state.screens[0].display, Some(6));

        // Monitor not connected: the screen keeps its assignment (shown as disconnected,
        // opened as a window) and finds the monitor again when it is plugged in.
        state.close_all();
        state.open_all();
        state.sync_screens(&[]);
        assert_eq!(state.screens[0].display, Some(6));
        assert_eq!(
            state.remembered[0].display_key.map(|k| k.serial),
            Some(111),
            "still remembered"
        );
        state.sync_screens(&[display(12, 111)]);
        assert_eq!(state.screens[0].display, Some(12));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn closing_one_of_several_stage_screens_forgets_only_that_one() {
        let mut state = StageState::default();
        state.add_screen();
        state.add_screen();
        state.screens[1].display = Some(4);
        state.sync_screens(&[display(4, 1)]);
        state.close_screen(0);
        assert_eq!(state.remembered.len(), 1);
        assert_eq!(state.remembered[0].display, Some(4));
        state.close_screen(0);
        assert_eq!(
            state.remembered.len(),
            1,
            "the last one is kept, like Stage off"
        );
        state.open_all();
        assert_eq!(state.screens[0].display, Some(4));
    }

    #[test]
    fn stage_files_without_screens_still_load() {
        let file: StageFile = serde_json::from_value(serde_json::json!({ "layouts": [] })).unwrap();
        assert!(file.screens.is_empty());
        let setup: StageScreenSetup =
            serde_json::from_value(serde_json::json!({ "layout": "x" })).unwrap();
        assert!(setup.fill_display && setup.display_key.is_none());
    }
}

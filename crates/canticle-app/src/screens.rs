//! Screens and Looks: ProPresenter's Configure Screens and Looks, merged with
//! FreeShow's Outputs and Styles.
//!
//! - From ProPresenter: named audience screens assigned to a display, Identify, and
//!   Looks that pick which layers a screen shows (slide, background, props,
//!   messages) with an alternate theme per Look.
//! - From FreeShow: output color, always on top, a per-style line limit
//!   (`Style.lines`), a background color, and the alternate template
//!   (`Style.template`, here an alternate theme).
//!
//! Each audience output is bound to one screen config by its `id` when it opens, so
//! closing or reopening other outputs never changes which config, Look, display or NDI
//! feed it uses. A screen can target a floating window, a physical display, or a
//! virtual destination that only appears in the operator preview. Saved in
//! `proworship-screens.json` in the config folder.

use super::{theme, CanticleApp};
use canticle_model::languages::{language_name, LANGUAGES};
use canticle_model::Item;
use eframe::egui;
use serde::{Deserialize, Serialize};

const SCREENS_FILE: &str = "proworship-screens.json";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub id: String,
    pub name: String,
    /// Background media and effects.
    pub background: bool,
    /// The slide's text and items.
    pub slide: bool,
    /// Overlays placed on the slide itself.
    pub slide_props: bool,
    /// Props toggled from the right panel.
    pub props: bool,
    /// The shown message.
    pub messages: bool,
    /// Alternate theme id; `None` keeps each presentation's own theme.
    pub theme: Option<String>,
    /// Show at most this many lines per text box; 0 shows all.
    pub max_lines: usize,
    /// Solid color behind everything; `None` is black.
    pub bg_color: Option<[u8; 3]>,
    /// Language codes shown for multi-language songs; empty shows all, stacked.
    pub languages: Vec<String>,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            id: "default".into(),
            name: "Default".into(),
            background: true,
            slide: true,
            slide_props: true,
            props: true,
            messages: true,
            theme: None,
            max_lines: 0,
            bg_color: None,
            languages: Vec::new(),
        }
    }
}

pub fn starter_looks() -> Vec<Look> {
    vec![
        Look::default(),
        Look {
            id: "stream".into(),
            name: "Stream (Lower Third)".into(),
            background: false,
            theme: Some(super::themes::LOWER_THIRD_LYRICS_ID.into()),
            max_lines: 2,
            bg_color: Some([0, 255, 0]),
            ..Look::default()
        },
        Look {
            id: "media-only".into(),
            name: "Media Only".into(),
            slide: false,
            slide_props: false,
            messages: false,
            ..Look::default()
        },
        Look {
            id: "text-only".into(),
            name: "Text Only".into(),
            background: false,
            props: false,
            ..Look::default()
        },
    ]
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScreenConfig {
    /// Stable identity an open audience output is bound to. Files saved before ids
    /// existed get fresh ones on load.
    pub id: String,
    pub name: String,
    pub look: String,
    /// CoreGraphics display id; `None` opens a normal window (unless virtual).
    pub display: Option<u32>,
    /// Cover the whole display without a title bar.
    pub fill_display: bool,
    pub always_on_top: bool,
    /// No OS window: live in the operator preview so a helper can set looks/layout up
    /// without a projector and without covering the presenter's Mac.
    #[serde(default)]
    pub virtual_screen: bool,
    pub color: [u8; 3],
}

impl Default for ScreenConfig {
    fn default() -> Self {
        ScreenConfig {
            id: new_screen_id(),
            name: "Screen".into(),
            look: "default".into(),
            display: None,
            fill_display: true,
            always_on_top: false,
            virtual_screen: false,
            // Graphite, like the rest of the chrome; each screen can pick its own.
            color: [0xa1, 0xa1, 0xa6],
        }
    }
}

impl ScreenConfig {
    /// True when this destination should not open an OS window.
    pub fn is_virtual(&self) -> bool {
        self.virtual_screen
    }
}

/// A process-unique screen id.
fn new_screen_id() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    format!(
        "screen-{}-{}",
        unique_suffix(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct ScreensFile {
    looks: Vec<Look>,
    screens: Vec<ScreenConfig>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Selection {
    Screen(usize),
    Look(usize),
}

#[derive(Default)]
pub struct ScreensState {
    pub looks: Vec<Look>,
    pub screens: Vec<ScreenConfig>,
    saved: ScreensFile,
    persist: bool,
    pub open: bool,
    pub selected: Option<Selection>,
    pub identify_until: Option<std::time::Instant>,
    pub error: Option<String>,
}

impl ScreensState {
    pub fn new() -> Self {
        ScreensState {
            looks: starter_looks(),
            screens: vec![ScreenConfig {
                name: "Audience".into(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    pub fn load(config_dir: &std::path::Path) -> Self {
        let (file, warning) =
            canticle_store::load_with_backup::<ScreensFile>(&config_dir.join(SCREENS_FILE));
        let mut state = Self::new();
        state.error = warning;
        if let Some(file) = file {
            if !file.looks.is_empty() {
                state.looks = file.looks;
            }
            if !file.screens.is_empty() {
                state.screens = file.screens;
            }
        }
        state.ensure_unique_ids();
        state.saved = state.file();
        state.persist = true;
        state
    }

    fn file(&self) -> ScreensFile {
        ScreensFile {
            looks: self.looks.clone(),
            screens: self.screens.clone(),
        }
    }

    pub fn save_if_changed(&mut self, config_dir: Option<&std::path::Path>) {
        if !self.persist {
            return;
        }
        let file = self.file();
        if file == self.saved {
            return;
        }
        if let Some(dir) = config_dir {
            let result = canticle_store::save_prefs(&dir.join(SCREENS_FILE), &file);
            if let Err(e) = result {
                self.error = Some(format!("Could not save screens: {e}"));
                return;
            }
        }
        self.saved = file;
    }

    /// Give every screen a non-empty id no other screen shares.
    fn ensure_unique_ids(&mut self) {
        let mut seen = std::collections::HashSet::new();
        for s in &mut self.screens {
            if s.id.is_empty() || !seen.insert(s.id.clone()) {
                s.id = new_screen_id();
                seen.insert(s.id.clone());
            }
        }
    }

    /// Position of the screen with this id.
    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.screens.iter().position(|s| s.id == id)
    }

    /// Config of the screen with this id.
    pub fn by_id(&self, id: &str) -> Option<&ScreenConfig> {
        self.screens.iter().find(|s| s.id == id)
    }

    /// Screen config `n`, created on demand.
    pub fn config(&mut self, n: usize) -> &ScreenConfig {
        while self.screens.len() <= n {
            let name = format!("Screen {}", self.screens.len() + 1);
            self.screens.push(ScreenConfig {
                name,
                ..Default::default()
            });
        }
        &self.screens[n]
    }

    pub fn look(&self, id: &str) -> Look {
        self.looks
            .iter()
            .find(|l| l.id == id)
            .or(self.looks.first())
            .cloned()
            .unwrap_or_default()
    }

    pub fn identifying(&self) -> bool {
        self.identify_until
            .is_some_and(|t| std::time::Instant::now() < t)
    }
}

/// Keep at most `max` lines in each text box (FreeShow's style line limit).
pub fn limit_lines(items: &mut [Item], max: usize) {
    if max == 0 {
        return;
    }
    for item in items {
        if let Some(lines) = &mut item.lines {
            // Empty lines are spacing, not content; skip past them before counting.
            let mut kept = 0;
            let mut cut = lines.len();
            for (i, line) in lines.iter().enumerate() {
                if line.text.iter().any(|r| !r.value.trim().is_empty()) {
                    kept += 1;
                    if kept > max {
                        cut = i;
                        break;
                    }
                }
            }
            lines.truncate(cut);
        }
    }
}

pub fn limit_text_lines(text: &str, max: usize) -> String {
    if max == 0 {
        return text.to_string();
    }
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .take(max)
        .collect::<Vec<_>>()
        .join("\n")
}

/// A connected display, in the global point coordinates windows are placed with.
#[derive(Clone, Debug)]
pub struct Display {
    pub id: u32,
    pub main: bool,
    pub rect: egui::Rect,
    /// Hardware identity that survives restarts and replugging (CoreGraphics display
    /// ids can change between launches).
    pub key: DisplayKey,
}

/// What we remember about a display so a saved assignment can find it again after a
/// restart: the monitor's vendor / model / serial numbers (from its EDID) and its size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DisplayKey {
    pub vendor: u32,
    pub model: u32,
    pub serial: u32,
    pub width: i64,
    pub height: i64,
}

impl DisplayKey {
    fn same_hardware(&self, other: &DisplayKey) -> bool {
        (self.vendor != 0 || self.model != 0)
            && self.vendor == other.vendor
            && self.model == other.model
            && self.serial == other.serial
    }

    fn same_size(&self, other: &DisplayKey) -> bool {
        self.width > 0 && self.width == other.width && self.height == other.height
    }
}

/// Find the connected output display a saved assignment means: the same monitor
/// (vendor/model/serial) first, then the same CoreGraphics id, then the only display of
/// the same size. `None` when nothing matches; the presenter's control display is never
/// chosen.
pub fn resolve_display(
    saved_id: Option<u32>,
    saved_key: Option<&DisplayKey>,
    displays: &[Display],
) -> Option<u32> {
    let candidates: Vec<&Display> = displays
        .iter()
        .filter(|d| !d.is_control_display())
        .collect();
    let unique = |matches: Vec<&&Display>| (matches.len() == 1).then(|| matches[0].id);
    if let Some(key) = saved_key {
        let hardware: Vec<_> = candidates
            .iter()
            .filter(|d| d.key.same_hardware(key))
            .collect();
        if let Some(id) = unique(hardware) {
            return Some(id);
        }
    }
    if let Some(id) = saved_id.filter(|id| candidates.iter().any(|d| d.id == *id)) {
        return Some(id);
    }
    let key = saved_key?;
    unique(candidates.iter().filter(|d| d.key.same_size(key)).collect())
}

impl Display {
    /// The Mac display that hosts the Canticle control window — never cover it.
    pub fn is_control_display(&self) -> bool {
        self.main
    }

    pub fn label(&self, n: usize) -> String {
        let kind = if self.is_control_display() {
            "Main display"
        } else {
            "Display"
        };
        format!(
            "{kind} {} — {}×{}",
            n + 1,
            self.rect.width() as i32,
            self.rect.height() as i32
        )
    }
}

/// Displays that audience/stage outputs may cover (everything except the control screen).
pub fn output_displays(displays: &[Display]) -> Vec<(usize, &Display)> {
    displays
        .iter()
        .enumerate()
        .filter(|(_, d)| !d.is_control_display())
        .collect()
}

#[cfg(target_os = "macos")]
pub fn displays() -> Vec<Display> {
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGRect {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
        fn CGDisplayBounds(display: u32) -> CGRect;
        fn CGMainDisplayID() -> u32;
        fn CGDisplayVendorNumber(display: u32) -> u32;
        fn CGDisplayModelNumber(display: u32) -> u32;
        fn CGDisplaySerialNumber(display: u32) -> u32;
    }
    let mut ids = [0u32; 16];
    let mut count = 0u32;
    // SAFETY: the buffer holds 16 ids and we pass 16 as its size.
    let status = unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    if status != 0 {
        return Vec::new();
    }
    // SAFETY: plain value-returning CoreGraphics calls on ids it just returned.
    let main = unsafe { CGMainDisplayID() };
    ids[..count as usize]
        .iter()
        .map(|&id| {
            // SAFETY: plain value-returning CoreGraphics calls on an id it just returned.
            let (b, vendor, model, serial) = unsafe {
                (
                    CGDisplayBounds(id),
                    CGDisplayVendorNumber(id),
                    CGDisplayModelNumber(id),
                    CGDisplaySerialNumber(id),
                )
            };
            Display {
                id,
                main: id == main,
                rect: egui::Rect::from_min_size(
                    egui::pos2(b.x as f32, b.y as f32),
                    egui::vec2(b.w as f32, b.h as f32),
                ),
                key: DisplayKey {
                    vendor,
                    model,
                    serial,
                    width: b.w as i64,
                    height: b.h as i64,
                },
            }
        })
        .collect()
}

#[cfg(not(target_os = "macos"))]
pub fn displays() -> Vec<Display> {
    Vec::new()
}

/// Which kinds of screen presenting should open on its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AutoOpen {
    pub audience: bool,
    pub stage: bool,
}

/// With the auto-open setting on, presenting opens audience screens that are off, and
/// stage screens that are off but were set up before (a stage screen nobody configured
/// is never conjured up). With it off, presenting never opens anything.
pub fn auto_open_screens(
    enabled: bool,
    audience_open: bool,
    stage_open: bool,
    stage_configured: bool,
) -> AutoOpen {
    AutoOpen {
        audience: enabled && !audience_open,
        stage: enabled && !stage_open && stage_configured,
    }
}

/// Window placement a screen config asks for.
#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    pub rect: Option<egui::Rect>,
    pub borderless: bool,
    pub on_top: bool,
}

impl Placement {
    pub fn of(config: &ScreenConfig, displays: &[Display]) -> Self {
        if config.is_virtual() {
            return Placement {
                rect: None,
                borderless: false,
                on_top: false,
            };
        }
        // Never place on the presenter's control display — keep that free for operating.
        let display = config.display.and_then(|id| {
            displays
                .iter()
                .find(|d| d.id == id && !d.is_control_display())
        });
        let rect = display.map(|d| {
            if config.fill_display {
                d.rect
            } else {
                egui::Rect::from_center_size(d.rect.center(), egui::vec2(960.0, 540.0))
            }
        });
        Placement {
            rect,
            borderless: rect.is_some() && config.fill_display,
            on_top: config.always_on_top,
        }
    }

    /// Stage screens use the same Window / Display / Virtual model as audience screens.
    pub fn for_stage(
        display: Option<u32>,
        fill_display: bool,
        always_on_top: bool,
        virtual_screen: bool,
        displays: &[Display],
    ) -> Self {
        Placement::of(
            &ScreenConfig {
                display,
                fill_display,
                always_on_top,
                virtual_screen,
                ..ScreenConfig::default()
            },
            displays,
        )
    }

    pub fn builder(&self, title: String) -> egui::ViewportBuilder {
        let mut b = egui::ViewportBuilder::default().with_title(title);
        b = match self.rect {
            Some(r) => b.with_position(r.min).with_inner_size(r.size()),
            None => b.with_inner_size([960.0, 540.0]),
        };
        if self.borderless {
            b = b.with_decorations(false);
        }
        if self.on_top {
            b = b.with_window_level(egui::WindowLevel::AlwaysOnTop);
        }
        b
    }

    /// Commands that move an open window from `old` to this placement.
    pub fn commands_from(&self, old: &Placement) -> Vec<egui::ViewportCommand> {
        let mut c = Vec::new();
        if self.borderless != old.borderless {
            c.push(egui::ViewportCommand::Decorations(!self.borderless));
        }
        if self.rect != old.rect {
            if let Some(r) = self.rect {
                c.push(egui::ViewportCommand::OuterPosition(r.min));
                c.push(egui::ViewportCommand::InnerSize(r.size()));
            }
        }
        if self.on_top != old.on_top {
            c.push(egui::ViewportCommand::WindowLevel(if self.on_top {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            }));
        }
        c
    }
}

/// Big screen number and name, painted on each audience window while identifying.
pub fn paint_identify(ui: &egui::Ui, rect: egui::Rect, n: usize, config: &ScreenConfig) {
    let [r, g, b] = config.color;
    let color = egui::Color32::from_rgb(r, g, b);
    ui.painter().rect_stroke(
        rect.shrink(6.0),
        0.0,
        egui::Stroke::new(12.0, color),
        egui::StrokeKind::Inside,
    );
    let h = rect.height();
    ui.painter().text(
        rect.center() - egui::vec2(0.0, h * 0.08),
        egui::Align2::CENTER_CENTER,
        (n + 1).to_string(),
        egui::FontId::proportional(h * 0.4),
        egui::Color32::WHITE,
    );
    ui.painter().text(
        rect.center() + egui::vec2(0.0, h * 0.2),
        egui::Align2::CENTER_CENTER,
        &config.name,
        egui::FontId::proportional(h * 0.07),
        egui::Color32::WHITE,
    );
}

fn section_label(ui: &mut egui::Ui, text: &str) {
    ui.add_space(10.0);
    ui.label(
        egui::RichText::new(text)
            .size(11.0)
            .strong()
            .color(theme::TEXT_SECONDARY),
    );
    ui.add_space(2.0);
}

fn list_row(
    ui: &mut egui::Ui,
    selected: bool,
    color: Option<egui::Color32>,
    text: &str,
    detail: &str,
) -> egui::Response {
    let (r, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), egui::Sense::click());
    if selected {
        ui.painter().rect_filled(r, 4.0, theme::SELECTION);
    } else if resp.hovered() {
        ui.painter().rect_filled(r, 4.0, theme::PRIMARY_LIGHTER);
    }
    let mut x = r.left() + 10.0;
    if let Some(c) = color {
        ui.painter()
            .circle_filled(egui::pos2(x + 4.0, r.center().y), 4.0, c);
        x += 16.0;
    }
    ui.painter().text(
        egui::pos2(x, r.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        egui::FontId::proportional(13.0),
        theme::TEXT_PRIMARY,
    );
    ui.painter().text(
        egui::pos2(r.right() - 10.0, r.center().y),
        egui::Align2::RIGHT_CENTER,
        detail,
        egui::FontId::proportional(11.0),
        if selected {
            egui::Color32::from_gray(0xd8)
        } else {
            theme::TEXT_SECONDARY
        },
    );
    resp
}

impl CanticleApp {
    /// Copy each screen's Look onto its audience window and move windows whose
    /// display settings changed. Called once per frame.
    pub(super) fn apply_screen_configs(&mut self, ctx: &egui::Context) {
        if self.outputs.is_empty() {
            return;
        }
        self.bind_output_screens();
        let themes = self.theme_list();
        for n in 0..self.outputs.len() {
            let Some(config) = self.screens.by_id(&self.outputs[n].screen) else {
                continue;
            };
            let look = self.screens.look(&config.look);
            let output = &mut self.outputs[n];
            if output.look != look {
                output.look_theme = look
                    .theme
                    .as_ref()
                    .and_then(|id| themes.iter().find(|(t, _)| t == id))
                    .map(|(_, t)| t.items.clone());
                output.look = look;
            }
        }
        let displays = self.display_cache();
        // Drop assignments that would cover the presenter's Mac display.
        for screen in &mut self.screens.screens {
            if screen.display.is_some_and(|id| {
                displays
                    .iter()
                    .any(|d| d.id == id && d.is_control_display())
            }) {
                screen.display = None;
                screen.fill_display = false;
            }
        }
        for n in 0..self.outputs.len() {
            let Some(config) = self.screens.by_id(&self.outputs[n].screen) else {
                continue;
            };
            let id = self.outputs[n].id;
            if config.is_virtual() {
                self.output_placements.remove(&id);
                continue;
            }
            let placement = Placement::of(config, &displays);
            match self.output_placements.get(&id) {
                Some(old) if *old != placement => {
                    for cmd in placement.commands_from(old) {
                        ctx.send_viewport_cmd_to(id, cmd);
                    }
                    self.output_placements.insert(id, placement);
                }
                Some(_) => {}
                None => {
                    self.output_placements.insert(id, placement);
                }
            }
        }
        self.output_placements.retain(|id, _| {
            self.outputs.iter().any(|o| {
                o.id == *id
                    && self
                        .screens
                        .by_id(&o.screen)
                        .is_some_and(|c| !c.is_virtual())
            }) || self
                .stage
                .screens
                .iter()
                .any(|s| s.id == *id && !s.is_virtual())
        });
    }

    /// Bind each audience window without a (still existing) screen to the first
    /// screen that has no window, adding a screen when every one is in use.
    pub(super) fn bind_output_screens(&mut self) {
        for i in 0..self.outputs.len() {
            if self.screens.by_id(&self.outputs[i].screen).is_some() {
                continue;
            }
            let n = (0..self.screens.screens.len())
                .find(|&n| {
                    !self
                        .outputs
                        .iter()
                        .any(|o| o.screen == self.screens.screens[n].id)
                })
                .unwrap_or(self.screens.screens.len());
            self.outputs[i].screen = self.screens.config(n).id.clone();
        }
    }

    /// Index of the open audience window showing screen `n`.
    pub(super) fn output_for_screen(&self, n: usize) -> Option<usize> {
        let id = &self.screens.screens.get(n)?.id;
        self.outputs.iter().position(|o| &o.screen == id)
    }

    /// Open an audience window for screen `n` unless it already has one.
    fn open_screen_window(&mut self, n: usize) {
        if self.output_for_screen(n).is_some() {
            return;
        }
        let screen = self.screens.config(n).id.clone();
        self.add_output_window();
        let i = self.outputs.len() - 1;
        self.outputs[i].screen = screen;
        self.assign_output_source(i, self.selected);
    }

    /// Displays, refreshed every couple of seconds (plugging in a projector mid-service).
    pub(super) fn display_cache(&mut self) -> Vec<Display> {
        let stale = self
            .displays_at
            .is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(2));
        if stale {
            self.displays = displays();
            self.displays_at = Some(std::time::Instant::now());
        }
        self.displays.clone()
    }

    pub(super) fn open_configure_screens(&mut self) {
        self.theme_editor = None;
        self.stage.editor = None;
        self.screens.open = true;
        if self.screens.selected.is_none() {
            self.screens.selected = Some(Selection::Screen(0));
        }
    }

    /// Settings › Screens › "Open screens automatically when presenting" (the
    /// `autoOutput` setting): when a slide is presented with screens off, open the
    /// configured audience screens and any stage screens set up before. Returns true when
    /// audience windows were opened.
    pub(super) fn open_screens_for_presenting(&mut self) -> bool {
        // A deliberate "off" (toolbar light or Turn Off Audience) sticks until the operator
        // turns the screens back on.
        let enabled =
            self.settings.as_ref().is_some_and(|s| s.auto_output) && !self.audience_turned_off;
        let open = auto_open_screens(
            enabled,
            !self.outputs.is_empty(),
            !self.stage.screens.is_empty(),
            !self.stage.remembered.is_empty(),
        );
        if open.stage {
            self.stage.open_all();
        }
        if open.audience {
            self.open_all_screens();
        }
        open.audience
    }

    /// Open audience windows for every configured screen (at least one).
    pub(super) fn open_all_screens(&mut self) {
        self.audience_turned_off = false;
        for n in 0..self.screens.screens.len().max(1) {
            self.open_screen_window(n);
        }
        self.refresh_global_overlays();
    }

    /// Configure Screens: audience screens and Looks on the left, settings on the right.
    pub(super) fn show_configure_screens(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Configure Screens")
                    .size(18.0)
                    .strong()
                    .color(theme::TEXT_PRIMARY),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Done").clicked() {
                    self.screens.open = false;
                }
                if ui
                    .button("Identify Screens")
                    .on_hover_text("Show each window's number and name for a few seconds")
                    .clicked()
                {
                    self.screens.identify_until =
                        Some(std::time::Instant::now() + std::time::Duration::from_secs(4));
                }
                let any_open = !self.outputs.is_empty();
                if ui
                    .button(if any_open {
                        "Turn Off Audience"
                    } else {
                        "Turn On Audience"
                    })
                    .clicked()
                {
                    if any_open {
                        self.outputs.clear();
                        self.audience_turned_off = true;
                    } else {
                        self.open_all_screens();
                    }
                }
            });
        });
        if let Some(e) = &self.screens.error {
            ui.colored_label(theme::SYS_RED, e);
        }
        ui.add_space(8.0);

        let avail = ui.available_rect_before_wrap();
        let list_w = 240.0;
        let list_rect = egui::Rect::from_min_size(avail.min, egui::vec2(list_w, avail.height()));
        let detail_rect = egui::Rect::from_min_max(
            egui::pos2(avail.left() + list_w + 12.0, avail.top()),
            avail.max,
        );
        ui.painter().rect_filled(list_rect, 6.0, theme::DETAIL_BG);
        ui.painter().rect_filled(detail_rect, 6.0, theme::DETAIL_BG);

        let mut select = None;
        let mut add_screen = false;
        let mut add_look = false;
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(list_rect.shrink(8.0)),
            |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("screens_list")
                    .show(ui, |ui| {
                        section_label(ui, "AUDIENCE SCREENS");
                        for (n, s) in self.screens.screens.iter().enumerate() {
                            let open = self.outputs.iter().any(|o| o.screen == s.id);
                            let [r, g, b] = s.color;
                            let detail = if !open {
                                "Off"
                            } else if s.is_virtual() {
                                "Virtual"
                            } else if s.display.is_some() {
                                "Display"
                            } else {
                                "Window"
                            };
                            let row = list_row(
                                ui,
                                self.screens.selected == Some(Selection::Screen(n)),
                                Some(egui::Color32::from_rgb(r, g, b)),
                                &s.name,
                                detail,
                            );
                            if row.clicked() {
                                select = Some(Selection::Screen(n));
                            }
                        }
                        if ui.button("+ Add Screen").clicked() {
                            add_screen = true;
                        }
                        section_label(ui, "LOOKS");
                        for (n, l) in self.looks_summary().into_iter().enumerate() {
                            if list_row(
                                ui,
                                self.screens.selected == Some(Selection::Look(n)),
                                None,
                                &l.0,
                                &l.1,
                            )
                            .clicked()
                            {
                                select = Some(Selection::Look(n));
                            }
                        }
                        if ui.button("+ New Look").clicked() {
                            add_look = true;
                        }
                        section_label(ui, "STAGE SCREENS");
                        ui.label(
                            egui::RichText::new(format!("{} open", self.stage.screens.len()))
                                .color(theme::TEXT_SECONDARY),
                        );
                        if ui.button("Edit Stage Layouts…").clicked() {
                            self.screens.open = false;
                            self.stage.editor = Some((0, None));
                        }
                    });
            },
        );
        if add_screen {
            let n = self.screens.screens.len();
            self.screens.config(n);
            select = Some(Selection::Screen(n));
        }
        if add_look {
            let n = self.screens.looks.len();
            self.screens.looks.push(Look {
                id: format!("look-{}", unique_suffix()),
                name: format!("Look {}", n + 1),
                ..Look::default()
            });
            select = Some(Selection::Look(n));
        }
        if let Some(s) = select {
            self.screens.selected = Some(s);
        }

        ui.scope_builder(
            egui::UiBuilder::new().max_rect(detail_rect.shrink(16.0)),
            |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("screens_detail")
                    .show(ui, |ui| match self.screens.selected {
                        Some(Selection::Screen(n)) if n < self.screens.screens.len() => {
                            self.screen_inspector(ui, n)
                        }
                        Some(Selection::Look(n)) if n < self.screens.looks.len() => {
                            self.look_inspector(ui, n)
                        }
                        _ => {
                            ui.label(
                                egui::RichText::new("Select a screen or look")
                                    .color(theme::TEXT_SECONDARY),
                            );
                        }
                    });
            },
        );
    }

    fn looks_summary(&self) -> Vec<(String, String)> {
        self.screens
            .looks
            .iter()
            .map(|l| {
                let users = self
                    .screens
                    .screens
                    .iter()
                    .filter(|s| s.look == l.id)
                    .count();
                (
                    l.name.clone(),
                    if users == 0 {
                        String::new()
                    } else {
                        format!("{users} screen{}", if users == 1 { "" } else { "s" })
                    },
                )
            })
            .collect()
    }

    fn screen_inspector(&mut self, ui: &mut egui::Ui, n: usize) {
        let displays = self.display_cache();
        let looks: Vec<(String, String)> = self
            .screens
            .looks
            .iter()
            .map(|l| (l.id.clone(), l.name.clone()))
            .collect();
        let open = self.output_for_screen(n);
        let mut remove = false;
        let mut toggle_open = false;
        let s = &mut self.screens.screens[n];
        ui.label(
            egui::RichText::new(format!("Audience Screen {}", n + 1))
                .size(15.0)
                .strong()
                .color(theme::TEXT_PRIMARY),
        );
        ui.add_space(8.0);
        egui::Grid::new("screen_grid")
            .num_columns(2)
            .spacing([16.0, 10.0])
            .show(ui, |ui| {
                ui.label("Name");
                ui.add(egui::TextEdit::singleline(&mut s.name).desired_width(240.0));
                ui.end_row();
                ui.label("Color");
                ui.color_edit_button_srgb(&mut s.color);
                ui.end_row();
                ui.label("Look");
                let current = looks
                    .iter()
                    .find(|(id, _)| *id == s.look)
                    .map_or("Default", |l| l.1.as_str())
                    .to_string();
                egui::ComboBox::from_id_salt("screen_look")
                    .selected_text(current)
                    .width(240.0)
                    .show_ui(ui, |ui| {
                        for (id, name) in &looks {
                            ui.selectable_value(&mut s.look, id.clone(), name);
                        }
                    });
                ui.end_row();
                ui.label("Output to");
                let assignable = output_displays(&displays);
                let current = if s.virtual_screen {
                    "Virtual (setup / preview)".into()
                } else {
                    match s
                        .display
                        .and_then(|id| assignable.iter().find(|(_, d)| d.id == id).map(|(i, _)| *i))
                    {
                        Some(i) => displays[i].label(i),
                        None if s.display.is_some() => "Disconnected display".into(),
                        None => "Window".into(),
                    }
                };
                egui::ComboBox::from_id_salt("screen_display")
                    .selected_text(current)
                    .width(240.0)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(!s.virtual_screen && s.display.is_none(), "Window")
                            .clicked()
                        {
                            s.virtual_screen = false;
                            s.display = None;
                        }
                        if ui
                            .selectable_label(s.virtual_screen, "Virtual (setup / preview)")
                            .clicked()
                        {
                            s.virtual_screen = true;
                            s.display = None;
                        }
                        for &(i, d) in &assignable {
                            let selected = !s.virtual_screen && s.display == Some(d.id);
                            if ui.selectable_label(selected, d.label(i)).clicked() {
                                s.virtual_screen = false;
                                s.display = Some(d.id);
                            }
                        }
                    });
                ui.end_row();
                ui.label("");
                ui.add_enabled(
                    !s.virtual_screen && s.display.is_some(),
                    egui::Checkbox::new(&mut s.fill_display, "Fill the display (no title bar)"),
                );
                ui.end_row();
                ui.label("");
                ui.add_enabled(
                    !s.virtual_screen,
                    egui::Checkbox::new(&mut s.always_on_top, "Always on top"),
                );
                ui.end_row();
            });
        if self.screens.screens[n].virtual_screen {
            ui.add_space(6.0);
            ui.label(egui::RichText::new("Virtual screens show in the operator preview (Screen ▾) so a helper can set looks and layout without a projector — and without covering the presenter's Mac.").size(11.5).color(theme::TEXT_SECONDARY));
        } else {
            ui.add_space(6.0);
            ui.label(egui::RichText::new("The presenter's main Mac display stays free for the control window — only other displays are listed. Use Virtual for setup when a projector isn't connected yet.").size(11.5).color(theme::TEXT_SECONDARY));
        }
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            let label = if open.is_some() {
                if self.screens.screens[n].is_virtual() {
                    "Hide from Preview"
                } else {
                    "Close Window"
                }
            } else if self.screens.screens[n].is_virtual() {
                "Show in Preview"
            } else {
                "Open Window"
            };
            if ui.button(label).clicked() {
                toggle_open = true;
            }
            if self.screens.screens.len() > 1 && ui.button("Delete Screen").clicked() {
                remove = true;
            }
        });
        ui.add_space(6.0);
        ui.label(egui::RichText::new("Assign each audience screen to a display, a floating window, or Virtual (preview only). The Audience light turns every screen on.").size(11.5).color(theme::TEXT_SECONDARY));
        if toggle_open {
            if let Some(i) = open {
                self.outputs.remove(i);
            } else {
                self.open_screen_window(n);
                self.refresh_global_overlays();
            }
        }
        if remove {
            if let Some(i) = open {
                self.outputs.remove(i);
            }
            self.screens.screens.remove(n);
            self.screens.selected = Some(Selection::Screen(n.saturating_sub(1)));
        }
    }

    fn look_inspector(&mut self, ui: &mut egui::Ui, n: usize) {
        let themes: Vec<(String, String)> = self
            .theme_list()
            .into_iter()
            .map(|(id, t)| (id, t.name))
            .collect();
        let mut remove = false;
        let mut duplicate = false;
        {
            let look = &mut self.screens.looks[n];
            ui.label(
                egui::RichText::new("Look")
                    .size(15.0)
                    .strong()
                    .color(theme::TEXT_PRIMARY),
            );
            ui.add_space(8.0);
            egui::Grid::new("look_grid")
                .num_columns(2)
                .spacing([16.0, 10.0])
                .show(ui, |ui| {
                    ui.label("Name");
                    ui.add(egui::TextEdit::singleline(&mut look.name).desired_width(240.0));
                    ui.end_row();
                    ui.label("Layers");
                    ui.vertical(|ui| {
                        ui.checkbox(&mut look.background, "Background media & effects");
                        ui.checkbox(&mut look.slide, "Slide text");
                        ui.checkbox(&mut look.slide_props, "Slide overlays");
                        ui.checkbox(&mut look.props, "Props");
                        ui.checkbox(&mut look.messages, "Messages");
                    });
                    ui.end_row();
                    ui.label("Theme");
                    let current = look
                        .theme
                        .as_ref()
                        .and_then(|id| themes.iter().find(|(t, _)| t == id))
                        .map_or("Presentation's own theme".to_string(), |t| t.1.clone());
                    egui::ComboBox::from_id_salt("look_theme")
                        .selected_text(current)
                        .width(240.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut look.theme, None, "Presentation's own theme");
                            for (id, name) in &themes {
                                ui.selectable_value(&mut look.theme, Some(id.clone()), name);
                            }
                        });
                    ui.end_row();
                    ui.label("Max lines");
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut look.max_lines).range(0..=12));
                        ui.label(
                            egui::RichText::new(if look.max_lines == 0 {
                                "all lines"
                            } else {
                                "per text box"
                            })
                            .color(theme::TEXT_SECONDARY),
                        );
                    });
                    ui.end_row();
                    ui.label("Languages");
                    ui.vertical(|ui| {
                        ui.set_max_width(300.0);
                        look_language_picker(ui, look);
                        let help = egui::RichText::new(
                            "Multi-language songs show only these languages on this screen, \
                         stacked in this order: the first full size, the rest smaller. \
                         A song without them shows its main language.",
                        )
                        .size(11.5)
                        .color(theme::TEXT_SECONDARY);
                        ui.add(egui::Label::new(help).wrap());
                    });
                    ui.end_row();
                    ui.label("Background");
                    ui.horizontal(|ui| {
                        let mut solid = look.bg_color.is_some();
                        if ui.checkbox(&mut solid, "Solid color").changed() {
                            look.bg_color = solid.then_some([0, 255, 0]);
                        }
                        if let Some(c) = &mut look.bg_color {
                            ui.color_edit_button_srgb(c);
                        }
                    });
                    ui.end_row();
                });
        }
        ui.add_space(14.0);
        self.look_preview(ui, n);
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.button("Duplicate").clicked() {
                duplicate = true;
            }
            if self.screens.looks.len() > 1 && ui.button("Delete Look").clicked() {
                remove = true;
            }
        });
        if duplicate {
            let mut copy = self.screens.looks[n].clone();
            copy.id = format!("look-{}", unique_suffix());
            copy.name = format!("{} Copy", copy.name);
            self.screens.looks.push(copy);
            self.screens.selected = Some(Selection::Look(self.screens.looks.len() - 1));
        }
        if remove {
            let id = self.screens.looks.remove(n).id;
            let fallback = self.screens.looks[0].id.clone();
            for s in &mut self.screens.screens {
                if s.look == id {
                    s.look = fallback.clone();
                }
            }
            self.screens.selected = Some(Selection::Look(n.saturating_sub(1)));
        }
    }

    /// The current slide as this Look would show it.
    fn look_preview(&mut self, ui: &mut egui::Ui, n: usize) {
        let look = self.screens.looks[n].clone();
        let source = self
            .preview_output_index()
            .and_then(|i| self.outputs.get(i));
        let mut window = match source {
            Some(o) => super::OutputWindow {
                text: o.text.clone(),
                slide_items: o.slide_items.clone(),
                slide_is_song: o.slide_is_song,
                background_path: o.background_path.clone(),
                effect: o.effect,
                overlay_text_items: o.overlay_text_items.clone(),
                overlay_box_items: o.overlay_box_items.clone(),
                global_text_items: o.global_text_items.clone(),
                global_box_items: o.global_box_items.clone(),
                message_text_items: o.message_text_items.clone(),
                message_box_items: o.message_box_items.clone(),
                copyright_text_items: o.copyright_text_items.clone(),
                countdowns: o.countdowns.clone(),
                ..super::OutputWindow::blank(egui::ViewportId::ROOT)
            },
            None => {
                let items = self.output_items_current();
                super::OutputWindow {
                    slide_items: items,
                    slide_is_song: self
                        .selected
                        .and_then(|i| self.listings.get(i))
                        .is_some_and(|l| l.category.as_deref() != Some("scripture")),
                    ..super::OutputWindow::blank(egui::ViewportId::ROOT)
                }
            }
        };
        window.look_theme = look
            .theme
            .as_ref()
            .and_then(|id| self.theme_list().into_iter().find(|(t, _)| t == id))
            .map(|(_, t)| t.items);
        window.look = look;
        let w = ui.available_width().min(480.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(w, w * 9.0 / 16.0), egui::Sense::hover());
        super::output_view::paint(
            ui,
            rect,
            &window,
            self.output_target_format,
            egui::Id::unique("look_preview").value(),
        );
        ui.painter().rect_stroke(
            rect,
            0.0,
            egui::Stroke::new(1.0, theme::PRIMARY_LIGHTER),
            egui::StrokeKind::Outside,
        );
        ui.label(
            egui::RichText::new("Preview of the current slide with this look")
                .size(11.5)
                .color(theme::TEXT_SECONDARY),
        );
    }
}

/// The picker's summary: "All languages", or the chosen languages, lead first.
fn look_languages_summary(languages: &[String]) -> String {
    if languages.is_empty() {
        "All languages".to_owned()
    } else {
        languages
            .iter()
            .map(|code| language_name(code))
            .collect::<Vec<_>>()
            .join(" + ")
    }
}

/// Move a chosen language one place up the stack (towards the lead).
fn raise_language(languages: &mut [String], index: usize) {
    if index > 0 && index < languages.len() {
        languages.swap(index - 1, index);
    }
}

fn look_language_picker(ui: &mut egui::Ui, look: &mut Look) {
    let current = look_languages_summary(&look.languages);
    egui::ComboBox::from_id_salt(("look_languages", &look.id))
        .selected_text(current.as_str())
        .width(240.0)
        .truncate()
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            if ui
                .selectable_label(look.languages.is_empty(), "All languages")
                .clicked()
            {
                look.languages.clear();
            }
            ui.horizontal(|ui| {
                let id = ui.make_persistent_id("custom_language_code");
                let mut custom: String = ui.data(|data| data.get_temp(id)).unwrap_or_default();
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut custom)
                        .id(id)
                        .hint_text("Custom code (hi-Latn)")
                        .desired_width(150.0),
                );
                let code = custom.trim();
                let can_add =
                    !code.is_empty() && !look.languages.iter().any(|chosen| chosen == code);
                let enter =
                    edit.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                if ui.add_enabled(can_add, egui::Button::new("Add")).clicked() || (can_add && enter)
                {
                    look.languages.push(code.to_owned());
                    custom.clear();
                }
                ui.data_mut(|data| data.insert_temp(id, custom));
            });

            // The chosen languages, top to bottom as stacked on the output.
            if !look.languages.is_empty() {
                ui.separator();
                ui.label(
                    egui::RichText::new("Shown, top to bottom")
                        .size(11.5)
                        .color(theme::TEXT_SECONDARY),
                );
                let mut remove = None;
                let mut raise = None;
                for (index, code) in look.languages.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let mut checked = true;
                        if ui.checkbox(&mut checked, language_name(code)).changed() {
                            remove = Some(index);
                        }
                        if index == 0 {
                            if look.languages.len() > 1 {
                                ui.label(
                                    egui::RichText::new("Full size")
                                        .size(11.5)
                                        .color(theme::TEXT_SECONDARY),
                                );
                            }
                        } else if ui
                            .small_button("Move up")
                            .on_hover_text("Show this language above the one before it")
                            .clicked()
                        {
                            raise = Some(index);
                        }
                    });
                }
                if let Some(index) = remove {
                    look.languages.remove(index);
                }
                if let Some(index) = raise {
                    raise_language(&mut look.languages, index);
                }
            }
            ui.separator();
            for &(code, _) in LANGUAGES {
                if look.languages.iter().any(|chosen| chosen == code) {
                    continue;
                }
                let mut checked = false;
                if ui.checkbox(&mut checked, language_name(code)).changed() && checked {
                    look.languages.push(code.to_owned());
                }
            }
        })
        .response
        .on_hover_text(current);
}

fn unique_suffix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(lines: &[&str]) -> Item {
        serde_json::from_value(serde_json::json!({
            "style": "",
            "lines": lines.iter().map(|t| serde_json::json!({"align": "", "text": [{"style": "", "value": t}]})).collect::<Vec<_>>(),
        })).unwrap()
    }

    #[test]
    fn screens_file_keeps_a_backup_and_recovers_from_a_corrupt_save() {
        let dir =
            std::env::temp_dir().join(format!("canticle-screens-backup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut state = ScreensState::load(&dir);
        assert_eq!(state.error, None, "first launch is silent");
        state.screens[0].name = "Lobby".into();
        state.save_if_changed(Some(&dir));
        state.screens[0].name = "Sanctuary".into();
        state.save_if_changed(Some(&dir));
        assert!(dir.join(format!("{SCREENS_FILE}.bak")).exists());
        // An interrupted write leaves a truncated file; the last good save comes back.
        std::fs::write(dir.join(SCREENS_FILE), b"{\"screens\": [").unwrap();
        let recovered = ScreensState::load(&dir);
        assert_eq!(recovered.screens[0].name, "Lobby");
        assert!(recovered.error.is_some());
        // With no usable backup, defaults load and the broken file is kept aside.
        std::fs::write(dir.join(SCREENS_FILE), b"garbage").unwrap();
        std::fs::write(dir.join(format!("{SCREENS_FILE}.bak")), b"garbage").unwrap();
        let fresh = ScreensState::load(&dir);
        // Defaults (screen ids are freshly generated, so compare without them).
        let without_ids = |screens: &[ScreenConfig]| {
            screens
                .iter()
                .map(|s| ScreenConfig {
                    id: String::new(),
                    ..s.clone()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            without_ids(&fresh.screens),
            without_ids(&ScreensState::new().screens)
        );
        assert!(fresh.error.unwrap().contains("defaults"));
        assert!(!dir.join(SCREENS_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn line_limit_keeps_the_first_lines_and_skips_blank_ones() {
        let mut items = vec![item(&["One", "", "Two", "Three", "Four"])];
        limit_lines(&mut items, 2);
        let kept: Vec<_> = items[0]
            .lines
            .as_ref()
            .unwrap()
            .iter()
            .map(|l| l.text[0].value.clone())
            .collect();
        assert_eq!(kept, ["One", "", "Two"]);
        assert_eq!(limit_text_lines("a\n\nb\nc", 2), "a\nb");
        let mut all = vec![item(&["One", "Two"])];
        limit_lines(&mut all, 0);
        assert_eq!(all[0].lines.as_ref().unwrap().len(), 2);
    }

    #[test]
    fn screens_file_round_trips_and_missing_looks_fall_back() {
        let mut state = ScreensState::new();
        state.config(2);
        assert_eq!(state.screens.len(), 3);
        let json = serde_json::to_string(&state.file()).unwrap();
        let back: ScreensFile = serde_json::from_str(&json).unwrap();
        assert_eq!(back, state.file());
        assert_eq!(state.look("missing").id, "default");
        assert_eq!(
            state.look("stream").theme.as_deref(),
            Some("pw-lower-third-lyrics")
        );
    }

    #[test]
    fn looks_saved_without_languages_show_all_languages() {
        let file: ScreensFile =
            serde_json::from_str(r#"{"looks":[{"id":"stream","name":"Stream","max_lines":2}]}"#)
                .unwrap();
        assert_eq!(file.looks[0].id, "stream");
        assert_eq!(file.looks[0].max_lines, 2);
        assert!(file.looks[0].languages.is_empty());
    }

    #[test]
    fn looks_round_trip_selected_languages_and_custom_codes() {
        let mut state = ScreensState::new();
        state.looks[0].languages = vec!["es".into(), "hi-Latn".into()];
        let file = state.file();
        let json = serde_json::to_string(&file).unwrap();
        assert_eq!(serde_json::from_str::<ScreensFile>(&json).unwrap(), file);
    }

    #[test]
    fn look_languages_keep_their_stacking_order() {
        let mut chosen: Vec<String> = vec!["en".into(), "es".into(), "hi-Latn".into()];
        assert_eq!(look_languages_summary(&[]), "All languages");
        assert_eq!(
            look_languages_summary(&chosen),
            "English + Spanish + hi-Latn"
        );
        raise_language(&mut chosen, 1);
        assert_eq!(chosen, ["es", "en", "hi-Latn"]);
        raise_language(&mut chosen, 0);
        raise_language(&mut chosen, 9);
        assert_eq!(chosen, ["es", "en", "hi-Latn"], "out of range: unchanged");
        // The order is what is saved, so the stack survives a restart.
        let mut state = ScreensState::new();
        state.looks[0].languages = chosen.clone();
        let json = serde_json::to_string(&state.file()).unwrap();
        let file = serde_json::from_str::<ScreensFile>(&json).unwrap();
        assert_eq!(file.looks[0].languages, chosen);
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("canticle-screens-{name}-{}", crate::uid()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Projector on display 1 with the default Look; lower third in a window with the stream Look.
    fn two_screen_app(dir: &std::path::Path) -> CanticleApp {
        let mut app = CanticleApp::with_config(Some(dir), false);
        app.screens.screens = vec![
            ScreenConfig {
                name: "Projector".into(),
                look: "default".into(),
                display: Some(1),
                ..Default::default()
            },
            ScreenConfig {
                name: "Lower third".into(),
                look: "stream".into(),
                display: None,
                always_on_top: true,
                ..Default::default()
            },
        ];
        app.open_all_screens();
        app.apply_screen_configs(&egui::Context::default());
        app
    }

    #[test]
    fn closing_an_output_keeps_the_other_bound_to_its_own_screen() {
        let dir = temp_dir("close");
        let mut app = two_screen_app(&dir);
        let (projector, lower_third) = (
            app.screens.screens[0].clone(),
            app.screens.screens[1].clone(),
        );
        assert_eq!(app.outputs.len(), 2);
        assert_eq!(app.outputs[0].look.id, "default");
        assert_eq!(app.outputs[1].look.id, "stream");
        let lower_window = app.outputs[1].id;

        // Close the projector (what the window close button and "Close" menu do).
        app.outputs.remove(0);
        app.apply_screen_configs(&egui::Context::default());
        assert_eq!(app.outputs[0].id, lower_window);
        assert_eq!(app.outputs[0].screen, lower_third.id);
        assert_eq!(
            app.outputs[0].look.id, "stream",
            "the lower third kept its own Look"
        );
        let displays = app.display_cache();
        assert_eq!(
            app.output_placements[&lower_window],
            Placement::of(&lower_third, &displays)
        );
        assert_eq!(app.output_for_screen(0), None);
        assert_eq!(app.output_for_screen(1), Some(0));

        // Reopening the projector reuses its own config, not the lower third's.
        app.open_all_screens();
        app.apply_screen_configs(&egui::Context::default());
        assert_eq!(app.outputs.len(), 2);
        assert_eq!(app.outputs[1].screen, projector.id);
        assert_eq!(app.outputs[1].look.id, "default");
        assert_eq!(app.outputs[0].look.id, "stream");
        assert_eq!(
            app.output_placements[&app.outputs[1].id],
            Placement::of(&projector, &displays)
        );
        assert_eq!(app.screens.screens.len(), 2, "no extra screen was created");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn adding_a_window_fills_the_first_screen_without_one() {
        let dir = temp_dir("add");
        let mut app = two_screen_app(&dir);
        let projector = app.screens.screens[0].id.clone();
        app.outputs.remove(0);
        app.add_output_window();
        assert_eq!(app.outputs[1].screen, projector);
        app.add_output_window();
        assert_eq!(
            app.screens.screens.len(),
            3,
            "a third window gets a new screen"
        );
        assert_eq!(app.outputs[2].screen, app.screens.screens[2].id);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ndi_follows_its_screen_not_the_window_position() {
        let dir = temp_dir("ndi");
        let mut app = two_screen_app(&dir);
        assert_eq!(app.ndi_output_viewport(), Some(app.outputs[0].id));

        app.outputs.remove(0);
        let lower_window = app.outputs[0].id;
        assert_eq!(
            app.ndi_output_viewport(),
            Some(lower_window),
            "only the lower third is open"
        );

        // Reopened, the projector sits second in the window list but NDI goes back to it.
        app.open_all_screens();
        assert_eq!(app.outputs[0].id, lower_window);
        assert_eq!(app.ndi_output_viewport(), Some(app.outputs[1].id));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn screens_saved_without_ids_load_with_unique_ids() {
        let dir = temp_dir("legacy");
        std::fs::write(
            dir.join(SCREENS_FILE),
            r#"{"screens":[{"name":"Projector","look":"default"},{"name":"Lower third","look":"stream"},{"id":"dup","name":"A"},{"id":"dup","name":"B"}]}"#,
        )
        .unwrap();
        let state = ScreensState::load(&dir);
        std::fs::remove_dir_all(dir).unwrap();
        let names: Vec<_> = state.screens.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Projector", "Lower third", "A", "B"]);
        assert_eq!(state.screens[1].look, "stream");
        assert_eq!(state.screens[2].id, "dup", "saved ids are kept");
        let ids: std::collections::HashSet<_> =
            state.screens.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids.len(), 4);
        assert!(!ids.contains(""));
    }

    #[test]
    fn placement_moves_windows_only_when_settings_change() {
        let d = vec![Display {
            id: 7,
            main: false,
            rect: egui::Rect::from_min_size(egui::pos2(1920.0, 0.0), egui::vec2(1920.0, 1080.0)),
            key: DisplayKey::default(),
        }];
        let window = Placement::of(&ScreenConfig::default(), &d);
        assert_eq!(window.rect, None);
        let full = Placement::of(
            &ScreenConfig {
                display: Some(7),
                ..Default::default()
            },
            &d,
        );
        assert!(full.borderless);
        assert_eq!(full.rect, Some(d[0].rect));
        assert!(full.commands_from(&full).is_empty());
        assert_eq!(full.commands_from(&window).len(), 3);
        let virtual_screen = Placement::of(
            &ScreenConfig {
                virtual_screen: true,
                display: Some(7),
                ..Default::default()
            },
            &d,
        );
        assert_eq!(virtual_screen.rect, None);
        assert!(!virtual_screen.borderless);
    }

    #[test]
    fn control_display_is_never_covered() {
        let displays = vec![
            Display {
                id: 1,
                main: true,
                rect: egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1512.0, 982.0)),
                key: DisplayKey::default(),
            },
            Display {
                id: 2,
                main: false,
                rect: egui::Rect::from_min_size(
                    egui::pos2(1512.0, 0.0),
                    egui::vec2(1920.0, 1080.0),
                ),
                key: DisplayKey::default(),
            },
        ];
        assert_eq!(output_displays(&displays).len(), 1);
        assert_eq!(output_displays(&displays)[0].1.id, 2);
        let blocked = Placement::of(
            &ScreenConfig {
                display: Some(1),
                fill_display: true,
                ..Default::default()
            },
            &displays,
        );
        assert_eq!(
            blocked.rect, None,
            "main/control display must stay free for the presenter"
        );
        let projector = Placement::of(
            &ScreenConfig {
                display: Some(2),
                fill_display: true,
                ..Default::default()
            },
            &displays,
        );
        assert_eq!(projector.rect, Some(displays[1].rect));
    }

    #[test]
    fn virtual_screen_stays_in_outputs_without_a_window_placement() {
        let dir = temp_dir("virtual");
        let mut app = CanticleApp::with_config(Some(&dir), false);
        app.screens.screens = vec![
            ScreenConfig {
                name: "Stream".into(),
                look: "stream".into(),
                virtual_screen: true,
                ..Default::default()
            },
            ScreenConfig {
                name: "Projector".into(),
                look: "default".into(),
                display: Some(1),
                ..Default::default()
            },
        ];
        app.open_all_screens();
        app.apply_screen_configs(&egui::Context::default());
        assert_eq!(app.outputs.len(), 2);
        assert!(app.screens.screens[0].is_virtual());
        assert!(
            !app.output_placements.contains_key(&app.outputs[0].id),
            "virtual screens get no OS placement"
        );
        assert_eq!(app.outputs[0].look.id, "stream");
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn monitor(id: u32, main: bool, key: DisplayKey) -> Display {
        Display {
            id,
            main,
            rect: egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(key.width as f32, key.height as f32),
            ),
            key,
        }
    }

    fn key(vendor: u32, model: u32, serial: u32, width: i64, height: i64) -> DisplayKey {
        DisplayKey {
            vendor,
            model,
            serial,
            width,
            height,
        }
    }

    #[test]
    fn saved_display_is_found_again_by_monitor_then_id_then_size() {
        let mac = monitor(1, true, key(0x610, 0xa050, 0, 1512, 982));
        let projector = key(0x4c2d, 0x1234, 777, 1920, 1080);
        let confidence = key(0x10ac, 0x40b0, 42, 1280, 720);
        // After a restart the projector came back with a different CoreGraphics id.
        let displays = vec![
            mac.clone(),
            monitor(9, false, confidence),
            monitor(5, false, projector),
        ];
        assert_eq!(
            resolve_display(Some(2), Some(&projector), &displays),
            Some(5)
        );
        // No key (older save): the id still matches when it is connected.
        assert_eq!(resolve_display(Some(9), None, &displays), Some(9));
        // A different monitor of the same size, and the old id is gone: match by size.
        let replaced = key(0x1111, 0x2222, 3, 1280, 720);
        assert_eq!(
            resolve_display(Some(3), Some(&replaced), &displays),
            Some(9)
        );
        // Nothing matches: fall back to the default (no display, a window).
        let missing = key(0x1111, 0x2222, 3, 3840, 2160);
        assert_eq!(resolve_display(Some(3), Some(&missing), &displays), None);
        assert_eq!(resolve_display(None, None, &displays), None);
        // The presenter's Mac display is never chosen, even when it matches.
        assert_eq!(resolve_display(Some(1), Some(&mac.key), &displays), None);
    }

    #[test]
    fn ambiguous_displays_fall_back_to_the_saved_id_or_nothing() {
        // Two identical TVs without serial numbers.
        let tv = key(0x4c2d, 0x0e00, 0, 1920, 1080);
        let displays = vec![monitor(3, false, tv), monitor(4, false, tv)];
        assert_eq!(resolve_display(Some(4), Some(&tv), &displays), Some(4));
        assert_eq!(resolve_display(Some(8), Some(&tv), &displays), None);
        // A key with no vendor or model information never matches by hardware.
        let blank = key(0, 0, 0, 1920, 1080);
        let one = vec![monitor(3, false, blank)];
        assert_eq!(
            resolve_display(Some(8), Some(&blank), &one),
            Some(3),
            "size"
        );
    }

    #[test]
    fn presenting_opens_screens_only_when_the_setting_is_on() {
        let off = auto_open_screens(false, false, false, true);
        assert_eq!(
            off,
            AutoOpen::default(),
            "off means presenting opens nothing"
        );
        let on = auto_open_screens(true, false, false, true);
        assert_eq!(
            on,
            AutoOpen {
                audience: true,
                stage: true
            }
        );
        assert_eq!(
            auto_open_screens(true, true, true, true),
            AutoOpen::default(),
            "screens already open stay as they are"
        );
        assert_eq!(
            auto_open_screens(true, false, false, false),
            AutoOpen {
                audience: true,
                stage: false
            },
            "a stage screen nobody set up is never opened"
        );
    }

    #[test]
    fn present_with_auto_open_follows_the_setting() {
        let dir = temp_dir("auto-open");
        let mut app = CanticleApp::with_config(Some(&dir), false);
        app.stage.remembered = vec![Default::default()];
        app.settings = Some(serde_json::from_value(serde_json::json!({})).unwrap());
        assert!(!app.open_screens_for_presenting(), "off by default");
        assert!(app.outputs.is_empty() && app.stage.screens.is_empty());
        app.settings.as_mut().unwrap().auto_output = true;
        assert!(app.open_screens_for_presenting());
        assert_eq!(app.outputs.len(), app.screens.screens.len().max(1));
        assert_eq!(app.stage.screens.len(), 1);
        assert!(
            !app.open_screens_for_presenting(),
            "already open: nothing more"
        );
        assert_eq!(app.stage.screens.len(), 1);
        // Turned off on purpose: presenting leaves the audience screens off.
        app.toggle_audience();
        assert!(app.outputs.is_empty());
        assert!(
            !app.open_screens_for_presenting(),
            "a deliberate off sticks"
        );
        assert!(app.outputs.is_empty());
        // Turned back on by the operator: auto-open works again.
        app.toggle_audience();
        app.outputs.clear();
        assert!(app.open_screens_for_presenting());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

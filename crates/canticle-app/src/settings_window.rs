//! Settings as a floating window: ProPresenter's page list with search (sub-pages
//! indented under their parent, e.g. Integrations → Planning Center), drawn the way macOS
//! System Settings is (HIG "Settings"): traffic lights over the sidebar with minimize and
//! zoom dimmed, the current page's name as the title, grouped rounded forms with
//! switches on the trailing edge and footnotes underneath. Opens on the last page used.
//! Everything saves as it changes.

use super::{library_import::ImportSource, theme, CanticleApp, PcoStatus};
use eframe::egui;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    Screens,
    Groups,
    Smart,
    Ai,
    Import,
    Integrations,
    PlanningCenter,
    Midi,
    Ccli,
    Resolume,
    Remote,
    Backups,
    /// Appended so stored Settings indices for older pages stay stable.
    Bible,
}

impl SettingsTab {
    const ALL: [SettingsTab; 14] = [
        SettingsTab::General,
        SettingsTab::Screens,
        SettingsTab::Groups,
        SettingsTab::Smart,
        SettingsTab::Ai,
        SettingsTab::Import,
        SettingsTab::Integrations,
        SettingsTab::PlanningCenter,
        SettingsTab::Midi,
        SettingsTab::Ccli,
        // Append new pages to preserve the stored indices. `pages()` sets sidebar order.
        SettingsTab::Resolume,
        SettingsTab::Remote,
        SettingsTab::Backups,
        SettingsTab::Bible,
    ];

    /// Stored in the view preferences so Settings reopens on the last page.
    pub fn index(self) -> u8 {
        Self::ALL.iter().position(|t| *t == self).unwrap_or(0) as u8
    }

    pub fn from_index(index: u8) -> Self {
        Self::ALL
            .get(index as usize)
            .copied()
            .unwrap_or(SettingsTab::General)
    }
}

struct Page {
    tab: SettingsTab,
    title: &'static str,
    /// Indented under the page above it.
    child: bool,
    icon: egui::ImageSource<'static>,
    keywords: &'static str,
}

fn pages() -> [Page; 14] {
    [
        Page { tab: SettingsTab::General, title: "General", child: false, icon: egui::include_image!("../assets/icons/fs_settings.svg"), keywords: "settings preferences language clock time 24 labels colors default lines per slide lyrics song update updates version download presenter volunteer mode library editing visuals messages countdowns smart" },
        Page { tab: SettingsTab::Screens, title: "Screens", child: false, icon: egui::include_image!("../assets/icons/fs_slide.svg"), keywords: "screen configuration configure output outputs audience stage display displays looks ndi streaming network test pattern alignment grid colour bars grayscale projector" },
        Page { tab: SettingsTab::Remote, title: "Remote Control", child: false, icon: egui::include_image!("../assets/icons/fs_remote.svg"), keywords: "remote phone tablet ipad iphone android browser pin pair pairing session sessions view control revoke expire speaker network lan wifi wi-fi bonjour obs vmix lower third livestream stream browser source" },
        Page { tab: SettingsTab::Groups, title: "Groups", child: false, icon: egui::include_image!("../assets/icons/fs_text.svg"), keywords: "verse chorus bridge numbers format new show slides" },
        Page { tab: SettingsTab::Smart, title: "Smart", child: false, icon: egui::include_image!("../assets/icons/fs_smart.svg"), keywords: "listen listening microphone speech transcript scripture lyrics suggestions auto present confirm show automatically chat" },
        Page { tab: SettingsTab::Ai, title: "AI Provider", child: true, icon: egui::include_image!("../assets/icons/fs_message.svg"), keywords: "ai llm openai chatgpt anthropic claude grok xai gemini google ollama model api key integration change log revert confirm" },
        Page { tab: SettingsTab::Import, title: "Import", child: false, icon: egui::include_image!("../assets/icons/fs_download.svg"), keywords: "propresenter pro6 pro opensong chordpro pdf powerpoint image lyrics rtf txt file presentation library" },
        Page { tab: SettingsTab::Integrations, title: "Integrations", child: false, icon: egui::include_image!("../assets/icons/fs_functions.svg"), keywords: "services third-party 3rd party plug-ins plugins partners" },
        Page { tab: SettingsTab::PlanningCenter, title: "Planning Center", child: true, icon: egui::include_image!("../assets/icons/fs_calendar.svg"), keywords: "services pco plan plans collection collections playlist service live songs lyrics lines per slide arrangement login logout connect account sign in" },
        Page { tab: SettingsTab::Resolume, title: "Resolume", child: true, icon: egui::include_image!("../assets/icons/fs_grid.svg"), keywords: "arena visuals video clips led wall rest osc local" },
        Page { tab: SettingsTab::Midi, title: "MIDI", child: false, icon: egui::include_image!("../assets/icons/fs_audio.svg"), keywords: "midi learn monitor keyboard controller notes control change input channel slide mappings" },
        Page { tab: SettingsTab::Backups, title: "Backups", child: false, icon: egui::include_image!("../assets/icons/fs_restart.svg"), keywords: "backup backups restore undo snapshot recover recovery library songs plans time machine extra folder external drive usb" },
        Page { tab: SettingsTab::Ccli, title: "CCLI", child: false, icon: egui::include_image!("../assets/icons/fs_list.svg"), keywords: "copyright licensing license licence songselect song usage reporting csv export" },
        Page { tab: SettingsTab::Bible, title: "Bible", child: false, icon: egui::include_image!("../assets/icons/fs_scripture.svg"), keywords: "bible scripture youversion online niv esv translation passage verse reference attribution" },
    ]
}

fn title_of(tab: SettingsTab) -> &'static str {
    pages()
        .into_iter()
        .find(|p| p.tab == tab)
        .map_or("Settings", |p| p.title)
}

/// For `--settings NAME`.
pub fn tab_by_name(name: &str) -> SettingsTab {
    let name = name.to_ascii_lowercase().replace([' ', '-', '_'], "");
    pages()
        .into_iter()
        .find(|p| p.title.to_ascii_lowercase().replace(' ', "") == name)
        .map_or(SettingsTab::General, |p| p.tab)
}

fn matches(page: &Page, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty() || page.title.to_lowercase().contains(&query) || page.keywords.contains(&query)
}

const SIDEBAR_W: f32 = 210.0;
const HEADER_H: f32 = 52.0;
const ROW_H: f32 = 36.0;

/// A macOS switch (HIG "Toggles": switches on the trailing edge of a grouped form row).
pub(super) fn switch(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let size = egui::vec2(32.0, 18.0);
    let (rect, mut response) = ui.allocate_exact_size(size, egui::Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(response.id, *on);
    let off = egui::Color32::from_gray(0x5a);
    let on_track = egui::Color32::from_white_alpha(77); // ~30% — readable on dark without blue chrome
    let fill = egui::Color32::from_rgba_unmultiplied(
        egui::lerp(off.r() as f32..=on_track.r() as f32, t) as u8,
        egui::lerp(off.g() as f32..=on_track.g() as f32, t) as u8,
        egui::lerp(off.b() as f32..=on_track.b() as f32, t) as u8,
        egui::lerp(255.0..=on_track.a() as f32, t) as u8,
    );
    let enabled = ui.is_enabled();
    let fill = if enabled {
        fill
    } else {
        fill.gamma_multiply(0.5)
    };
    ui.painter().rect_filled(rect, rect.height() / 2.0, fill);
    let knob_x = egui::lerp((rect.left() + 9.0)..=(rect.right() - 9.0), t);
    ui.painter().circle_filled(
        egui::pos2(knob_x, rect.center().y + 0.5),
        7.6,
        egui::Color32::from_black_alpha(60),
    );
    ui.painter().circle_filled(
        egui::pos2(knob_x, rect.center().y),
        7.5,
        if enabled {
            egui::Color32::WHITE
        } else {
            egui::Color32::from_gray(0xa0)
        },
    );
    response
}

/// A System Settings-style grouped form: a rounded box whose rows are separated by
/// hairlines, with the label on the leading edge and the control on the trailing edge.
pub(super) struct Form<'a> {
    ui: &'a mut egui::Ui,
    rows: usize,
}

impl Form<'_> {
    fn divider(&mut self) {
        if self.rows > 0 {
            let x = self.ui.max_rect().x_range();
            let y = self.ui.cursor().top();
            self.ui
                .painter()
                .hline(x, y, egui::Stroke::new(1.0, theme::SEPARATOR));
        }
        self.rows += 1;
    }

    /// Label on the left, `control` laid out from the right edge.
    pub(super) fn row(&mut self, label: &str, control: impl FnOnce(&mut egui::Ui)) {
        self.divider();
        let width = self.ui.available_width();
        self.ui.allocate_ui_with_layout(
            egui::vec2(width, ROW_H),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_height(ROW_H);
                ui.label(
                    egui::RichText::new(label)
                        .size(13.0)
                        .color(theme::TEXT_PRIMARY),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control);
            },
        );
    }

    pub(super) fn toggle(&mut self, label: &str, on: &mut bool) -> bool {
        let mut changed = false;
        self.row(label, |ui| changed = switch(ui, on).changed());
        changed
    }

    /// A row that draws its own content.
    pub(super) fn custom(&mut self, add: impl FnOnce(&mut egui::Ui)) {
        self.divider();
        let width = self.ui.available_width();
        self.ui.allocate_ui_with_layout(
            egui::vec2(width, ROW_H),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_height(ROW_H);
                add(ui);
            },
        );
    }
}

pub(super) fn group(ui: &mut egui::Ui, add: impl FnOnce(&mut Form<'_>)) {
    egui::Frame::new()
        .fill(theme::GROUP_BG)
        .corner_radius(10)
        .stroke(egui::Stroke::new(1.0, egui::Color32::from_white_alpha(8)))
        .inner_margin(egui::Margin::symmetric(12, 0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            add(&mut Form { ui, rows: 0 });
        });
}

pub(super) fn heading(ui: &mut egui::Ui, text: &str) {
    ui.add_space(14.0);
    ui.label(
        egui::RichText::new(text)
            .size(13.0)
            .family(egui::FontFamily::Name("bold".into()))
            .color(theme::TEXT_PRIMARY),
    );
    ui.add_space(6.0);
}

pub(super) fn footnote(ui: &mut egui::Ui, text: &str) {
    ui.add_space(5.0);
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(4, 0))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(text)
                    .size(11.0)
                    .color(theme::TEXT_SECONDARY),
            );
        });
}

fn hint(ui: &mut egui::Ui, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .size(11.0)
            .color(theme::TEXT_SECONDARY),
    );
}

/// The three traffic lights; only close is live (HIG: dim a settings window's
/// minimize and zoom buttons). Returns true when close was clicked.
fn traffic_lights(ui: &mut egui::Ui, origin: egui::Pos2) -> bool {
    let close = egui::Rect::from_center_size(origin, egui::vec2(14.0, 14.0));
    let response = ui.interact(
        close.expand(3.0),
        egui::Id::unique("canticle_settings_close"),
        egui::Sense::click(),
    );
    let hovering = ui.rect_contains_pointer(egui::Rect::from_min_size(
        origin - egui::vec2(10.0, 10.0),
        egui::vec2(60.0, 20.0),
    ));
    ui.painter()
        .circle_filled(origin, 6.5, egui::Color32::from_rgb(0xff, 0x5f, 0x57));
    if hovering {
        let s = egui::Stroke::new(1.3, egui::Color32::from_rgb(0x4d, 0x00, 0x00));
        ui.painter().line_segment(
            [
                origin + egui::vec2(-2.6, -2.6),
                origin + egui::vec2(2.6, 2.6),
            ],
            s,
        );
        ui.painter().line_segment(
            [
                origin + egui::vec2(-2.6, 2.6),
                origin + egui::vec2(2.6, -2.6),
            ],
            s,
        );
    }
    for n in 1..3 {
        ui.painter().circle_filled(
            origin + egui::vec2(20.0 * n as f32, 0.0),
            6.5,
            egui::Color32::from_gray(0x4a),
        );
    }
    response.clicked()
}

fn integration_row(
    ui: &mut egui::Ui,
    title: &str,
    icon: egui::ImageSource<'static>,
    status: Option<(&str, egui::Color32)>,
) -> bool {
    let (row, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), ROW_H),
        egui::Sense::click(),
    );
    let tile = egui::Rect::from_center_size(
        egui::pos2(row.left() + 11.0, row.center().y),
        egui::vec2(22.0, 22.0),
    );
    ui.painter().rect_filled(tile, 5.0, theme::ACCENT);
    egui::Image::new(icon)
        .tint(egui::Color32::WHITE)
        .paint_at(ui, tile.shrink(4.0));
    ui.painter().text(
        egui::pos2(tile.right() + 10.0, row.center().y),
        egui::Align2::LEFT_CENTER,
        title,
        egui::FontId::proportional(13.0),
        theme::TEXT_PRIMARY,
    );
    if let Some((status, color)) = status {
        ui.painter().text(
            egui::pos2(row.right() - 20.0, row.center().y),
            egui::Align2::RIGHT_CENTER,
            status,
            egui::FontId::proportional(12.0),
            color,
        );
    }
    ui.painter().text(
        egui::pos2(row.right() - 4.0, row.center().y),
        egui::Align2::RIGHT_CENTER,
        "›",
        egui::FontId::proportional(16.0),
        theme::TEXT_SECONDARY,
    );
    response.clicked()
}

impl CanticleApp {
    pub(super) fn open_settings(&mut self, tab: SettingsTab) {
        self.show_settings = true;
        self.settings_tab =
            if tab == SettingsTab::Import && !self.shows(super::app_mode::Panel::LibraryEditing) {
                SettingsTab::General
            } else {
                tab
            };
    }

    /// Draw the Settings window while `show_settings` is on.
    pub(super) fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.show_settings {
            return;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape))
            && !ctx.text_edit_focused()
            && ctx.memory(|memory| memory.top_modal_layer().is_none())
        {
            self.show_settings = false;
            return;
        }
        let screen = ctx.content_rect();
        let size = egui::vec2(
            860.0_f32.min(screen.width() - 40.0),
            600.0_f32.min(screen.height() - 80.0),
        );
        let mut close = false;
        egui::Window::new(title_of(self.settings_tab))
            .id(egui::Id::unique("canticle_settings"))
            .title_bar(false)
            .fade_in(false)
            .fade_out(false)
            .collapsible(false)
            .resizable(true)
            .default_size(size)
            .min_size(egui::vec2(680.0, 440.0))
            .default_pos(screen.center() - size / 2.0)
            .frame(
                egui::Frame::window(&ctx.global_style())
                    .fill(theme::DETAIL_BG)
                    .inner_margin(0)
                    .corner_radius(14),
            )
            .show(ctx, |ui| {
                let full = ui.available_rect_before_wrap();
                let sidebar =
                    egui::Rect::from_min_size(full.min, egui::vec2(SIDEBAR_W, full.height()));
                let content = egui::Rect::from_min_max(
                    egui::pos2(sidebar.right() + 1.0, full.top()),
                    full.max,
                );
                let r = 14;
                ui.painter().rect_filled(
                    sidebar,
                    egui::CornerRadius {
                        nw: r,
                        sw: r,
                        ne: 0,
                        se: 0,
                    },
                    theme::BAR_BG,
                );
                ui.painter().vline(
                    sidebar.right(),
                    sidebar.y_range(),
                    egui::Stroke::new(1.0, theme::PRIMARY_DARKEST),
                );

                close = traffic_lights(ui, sidebar.left_top() + egui::vec2(20.0, 20.0));
                // The current page's name is the window title (HIG "Settings").
                ui.painter().text(
                    egui::pos2(content.left() + 22.0, content.top() + 21.0),
                    egui::Align2::LEFT_CENTER,
                    title_of(self.settings_tab),
                    egui::FontId::new(15.0, egui::FontFamily::Name("bold".into())),
                    theme::TEXT_PRIMARY,
                );
                ui.painter().hline(
                    content.x_range(),
                    content.top() + HEADER_H - 10.0,
                    egui::Stroke::new(1.0, theme::PRIMARY_DARKEST),
                );

                let list = egui::Rect::from_min_max(
                    sidebar.min + egui::vec2(10.0, 40.0),
                    sidebar.max - egui::vec2(10.0, 10.0),
                );
                ui.scope_builder(egui::UiBuilder::new().max_rect(list), |ui| {
                    self.settings_sidebar(ui)
                });
                let body = egui::Rect::from_min_max(
                    egui::pos2(content.left(), content.top() + HEADER_H - 9.0),
                    content.max,
                );
                ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("settings_page")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            egui::Frame::new()
                                .inner_margin(egui::Margin {
                                    left: 22,
                                    right: 22,
                                    top: 4,
                                    bottom: 18,
                                })
                                .show(ui, |ui| {
                                    self.settings_page(ui);
                                });
                        });
                });
                ui.allocate_rect(full, egui::Sense::hover());
            });
        if close {
            self.show_settings = false;
        }
    }

    fn settings_sidebar(&mut self, ui: &mut egui::Ui) {
        egui::Frame::new()
            .fill(theme::FIELD_BG)
            .corner_radius(7)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::Image::new(egui::include_image!("../assets/icons/fs_search.svg"))
                            .tint(theme::TEXT_SECONDARY)
                            .fit_to_exact_size(egui::vec2(13.0, 13.0)),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut self.settings_search)
                            .hint_text("Search")
                            .frame(egui::Frame::NONE)
                            .desired_width(f32::INFINITY),
                    );
                });
            });
        ui.add_space(10.0);
        let query = self.settings_search.clone();
        let library_editing = self.shows(super::app_mode::Panel::LibraryEditing);
        let visible: Vec<Page> = pages()
            .into_iter()
            .filter(|p| matches(p, &query))
            .filter(|p| library_editing || p.tab != SettingsTab::Import)
            .collect();
        if !library_editing && self.settings_tab == SettingsTab::Import {
            self.settings_tab = visible
                .first()
                .map(|p| p.tab)
                .unwrap_or(SettingsTab::General);
        }
        if visible.is_empty() {
            hint(ui, &format!("No matches found for \"{}\"", query.trim()));
            return;
        }
        // Searching jumps to the first match, like ProPresenter.
        if !query.trim().is_empty() && !visible.iter().any(|p| p.tab == self.settings_tab) {
            self.settings_tab = visible[0].tab;
        }
        for page in visible {
            let selected = self.settings_tab == page.tab;
            let (row, response) = ui
                .allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::click());
            if selected {
                ui.painter().rect_filled(row, 6.0, theme::ACCENT);
            } else if response.hovered() {
                ui.painter()
                    .rect_filled(row, 6.0, egui::Color32::from_white_alpha(12));
            }
            let indent = if page.child { 22.0 } else { 6.0 };
            // Icons sit on a small rounded tile, as in System Settings.
            let tile = egui::Rect::from_center_size(
                egui::pos2(row.left() + indent + 10.0, row.center().y),
                egui::vec2(20.0, 20.0),
            );
            ui.painter().rect_filled(
                tile,
                5.0,
                if selected {
                    egui::Color32::from_white_alpha(40)
                } else {
                    egui::Color32::from_gray(0x4a)
                },
            );
            egui::Image::new(page.icon)
                .tint(egui::Color32::WHITE)
                .paint_at(ui, tile.shrink(3.5));
            ui.painter().text(
                egui::pos2(tile.right() + 8.0, row.center().y),
                egui::Align2::LEFT_CENTER,
                page.title,
                egui::FontId::proportional(13.0),
                if selected {
                    egui::Color32::WHITE
                } else {
                    theme::TEXT_PRIMARY
                },
            );
            if response.clicked() {
                self.settings_tab = page.tab;
            }
        }
    }

    fn settings_page(&mut self, ui: &mut egui::Ui) {
        match self.settings_tab {
            SettingsTab::General => {
                let mut changed = false;
                if let Some(settings) = &mut self.settings {
                    heading(ui, "Language");
                    group(ui, |f| {
                        f.row("Preferred language", |ui| {
                            changed |= ui
                                .add(
                                    egui::TextEdit::singleline(&mut settings.language)
                                        .desired_width(70.0),
                                )
                                .changed();
                        });
                    });
                    heading(ui, "Appearance");
                    group(ui, |f| {
                        let mut use_24h = settings.time_format == "24";
                        if f.toggle("Use 24-hour clock", &mut use_24h) {
                            settings.time_format = if use_24h { "24" } else { "12" }.to_string();
                            changed = true;
                        }
                        changed |= f.toggle("Hide slide labels", &mut settings.labels_disabled);
                        changed |= f.toggle("Full group colors", &mut settings.full_colors);
                    });
                    heading(ui, "Songs");
                    group(ui, |f| {
                        f.row("Default lines per slide", |ui| {
                            changed |= super::lyric_layout::line_limit_picker(
                                ui,
                                "default_song_lines",
                                &mut settings.default_lines_per_slide,
                            );
                        });
                    });
                } else {
                    footnote(ui, "No settings.json found in the data folder, so there is nothing to edit here.");
                }
                heading(ui, "Presenter mode");
                group(ui, |f| {
                    for (label, field) in super::app_mode::VolunteerParts::TOGGLES {
                        let on = field(&mut self.volunteer_parts);
                        f.toggle(label, on);
                    }
                });
                footnote(ui, "These switches apply when this computer is in Presenter mode. Next, previous, clear and black stay available, and the mode chip always returns to Setup or Admin.");
                heading(ui, "Updates");
                group(ui, |f| {
                    f.row("Canticle", |ui| {
                        let checking = matches!(
                            self.update_check.status,
                            Some(crate::update_check::UpdateStatus::Checking)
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
                            Some(crate::update_check::UpdateStatus::UpToDate) => {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "Version {} — up to date",
                                        env!("CARGO_PKG_VERSION")
                                    ))
                                    .color(theme::TEXT_SECONDARY),
                                );
                            }
                            Some(crate::update_check::UpdateStatus::Available {
                                version, ..
                            }) => {
                                if ui.button(format!("Download {version}…")).clicked() {
                                    self.update_check.open_download_page();
                                }
                                if self.update_check.reminder_hidden() {
                                    ui.label(
                                        egui::RichText::new("Reminder hidden for about 3 days")
                                            .color(theme::TEXT_SECONDARY),
                                    );
                                }
                            }
                            Some(crate::update_check::UpdateStatus::Failed(error)) => {
                                ui.colored_label(theme::SYS_ORANGE, error);
                            }
                            Some(crate::update_check::UpdateStatus::Checking) | None => {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "Version {}",
                                        env!("CARGO_PKG_VERSION")
                                    ))
                                    .color(theme::TEXT_SECONDARY),
                                );
                            }
                        }
                    });
                });
                footnote(ui, "Checks GitHub Releases for a newer build. Download and install it yourself; Canticle does not update in place.");
                if changed {
                    self.save_settings();
                }
                self.settings_error_ui(ui);
                self.copyright_settings_ui(ui);
            }
            SettingsTab::Screens => {
                let mut configure = false;
                let mut changed = false;
                group(ui, |f| {
                    f.row("Screens and Looks", |ui| {
                        configure = ui.button("Configure Screens…").clicked()
                    });
                    if let Some(settings) = &mut self.settings {
                        changed |= f.toggle(
                            "Open screens automatically when presenting",
                            &mut settings.auto_output,
                        );
                    }
                });
                footnote(ui, "Name each screen, pick the display it fills, and choose a Look: which layers (background, slide, props, messages) it shows.");
                heading(ui, "Test pattern");
                group(ui, |f| {
                    f.custom(|ui| {
                        super::screen_test::controls_ui(self, ui);
                    });
                });
                footnote(ui, "Alignment grid, colour bars, grayscale and solid fields for checking a projector or TV. Hide, go live, or clear to restore what was on the screens. NDI follows the same picture as the first open audience window.");
                if let Some(settings) = &mut self.settings {
                    if !settings.outputs.is_empty() {
                        heading(ui, "Outputs");
                        group(ui, |f| {
                            for output in settings.outputs.values_mut() {
                                f.custom(|ui| {
                                    let mut rgb = super::hex_to_rgb(&output.color);
                                    if ui.color_edit_button_srgb(&mut rgb).changed() {
                                        output.color = super::rgb_to_hex(rgb);
                                        changed = true;
                                    }
                                    changed |= ui
                                        .add(
                                            egui::TextEdit::singleline(&mut output.name)
                                                .desired_width(200.0),
                                        )
                                        .changed();
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{} × {}",
                                            output.bounds.width, output.bounds.height
                                        ))
                                        .color(theme::TEXT_SECONDARY),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            changed |= switch(ui, &mut output.enabled).changed();
                                        },
                                    );
                                });
                            }
                        });
                    } else {
                        footnote(
                            ui,
                            "No screens yet. Click Audience in the toolbar to open one.",
                        );
                    }
                }
                if changed {
                    self.save_settings();
                }
                self.ndi_settings_ui(ui);
                if configure {
                    self.show_settings = false;
                    self.open_configure_screens();
                }
                self.settings_error_ui(ui);
            }
            SettingsTab::Groups => {
                let mut changed = false;
                if let Some(settings) = &mut self.settings {
                    group(ui, |f| {
                        changed |= f.toggle(
                            "Number repeated groups (Verse 1, Verse 2…)",
                            &mut settings.group_numbers,
                        );
                        changed |= f.toggle("Format new shows", &mut settings.format_new_show);
                    });
                } else {
                    footnote(ui, "No settings.json found in the data folder, so there is nothing to edit here.");
                }
                if changed {
                    self.save_settings();
                }
                self.settings_error_ui(ui);
            }
            SettingsTab::Smart => {
                ui.add_space(6.0);
                self.smart_tab_body(ui);
                if self.smart.engine.settings.enabled {
                    heading(ui, "Songs");
                    group(ui, |f| f.custom(|ui| self.song_follow_settings_ui(ui)));
                    footnote(ui, "While listening, follows the band through the live song and turns the lyric slides. Page Down or Page Up takes over; Resume Following hands back.");
                }
            }
            SettingsTab::Ai => {
                footnote(ui, "Optional cloud integrations for Smart chat and speech fallback: ChatGPT, Claude, Grok, Gemini, or local Ollama. Listening stays on this computer. Keys are kept in the system password store (Keychain on Mac, Credential Manager on Windows, the keyring on Linux).");
                ui.add_space(8.0);
                self.ai_settings_ui(ui);
                self.ai_change_log_ui(ui);
            }
            SettingsTab::Import => {
                if !self.shows(super::app_mode::Panel::LibraryEditing) {
                    footnote(
                        ui,
                        "Library changes are off in Presenter. Switch to Setup to import songs.",
                    );
                    return;
                }
                let ctx = ui.ctx().clone();
                let state = self.library_import_state(&ctx);
                let mut scan_again = false;
                let mut import_library = None;
                let view = state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let importing = view.active.is_some();

                heading(ui, "Song Libraries");
                let mut choose_database = false;
                let choosing = view.choosing;
                group(ui, |f| {
                    if view.scanning {
                        f.row("Looking for song libraries…", |ui| {
                            ui.spinner();
                        });
                    } else if view.libraries.is_empty() {
                        f.row("No song libraries found", |ui| {
                            scan_again = ui.button("Scan Again").clicked()
                        });
                    } else {
                        for library in &view.libraries {
                            f.custom(|ui| {
                                if view.show_library_row(ui, library) {
                                    import_library = Some(library.clone());
                                }
                            });
                        }
                        f.custom(|ui| {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    scan_again = ui
                                        .add_enabled(!importing, egui::Button::new("Scan Again"))
                                        .clicked();
                                },
                            );
                        });
                    }
                    f.row("OpenLP or EasyWorship database", |ui| {
                        choose_database = ui
                            .add_enabled(
                                !importing && !choosing && !view.scanning,
                                egui::Button::new("Choose Database…"),
                            )
                            .on_hover_text(
                                "For a library kept somewhere else: OpenLP's songs.sqlite or EasyWorship's Songs.db",
                            )
                            .clicked();
                    });
                });
                if let Some(msg) = &view.message {
                    footnote(ui, msg);
                }
                for library in view
                    .libraries
                    .iter()
                    .filter(|library| library.is_importable() && !library.detail.is_empty())
                {
                    footnote(ui, &library.detail);
                }
                drop(view);
                if scan_again {
                    self.scan_song_libraries(&ctx, &state);
                }
                if let Some(library) = import_library {
                    self.import_song_library(&ctx, &state, library);
                }
                if choose_database {
                    self.choose_song_database(&ctx, &state);
                }

                let mut source = None;
                let ready = !self.file_imports.active();
                heading(ui, "Import Files");
                group(ui, |f| {
                    f.row("Files and folders", |ui| {
                        if ui
                            .add_enabled(ready, egui::Button::new("Import Files…"))
                            .clicked()
                        {
                            source = Some(ImportSource::Files);
                        }
                        if ui
                            .add_enabled(ready, egui::Button::new("Import Image Folder…"))
                            .clicked()
                        {
                            source = Some(ImportSource::Folder);
                        }
                    });
                    f.row("Path", |ui| {
                        let enabled = ready && !self.file_imports.path.trim().is_empty();
                        let clicked = ui
                            .add_enabled(enabled, egui::Button::new("Import"))
                            .clicked();
                        let path = ui.add(
                            egui::TextEdit::singleline(&mut self.file_imports.path)
                                .hint_text("Path to a file or folder")
                                .desired_width(260.0),
                        );
                        let enter = path.lost_focus()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter));
                        if clicked || (enabled && enter) {
                            let path = self.file_imports.path.trim().into();
                            source = Some(ImportSource::Paths(vec![path]));
                            self.file_imports.path.clear();
                        }
                    });
                });
                footnote(ui, "ProPresenter (.pro6, .pro, .probundle songs), OpenSong (.xml), SongSelect (.usr, lyrics .txt), ChordPro (.cho, .chordpro, .chopro, .crd, text .pro), plain text (.txt), rich text (.rtf), images (PNG, JPEG, JFIF, GIF, BMP, WebP), PDF, and PowerPoint (.pptx). XML Bibles (Zefania, OSIS, OpenSong, Beblia) are added to the Bible drawer.");
                footnote(ui, canticle_import::POWERPOINT_IMPORT_NOTE);
                if let Some(source) = source {
                    self.start_file_import(&ctx, source);
                }
                if let Some(msg) = &self.file_imports.message {
                    footnote(ui, msg);
                }
            }
            SettingsTab::Integrations => {
                let (status, color) = match self.pco_status {
                    PcoStatus::LoggedOut => ("Logged Out", theme::TEXT_SECONDARY),
                    PcoStatus::WaitingForLogin => ("Logging In…", theme::TEXT_SECONDARY),
                    _ => ("Logged In", theme::SYS_GREEN),
                };
                group(ui, |f| {
                    f.custom(|ui| {
                        if integration_row(
                            ui,
                            "Planning Center",
                            egui::include_image!("../assets/icons/fs_calendar.svg"),
                            Some((status, color)),
                        ) {
                            self.settings_tab = SettingsTab::PlanningCenter;
                        }
                    });
                    f.custom(|ui| {
                        if integration_row(
                            ui,
                            "Resolume",
                            egui::include_image!("../assets/icons/fs_grid.svg"),
                            None,
                        ) {
                            self.settings_tab = SettingsTab::Resolume;
                        }
                    });
                    f.custom(|ui| {
                        if integration_row(
                            ui,
                            "Bible / YouVersion",
                            egui::include_image!("../assets/icons/fs_scripture.svg"),
                            None,
                        ) {
                            self.settings_tab = SettingsTab::Bible;
                        }
                    });
                });
            }
            SettingsTab::Resolume => {
                self.resolume_settings_page(ui);
                self.lyrics_feeds_settings(ui);
            }
            SettingsTab::PlanningCenter => self.pco_settings_page(ui),
            SettingsTab::Midi => self.midi_settings_ui(ui),
            SettingsTab::Ccli => self.ccli_settings_ui(ui),
            SettingsTab::Remote => self.remote_settings_page(ui),
            SettingsTab::Backups => self.backups_settings_page(ui),
            SettingsTab::Bible => self.bible_settings_page(ui),
        }
    }

    fn remote_settings_page(&mut self, ui: &mut egui::Ui) {
        let flag_off = self.remote_disabled_by_flag;
        let mut enabled = self.remote_control.enabled;
        let mut toggled = false;
        group(ui, |f| {
            f.row("Allow phone/tablet remote control", |ui| {
                ui.add_enabled_ui(!flag_off, |ui| toggled = switch(ui, &mut enabled).changed());
            });
        });
        if flag_off {
            footnote(
                ui,
                "Off for this session: Canticle was started with --no-remote.",
            );
        }
        footnote(ui, "Lets a phone or tablet on the same Wi-Fi change slides from its web browser. Anyone with the PIN can do that, so share it only with your team. Use a staff network, not guest Wi-Fi: the PIN is sent unencrypted, so anyone on the same network could read it.");
        if toggled {
            self.set_remote_enabled(enabled);
            enabled = self.remote_control.enabled;
        }
        if !enabled {
            if let Some(error) = &self.remote_error {
                ui.colored_label(theme::SYS_RED, error);
            }
        }

        let pin = self.remote_control.pin.clone();
        if enabled && !flag_off {
            let mut new_pin = false;
            heading(ui, "Pairing");
            group(ui, |f| {
                for (i, url) in super::remote_urls(self.remote_listen_port())
                    .into_iter()
                    .enumerate()
                {
                    f.row(if i == 0 { "Open in the browser" } else { "" }, |ui| {
                        ui.label(
                            egui::RichText::new(url)
                                .monospace()
                                .color(theme::TEXT_PRIMARY),
                        );
                    });
                }
                for (i, url) in super::remote_urls(self.remote_listen_port())
                    .into_iter()
                    .enumerate()
                {
                    let url = format!("{}/control", url.trim_end_matches('/'));
                    f.row(if i == 0 { "iPad control page" } else { "" }, |ui| {
                        ui.label(
                            egui::RichText::new(url)
                                .monospace()
                                .color(theme::TEXT_PRIMARY),
                        );
                    });
                }
                f.row("PIN", |ui| {
                    new_pin = ui.button("New PIN").clicked();
                    ui.label(
                        egui::RichText::new(&pin)
                            .monospace()
                            .size(16.0)
                            .strong()
                            .color(theme::TEXT_PRIMARY),
                    );
                });
                let (status, color) = match (&self.remote_server, &self.remote_error) {
                    (Some(_), _) => ("Running".to_string(), theme::SYS_GREEN),
                    (None, Some(err)) => (err.clone(), theme::SYS_RED),
                    (None, None) => ("Stopped".to_string(), theme::TEXT_SECONDARY),
                };
                f.row("Status", |ui| {
                    ui.label(egui::RichText::new(status).color(color));
                });
            });
            footnote(ui, "Enter the PIN once on each phone or tablet; its browser remembers it. A new PIN signs every device out. After five wrong PINs a device has to wait a minute.");
            footnote(ui, "The iPad control page can put any slide of the live plan on screen, and anyone signed in there with the PIN can read the plan's lyrics.");
            if new_pin {
                self.new_remote_pin();
            }
            self.remote_sessions_settings(ui);
            self.draw_remote_settings(ui);
        }
        self.lower_third_settings(ui);
        self.settings_error_ui(ui);
    }

    fn pco_settings_page(&mut self, ui: &mut egui::Ui) {
        if self.pco_status != PcoStatus::LoggedIn {
            heading(ui, "Account");
            ui.add_space(6.0);
            self.show_pco_panel(ui);
            footnote(ui, "After you sign in, use the Plan button in the toolbar to refresh and open upcoming plans in the sidebar.");
            return;
        }
        let mut logout = false;
        let mut open_plans = false;
        let mut refresh = false;
        let types: Vec<String> = self
            .pco_service_types
            .iter()
            .map(|s| s.name.clone())
            .collect();
        heading(ui, "Account");
        group(ui, |f| {
            f.row("Planning Center", |ui| {
                logout = ui.button("Logout").clicked();
                ui.label(egui::RichText::new("Logged In").color(theme::SYS_GREEN));
            });
            if !types.is_empty() {
                f.row("Service types", |ui| {
                    ui.label(egui::RichText::new(types.join(", ")).color(theme::TEXT_SECONDARY));
                });
            }
        });
        footnote(ui, "Sign in with your Planning Center username and password in the browser; sign-in stays on this computer until you log out. To pull plans, use the Plan button in the toolbar.");

        heading(ui, "Plans");
        let settings = &mut self.pco_sidebar.settings;
        group(ui, |f| {
            f.toggle(
                "Automatically Check for Plan Updates",
                &mut settings.auto_check_updates,
            );
            f.row("Upcoming plans", |ui| {
                open_plans = ui.button("Show Plans").clicked();
                refresh = ui.button("Refresh Plans").clicked();
            });
        });
        footnote(ui, "Checked every five minutes. A plan that changed gets an Update badge; updating keeps the links you made by hand. The Plan button in the toolbar also opens and refreshes this list.");

        heading(ui, "Songs");
        group(ui, |f| {
            f.row("Lines per slide", |ui| {
                ui.add(egui::DragValue::new(&mut settings.lines_per_slide).range(0..=8));
                ui.label(
                    egui::RichText::new(if settings.lines_per_slide == 0 {
                        "whole section"
                    } else {
                        ""
                    })
                    .color(theme::TEXT_SECONDARY),
                );
            });
            f.toggle(
                "Download lyrics Planning Center doesn't have",
                &mut settings.download_lyrics,
            );
        });
        footnote(ui, "Songs that aren't in your library are built when a plan is imported, in the arrangement's order, and saved in the \"Planning Center\" library. Missing lyrics are searched on Genius, Ultimate Guitar, Letras and Hymnary; only the song title and author are sent. Check downloaded lyrics before the service.");

        if let Some(msg) = &self.pco_message {
            footnote(ui, msg);
        }
        if logout {
            self.log_out_pco(None);
        }
        if open_plans {
            self.open_pco_plans();
        } else if refresh {
            if self.pco_service_types.is_empty() {
                self.fetch_pco_service_types();
            } else {
                self.fetch_all_pco_plans();
            }
        }
    }

    fn settings_error_ui(&self, ui: &mut egui::Ui) {
        if let Some(err) = &self.settings_error {
            ui.add_space(6.0);
            ui.colored_label(theme::SYS_RED, err);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_matches_titles_and_keywords() {
        let found = |q: &str| {
            pages()
                .into_iter()
                .filter(|p| matches(p, q))
                .map(|p| p.title)
                .collect::<Vec<_>>()
        };
        assert_eq!(found("pco"), ["Planning Center"]);
        assert_eq!(found("microphone"), ["Smart"]);
        assert_eq!(found("").len(), SettingsTab::ALL.len());
        assert_eq!(found("midi learn"), ["MIDI"]);
        assert!(found("zzz").is_empty());
        assert_eq!(tab_by_name("planning-center"), SettingsTab::PlanningCenter);
        assert_eq!(tab_by_name("smart"), SettingsTab::Smart);
        assert_eq!(tab_by_name("midi"), SettingsTab::Midi);
        assert_eq!(found("pairing"), ["Remote Control"]);
        assert_eq!(tab_by_name("remote-control"), SettingsTab::Remote);
        for tab in SettingsTab::ALL {
            assert_eq!(SettingsTab::from_index(tab.index()), tab);
        }
    }
}

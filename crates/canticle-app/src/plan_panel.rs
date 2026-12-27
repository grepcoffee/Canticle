//! Plan (playlist) view in the ProPresenter / Planning Center "header and item" format:
//! headers are full-width bands showing their section's running time; items show their
//! length, name, and a notes line; placeholders are marked until linked to a show; the
//! plan total sits at the bottom, like the "Length in mins" column of a PCO export.
//!
//! Drawing only: every user intent is returned as a [`PlanAction`] for the app to apply
//! through `library_actions`, so all persistence stays in one tested place.
//!
//! The pre-service check banner is drawn above this list (missing media, lyric overflow,
//! contrast, screens, backup age). It never blocks going live and never paints on an
//! audience output.

use super::theme;
use canticle_model::{format_duration, plan_timing, section_range, Project};
use eframe::egui;

/// Drag payload for a library show being dragged toward the service order
/// (index into the app's listings). Set by Library rows and drawer cards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ShowDrag(pub usize);

pub(super) enum PlanAction {
    Select(usize),
    /// Open the linked library show (index into the app's listings).
    OpenShow(usize, usize),
    Move(usize, usize),
    /// Move a header with all of its items (`true` = up).
    MoveSection(usize, bool),
    Remove(usize),
    /// Remove a header; `true` keeps its items under the previous section.
    RemoveHeader(usize, bool),
    AddHeader,
    AddPlaceholder,
    AddShow(usize),
    /// A library show dragged into the plan: insert it after entry `at` (`None` = append).
    InsertShow {
        show: usize,
        at: Option<usize>,
    },
    Link(usize),
    /// Link the entry to a library show (index into the app's listings).
    LinkShow(usize, usize),
    /// Placeholder "New item": create a show named after it and link it.
    NewShowFor(usize),
    /// Import a dropped show file or image folder and link it to a placeholder.
    ImportInto(usize, std::path::PathBuf),
    SetColor(usize, Option<String>),
    /// Show layout (arrangement) for a linked item; `None` = the show's active one.
    SetLayout(usize, Option<String>),
    Save {
        index: usize,
        name: String,
        notes: String,
        duration: Option<u32>,
    },
    SaveAsTemplate,
    PrintService,
    /// Answer to the template-name conflict: overwrite it, or save as a new version.
    SaveTemplate {
        name: String,
        replace: bool,
    },
    RenameTemplate(String, String),
    DeleteTemplate(String),
    SetHidden(usize, bool),
    CheckPcoUpdate,
    UpdateFromPco,
}

impl PlanAction {
    pub fn undo_label(&self) -> Option<&'static str> {
        use PlanAction::*;
        Some(match self {
            Move(..) => "Move item",
            MoveSection(..) => "Move section",
            Remove(_) => "Remove item",
            RemoveHeader(..) => "Remove header",
            AddHeader => "Add header",
            AddPlaceholder => "Add placeholder",
            AddShow(_) | InsertShow { .. } => "Add item",
            Link(_) | LinkShow(..) => "Link item",
            NewShowFor(_) => "Create and link item",
            ImportInto(..) => "Import and link item",
            SetColor(..) => "Change color",
            SetLayout(..) => "Change arrangement",
            Save { .. } => "Edit item",
            SaveAsTemplate | SaveTemplate { .. } => "Save template",
            RenameTemplate(..) => "Rename template",
            DeleteTemplate(_) => "Delete template",
            SetHidden(_, true) => "Hide item",
            SetHidden(_, false) => "Unhide item",
            Select(_) | OpenShow(..) | PrintService | CheckPcoUpdate | UpdateFromPco => {
                return None
            }
        })
    }
}

/// Text fields for the selected entry; reloaded whenever the selection changes.
#[derive(Clone, Default)]
pub(super) struct EntryEditor {
    pub for_entry: Option<(String, usize)>,
    /// Stable row id for the draft, so a reorder keeps unsaved name/notes/length.
    pub for_entry_id: Option<String>,
    pub name: String,
    pub notes: String,
    pub length: String,
    pub error: Option<String>,
    /// Placeholder "find in library" query.
    pub search: String,
}

/// Arrangements (show layouts) of the selected entry's linked show, filled by the app
/// each frame: `(entry index, [(layout id, name)], layout in use)`.
pub(super) struct EntryLayouts {
    pub entry: usize,
    pub layouts: Vec<(String, String)>,
    pub current: Option<String>,
}

/// Per-session view state of the plan panel.
#[derive(Default)]
pub(super) struct PanelState {
    pub editor: EntryEditor,
    pub layouts: Option<EntryLayouts>,
    /// Planning Center update status of the open plan (PCO plans only).
    pub pco_status: Option<super::PcoPlanStatus>,
    /// Template name that already exists, waiting for "replace" or "new version".
    pub template_conflict: Option<String>,
    /// Template being renamed: (id, new name).
    pub template_rename: Option<(String, String)>,
    pub reveal_entry: Option<usize>,
    pub item_picker_query: String,
    pub item_picker_focus: bool,
}

/// ProPresenter-style header/item colors.
const PLAN_COLORS: [(&str, &str); 8] = [
    ("Red", "#c0392b"),
    ("Orange", "#e67e22"),
    ("Yellow", "#f1c40f"),
    ("Green", "#27ae60"),
    ("Teal", "#16a085"),
    ("Blue", "#2e86de"),
    ("Purple", "#8e44ad"),
    ("Gray", "#7f8c8d"),
];

fn color_swatch(ui: &mut egui::Ui, name: &str, hex: &str, chosen: bool) -> bool {
    let color = egui::Color32::from_hex(hex).unwrap_or(theme::PRIMARY_LIGHTER);
    let (hit, swatch) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::click());
    swatch.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, swatch.enabled(), chosen, name)
    });
    let rect = hit.shrink(3.0);
    ui.painter().rect_filled(rect, 3.0, color);
    if chosen || swatch.has_focus() || swatch.hovered() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            4.0,
            egui::Stroke::new(if chosen { 2.0 } else { 1.0 }, theme::TEXT_PRIMARY),
            egui::StrokeKind::Outside,
        );
    }
    swatch
        .on_hover_ui(|ui| {
            if chosen {
                ui.label(format!("{name} selected. Click to clear the color."));
            } else {
                ui.label(format!("Set color to {}", name.to_lowercase()));
            }
        })
        .clicked()
}

/// "3 items", like ProPresenter's header item count.
pub(super) fn item_count(n: usize) -> String {
    if n == 1 {
        "1 item".into()
    } else {
        format!("{n} items")
    }
}

/// A show file or image folder dropped this frame.
pub(super) fn dropped_show_file(ctx: &egui::Context) -> Option<std::path::PathBuf> {
    ctx.input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|file| file.path())
            .find(|path| canticle_import::can_import(path))
            .map(std::path::Path::to_path_buf)
    })
}

/// Whether files are being dragged over the window.
pub(super) fn files_hovering(ctx: &egui::Context) -> bool {
    ctx.input(|i| !i.raw.hovered_files.is_empty())
}

const HEADER_BAND: egui::Color32 = egui::Color32::from_rgb(0x3e, 0x3e, 0x42);
// Match the live badge on the slide grid.
const LIVE_RED: egui::Color32 = egui::Color32::from_rgb(0xe5, 0x39, 0x35);
const SECTION_HEIGHT: f32 = 31.0;
const ITEM_HEIGHT: f32 = 27.0;

pub(super) fn paint_drag_pill(ctx: &egui::Context, listings: &[super::ShowListing]) {
    let Some(show) =
        egui::DragAndDrop::payload::<ShowDrag>(ctx).and_then(|drag| listings.get(drag.0))
    else {
        return;
    };
    let Some(pointer) = ctx.input(|i| i.pointer.interact_pos()) else {
        return;
    };
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::unique("show_drag_pill"),
    ));
    let mut job = egui::text::LayoutJob::simple_singleline(
        show.name.clone(),
        egui::FontId::proportional(13.0),
        theme::TEXT_PRIMARY,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(220.0);
    let title = painter.layout_job(job);
    let padding = egui::vec2(12.0, 5.0);
    let rect = egui::Rect::from_min_size(
        pointer + egui::vec2(14.0, 12.0),
        title.size() + 2.0 * padding,
    );
    painter.rect(
        rect,
        14.0,
        egui::Color32::from_black_alpha(212),
        egui::Stroke::new(1.0, theme::ACCENT),
        egui::StrokeKind::Inside,
    );
    painter.galley(rect.min + padding, title, theme::TEXT_PRIMARY);
    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
}

pub(super) fn paint_show_drop_target(painter: &egui::Painter, rect: egui::Rect) {
    let rect = rect.intersect(painter.clip_rect());
    painter.rect(
        rect,
        3.0,
        theme::ACCENT.gamma_multiply(0.12),
        egui::Stroke::new(1.0, theme::ACCENT),
        egui::StrokeKind::Inside,
    );
}

/// The slot after a row, using row midpoints to choose the closest gap.
fn insertion_after(rows: &[egui::Rect], pointer_y: f32) -> Option<usize> {
    let slot = rows
        .partition_point(|row| row.center().y <= pointer_y)
        .max(1);
    (slot < rows.len()).then_some(slot - 1)
}

// One immediate-mode panel draw needs all of this state; bundling it into a struct would
// be a refactor of every caller for no behaviour gain.
#[allow(clippy::too_many_arguments)]
pub(super) fn show(
    ui: &mut egui::Ui,
    plan_id: &str,
    plan: &Project,
    selected_entry: Option<usize>,
    state: &mut PanelState,
    listings: &[super::ShowListing],
    open_show_index: Option<usize>,
    // Id of the show on output right now, to mark its plan entry LIVE.
    live_show: Option<&str>,
    // Plan entry on output, when known, so a repeated song marks the live row only.
    live_entry: Option<usize>,
    // Plan entry Next will enter, when that is a different item from LIVE.
    next_entry: Option<usize>,
    // False in Presenter mode: the plan can be run but not changed.
    editable: bool,
) -> Option<PlanAction> {
    let resolve_show = |id: &str| listings.iter().position(|l| l.id == id);
    let dropped = dropped_show_file(ui.ctx());
    let hovering_files = files_hovering(ui.ctx());
    let editor = &mut state.editor;
    let open_item = open_show_index.and_then(|index| listings.get(index));
    let mut action = None;
    let (per_header, total) = plan_timing(&plan.shows);
    let width = ui.available_width();
    let reveal_entry = state.reveal_entry.take();

    if ui.small_button("Print Service…").clicked() {
        action = Some(PlanAction::PrintService);
    }

    if plan.origin.as_deref() == Some("pco") {
        use super::PcoPlanStatus as S;
        let frame = egui::Frame::new()
            .fill(theme::PRIMARY_DARKEST)
            .inner_margin(egui::Margin::symmetric(8, 5))
            .corner_radius(4);
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (text, color, button): (&str, egui::Color32, Option<(&str, &str, PlanAction)>) = match state.pco_status {
                    Some(S::UpdateAvailable) => ("● Update available", egui::Color32::from_rgb(0xf1, 0xc4, 0x0f),
                        editable.then_some(("Update", "Download the changed plan from Planning Center. Links, colors and arrangements you set are kept.", PlanAction::UpdateFromPco))),
                    Some(S::Checking) => ("Checking Planning Center…", theme::TEXT_SECONDARY, None),
                    Some(S::UpToDate) => ("✓ Up to date with Planning Center", theme::TEXT_SECONDARY,
                        Some(("Check", "Check Planning Center for changes", PlanAction::CheckPcoUpdate))),
                    Some(S::LoggedOut) => ("Log in to Planning Center to check for changes", theme::TEXT_SECONDARY, None),
                    Some(S::Unknown) => ("From Planning Center", theme::TEXT_SECONDARY,
                        editable.then_some(("Refresh", "Download this plan again so Canticle can tell when it changes. Your links, colors and arrangements are kept.", PlanAction::UpdateFromPco))),
                    Some(S::Failed) => ("Could not reach Planning Center", theme::SYS_RED,
                        Some(("Retry", "Check Planning Center for changes", PlanAction::CheckPcoUpdate))),
                    None => ("From Planning Center", theme::TEXT_SECONDARY,
                        Some(("Check", "Check Planning Center for changes", PlanAction::CheckPcoUpdate))),
                };
                if matches!(state.pco_status, Some(S::Checking)) { ui.spinner(); }
                ui.add(egui::Label::new(egui::RichText::new(text).size(12.0).color(color)).truncate());
                if let Some((label, hover, act)) = button {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button(label).on_hover_text(hover).clicked() { action = Some(act); }
                    });
                }
            });
        });
        ui.add_space(4.0);
    }

    let list_start = ui.cursor().min;
    let mut rows = Vec::with_capacity(plan.shows.len());
    let mut in_section = false;
    for (index, entry) in plan.shows.iter().enumerate() {
        let selected = selected_entry == Some(index);
        let name = entry
            .show_ref
            .name
            .clone()
            .unwrap_or_else(|| "Untitled".into());
        if entry.is_header() {
            in_section = true;
            if index > 0 {
                ui.add_space(8.0);
            }
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(width, SECTION_HEIGHT), egui::Sense::click());
            rows.push(rect);
            if reveal_entry == Some(index) {
                response.scroll_to_me(None);
            }
            let painter = ui.painter();
            // Section rows take the header's color, as in ProPresenter's playlist, but
            // retain enough dark value that white text remains comfortable to read.
            let color = entry
                .color
                .as_deref()
                .and_then(|c| egui::Color32::from_hex(c).ok());
            let band = color.map_or(HEADER_BAND, |c| {
                c.lerp_to_gamma(egui::Color32::from_rgb(0x24, 0x25, 0x2a), 0.68)
            });
            painter.rect_filled(rect, 3.0, if selected { theme::SELECTION } else { band });
            if let Some(color) = color {
                painter.rect_filled(
                    egui::Rect::from_min_size(rect.min, egui::vec2(4.0, rect.height())),
                    3.0,
                    color,
                );
            }
            painter.line_segment(
                [rect.left_bottom(), rect.right_bottom()],
                egui::Stroke::new(
                    1.0,
                    color.unwrap_or(theme::TEXT_SECONDARY).gamma_multiply(0.55),
                ),
            );
            let items = canticle_model::section_item_count(&plan.shows, index);
            let time = match per_header.get(&index).copied().filter(|t| *t > 0) {
                Some(t) => format!("{} · {}", item_count(items), format_duration(t)),
                None => item_count(items),
            };
            let time_w = 96.0;
            let name_w = rect.width() - 18.0 - time_w;
            elided(
                painter,
                rect.left_center() + egui::vec2(14.0, 0.0),
                &name,
                egui::FontId::new(13.5, egui::FontFamily::Name("bold".into())),
                egui::Color32::WHITE,
                name_w,
            );
            if !time.is_empty() {
                painter.text(
                    rect.right_center() - egui::vec2(8.0, 0.0),
                    egui::Align2::RIGHT_CENTER,
                    time,
                    egui::FontId::proportional(11.0),
                    egui::Color32::from_white_alpha(190),
                );
            }
            if response.clicked() {
                action = Some(PlanAction::Select(index));
            }
            continue;
        }

        if in_section {
            ui.add_space(2.0);
        }
        let notes = entry.notes();
        let height = if notes.is_some() || entry.is_outside_service() {
            40.0
        } else {
            ITEM_HEIGHT
        };
        let (full_rect, response) =
            ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
        rows.push(full_rect);
        if reveal_entry == Some(index) {
            response.scroll_to_me(None);
        }
        // Items under a header are indented with a guide line: header = parent, item = child.
        let indent = if in_section { 18.0 } else { 0.0 };
        let rect = egui::Rect::from_min_max(
            full_rect.min + egui::vec2(indent, 0.0),
            full_rect.max - egui::vec2(if in_section { 4.0 } else { 0.0 }, 0.0),
        );
        let painter = ui.painter();
        if in_section {
            painter.vline(
                full_rect.left() + 8.0,
                full_rect.y_range(),
                egui::Stroke::new(1.5, egui::Color32::from_rgb(0x55, 0x58, 0x61)),
            );
        }
        let linked = resolve_show(&entry.show_ref.id);
        let is_open = linked.is_some() && linked == open_show_index;
        let is_live = linked.is_some()
            && !entry.is_placeholder()
            && match live_entry {
                Some(live) => live == index,
                None => live_show == Some(entry.show_ref.id.as_str()),
            };
        let is_next = !is_live && next_entry == Some(index);
        if selected {
            painter.rect_filled(rect, 3.0, theme::SELECTION);
            painter.rect_stroke(
                rect,
                3.0,
                egui::Stroke::new(1.0, theme::ACCENT),
                egui::StrokeKind::Inside,
            );
        } else if is_open {
            painter.rect_filled(rect, 3.0, theme::PRIMARY_LIGHTER);
        } else if response.hovered() {
            painter.rect_filled(rect, 3.0, theme::PRIMARY_LIGHTER.gamma_multiply(0.5));
        }
        if let Some(color) = entry
            .color
            .as_deref()
            .and_then(|c| egui::Color32::from_hex(c).ok())
        {
            painter.rect_filled(
                egui::Rect::from_min_size(
                    egui::pos2(rect.left() + 4.0, rect.top() + 6.0),
                    egui::vec2(4.0, 14.0),
                ),
                1.0,
                color,
            );
        }
        if is_live {
            let bar = egui::Rect::from_min_size(
                egui::pos2(rect.left(), rect.top()),
                egui::vec2(3.0, rect.height()),
            );
            painter.rect_filled(bar, 2.0, LIVE_RED);
            if !selected {
                painter.rect_stroke(
                    rect,
                    3.0,
                    egui::Stroke::new(1.0, LIVE_RED.gamma_multiply(0.8)),
                    egui::StrokeKind::Inside,
                );
            }
        } else if is_next {
            let bar = egui::Rect::from_min_size(
                egui::pos2(rect.left(), rect.top()),
                egui::vec2(3.0, rect.height()),
            );
            painter.rect_filled(bar, 2.0, theme::ACCENT);
            if !selected {
                painter.rect_stroke(
                    rect,
                    3.0,
                    egui::Stroke::new(1.0, theme::ACCENT),
                    egui::StrokeKind::Inside,
                );
            }
        }
        if editable && entry.is_placeholder() && hovering_files && response.contains_pointer() {
            painter.rect_stroke(
                rect,
                2.0,
                egui::Stroke::new(1.5, theme::ACCENT),
                egui::StrokeKind::Inside,
            );
        }
        if editable && entry.is_placeholder() && response.contains_pointer() {
            if let Some(path) = &dropped {
                action = Some(PlanAction::ImportInto(index, path.clone()));
            }
        }
        let top = rect.top() + 13.0;
        if let Some(d) = entry.duration_secs() {
            painter.text(
                egui::pos2(rect.left() + 44.0, top),
                egui::Align2::RIGHT_CENTER,
                format_duration(d),
                egui::FontId::monospace(11.5),
                theme::TEXT_SECONDARY,
            );
        }
        let mut text_left = rect.left() + 52.0;
        if let Some(listing) = linked.and_then(|i| listings.get(i)) {
            let icon_rect = egui::Rect::from_center_size(
                egui::pos2(text_left + 7.0, top),
                egui::vec2(13.0, 13.0),
            );
            let tint = if selected {
                egui::Color32::WHITE
            } else {
                theme::TEXT_SECONDARY
            };
            egui::Image::new(super::category_icon::category_icon(
                listing.category.as_deref(),
            ))
            .tint(tint)
            .paint_at(ui, icon_rect);
            text_left += 19.0;
        }
        let mut text_w = rect.right() - text_left - 6.0;
        if is_live {
            let badge = egui::Rect::from_center_size(
                egui::pos2(rect.right() - 23.0, top),
                egui::vec2(34.0, 15.0),
            );
            painter.rect_filled(badge, 7.0, LIVE_RED);
            painter.text(
                badge.center(),
                egui::Align2::CENTER_CENTER,
                "LIVE",
                egui::FontId::proportional(9.0),
                egui::Color32::WHITE,
            );
            text_w -= 38.0;
        } else if is_next {
            let badge = egui::Rect::from_center_size(
                egui::pos2(rect.right() - 23.0, top),
                egui::vec2(36.0, 15.0),
            );
            painter.rect_stroke(
                badge,
                7.0,
                egui::Stroke::new(1.0, theme::ACCENT),
                egui::StrokeKind::Inside,
            );
            painter.text(
                badge.center(),
                egui::Align2::CENTER_CENTER,
                "NEXT",
                egui::FontId::proportional(9.0),
                theme::ACCENT,
            );
            text_w -= 40.0;
        }
        let (label, color) = if entry.is_hidden() {
            (
                format!("{name} (hidden)"),
                theme::TEXT_SECONDARY.gamma_multiply(0.6),
            )
        } else if entry.is_placeholder() {
            (format!("◌ {name}"), theme::TEXT_SECONDARY)
        } else if linked.is_none() && !entry.is_placeholder() {
            (format!("{name} (missing)"), theme::SYS_RED)
        } else {
            (name.clone(), theme::TEXT_PRIMARY)
        };
        let name_font = if selected {
            egui::FontId::new(13.5, egui::FontFamily::Name("bold".into()))
        } else {
            egui::FontId::proportional(13.5)
        };
        elided(
            painter,
            egui::pos2(text_left, top),
            &label,
            name_font,
            color,
            text_w,
        );
        let position = match entry.service_position() {
            Some("pre") => Some("Pre-service"),
            Some(_) => Some("Post-service"),
            None => None,
        };
        let subtitle = match (position, notes) {
            (Some(p), Some(n)) => Some(format!("{p} · {n}")),
            (p, n) => p.map(str::to_string).or_else(|| n.map(str::to_string)),
        };
        if let Some(n) = subtitle {
            elided(
                painter,
                egui::pos2(text_left, top + 15.0),
                &n,
                egui::FontId::proportional(11.5),
                theme::TEXT_SECONDARY,
                text_w,
            );
        }
        let hover = if entry.is_placeholder() {
            "Placeholder: select it to find an item or make a new one, or drop a presentation file or image folder here"
        } else {
            "Click to open"
        };
        let response = response.on_hover_text(hover);
        if response.clicked() && action.is_none() {
            action = Some(match linked {
                Some(show) => PlanAction::OpenShow(index, show),
                None => PlanAction::Select(index),
            });
        }
    }

    if plan.shows.is_empty() {
        ui.weak("Empty plan. Add headers and items below, or import one from Planning Center.");
    } else {
        ui.add_space(2.0);
        let left = ui.cursor().left();
        ui.painter().hline(
            egui::Rangef::new(left, left + width),
            ui.cursor().top(),
            egui::Stroke::new(1.5, theme::TEXT_SECONDARY),
        );
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format_duration(total))
                    .monospace()
                    .strong(),
            );
            ui.weak("service length");
        });
    }

    let target_rect = egui::Rect::from_min_max(
        list_start,
        egui::pos2(list_start.x + width, ui.cursor().top()),
    );
    let target = ui.interact(
        target_rect,
        ui.scope_id().with("plan_show_drop"),
        egui::Sense::hover(),
    );
    let drag_pointer = target
        .dnd_hover_payload::<ShowDrag>()
        .filter(|_| editable)
        .and_then(|_| ui.input(|i| i.pointer.interact_pos()));
    if let Some(pointer) = drag_pointer {
        let at = insertion_after(&rows, pointer.y);
        paint_show_drop_target(ui.painter(), target_rect);
        let y = match at {
            Some(index) => (rows[index].bottom() + rows[index + 1].top()) / 2.0,
            None => rows
                .last()
                .map_or(target_rect.bottom() - 2.0, egui::Rect::bottom),
        };
        ui.painter().hline(
            target_rect.shrink(3.0).x_range(),
            y,
            egui::Stroke::new(2.0, theme::ACCENT),
        );
        if let Some(show) = target.dnd_release_payload::<ShowDrag>() {
            action = Some(PlanAction::InsertShow { show: show.0, at });
        }
    }

    if !editable {
        return action;
    }
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("Add header")
            .on_hover_text(
                "Start a section such as Worship. Items added after the header go inside it.",
            )
            .clicked()
        {
            action = Some(PlanAction::AddHeader);
        }
        if ui
            .button("Add placeholder")
            .on_hover_text("Reserve a place in the plan for an item you can link later")
            .clicked()
        {
            action = Some(PlanAction::AddPlaceholder);
        }
        let (add_item_button, _) = egui::containers::menu::MenuButton::new("Add item")
            .config(
                egui::containers::menu::MenuConfig::new()
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside),
            )
            .ui(ui, |ui| {
                ui.label("Choose an item from Categories");
                let filter = ui.add(
                    egui::TextEdit::singleline(&mut state.item_picker_query)
                        .hint_text("Filter items…")
                        .desired_width(220.0),
                );
                if std::mem::take(&mut state.item_picker_focus) {
                    filter.request_focus();
                }
                ui.separator();
                let query = state.item_picker_query.trim().to_lowercase();
                let mut matches: Vec<_> = listings
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| {
                        let category = item
                            .category
                            .as_deref()
                            .map(super::category_display_label)
                            .unwrap_or_else(|| "Unlabeled".into());
                        query.is_empty()
                            || item.name.to_lowercase().contains(&query)
                            || category.to_lowercase().contains(&query)
                    })
                    .collect();
                matches.sort_by_key(|(_, item)| item.name.to_lowercase());
                egui::ScrollArea::vertical()
                    .max_height(240.0)
                    .show(ui, |ui| {
                        if matches.is_empty() {
                            ui.weak("No matching items");
                        }
                        for (index, item) in matches {
                            let detail = item
                                .category
                                .as_deref()
                                .map(super::category_display_label)
                                .unwrap_or_else(|| "Unlabeled".into());
                            if ui
                                .button(format!("{}  ·  {detail}", item.name))
                                .on_hover_text("Add this item to the collection")
                                .clicked()
                            {
                                action = Some(PlanAction::AddShow(index));
                                ui.close();
                            }
                        }
                    });
            });
        if add_item_button.clicked() {
            state.item_picker_focus = true;
        }
        add_item_button.on_hover_text("Choose an item from Categories to add to this collection");
    });

    if let Some(index) = selected_entry.filter(|i| *i < plan.shows.len()) {
        let entry = &plan.shows[index];
        let key = (plan_id.to_string(), index);
        let entry_id = entry.plan_entry_id().map(str::to_string);
        let same_row = match (&editor.for_entry_id, &entry_id) {
            (Some(open), Some(id)) => {
                editor
                    .for_entry
                    .as_ref()
                    .is_some_and(|(plan, _)| plan == plan_id)
                    && open == id
            }
            _ => editor.for_entry.as_ref() == Some(&key),
        };
        if !same_row {
            *editor = EntryEditor {
                for_entry: Some(key),
                for_entry_id: entry_id,
                name: entry.show_ref.name.clone().unwrap_or_default(),
                notes: entry.notes().unwrap_or_default().to_string(),
                length: entry
                    .duration_secs()
                    .map(format_duration)
                    .unwrap_or_default(),
                error: None,
                search: String::new(),
            };
        } else {
            editor.for_entry = Some(key);
            editor.for_entry_id = entry_id;
        }
        ui.add_space(8.0);
        let editor_frame = egui::Frame::new().fill(theme::PRIMARY_DARKEST).inner_margin(8).corner_radius(4).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new(if entry.is_header() { "Header" } else if entry.is_placeholder() { "Placeholder" } else { "Item" }).strong());
            let field_w = ui.available_width();
            ui.add(egui::TextEdit::singleline(&mut editor.name).hint_text("Name").desired_width(field_w)).accessible_name("Name");
            if !entry.is_header() {
                ui.add(egui::TextEdit::singleline(&mut editor.notes).hint_text("Notes, e.g. Welcome by Prince").desired_width(field_w)).accessible_name("Notes");
                ui.horizontal(|ui| {
                    let length = ui.weak("Length");
                    ui.add(egui::TextEdit::singleline(&mut editor.length).hint_text("m:ss").desired_width(60.0)).labelled_by(length.id);
                });
            }
            if let Some(error) = &editor.error { ui.colored_label(theme::SYS_RED, error); }
            ui.horizontal_wrapped(|ui| {
                if ui.button("Save").clicked() {
                    match canticle_model::parse_duration(&editor.length) {
                        Some(duration) => action = Some(PlanAction::Save { index, name: editor.name.clone(), notes: editor.notes.clone(), duration }),
                        None => editor.error = Some("Length must look like 5:00 or 1:05:00".into()),
                    }
                }
                if entry.is_header() {
                    let can_up = canticle_model::owning_header(&plan.shows, index.wrapping_sub(1)).is_some() && index > 0;
                    let can_down = section_range(&plan.shows, index).is_some_and(|r| r.end < plan.shows.len());
                    if ui.add_enabled(can_up, egui::Button::new("Move up")).on_hover_text("Move the header and its items up one section").clicked() { action = Some(PlanAction::MoveSection(index, true)); }
                    if ui.add_enabled(can_down, egui::Button::new("Move down")).on_hover_text("Move the header and its items down one section").clicked() { action = Some(PlanAction::MoveSection(index, false)); }
                } else {
                    if ui.add_enabled(index > 0, egui::Button::new("Move up")).on_hover_text("Move up one row, including into the previous section").clicked() { action = Some(PlanAction::Move(index, index - 1)); }
                    if ui.add_enabled(index + 1 < plan.shows.len(), egui::Button::new("Move down")).on_hover_text("Move down one row, including into the next section").clicked() { action = Some(PlanAction::Move(index, index + 1)); }
                }
                if !entry.is_header() && ui.add_enabled(open_item.is_some(), egui::Button::new("Link item"))
                    .on_hover_ui(|ui| {
                        if let Some(item) = open_item {
                            ui.label(format!("Link “{}” to this position in the plan", item.name));
                        }
                    }).on_disabled_hover_text("Open an item from Categories first").clicked() {
                    action = Some(PlanAction::Link(index));
                }
                if !entry.is_header() {
                    let hidden = entry.is_hidden();
                    if ui.button(if hidden { "Unhide" } else { "Hide" }).on_hover_text("Hidden items stay in the plan but are skipped when presenting and not counted in the service length").clicked() {
                        action = Some(PlanAction::SetHidden(index, !hidden));
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.weak("Color");
                for (name, hex) in PLAN_COLORS {
                    let chosen = entry.color.as_deref() == Some(hex);
                    if color_swatch(ui, name, hex, chosen) {
                        action = Some(PlanAction::SetColor(index, (!chosen).then(|| hex.to_string())));
                    }
                }
                if entry.color.is_some() && ui.small_button("Clear color").on_hover_text("Remove the selected color").clicked() { action = Some(PlanAction::SetColor(index, None)); }
            });
            if let Some(layouts) = state.layouts.as_ref().filter(|l| l.entry == index && l.layouts.len() > 1) {
                ui.horizontal_wrapped(|ui| {
                    ui.weak("Arrangement");
                    let current = layouts.current.as_deref().and_then(|id| layouts.layouts.iter().find(|(l, _)| l == id)).map_or("Active layout", |(_, n)| n.as_str());
                    egui::ComboBox::from_id_salt(("plan_arrangement", index)).selected_text(current).width(field_w.min(130.0)).truncate().show_ui(ui, |ui| {
                        for (id, name) in &layouts.layouts {
                            if ui.selectable_label(layouts.current.as_deref() == Some(id.as_str()), name).clicked() {
                                action = Some(PlanAction::SetLayout(index, Some(id.clone())));
                            }
                        }
                    });
                }).response.on_hover_text("Choose the arrangement for this item. Canticle selects matching Planning Center arrangements automatically.");
            }
            if entry.is_placeholder() {
                ui.add_space(4.0);
                ui.add(egui::TextEdit::singleline(&mut editor.search).hint_text("Find an item in Categories…").desired_width(field_w)).accessible_name("Find an item in Categories");
                ui.horizontal(|ui| {
                    if ui.button("New item").on_hover_text("Create and link an item using the placeholder’s saved name").clicked() {
                        action = Some(PlanAction::NewShowFor(index));
                    }
                });
                let query = editor.search.trim().to_lowercase();
                if !query.is_empty() {
                    let matches: Vec<_> = listings.iter().enumerate().filter(|(_, l)| l.name.to_lowercase().contains(&query)).take(6).collect();
                    if matches.is_empty() { ui.weak("No matching items"); }
                    for (show_index, listing) in matches {
                        if ui.selectable_label(false, format!("↳ {}", listing.name)).on_hover_text("Link this item").clicked() {
                            action = Some(PlanAction::LinkShow(index, show_index));
                        }
                    }
                }
                ui.weak("Or drop a presentation file or image folder here.");
            }
            if entry.is_header() {
                let items = section_range(&plan.shows, index).map_or(0, |r| r.len() - 1);
                ui.horizontal_wrapped(|ui| {
                    let remove = if items == 0 { "Remove header" } else { "Remove header, keep items" };
                    if ui.small_button(remove).on_hover_text("Keep any items in the plan").clicked() { action = Some(PlanAction::RemoveHeader(index, true)); }
                    if items > 0 && ui.small_button(format!("Delete section ({})", item_count(items))).on_hover_text("Remove the header and every item under it").clicked() {
                        action = Some(PlanAction::RemoveHeader(index, false));
                    }
                });
            } else if ui.small_button("Remove").on_hover_text("Remove this entry from the plan. Saved items stay in Categories.").clicked() {
                action = Some(PlanAction::Remove(index));
            }
        });
        if entry.is_placeholder()
            && action.is_none()
            && ui.rect_contains_pointer(editor_frame.response.rect)
        {
            if let Some(path) = &dropped {
                action = Some(PlanAction::ImportInto(index, path.clone()));
            }
        }
    }

    ui.add_space(8.0);
    if let Some(name) = state.template_conflict.clone() {
        egui::Frame::new()
            .fill(theme::PRIMARY_DARKEST)
            .inner_margin(8)
            .corner_radius(4)
            .show(ui, |ui| {
                ui.label(format!("A template named \"{name}\" already exists."));
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Replace it").clicked() {
                        action = Some(PlanAction::SaveTemplate {
                            name: name.clone(),
                            replace: true,
                        });
                    }
                    if ui.button("Save as new version").clicked() {
                        action = Some(PlanAction::SaveTemplate {
                            name: name.clone(),
                            replace: false,
                        });
                    }
                    if ui.button("Cancel").clicked() {
                        state.template_conflict = None;
                    }
                });
            });
    } else if ui
        .button("Save plan as template")
        .on_hover_text("Reuse this header/item structure for future plans")
        .clicked()
    {
        action = Some(PlanAction::SaveAsTemplate);
    }
    action
}

/// ProPresenter's playlist template editor: rename or delete saved templates.
pub(super) fn template_manager(
    ui: &mut egui::Ui,
    templates: &[(String, String)],
    state: &mut PanelState,
) -> Option<PlanAction> {
    let mut action = None;
    egui::CollapsingHeader::new(format!("Plan templates ({})", templates.len()))
        .id_salt("plan_template_manager")
        .show(ui, |ui| {
            for (id, name) in templates {
                match &mut state.template_rename {
                    Some((renaming, text)) if renaming == id => {
                        let field = ui.add(
                            egui::TextEdit::singleline(text).desired_width(ui.available_width()),
                        );
                        ui.horizontal(|ui| {
                            if ui.button("Save").clicked()
                                || (field.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                            {
                                action = Some(PlanAction::RenameTemplate(id.clone(), text.clone()));
                            }
                            if ui.button("Cancel").clicked() {
                                action = Some(PlanAction::Select(usize::MAX));
                            }
                        });
                    }
                    _ => {
                        ui.horizontal(|ui| {
                            let max = ui.available_width() - 110.0;
                            ui.add_sized(
                                [max.max(40.0), 18.0],
                                egui::Label::new(name.as_str()).truncate(),
                            );
                            if ui.small_button("Rename").clicked() {
                                state.template_rename = Some((id.clone(), name.clone()));
                            }
                            if ui.small_button("Delete").clicked() {
                                action = Some(PlanAction::DeleteTemplate(id.clone()));
                            }
                        });
                    }
                }
            }
        });
    if matches!(action, Some(PlanAction::Select(usize::MAX))) {
        state.template_rename = None;
        return None;
    }
    action
}

/// One line of text, cut with "…" to fit `max_width`.
fn elided(
    painter: &egui::Painter,
    left_center: egui::Pos2,
    text: &str,
    font: egui::FontId,
    color: egui::Color32,
    max_width: f32,
) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = egui::text::TextWrapping {
        max_width: max_width.max(10.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let galley = painter.layout_job(job);
    painter.galley(
        left_center - egui::vec2(0.0, galley.size().y / 2.0),
        galley,
        color,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_actions_fit_the_narrow_sidebar_and_report_button_state() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let plan: Project = serde_json::from_value(serde_json::json!({
            "name": "Sunday", "created": 0, "parent": "/",
            "shows": [
                {"id": "worship", "type": "section", "name": "Worship"},
                {"id": "welcome", "type": "show_placeholder", "name": "Welcome", "color": "#c0392b"}
            ]
        }))
        .unwrap();
        let mut state = PanelState::default();
        for index in 0..2 {
            let mut output = ctx.run_ui(Default::default(), |ui| {
                // Minimum sidebar width, less the two 6-point margins.
                ui.set_width(178.0);
                show(
                    ui,
                    "sunday",
                    &plan,
                    Some(index),
                    &mut state,
                    &[],
                    None,
                    None,
                    None,
                    None,
                    true,
                );
                assert!(ui.min_rect().width() <= 178.5, "{:?}", ui.min_rect());
            });
            let tree = output.platform_output.accesskit_update.take().unwrap();
            output.drop_without_applying_deltas();
            let button = |label: &str| {
                tree.nodes.iter().find_map(|(_, node)| {
                    (node.role() == egui::Role::Button && node.label() == Some(label))
                        .then_some(node)
                })
            };
            assert!(button("Add placeholder").is_some());
            assert!(button("Move down").is_some());
            if index == 1 {
                assert!(button("Link item").unwrap().is_disabled());
                assert_eq!(
                    button("Red").unwrap().toggled(),
                    Some(egui::accesskit::Toggled::True)
                );
            }
        }
    }

    #[test]
    fn drop_uses_the_gap_before_or_after_the_row_midpoint() {
        let rows = [
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(160.0, 26.0)),
            egui::Rect::from_min_max(egui::pos2(0.0, 28.0), egui::pos2(160.0, 68.0)),
            egui::Rect::from_min_max(egui::pos2(0.0, 70.0), egui::pos2(160.0, 96.0)),
        ];
        assert_eq!(insertion_after(&rows, 3.0), Some(0));
        assert_eq!(insertion_after(&rows, 27.0), Some(0));
        assert_eq!(insertion_after(&rows, 47.0), Some(0));
        assert_eq!(insertion_after(&rows, 48.0), Some(1));
        assert_eq!(insertion_after(&rows, 82.0), Some(1));
        assert_eq!(insertion_after(&rows, 83.0), None);
        assert_eq!(insertion_after(&rows, 110.0), None);
    }

    #[test]
    fn empty_and_single_row_plans_append() {
        assert_eq!(insertion_after(&[], 5.0), None);
        let row = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(160.0, 26.0));
        assert_eq!(insertion_after(&[row], 1.0), None);
        assert_eq!(insertion_after(&[row], 25.0), None);
    }

    #[test]
    fn egui_mouse_release_in_the_plan_list_inserts_the_dragged_show() {
        assert!(matches!(
            drag_show_into_plan(true),
            Some(PlanAction::InsertShow {
                show: 7,
                at: Some(0)
            })
        ));
    }

    #[test]
    fn presenter_plan_ignores_a_dragged_show() {
        assert!(drag_show_into_plan(false).is_none());
    }

    /// Drags a library row into a two-entry plan with real egui pointer events.
    fn drag_show_into_plan(editable: bool) -> Option<PlanAction> {
        let ctx = egui::Context::default();
        let plan: Project = serde_json::from_value(serde_json::json!({
            "name": "Sunday", "created": 0, "parent": "/",
            "shows": [
                {"id": "worship", "type": "section", "name": "Worship"},
                {"id": "welcome", "type": "show", "name": "Welcome"}
            ]
        }))
        .unwrap();
        let mut state = PanelState::default();
        let mut frame = |events| {
            let mut action = None;
            let mut source = egui::Pos2::ZERO;
            let mut target = egui::Pos2::ZERO;
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(300.0, 500.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let row = super::super::item_row(ui, false, None, "Amazing Grace", "");
                    row.dnd_set_drag_payload(ShowDrag(7));
                    source = row.rect.center();
                    // Below "Print Service…" and in the lower half of the first entry.
                    target = egui::pos2(
                        source.x,
                        ui.cursor().top() + ui.spacing().interact_size.y + 20.0,
                    );
                    action = show(
                        ui,
                        "sunday",
                        &plan,
                        None,
                        &mut state,
                        &[],
                        None,
                        None,
                        None,
                        None,
                        editable,
                    );
                },
            )
            .drop_without_applying_deltas();
            (source, target, action)
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        let (source, target, _) = frame(vec![]);
        frame(vec![
            egui::Event::PointerMoved(source),
            button(source, true),
        ]);
        frame(vec![egui::Event::PointerMoved(target)]);
        let (_, _, action) = frame(vec![button(target, false)]);
        action
    }
}

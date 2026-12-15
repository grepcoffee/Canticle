//! Sidebar rows: the Library source rows (categories, playlists) and the item rows that
//! list shows. Kept apart from `main.rs` so their look (selection, icons) lives in one place.

use super::theme;
use eframe::egui;

fn row_name_font(selected: bool) -> egui::FontId {
    if selected {
        egui::FontId::new(13.0, egui::FontFamily::Name("bold".into()))
    } else {
        egui::FontId::proportional(13.0)
    }
}

pub(super) fn source_row(
    ui: &mut egui::Ui,
    selected: bool,
    icon: egui::ImageSource<'_>,
    text: &str,
    count: Option<usize>,
) -> bool {
    source_row_response(ui, selected, icon, text, count).clicked()
}

pub(super) fn source_row_response(
    ui: &mut egui::Ui,
    selected: bool,
    icon: egui::ImageSource<'_>,
    text: &str,
    count: Option<usize>,
) -> egui::Response {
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
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(row.left() + 18.0, row.center().y),
        egui::vec2(15.0, 15.0),
    );
    egui::Image::new(icon)
        .tint(egui::Color32::from_rgb(0xf0, 0x8a, 0x3c))
        .paint_at(ui, icon_rect);
    let count_w = count.map_or(0.0, |_| 30.0);
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat::simple(row_name_font(selected), theme::TEXT_PRIMARY),
    );
    job.wrap =
        egui::text::TextWrapping::truncate_at_width((row.width() - 40.0 - count_w).max(10.0));
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        egui::pos2(row.left() + 33.0, row.center().y - galley.size().y / 2.0),
        galley,
        theme::TEXT_PRIMARY,
    );
    if let Some(n) = count {
        ui.painter().text(
            row.right_center() - egui::vec2(8.0, 0.0),
            egui::Align2::RIGHT_CENTER,
            n.to_string(),
            egui::FontId::proportional(11.0),
            theme::TEXT_TERTIARY,
        );
    }
    resp
}

/// One show in the sidebar's item list: name on the left, its library on the right.
pub(super) fn item_row(
    ui: &mut egui::Ui,
    selected: bool,
    icon: Option<egui::ImageSource<'_>>,
    name: &str,
    detail: &str,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), 26.0),
        egui::Sense::click_and_drag(),
    );
    if selected {
        ui.painter().rect_filled(rect, 0.0, theme::SELECTION);
        let rail = egui::Rect::from_min_max(
            egui::pos2(rect.left(), rect.top() + 3.0),
            egui::pos2(rect.left() + 2.0, rect.bottom() - 3.0),
        );
        ui.painter().rect_filled(rail, 1.0, theme::ACCENT);
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, 0.0, theme::HOVER);
    }
    let mut name_offset = 10.0;
    if let Some(icon) = icon {
        let size = 14.0;
        let icon_rect = egui::Rect::from_min_size(
            egui::pos2(rect.left() + name_offset, rect.center().y - size / 2.0),
            egui::Vec2::splat(size),
        );
        let tint = if selected {
            egui::Color32::WHITE
        } else {
            theme::TEXT_SECONDARY
        };
        egui::Image::new(icon).tint(tint).paint_at(ui, icon_rect);
        name_offset += size + 6.0;
    }

    let detail_color = if selected {
        egui::Color32::from_white_alpha(190)
    } else {
        theme::TEXT_SECONDARY
    };
    let detail_galley = ui.painter().layout_no_wrap(
        detail.to_owned(),
        egui::FontId::proportional(12.0),
        detail_color,
    );
    let detail_w = detail_galley.size().x.min(rect.width() * 0.4);
    let mut job = egui::text::LayoutJob::single_section(
        name.to_owned(),
        egui::TextFormat::simple(row_name_font(selected), theme::TEXT_PRIMARY),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(
        (rect.width() - name_offset - 20.0 - detail_w).max(10.0),
    );
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        egui::pos2(
            rect.left() + name_offset,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        theme::TEXT_PRIMARY,
    );
    if detail_w > 0.0 {
        let mut job = egui::text::LayoutJob::single_section(
            detail.to_owned(),
            egui::TextFormat::simple(egui::FontId::proportional(12.0), detail_color),
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(detail_w);
        let g = ui.painter().layout_job(job);
        ui.painter().galley(
            egui::pos2(
                rect.right() - 10.0 - g.size().x,
                rect.center().y - g.size().y / 2.0,
            ),
            g,
            detail_color,
        );
    }
    resp
}

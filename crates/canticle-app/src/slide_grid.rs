//! FreeShow-style slide-card grid for the center panel.
//!
//! Each card is an exact 16:9 thumbnail area with a fixed-height footer underneath, so
//! every card in every row has the same height regardless of its text. The thumbnail itself
//! is painted by the caller (`paint_thumbnail`), which is only invoked for cards that
//! intersect the visible clip rect. Every card is still registered as a focusable widget so
//! Tab/Shift+Tab focus traversal and Enter/Space activation work across the whole show.
//!
//! A selected slide off output has a graphite outline and a `CURRENT` badge. The live
//! slide has a red outline and a `LIVE` badge, with an inner graphite line when also
//! selected. The slide that Next (→) will present gets a dashed graphite outline and a
//! `NEXT` badge. Page Down usually goes to the same slide, but while Smart is listening
//! to a song, song follow takes Page Down / Page Up and steps within that song instead.
//! The marker is hidden while song follow is following and while Auto-Advance timings
//! are being recorded, since Next does not simply go to the next card then.

use eframe::egui;
use egui::{
    text::{LayoutJob, TextWrapping},
    Color32, CornerRadius, FontId, Rect, Sense, Stroke, StrokeKind, TextFormat, UiBuilder,
};

use super::theme;

/// Footer text for one slide card.
pub(super) struct SlideLabel {
    /// Short slide title, typically the first line of the slide's text.
    pub title: String,
    /// Group name such as "Verse 1" or "Chorus", if the slide belongs to one.
    pub group: Option<String>,
    /// Group color, drawn as a band between thumbnail and footer when `group` is set.
    pub group_color: Color32,
}

/// Space between cards, both horizontally and between rows.
const GAP: f32 = 10.0;
/// Fixed footer height below every thumbnail.
const FOOTER_HEIGHT: f32 = 24.0;
/// Smallest card width the grid will lay out for, even if a smaller size is requested.
const MIN_CARD_WIDTH: f32 = 48.0;
const CORNER: u8 = 2;
const FOOTER_PAD_X: f32 = 7.0;
const OUTLINE_WIDTH: f32 = 2.0;
const CURRENT_BADGE_WIDTH: f32 = 62.0;
const NEXT_BADGE_WIDTH: f32 = 40.0;
const LIVE_OUTLINE_WIDTH: f32 = 3.5;
const SELECTION_HAIRLINE_INSET: f32 = LIVE_OUTLINE_WIDTH + 1.0;
/// The live-output red.
const LIVE_RED: Color32 = Color32::from_rgb(0xE5, 0x39, 0x35);

/// Where the slide after `current` is, for the NEXT marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NextSlide {
    /// Another card in the same show.
    At(usize),
    /// `current` is the last card: next continues into the following item, if any.
    FollowingItem,
    /// Nothing is current here.
    None,
}

/// The NEXT marker for a show of `len` cards whose current card is `current`
/// (`usize::MAX` or any out-of-range value when none is).
pub(super) fn next_slide(current: usize, len: usize) -> NextSlide {
    if current >= len {
        NextSlide::None
    } else if current + 1 < len {
        NextSlide::At(current + 1)
    } else {
        NextSlide::FollowingItem
    }
}

/// Draws the slide grid inside a vertical scroll area and returns the index of the card
/// that was activated this frame (mouse click, or Enter/Space while focused).
///
/// `thumbnail_width` is the desired card width. Columns are derived from it and the
/// available width; cards then stretch to fill each row evenly, never narrower than the
/// space allows, so a narrow panel falls back to one column instead of overflowing.
pub(super) fn show(
    ui: &mut egui::Ui,
    slides: &[SlideLabel],
    current_index: usize,
    live_index: Option<usize>,
    next_index: Option<usize>,
    thumbnail_width: f32,
    mut paint_thumbnail: impl FnMut(&mut egui::Ui, egui::Rect, usize),
) -> Option<usize> {
    if slides.is_empty() {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.label(egui::RichText::new("This show has no slides").color(theme::TEXT_SECONDARY));
        });
        return None;
    }

    // Scroll the current card into view whenever the cursor moves (or on first display),
    // so keyboard/remote navigation never leaves the current slide off-screen.
    let memory_id = ui.make_persistent_id("freeshow_slide_grid_last_current");
    let previous_current: Option<usize> = ui.data(|d| d.get_temp(memory_id));
    let reveal_current = previous_current != Some(current_index);
    ui.data_mut(|d| d.insert_temp(memory_id, current_index));

    egui::ScrollArea::vertical()
        .id_salt("freeshow_slide_grid")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            cards_inner(
                ui,
                slides,
                current_index,
                live_index,
                next_index,
                thumbnail_width,
                reveal_current,
                &mut paint_thumbnail,
            )
        })
        .inner
}

/// The same cards laid out in the current `ui` without a scroll area of their own, so a
/// caller (the continuous plan view) can stack several shows in one scroll area.
#[allow(clippy::too_many_arguments)]
pub(super) fn cards(
    ui: &mut egui::Ui,
    slides: &[SlideLabel],
    current_index: usize,
    live_index: Option<usize>,
    next_index: Option<usize>,
    thumbnail_width: f32,
    reveal_current: bool,
    mut paint_thumbnail: impl FnMut(&mut egui::Ui, egui::Rect, usize),
) -> Option<usize> {
    cards_inner(
        ui,
        slides,
        current_index,
        live_index,
        next_index,
        thumbnail_width,
        reveal_current,
        &mut paint_thumbnail,
    )
}

#[allow(clippy::too_many_arguments)]
fn cards_inner(
    ui: &mut egui::Ui,
    slides: &[SlideLabel],
    current_index: usize,
    live_index: Option<usize>,
    next_index: Option<usize>,
    thumbnail_width: f32,
    reveal_current: bool,
    paint_thumbnail: &mut impl FnMut(&mut egui::Ui, egui::Rect, usize),
) -> Option<usize> {
    let mut activated = None;
    let available_width = ui.available_width().max(1.0);
    let desired_width = thumbnail_width.max(MIN_CARD_WIDTH);
    let columns = (((available_width + GAP) / (desired_width + GAP)).floor() as usize).max(1);
    let card_width = ((available_width - GAP * (columns - 1) as f32) / columns as f32)
        .floor()
        .max(1.0);
    let thumb_height = card_width * 9.0 / 16.0;
    let card_height = thumb_height + FOOTER_HEIGHT;
    let rows = slides.len().div_ceil(columns);
    let total_height = rows as f32 * card_height + (rows - 1) as f32 * GAP;

    let (grid_rect, _) =
        ui.allocate_exact_size(egui::vec2(available_width, total_height), Sense::hover());

    for (index, label) in slides.iter().enumerate() {
        let column = index % columns;
        let row = index / columns;
        let min = grid_rect.min
            + egui::vec2(
                column as f32 * (card_width + GAP),
                row as f32 * (card_height + GAP),
            );
        let card_rect = Rect::from_min_size(min, egui::vec2(card_width, card_height));
        let state = CardState {
            index,
            is_current: index == current_index,
            is_live: live_index == Some(index),
            is_next: next_index == Some(index),
        };

        let response = ui.interact(
            card_rect,
            ui.make_persistent_id(("slide_card", index)),
            Sense::click(),
        );
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::Role::Button,
                true,
                state.is_current,
                accessible_label(label, &state),
            )
        });
        if (reveal_current && state.is_current) || response.gained_focus() {
            response.scroll_to_me(None);
        }

        if ui.is_rect_visible(card_rect) {
            let thumb_rect =
                Rect::from_min_size(card_rect.min, egui::vec2(card_width, thumb_height));
            paint_card(
                ui,
                card_rect,
                thumb_rect,
                label,
                &state,
                &response,
                paint_thumbnail,
            );
        }

        let response = response.on_hover_ui(|ui| tooltip(ui, label, &state));
        if response.clicked() {
            activated = Some(index);
        }
    }
    activated
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Badge {
    Current,
    Live,
    Next,
}

struct CardState {
    index: usize,
    is_current: bool,
    is_live: bool,
    is_next: bool,
}

impl CardState {
    /// One-based slide number as shown to the operator.
    fn number(&self) -> usize {
        self.index + 1
    }

    fn badge(&self) -> Option<Badge> {
        if self.is_live {
            Some(Badge::Live)
        } else if self.is_current {
            Some(Badge::Current)
        } else if self.is_next {
            Some(Badge::Next)
        } else {
            None
        }
    }

    /// The dashed outline is only for a card that is neither live nor current.
    fn next_outline(&self) -> bool {
        self.badge() == Some(Badge::Next)
    }

    fn outline(&self, hovered: bool) -> Stroke {
        if self.is_live {
            Stroke::new(LIVE_OUTLINE_WIDTH, LIVE_RED)
        } else if self.is_current {
            Stroke::new(OUTLINE_WIDTH, theme::ACCENT)
        } else if hovered {
            Stroke::new(1.0, theme::TEXT_SECONDARY)
        } else {
            Stroke::new(1.0, theme::PRIMARY_LIGHTER)
        }
    }

    fn selection_hairline(&self) -> Option<Stroke> {
        (self.is_current && self.is_live).then_some(Stroke::new(1.0, theme::ACCENT))
    }
}

fn paint_card(
    ui: &mut egui::Ui,
    card_rect: Rect,
    thumb_rect: Rect,
    label: &SlideLabel,
    state: &CardState,
    response: &egui::Response,
    paint_thumbnail: &mut impl FnMut(&mut egui::Ui, egui::Rect, usize),
) {
    let hovered = response.hovered();
    let pressed = response.is_pointer_button_down_on();
    let footer_rect = Rect::from_min_max(
        egui::pos2(card_rect.left(), thumb_rect.bottom()),
        card_rect.max,
    );

    // Thumbnail backdrop, then the caller's real slide rendering, clipped to the thumbnail.
    ui.painter().rect_filled(
        thumb_rect,
        CornerRadius {
            nw: CORNER,
            ne: CORNER,
            sw: 0,
            se: 0,
        },
        theme::PRIMARY_DARKEST,
    );
    {
        let mut thumb_ui = ui.new_child(
            UiBuilder::new()
                .id_salt(("slide_thumb", state.index))
                .max_rect(thumb_rect),
        );
        thumb_ui.set_clip_rect(thumb_rect.intersect(ui.clip_rect()));
        paint_thumbnail(&mut thumb_ui, thumb_rect, state.index);
    }

    let painter = ui.painter_at(card_rect);

    // Footer surface.
    let footer_fill = if state.is_current {
        theme::PRIMARY_LIGHTER
    } else if pressed {
        theme::PRIMARY_DARKEST
    } else if hovered {
        theme::HEADER_BG.lerp_to_gamma(theme::PRIMARY_LIGHTER, 0.6)
    } else {
        theme::HEADER_BG
    };
    painter.rect_filled(
        footer_rect,
        CornerRadius {
            nw: 0,
            ne: 0,
            sw: CORNER,
            se: CORNER,
        },
        footer_fill,
    );
    // ProPresenter-style label bar: the whole footer takes the group's color.
    let has_group = group_name(label).is_some();
    if has_group {
        let fill = if hovered && !state.is_current {
            label.group_color.lerp_to_gamma(Color32::WHITE, 0.12)
        } else {
            label.group_color
        };
        painter.rect_filled(
            footer_rect,
            CornerRadius {
                nw: 0,
                ne: 0,
                sw: CORNER,
                se: CORNER,
            },
            fill,
        );
    }

    // Footer text: slide number, then group name and title on one truncated line.
    let text_top = footer_rect.top();
    let text_center_y = (text_top + footer_rect.bottom()) / 2.0;
    let number_color = if has_group {
        Color32::WHITE
    } else if state.is_current {
        theme::TEXT_PRIMARY
    } else {
        theme::TEXT_SECONDARY
    };
    let number = painter.layout_no_wrap(
        state.number().to_string(),
        FontId::proportional(12.0),
        number_color,
    );
    let number_pos = egui::pos2(
        footer_rect.left() + FOOTER_PAD_X,
        text_center_y - number.size().y / 2.0,
    );
    let number_right = number_pos.x + number.size().x;
    let text_left = number_right + 6.0;
    // Status belongs in the footer so it never obscures slide content.
    let footer_painter = ui.painter_at(footer_rect);
    let badge = state.badge();
    let text_right = match badge {
        Some(Badge::Live) => live_badge(&footer_painter, footer_rect).left() - 4.0,
        Some(Badge::Current) => footer_rect.right() - FOOTER_PAD_X - CURRENT_BADGE_WIDTH,
        Some(Badge::Next) => footer_rect.right() - FOOTER_PAD_X - NEXT_BADGE_WIDTH,
        None => footer_rect.right() - FOOTER_PAD_X,
    };
    if badge != Some(Badge::Live) || number_right <= text_right {
        painter.galley(number_pos, number, number_color);
    }
    let text_width = text_right - text_left;
    if text_width > 4.0 {
        let job = footer_job(label, text_width);
        let galley = painter.layout_job(job);
        let pos = egui::pos2(text_left, text_center_y - galley.size().y / 2.0);
        painter.galley(pos, galley, theme::TEXT_PRIMARY);
    }
    if badge == Some(Badge::Current) {
        let origin = egui::pos2(
            footer_rect.right() - CURRENT_BADGE_WIDTH + 1.0,
            text_top + 2.0,
        );
        current_badge(&footer_painter, origin);
    }
    if badge == Some(Badge::Next) {
        let origin = egui::pos2(footer_rect.right() - NEXT_BADGE_WIDTH + 1.0, text_top + 2.0);
        next_badge(&footer_painter, origin);
    }

    if state.is_live {
        // Use the panel clip so the glow can extend into the gaps around the card.
        for (expansion, alpha) in [(3, 18), (2, 32), (1, 53), (0, 82)] {
            let color =
                Color32::from_rgba_unmultiplied(LIVE_RED.r(), LIVE_RED.g(), LIVE_RED.b(), alpha);
            ui.painter().rect_stroke(
                card_rect.expand(f32::from(expansion)),
                CORNER + expansion,
                Stroke::new(1.0, color),
                StrokeKind::Outside,
            );
        }
    }
    let outline = state.outline(hovered);
    painter.rect_stroke(card_rect, CORNER, outline, StrokeKind::Inside);
    if state.next_outline() {
        let r = card_rect.shrink(1.0);
        let corners = [
            r.left_top(),
            r.right_top(),
            r.right_bottom(),
            r.left_bottom(),
            r.left_top(),
        ];
        painter.extend(egui::Shape::dashed_line(
            &corners,
            Stroke::new(OUTLINE_WIDTH, theme::ACCENT),
            6.0,
            4.0,
        ));
    }
    let selection_hairline = state.selection_hairline();
    if let Some(stroke) = selection_hairline {
        painter.rect_stroke(
            card_rect.shrink(SELECTION_HAIRLINE_INSET),
            CORNER,
            stroke,
            StrokeKind::Inside,
        );
    }

    // Keep the focus ring clear of either state outline.
    if response.has_focus() {
        let inset = if selection_hairline.is_some() {
            SELECTION_HAIRLINE_INSET + 2.0
        } else {
            outline.width.max(OUTLINE_WIDTH) + 1.0
        };
        painter.rect_stroke(
            card_rect.shrink(inset),
            CORNER,
            Stroke::new(1.0, theme::TEXT_PRIMARY),
            StrokeKind::Inside,
        );
    }
}

/// One-line footer text: group name (primary) followed by the title (dimmed), elided with
/// an ellipsis when it does not fit.
fn footer_job(label: &SlideLabel, max_width: f32) -> LayoutJob {
    let font = FontId::proportional(12.0);
    let mut job = LayoutJob::default();
    let title = single_line(&label.title);
    let group = group_name(label);

    if let Some(group) = group {
        job.append(
            &single_line(group),
            0.0,
            TextFormat::simple(font.clone(), theme::TEXT_PRIMARY),
        );
        if !title.is_empty() {
            job.append(
                &title,
                8.0,
                TextFormat::simple(font, Color32::from_white_alpha(170)),
            );
        }
    } else if title.is_empty() {
        job.append(
            "(empty)",
            0.0,
            TextFormat::simple(font, theme::TEXT_SECONDARY),
        );
    } else {
        job.append(&title, 0.0, TextFormat::simple(font, theme::TEXT_PRIMARY));
    }
    job.wrap = TextWrapping::truncate_at_width(max_width);
    job
}

/// Trimmed text with line breaks collapsed, so multi-line slide text stays on one row.
fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn group_name(label: &SlideLabel) -> Option<&str> {
    label
        .group
        .as_deref()
        .map(str::trim)
        .filter(|g| !g.is_empty())
}

fn live_badge(painter: &egui::Painter, footer: Rect) -> Rect {
    let white = Color32::WHITE;
    let font = FontId::new(12.0, egui::FontFamily::Name("bold".into()));
    let galley = painter.layout_no_wrap("LIVE".to_owned(), font, white);
    let width = galley.size().x + 16.0;
    let height = 16.0;
    let rect = Rect::from_center_size(
        egui::pos2(footer.right() - 8.0 - width / 2.0, footer.center().y - 3.5),
        egui::vec2(width, height),
    );
    painter.rect_filled(rect, height / 2.0, LIVE_RED);
    painter.galley(rect.center() - galley.size() / 2.0, galley, white);
    rect
}

fn current_badge(painter: &egui::Painter, origin: egui::Pos2) {
    let ink = Color32::WHITE;
    let galley = painter.layout_no_wrap("CURRENT".to_owned(), FontId::proportional(9.5), ink);
    let padding = egui::vec2(5.0, 2.0);
    let rect = Rect::from_min_size(origin, galley.size() + padding * 2.0);
    painter.rect_filled(rect, 2.0, theme::ACCENT);
    painter.galley(rect.min + padding, galley, ink);
}

/// Outlined (not filled) so it never reads as stronger than CURRENT or LIVE.
fn next_badge(painter: &egui::Painter, origin: egui::Pos2) {
    let galley =
        painter.layout_no_wrap("NEXT".to_owned(), FontId::proportional(9.5), theme::ACCENT);
    let padding = egui::vec2(5.0, 2.0);
    let rect = Rect::from_min_size(origin, galley.size() + padding * 2.0);
    painter.rect_stroke(
        rect,
        2.0,
        Stroke::new(1.0, theme::ACCENT),
        StrokeKind::Inside,
    );
    painter.galley(rect.min + padding, galley, theme::ACCENT);
}

fn status_text(state: &CardState) -> Option<&'static str> {
    match (state.is_current, state.is_live) {
        (true, true) => Some("Current slide, live on output"),
        (false, true) => Some("Live on output"),
        (true, false) => Some("Current slide"),
        (false, false) if state.is_next => Some("Next slide"),
        (false, false) => None,
    }
}

fn accessible_label(label: &SlideLabel, state: &CardState) -> String {
    let mut text = format!("Slide {}", state.number());
    if let Some(group) = group_name(label) {
        text.push_str(", ");
        text.push_str(&single_line(group));
    }
    let title = single_line(&label.title);
    if !title.is_empty() {
        text.push_str(": ");
        text.push_str(&title);
    }
    if let Some(status) = status_text(state) {
        text.push_str(" (");
        text.push_str(status);
        text.push(')');
    }
    text
}

fn tooltip(ui: &mut egui::Ui, label: &SlideLabel, state: &CardState) {
    ui.set_max_width(320.0);
    let heading = match group_name(label) {
        Some(group) => format!("Slide {} · {group}", state.number()),
        None => format!("Slide {}", state.number()),
    };
    ui.label(egui::RichText::new(heading).strong());
    let title = label.title.trim();
    if !title.is_empty() {
        ui.label(egui::RichText::new(title).color(theme::TEXT_SECONDARY));
    }
    if let Some(status) = status_text(state) {
        let color = if state.is_live {
            LIVE_RED
        } else {
            theme::ACCENT
        };
        ui.label(egui::RichText::new(status).color(color));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_badge_and_red_outline_take_precedence() {
        for is_current in [false, true] {
            let state = CardState {
                index: 0,
                is_current,
                is_live: true,
                is_next: true,
            };

            assert_eq!(state.badge(), Some(Badge::Live));
            assert_eq!(state.outline(false), Stroke::new(3.5, LIVE_RED));
            assert_eq!(state.outline(true), state.outline(false));
            assert_eq!(
                state.selection_hairline(),
                is_current.then_some(Stroke::new(1.0, theme::ACCENT))
            );
        }
    }

    #[test]
    fn non_live_cards_retain_current_and_hover_styles() {
        let mut state = CardState {
            index: 0,
            is_current: true,
            is_live: false,
            is_next: false,
        };
        assert_eq!(state.badge(), Some(Badge::Current));
        assert_eq!(state.outline(false), Stroke::new(2.0, theme::ACCENT));
        assert_eq!(state.selection_hairline(), None);

        state.is_current = false;
        assert_eq!(state.badge(), None);
        assert_eq!(
            state.outline(false),
            Stroke::new(1.0, theme::PRIMARY_LIGHTER)
        );
        assert_eq!(state.outline(true), Stroke::new(1.0, theme::TEXT_SECONDARY));
        assert_eq!(state.selection_hairline(), None);
    }

    #[test]
    fn next_marker_is_the_following_card_or_the_next_item() {
        assert_eq!(next_slide(0, 3), NextSlide::At(1));
        assert_eq!(next_slide(1, 3), NextSlide::At(2));
        assert_eq!(next_slide(2, 3), NextSlide::FollowingItem);
        assert_eq!(next_slide(0, 1), NextSlide::FollowingItem);
        assert_eq!(next_slide(usize::MAX, 3), NextSlide::None);
        assert_eq!(next_slide(0, 0), NextSlide::None);
    }

    #[test]
    fn next_badge_only_on_a_card_that_is_not_current_or_live() {
        let mut state = CardState {
            index: 1,
            is_current: false,
            is_live: false,
            is_next: true,
        };
        assert_eq!(state.badge(), Some(Badge::Next));
        assert!(state.next_outline());
        assert_eq!(status_text(&state), Some("Next slide"));
        state.is_live = true;
        assert_eq!(state.badge(), Some(Badge::Live));
        assert!(!state.next_outline());
        state.is_live = false;
        state.is_current = true;
        assert_eq!(state.badge(), Some(Badge::Current));
        assert!(!state.next_outline());
    }
}

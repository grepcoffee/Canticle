//! Pure cropping math, matching `EditboxCropping.svelte`'s percentage-based model:
//! `Cropping.{top,right,bottom,left}` are percentages of the item's own box, trimmed in
//! from each edge - independent of screen/window scale, so this is plain geometry with
//! no GUI framework involved, fully testable on its own.

use proworship_model::Cropping;

/// Visible (uncropped) rectangle in box-local units, given the box's own width/height
/// and a crop percentage on each edge.
pub fn visible_rect(box_width: f64, box_height: f64, crop: &Cropping) -> (f64, f64, f64, f64) {
    let left = box_width * (crop.left / 100.0);
    let top = box_height * (crop.top / 100.0);
    let right = box_width * (crop.right / 100.0);
    let bottom = box_height * (crop.bottom / 100.0);
    (
        left,
        top,
        (box_width - left - right).max(0.0),
        (box_height - top - bottom).max(0.0),
    )
}

/// Clamp applied after any edge-drag adjustment: each percentage individually capped to
/// [0, 45], and opposite edges additionally capped so they can never together reach or
/// exceed 100% (which would invert/zero the visible area).
pub fn clamp(crop: &mut Cropping) {
    crop.left = crop.left.clamp(0.0, 45.0);
    crop.right = crop.right.clamp(0.0, 45.0);
    crop.top = crop.top.clamp(0.0, 45.0);
    crop.bottom = crop.bottom.clamp(0.0, 45.0);

    if crop.left + crop.right >= 100.0 {
        let excess = crop.left + crop.right - 99.0;
        crop.right = (crop.right - excess / 2.0).max(0.0);
        crop.left = (crop.left - excess / 2.0).max(0.0);
    }
    if crop.top + crop.bottom >= 100.0 {
        let excess = crop.top + crop.bottom - 99.0;
        crop.bottom = (crop.bottom - excess / 2.0).max(0.0);
        crop.top = (crop.top - excess / 2.0).max(0.0);
    }
}

/// Converts a drag delta (box-local pixels) on one edge handle into an updated crop
/// percentage for that edge, then re-clamps the whole `Cropping`.
pub fn drag_edge(crop: &mut Cropping, edge: Edge, delta_px: f64, box_width: f64, box_height: f64) {
    let (dimension, field): (f64, &mut f64) = match edge {
        Edge::Left => (box_width, &mut crop.left),
        Edge::Right => (box_width, &mut crop.right),
        Edge::Top => (box_height, &mut crop.top),
        Edge::Bottom => (box_height, &mut crop.bottom),
    };
    if dimension > 0.0 {
        let delta_percent = (delta_px / dimension) * 100.0;
        let signed = match edge {
            Edge::Left | Edge::Top => delta_percent,
            Edge::Right | Edge::Bottom => -delta_percent,
        };
        *field += signed;
    }
    clamp(crop);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crop(top: f64, right: f64, bottom: f64, left: f64) -> Cropping {
        Cropping {
            top,
            right,
            bottom,
            left,
            crop_type: None,
        }
    }

    #[test]
    fn no_crop_covers_the_whole_box() {
        let (x, y, w, h) = visible_rect(1000.0, 500.0, &crop(0.0, 0.0, 0.0, 0.0));
        assert_eq!((x, y, w, h), (0.0, 0.0, 1000.0, 500.0));
    }

    #[test]
    fn symmetric_crop_shrinks_from_both_sides() {
        let (x, y, w, h) = visible_rect(1000.0, 500.0, &crop(10.0, 20.0, 10.0, 20.0));
        assert_eq!(x, 200.0); // 20% of 1000
        assert_eq!(y, 50.0); // 10% of 500
        assert_eq!(w, 600.0); // 1000 - 200 - 200
        assert_eq!(h, 400.0); // 500 - 50 - 50
    }

    #[test]
    fn dragging_right_edge_inward_increases_right_crop() {
        let mut c = crop(0.0, 0.0, 0.0, 0.0);
        drag_edge(&mut c, Edge::Right, -100.0, 1000.0, 500.0); // dragging left (inward) by 100px
        assert!((c.right - 10.0).abs() < 0.001); // 100/1000 = 10%
        assert_eq!(c.left, 0.0, "only the dragged edge should change");
    }

    #[test]
    fn dragging_left_edge_inward_increases_left_crop() {
        let mut c = crop(0.0, 0.0, 0.0, 0.0);
        drag_edge(&mut c, Edge::Left, 150.0, 1000.0, 500.0); // dragging right (inward) by 150px
        assert!((c.left - 15.0).abs() < 0.001);
    }

    #[test]
    fn clamp_prevents_opposite_edges_from_inverting_the_box() {
        let mut c = crop(0.0, 60.0, 0.0, 60.0);
        clamp(&mut c);
        assert!(
            c.left + c.right < 100.0,
            "opposite edges must never reach/exceed 100%"
        );
        assert!(
            c.left <= 45.0 && c.right <= 45.0,
            "each edge individually capped too"
        );
    }

    #[test]
    fn clamp_rejects_negative_crop() {
        let mut c = crop(-5.0, -5.0, -5.0, -5.0);
        clamp(&mut c);
        assert_eq!((c.top, c.right, c.bottom, c.left), (0.0, 0.0, 0.0, 0.0));
    }
}

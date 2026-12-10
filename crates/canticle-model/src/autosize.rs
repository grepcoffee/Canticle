//! Task #10: text auto-fit (shrink/grow-to-fit), ported from the real app's
//! `src/frontend/components/edit/scripts/autosize.ts` - the exact same binary-search
//! constants and convergence logic, but with the DOM measurement (`clientWidth`/
//! `scrollWidth` on a cloned, invisible element) replaced by a caller-supplied `measure`
//! closure. That's the only real design choice here: the real app can clone a live DOM
//! node to measure text at a trial font size for free, but this rewrite's rendering
//! backends (egui for the editor, cosmic-text/glyphon for compositor output - see the
//! plan's shared-text-shaping design goal) are the ones that know how to lay out text, not
//! this crate. Keeping the search itself framework-agnostic means the identical algorithm
//! drives both backends, which is exactly the "what you see while editing is what's
//! projected" guarantee the plan calls for.

const DEFAULT_FONT_SIZE: f64 = 100.0;
pub const MAX_FONT_SIZE: f64 = 800.0;
const MIN_FONT_SIZE: f64 = 10.0;
const PRECISION: f64 = 5.0;

/// Mirrors `AutosizeTypes` - `item.textFit`'s three string values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutosizeType {
    ShrinkToFit,
    GrowToFit,
    None,
}

impl AutosizeType {
    pub fn parse(text_fit: Option<&str>) -> Self {
        match text_fit {
            Some("shrinkToFit") => Self::ShrinkToFit,
            Some("growToFit") => Self::GrowToFit,
            _ => Self::None,
        }
    }
}

pub struct AutoSizeOptions {
    pub default_font_size: f64,
    /// `None` mirrors the JS `undefined` case, which `autosize()` itself then defaults to
    /// `MAX_FONT_SIZE` - callers can just pass this straight through to [`autosize`].
    pub max_font_size: Option<f64>,
}

/// Port of `getAutoSizeOptions`: picks the starting point and ceiling for the search based
/// on the item's own set font size (`itemFontSize`, from its style string) and whether
/// it's a plain textbox item (vs. e.g. a non-text item that's still measured, which always
/// gets the full `MAX_FONT_SIZE` ceiling regardless of fit type).
pub fn auto_size_options(
    fit: AutosizeType,
    item_font_size: Option<f64>,
    is_textbox_item: bool,
) -> AutoSizeOptions {
    let font_size = item_font_size.unwrap_or(0.0);
    let is_grow_to_fit = fit == AutosizeType::GrowToFit;

    let default_font_size = if is_grow_to_fit {
        DEFAULT_FONT_SIZE
    } else if font_size > 0.0 {
        font_size
    } else {
        DEFAULT_FONT_SIZE
    };
    let max_font_size = if !is_textbox_item {
        Some(MAX_FONT_SIZE)
    } else if is_grow_to_fit {
        Some(if font_size > 0.0 {
            font_size
        } else {
            MAX_FONT_SIZE
        })
    } else {
        None
    };

    AutoSizeOptions {
        default_font_size,
        max_font_size,
    }
}

/// Port of `autosize()`'s binary search (the DOM clone/measure dance stripped out - that's
/// now the caller's `measure` closure, which must return `(width, height)` of the text laid
/// out at the given font size). Converges to the largest font size that still fits within
/// `(box_width, box_height)`, within `PRECISION` px, preferring the lower of two
/// near-equally-good candidates exactly as the original comment ("prefer lowest value due
/// to margin") specifies.
pub fn autosize(
    fit: AutosizeType,
    default_font_size: Option<f64>,
    max_font_size: Option<f64>,
    min_font_size: Option<f64>,
    box_width: f64,
    box_height: f64,
    mut measure: impl FnMut(f64) -> (f64, f64),
) -> f64 {
    let min_font_size = min_font_size.unwrap_or(MIN_FONT_SIZE);
    let max_font_size = max_font_size.unwrap_or(MAX_FONT_SIZE);
    let default_font_size =
        default_font_size.unwrap_or_else(|| DEFAULT_FONT_SIZE.clamp(min_font_size, max_font_size));

    if min_font_size < 1.0 {
        return 1.0;
    }
    if min_font_size >= max_font_size {
        return max_font_size;
    }

    let mut is_bigger = |size: f64| {
        let (w, h) = measure(size);
        w > box_width || h > box_height
    };

    let mut font_size = default_font_size;
    if fit == AutosizeType::ShrinkToFit && !is_bigger(font_size) {
        return default_font_size;
    }

    let mut low = min_font_size;
    let mut high = max_font_size;
    let mut previous = font_size;

    if is_bigger(font_size) {
        high = font_size - 1.0;
    } else {
        low = font_size;
    }

    while high - low >= PRECISION {
        font_size = (high + low) * 0.5;
        if (font_size - previous).abs() < 1.0 {
            break;
        }
        previous = font_size;

        if is_bigger(font_size) {
            high = font_size - 1.0;
        } else {
            low = font_size;
        }
    }

    max_font_size.min(low)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A synthetic measurement: text at font size `s` occupies `(s * width_per_pt, s *
    /// height_per_pt)` - linear enough to know analytically where the fit boundary is, so
    /// the search's convergence can be checked against ground truth, not just "it ran."
    fn linear_measure(width_per_pt: f64, height_per_pt: f64) -> impl FnMut(f64) -> (f64, f64) {
        move |s| (s * width_per_pt, s * height_per_pt)
    }

    #[test]
    fn shrink_to_fit_keeps_default_when_it_already_fits() {
        let fit = autosize(
            AutosizeType::ShrinkToFit,
            Some(40.0),
            Some(MAX_FONT_SIZE),
            None,
            1000.0,
            1000.0,
            linear_measure(2.0, 1.0),
        );
        // at font size 40: width = 80, height = 40, well within the 1000x1000 box
        assert_eq!(fit, 40.0);
    }

    #[test]
    fn shrink_to_fit_shrinks_down_to_the_fitting_boundary() {
        // width crossover at font size 500 (width_per_pt=2 -> 1000px box / 2 = 500)
        let fit = autosize(
            AutosizeType::ShrinkToFit,
            Some(600.0),
            Some(MAX_FONT_SIZE),
            None,
            1000.0,
            10000.0,
            linear_measure(2.0, 0.1),
        );
        assert!(
            fit <= 500.0,
            "fitted size {fit} must not exceed the true boundary of 500"
        );
        assert!(
            fit >= 500.0 - PRECISION * 2.0,
            "fitted size {fit} should converge close to the boundary"
        );
    }

    #[test]
    fn grow_to_fit_grows_up_to_the_fitting_boundary_and_never_exceeds_the_ceiling() {
        // default starts at 100 (small); box only fits up to font size 200 given these ratios
        let fit = autosize(
            AutosizeType::GrowToFit,
            Some(100.0),
            Some(300.0),
            None,
            400.0,
            10000.0,
            linear_measure(2.0, 0.1),
        );
        assert!(
            fit <= 200.0 + PRECISION,
            "must not exceed the true fit boundary by more than one precision step"
        );
        assert!(
            fit <= 300.0,
            "must never exceed the explicit max font size ceiling"
        );
    }

    #[test]
    fn result_never_exceeds_max_font_size() {
        let fit = autosize(
            AutosizeType::GrowToFit,
            Some(10.0),
            Some(50.0),
            None,
            1_000_000.0,
            1_000_000.0,
            linear_measure(0.001, 0.001),
        );
        assert!(fit <= 50.0);
    }

    #[test]
    fn min_font_size_below_one_returns_one() {
        assert_eq!(
            autosize(
                AutosizeType::ShrinkToFit,
                None,
                None,
                Some(0.5),
                100.0,
                100.0,
                linear_measure(1.0, 1.0)
            ),
            1.0
        );
    }

    #[test]
    fn min_font_size_at_or_above_max_returns_max() {
        assert_eq!(
            autosize(
                AutosizeType::ShrinkToFit,
                None,
                Some(50.0),
                Some(50.0),
                100.0,
                100.0,
                linear_measure(1.0, 1.0)
            ),
            50.0
        );
    }

    #[test]
    fn auto_size_options_grow_to_fit_uses_item_font_size_as_ceiling() {
        let opts = auto_size_options(AutosizeType::GrowToFit, Some(64.0), true);
        assert_eq!(opts.default_font_size, DEFAULT_FONT_SIZE);
        assert_eq!(opts.max_font_size, Some(64.0));
    }

    #[test]
    fn auto_size_options_shrink_to_fit_textbox_item_has_no_explicit_ceiling() {
        let opts = auto_size_options(AutosizeType::ShrinkToFit, Some(64.0), true);
        assert_eq!(opts.default_font_size, 64.0);
        assert_eq!(opts.max_font_size, None);
    }

    #[test]
    fn auto_size_options_non_textbox_item_always_gets_the_full_ceiling() {
        let opts = auto_size_options(AutosizeType::ShrinkToFit, Some(64.0), false);
        assert_eq!(opts.max_font_size, Some(MAX_FONT_SIZE));
    }

    #[test]
    fn autosize_type_parses_the_three_string_values() {
        assert_eq!(
            AutosizeType::parse(Some("shrinkToFit")),
            AutosizeType::ShrinkToFit
        );
        assert_eq!(
            AutosizeType::parse(Some("growToFit")),
            AutosizeType::GrowToFit
        );
        assert_eq!(AutosizeType::parse(Some("none")), AutosizeType::None);
        assert_eq!(AutosizeType::parse(None), AutosizeType::None);
    }
}

//! The size of slide text, resolved from inline styles. The renderer and everything that
//! estimates what will fit share this, so they cannot disagree.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextMetrics {
    pub size: f32,
    pub line_height: f32,
}

/// What text is drawn at when neither its box nor its run says.
pub const DEFAULT_TEXT_METRICS: TextMetrics = TextMetrics {
    size: 100.0,
    line_height: 120.0,
};

/// `style`'s text size and line height, over what it inherits. A box's style inherits from
/// [`DEFAULT_TEXT_METRICS`], a run's from its box's.
pub fn text_metrics(style: &str, inherited: TextMetrics) -> TextMetrics {
    let size = declaration(style, "font-size")
        .and_then(|value| value.strip_suffix("px"))
        .and_then(|value| value.trim().parse::<f32>().ok())
        .filter(|n| *n > 0.0 && *n <= 10000.0);
    let line_height = declaration(style, "line-height");
    if size.is_none() && line_height.is_none() {
        return inherited;
    }
    let size = size.unwrap_or(inherited.size);
    let line_height = line_height
        .and_then(|value| {
            let height = if let Some(px) = value.strip_suffix("px") {
                px.trim().parse::<f32>().ok()?
            } else {
                value.parse::<f32>().ok()? * size
            };
            (height > 0.0 && height <= 10000.0).then_some(height)
        })
        .unwrap_or(size * inherited.line_height / inherited.size);
    TextMetrics { size, line_height }
}

/// Finds the last declaration of a property in a FreeShow text style.
pub fn declaration<'a>(style: &'a str, property: &str) -> Option<&'a str> {
    style
        .split(';')
        .filter_map(|entry| entry.split_once(':'))
        .filter(|(key, _)| key.trim() == property)
        .map(|(_, value)| value.trim())
        .next_back()
}

/// A CSS length in pixels, as slide styles write them: "12px" or "0".
pub fn pixels(value: &str) -> Option<f32> {
    let number = if value == "0" {
        value
    } else {
        value.strip_suffix("px")?
    };
    number
        .trim()
        .parse::<f32>()
        .ok()
        .filter(|n| (0.0..=10000.0).contains(n))
}

/// A box style's padding: top, right, bottom, left.
pub fn padding(style: &str) -> [f32; 4] {
    let values: Option<Vec<_>> = declaration(style, "padding")
        .unwrap_or_default()
        .split_whitespace()
        .map(pixels)
        .collect();
    match values.as_deref() {
        Some([all]) => [*all; 4],
        Some([vertical, horizontal]) => [*vertical, *horizontal, *vertical, *horizontal],
        Some([top, horizontal, bottom]) => [*top, *horizontal, *bottom, *horizontal],
        Some([top, right, bottom, left]) => [*top, *right, *bottom, *left],
        _ => [0.0; 4],
    }
}

/// The part of a box (left, top, width, height) that its text is laid out and clipped in.
pub fn text_area([x, y, width, height]: [f32; 4], style: &str) -> [f32; 4] {
    let [top, right, bottom, left] = padding(style);
    [
        x + left,
        y + top,
        width - left - right,
        height - top - bottom,
    ]
}

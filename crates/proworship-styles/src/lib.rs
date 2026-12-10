//! Structured box-position schema bridging FreeShow's raw inline-CSS-string convention
//! (`Item.style`, e.g. `"left:26.67px;top:13.92px;width:1873.87px;height:500.09px;"`).
//!
//! Surveyed real style strings across ~300 shows in a live FreeShow data directory (plus
//! two hand-created shows made through the app's own UI this session) to confirm the
//! actual convention before writing this: always `left/top/width/height` in `px`, no
//! other declarations observed in that sample - but any other declaration that does show
//! up (rotation/transform from manual editing, etc.) is preserved verbatim in `extra`
//! rather than assumed away, so this never silently drops data on a save.

pub mod crop;
pub use crop::{
    clamp as clamp_crop, drag_edge as drag_crop_edge, visible_rect as crop_visible_rect,
    Edge as CropEdge,
};

/// A parsed `top/left/width/height` box position, plus whatever other CSS declarations
/// were present in the original string (preserved verbatim, in original order).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BoxStyle {
    pub top: f64,
    pub left: f64,
    pub width: f64,
    pub height: f64,
    pub extra: Vec<String>,
}

impl BoxStyle {
    pub fn parse(style: &str) -> Self {
        let mut result = Self::default();
        for decl in style.split(';') {
            let decl = decl.trim();
            if decl.is_empty() {
                continue;
            }
            let Some((key, value)) = decl.split_once(':') else {
                result.extra.push(decl.to_string());
                continue;
            };
            let key = key.trim();
            let value = value.trim();
            match (key, parse_px(value)) {
                ("top", Some(v)) => result.top = v,
                ("left", Some(v)) => result.left = v,
                ("width", Some(v)) => result.width = v,
                ("height", Some(v)) => result.height = v,
                _ => result.extra.push(decl.to_string()),
            }
        }
        result
    }

    /// Writes back in the same `key:value;` convention FreeShow itself generates, so a
    /// show not touched by the box-position editor round-trips byte-for-byte, and one
    /// that is only changes the four fields this type understands.
    pub fn to_style_string(&self) -> String {
        let mut out = format!(
            "left:{}px;top:{}px;width:{}px;height:{}px;",
            format_num(self.left),
            format_num(self.top),
            format_num(self.width),
            format_num(self.height)
        );
        for decl in &self.extra {
            out.push_str(decl);
            out.push(';');
        }
        out
    }
}

fn parse_px(value: &str) -> Option<f64> {
    value.strip_suffix("px")?.trim().parse().ok()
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

/// Returns the first family in a CSS font stack, without surrounding quotes.
pub fn first_font_family(families: &str) -> &str {
    families
        .split(',')
        .next()
        .unwrap_or("")
        .trim()
        .trim_matches(['\'', '"'])
}

/// Extracts a `color:#RRGGBB`/`color:#RGB` hex declaration from an inline style string -
/// typically a `TextRun.style`, confirmed against the real `overlays.json` on this
/// machine (e.g. `"font-size:50px;font-weight:bold;color:#F0008C;"` from the real
/// "Watermark" overlay's "FreeShow" run). Named CSS colors (`color:red`) are **not**
/// parsed - a documented simplification, since none appeared in any real `TextRun.style`
/// sampled here (only overlay-level UI-accent `color` fields use names like `"red"`,
/// never a run's own text color) - callers should fall back to a sensible default when
/// this returns `None`.
pub fn parse_hex_color(style: &str) -> Option<[u8; 3]> {
    for decl in style.split(';') {
        let decl = decl.trim();
        let Some((key, value)) = decl.split_once(':') else {
            continue;
        };
        if key.trim() != "color" {
            continue;
        }
        let hex = value.trim().strip_prefix('#')?;
        if !hex.is_ascii() {
            return None;
        }
        return match hex.len() {
            6 => Some([
                u8::from_str_radix(&hex[0..2], 16).ok()?,
                u8::from_str_radix(&hex[2..4], 16).ok()?,
                u8::from_str_radix(&hex[4..6], 16).ok()?,
            ]),
            3 => {
                let expand = |c: char| u8::from_str_radix(&c.to_string().repeat(2), 16).ok();
                let mut chars = hex.chars();
                Some([
                    expand(chars.next()?)?,
                    expand(chars.next()?)?,
                    expand(chars.next()?)?,
                ])
            }
            _ => None,
        };
    }
    None
}

/// Extracts a `font-size:Npx` declaration from an inline style string, same real-data
/// source as [`parse_hex_color`] above (e.g. `"font-size: 70px;"` from the real "Name"
/// overlay - note the space after the colon, which this handles the same way
/// [`BoxStyle::parse`] already does).
pub fn parse_font_size_px(style: &str) -> Option<f64> {
    for decl in style.split(';') {
        let decl = decl.trim();
        let Some((key, value)) = decl.split_once(':') else {
            continue;
        };
        if key.trim() == "font-size" {
            return parse_px(value.trim());
        }
    }
    None
}

/// A small, bounded table of common CSS named colors - unlike [`parse_hex_color`] (text
/// run colors, where no real sample ever used a name), this machine's real
/// `overlays.json` *does* use named colors on non-text box items (`border:4px solid
/// white;` on the real "Recording" overlay's frame, `background-color:red;` on its
/// recording-indicator dot) - not every one of CSS's ~148 keywords, just this common
/// subset plus the few observed in real data here.
fn named_color(name: &str) -> Option<[u8; 3]> {
    Some(match name {
        "black" => [0, 0, 0],
        "white" => [255, 255, 255],
        "red" => [255, 0, 0],
        "green" => [0, 128, 0],
        "blue" => [0, 0, 255],
        "yellow" => [255, 255, 0],
        "cyan" | "aqua" => [0, 255, 255],
        "magenta" | "fuchsia" => [255, 0, 255],
        "silver" => [192, 192, 192],
        "gray" | "grey" => [128, 128, 128],
        "maroon" => [128, 0, 0],
        "olive" => [128, 128, 0],
        "lime" => [0, 255, 0],
        "teal" => [0, 128, 128],
        "navy" => [0, 0, 128],
        "purple" => [128, 0, 128],
        "orange" => [255, 165, 0],
        "pink" => [255, 192, 203],
        "dodgerblue" => [30, 144, 255],
        _ => return None,
    })
}

/// Parses a single CSS color token - `#RRGGBB`/`#RGB` hex or one of [`named_color`]'s
/// keywords. Unlike [`parse_hex_color`] (which deliberately stays hex-only for the real
/// reason documented there), this is for declarations real non-text overlay items
/// actually use named colors on (`background-color`, `border`).
fn parse_color_token(token: &str) -> Option<[u8; 3]> {
    let token = token.trim();
    if let Some(hex) = token.strip_prefix('#') {
        if !hex.is_ascii() {
            return None;
        }
        return match hex.len() {
            6 => Some([
                u8::from_str_radix(&hex[0..2], 16).ok()?,
                u8::from_str_radix(&hex[2..4], 16).ok()?,
                u8::from_str_radix(&hex[4..6], 16).ok()?,
            ]),
            3 => {
                let expand = |c: char| u8::from_str_radix(&c.to_string().repeat(2), 16).ok();
                let mut chars = hex.chars();
                Some([
                    expand(chars.next()?)?,
                    expand(chars.next()?)?,
                    expand(chars.next()?)?,
                ])
            }
            _ => None,
        };
    }
    named_color(&token.to_lowercase())
}

/// Extracts a `background-color:<color>` declaration (hex or named) - deliberately the
/// exact property name, not the shorthand `background:` property, which on this
/// machine's real `overlays.json` is only ever used for `radial-gradient(...)` corner
/// masks (the real "rounded" overlay) - a filled-path/gradient primitive out of scope
/// here, the same category of exclusion as the particle-effects engine's Galaxy/Wave.
/// Using this exact key name means those gradient items are naturally skipped without
/// extra gradient-detection logic.
pub fn parse_background_color(style: &str) -> Option<[u8; 3]> {
    for decl in style.split(';') {
        let decl = decl.trim();
        let Some((key, value)) = decl.split_once(':') else {
            continue;
        };
        if key.trim() == "background-color" {
            return parse_color_token(value);
        }
    }
    None
}

/// Extracts a `border:<width>px <style-keyword> <color>;` shorthand declaration (e.g. the
/// real "Recording" overlay's `"border:4px solid white;"`) - `<style-keyword>` (`solid`,
/// `dashed`, etc.) is read but not used, since the renderer only draws a solid stroke;
/// a documented simplification, not an oversight.
pub fn parse_border(style: &str) -> Option<(f64, [u8; 3])> {
    for decl in style.split(';') {
        let decl = decl.trim();
        let Some((key, value)) = decl.split_once(':') else {
            continue;
        };
        if key.trim() != "border" {
            continue;
        }
        let tokens: Vec<&str> = value.split_whitespace().collect();
        let width = tokens.first().and_then(|t| parse_px(t))?;
        let color = tokens.last().and_then(|t| parse_color_token(t))?;
        return Some((width, color));
    }
    None
}

/// Detects the real "Recording" overlay's `border-radius:50%;` (a perfect circle, since
/// that item's real `width`/`height` are equal) - any other `border-radius` value (a
/// generic rounded-rectangle corner) is deliberately not distinguished from a plain
/// rectangle, since the real data sampled here only ever uses the circle case.
pub fn is_circle(style: &str) -> bool {
    style.split(';').any(|decl| {
        let decl = decl.trim();
        let Some((key, value)) = decl.split_once(':') else {
            return false;
        };
        key.trim() == "border-radius" && value.trim() == "50%"
    })
}

/// Avoids turning whole-pixel values like `120` into `120.0` on round trip, matching
/// FreeShow's own generated strings (and the same int-vs-float pitfall task #03 already
/// caught once in proworship-model).
fn format_num(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{v:.0}")
    } else {
        // trim trailing zeros from a fixed-precision format rather than relying on
        // f64's default Display, which can print long binary-float artifacts
        let s = format!("{v:.4}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_freeshow_style_string() {
        let parsed = BoxStyle::parse("left:26.67px;top:13.92px;width:1873.87px;height:500.09px;");
        assert_eq!(parsed.left, 26.67);
        assert_eq!(parsed.top, 13.92);
        assert_eq!(parsed.width, 1873.87);
        assert_eq!(parsed.height, 500.09);
        assert!(parsed.extra.is_empty());
    }

    #[test]
    fn round_trips_whole_pixel_values_without_adding_decimals() {
        let original = "top:120px;left:50px;height:840px;width:1820px;";
        let parsed = BoxStyle::parse(original);
        // order is normalized (left/top/width/height) but every value must still parse
        // back to the same numbers - this is the exact style string from the real
        // "Holy, Holy, Holy"/"It Is Well" fixtures used in proworship-model's tests
        let reparsed = BoxStyle::parse(&parsed.to_style_string());
        assert_eq!(parsed, reparsed);
        assert!(parsed.to_style_string().contains("top:120px"));
        assert!(!parsed.to_style_string().contains("120.0"));
    }

    #[test]
    fn preserves_unknown_declarations() {
        let parsed =
            BoxStyle::parse("left:0px;top:0px;width:100px;height:100px;transform:rotate(5deg);");
        assert_eq!(parsed.extra, vec!["transform:rotate(5deg)".to_string()]);
        assert!(parsed.to_style_string().contains("transform:rotate(5deg);"));
    }

    #[test]
    fn parses_hex_color_and_font_size_from_the_real_watermark_overlays_run_style() {
        // The exact real run style from this machine's `overlays.json` "Watermark" entry.
        let style = "font-size:50px;font-weight:bold;color:#F0008C;";
        assert_eq!(parse_hex_color(style), Some([0xF0, 0x00, 0x8C]));
        assert_eq!(parse_font_size_px(style), Some(50.0));
    }

    #[test]
    fn parses_font_size_with_a_space_after_the_colon_from_the_real_name_overlay() {
        // The real "Name" overlay's run style has a space after `:` (unlike Watermark's)
        // and no color at all - both must be handled.
        let style = "font-family: Arial;font-size: 70px;text-shadow: 0 0 #000000;";
        assert_eq!(parse_font_size_px(style), Some(70.0));
        assert_eq!(
            parse_hex_color(style),
            None,
            "no `color` declaration should parse as None, not pick up text-shadow's hex"
        );
    }

    #[test]
    fn three_digit_hex_colors_expand_correctly() {
        assert_eq!(parse_hex_color("color:#0f8;"), Some([0x00, 0xff, 0x88]));
    }

    #[test]
    fn named_css_colors_are_not_parsed() {
        // Documented simplification - confirmed no real run style in this machine's
        // overlays.json ever uses a named color (only overlay-level UI-accent fields do).
        assert_eq!(parse_hex_color("color:red;"), None);
    }

    #[test]
    fn missing_declarations_return_none_without_panicking() {
        assert_eq!(parse_hex_color("font-weight:bold;"), None);
        assert_eq!(parse_font_size_px("color:#fff;"), None);
        assert_eq!(parse_hex_color(""), None);
        assert_eq!(parse_font_size_px(""), None);
    }

    #[test]
    fn parses_the_real_recording_overlays_red_dot_background_color() {
        // The exact real style from this machine's "visual"/Recording overlay's dot item.
        assert_eq!(
            parse_background_color("background-color:red;border-radius:50%;"),
            Some([255, 0, 0])
        );
        assert!(is_circle("background-color:red;border-radius:50%;"));
    }

    #[test]
    fn parses_the_real_names_overlay_hex_background_colors_with_a_leading_space() {
        // The real "Name" overlay's two box items - hex with a space after the colon.
        assert_eq!(
            parse_background_color(
                "background-color: #b10dc9;box-shadow: 2px 2px 10px 0px rgb(0 0 0 / 0.8);"
            ),
            Some([0xb1, 0x0d, 0xc9])
        );
        assert_eq!(
            parse_background_color("background-color: #7fdbff;"),
            Some([0x7f, 0xdb, 0xff])
        );
    }

    #[test]
    fn parses_the_real_recording_overlays_white_border_and_ignores_the_style_keyword() {
        // The exact real style from this machine's "visual"/Recording overlay's frame.
        assert_eq!(
            parse_border("border:4px solid white;"),
            Some((4.0, [255, 255, 255]))
        );
    }

    #[test]
    fn background_color_never_matches_the_real_roundeds_gradient_shorthand() {
        // The real "rounded" overlay uses `background:` (shorthand, radial-gradient), not
        // `background-color:` - confirming the exact-key match naturally excludes it
        // without any gradient-detection logic.
        let style = "top:0px;left:0px;height:50px;width:50px;background:radial-gradient(circle at 100% 100%, transparent 50px, black 0px);";
        assert_eq!(parse_background_color(style), None);
    }

    #[test]
    fn non_circle_border_radius_values_are_not_treated_as_a_circle() {
        assert!(!is_circle("border-radius:8px;"));
        assert!(!is_circle(""));
    }

    #[test]
    fn border_and_background_color_return_none_when_absent_without_panicking() {
        assert_eq!(parse_border(""), None);
        assert_eq!(parse_border("background-color:red;"), None);
        assert_eq!(parse_background_color(""), None);
        assert_eq!(parse_background_color("border:4px solid white;"), None);
    }
}

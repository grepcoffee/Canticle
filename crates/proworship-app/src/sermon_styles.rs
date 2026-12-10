//! Sermon Studio's design styles (the 12 originals, the Vintage Harvest package and five more
//! art-led presets) as native, editable ProWorship slides.
//!
//! Each style is a palette, two macOS fonts and a decoration; its matching artwork direction
//! lives in `sermon_artwork`. [`sermon_slide`] lays out the
//! verified text blocks for a [`SermonLayout`] on the 1920×1080 canvas inside the projector
//! safe area (140 px sides, 90 px top/bottom), shrinking text toward the minimum sizes when
//! needed, and [`readability_issues`] reports what still can't meet the projector standards.
//! Text is never changed: each block becomes its own text item, in reading order.

use proworship_ai::sermon::SermonLayout;
use proworship_model::{Item, Slide};

pub(super) const WIDTH: u32 = 1920;
pub(super) const HEIGHT: u32 = 1080;
const SAFE_X: u32 = 140;
const SAFE_Y: u32 = 90;
const SAFE_W: u32 = WIDTH - 2 * SAFE_X;
const SAFE_H: u32 = HEIGHT - 2 * SAFE_Y;
/// Smallest readable sizes on a projector (px on the 1920×1080 canvas).
const MIN_LABEL: u32 = 28;
const MIN_BODY: u32 = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Decoration {
    None,
    /// Thin accent rule under headings / above statements.
    Rule,
    /// Inset accent frame around the safe area.
    Frame,
    /// Solid accent band along the top edge.
    Band,
    /// Dark bars top and bottom (cinematic letterbox).
    Letterbox,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SermonStyle {
    pub id: &'static str,
    pub name: &'static str,
    pub background: &'static str,
    pub text: &'static str,
    /// Accent for references, rules and attributions.
    pub accent: &'static str,
    pub display_font: &'static str,
    pub body_font: &'static str,
    pub display_weight: &'static str,
    pub decoration: Decoration,
    /// Colour of frames and rules.
    pub line: &'static str,
    /// Set quotes in italics.
    pub italic_quotes: bool,
    /// A graphics package: each layout gets its own surface from the palette.
    pub package: bool,
}

#[allow(clippy::too_many_arguments)]
const fn style(
    id: &'static str,
    name: &'static str,
    background: &'static str,
    text: &'static str,
    accent: &'static str,
    display_font: &'static str,
    body_font: &'static str,
    display_weight: &'static str,
    decoration: Decoration,
) -> SermonStyle {
    SermonStyle {
        id,
        name,
        background,
        text,
        accent,
        display_font,
        body_font,
        display_weight,
        decoration,
        line: accent,
        italic_quotes: false,
        package: false,
    }
}

/// Vintage Harvest palette: parchment, olive, rust, ochre, espresso.
const PARCHMENT: &str = "#E4D6BA";
const OLIVE: &str = "#393D2A";
const RUST: &str = "#773E2D";
const OCHRE: &str = "#C29B50";
/// Ochre lifted slightly so references stay readable on olive.
const OCHRE_TEXT: &str = "#D2AE68";
const ESPRESSO: &str = "#30271F";

/// The default package: warm, timeless and reverent, with a different palette surface
/// for each kind of slide so the sermon reads as one designed collection.
const VINTAGE_HARVEST: SermonStyle = SermonStyle {
    id: "vintage-harvest",
    name: "Vintage Harvest",
    background: PARCHMENT,
    text: OLIVE,
    accent: RUST,
    display_font: "Georgia",
    body_font: "Avenir Next",
    display_weight: "normal",
    decoration: Decoration::Frame,
    line: OCHRE,
    italic_quotes: true,
    package: true,
};

/// Background and text colour of `layout` in `style` (packages vary them per layout).
pub(super) fn surface_colors(
    style: &SermonStyle,
    layout: SermonLayout,
) -> (&'static str, &'static str) {
    let s = surface(style, layout);
    (s.background, s.text)
}

/// The style as it applies to one layout (packages change surface per layout).
fn surface(style: &SermonStyle, layout: SermonLayout) -> SermonStyle {
    if !style.package {
        return *style;
    }
    let on = |background, text, accent, line, decoration| SermonStyle {
        background,
        text,
        accent,
        line,
        decoration,
        ..*style
    };
    match layout {
        SermonLayout::Title => on(PARCHMENT, OLIVE, RUST, OCHRE, Decoration::Frame),
        SermonLayout::Scripture => on(OLIVE, PARCHMENT, OCHRE_TEXT, OCHRE, Decoration::Frame),
        SermonLayout::MainPoint => on(RUST, PARCHMENT, OCHRE_TEXT, PARCHMENT, Decoration::Frame),
        SermonLayout::HeadingBullets | SermonLayout::HeadingBody => {
            on(PARCHMENT, ESPRESSO, RUST, OCHRE, Decoration::Rule)
        }
        SermonLayout::Quote => on(ESPRESSO, PARCHMENT, OCHRE_TEXT, OCHRE, Decoration::None),
        SermonLayout::Section => on(ESPRESSO, PARCHMENT, OCHRE_TEXT, OCHRE, Decoration::Frame),
        SermonLayout::Closing => on(OLIVE, PARCHMENT, OCHRE_TEXT, OCHRE, Decoration::None),
        SermonLayout::Blank => on(PARCHMENT, OLIVE, RUST, OCHRE, Decoration::None),
        SermonLayout::Welcome => on(ESPRESSO, PARCHMENT, OCHRE_TEXT, OCHRE, Decoration::Frame),
    }
}

static STYLES: [SermonStyle; 18] = [
    VINTAGE_HARVEST,
    style(
        "vintage-botanical",
        "Vintage Botanical",
        "#E8DBC0",
        "#303B29",
        "#7A4E2D",
        "Baskerville",
        "Gill Sans",
        "normal",
        Decoration::Frame,
    ),
    style(
        "modern-editorial",
        "Modern Editorial",
        "#F4F1EA",
        "#111111",
        "#B0102A",
        "Didot",
        "Helvetica Neue",
        "bold",
        Decoration::Rule,
    ),
    style(
        "cinematic",
        "Cinematic",
        "#11161D",
        "#F2F2F2",
        "#E0B15A",
        "Futura",
        "Avenir Next",
        "normal",
        Decoration::Letterbox,
    ),
    style(
        "retro-print",
        "Retro Print",
        "#F2E3C6",
        "#1F2A44",
        "#B23A0B",
        "Bebas Neue",
        "Futura",
        "normal",
        Decoration::Band,
    ),
    style(
        "classical-art",
        "Classical Art",
        "#1E1A16",
        "#F3E9D2",
        "#C9A45C",
        "Baskerville",
        "Georgia",
        "normal",
        Decoration::Frame,
    ),
    style(
        "contemporary-abstract",
        "Contemporary Abstract",
        "#1B1F3B",
        "#FFFFFF",
        "#FF7A7A",
        "Avenir Next",
        "Avenir Next",
        "bold",
        Decoration::Band,
    ),
    style(
        "industrial-brutalism",
        "Industrial Brutalism",
        "#D9D9D6",
        "#111111",
        "#B33A00",
        "Bebas Neue",
        "Helvetica Neue",
        "normal",
        Decoration::Band,
    ),
    style(
        "refined-minimalism",
        "Refined Minimalism",
        "#FFFFFF",
        "#1A1A1A",
        "#5B6270",
        "Helvetica Neue",
        "Helvetica Neue",
        "normal",
        Decoration::None,
    ),
    style(
        "mixed-media",
        "Mixed Media",
        "#2B2D42",
        "#EDF2F4",
        "#F2C14E",
        "Georgia",
        "Avenir Next",
        "bold",
        Decoration::Frame,
    ),
    style(
        "handcrafted-illustration",
        "Handcrafted Illustration",
        "#FFF8EC",
        "#3A2E2A",
        "#A1452F",
        "Georgia",
        "Avenir Next",
        "normal",
        Decoration::Rule,
    ),
    style(
        "experimental",
        "Experimental",
        "#0D0D0D",
        "#F5F5F5",
        "#39FF88",
        "Futura",
        "Helvetica Neue",
        "bold",
        Decoration::Band,
    ),
    style(
        "seasonal",
        "Seasonal",
        "#24362B",
        "#F7F3E8",
        "#D4A84A",
        "Baskerville",
        "Gill Sans",
        "normal",
        Decoration::Frame,
    ),
    // Art-led presets: made to sit over generated (or the church's own) full-bleed artwork.
    style(
        "watercolour",
        "Watercolour",
        "#F4F0E8",
        "#26313F",
        "#3D6A87",
        "Hoefler Text",
        "Seravek",
        "normal",
        Decoration::Rule,
    ),
    style(
        "minimal-line-art",
        "Minimal Line Art",
        "#FAF9F6",
        "#1C1C1C",
        "#5E5E5E",
        "Optima",
        "Avenir Next",
        "normal",
        Decoration::Frame,
    ),
    style(
        "linocut-woodcut",
        "Linocut & Woodcut",
        "#EDE5D3",
        "#191919",
        "#9C3420",
        "Rockwell",
        "Charter",
        "bold",
        Decoration::Band,
    ),
    SermonStyle {
        italic_quotes: true,
        ..style(
            "stained-light",
            "Stained Light",
            "#121626",
            "#F4EFE4",
            "#E8B04B",
            "Cochin",
            "Gill Sans",
            "normal",
            Decoration::Frame,
        )
    },
    style(
        "nature-photography",
        "Nature Photography",
        "#1B231F",
        "#F2F4F1",
        "#A3C9A8",
        "Avenir Next",
        "Avenir Next",
        "normal",
        Decoration::Letterbox,
    ),
];

pub(super) fn styles() -> &'static [SermonStyle] {
    &STYLES
}

pub(super) fn style_by_id(id: &str) -> Option<&'static SermonStyle> {
    STYLES.iter().find(|s| s.id == id)
}

/// Colours for a style's preview swatch: (background, text, accent) of each surface it uses.
/// Packages show their three main surfaces; other styles have one.
pub(super) fn swatch(style: &SermonStyle) -> Vec<(&'static str, &'static str, &'static str)> {
    let layouts: &[SermonLayout] = if style.package {
        &[
            SermonLayout::Title,
            SermonLayout::Scripture,
            SermonLayout::MainPoint,
        ]
    } else {
        &[SermonLayout::Title]
    };
    layouts
        .iter()
        .map(|&layout| {
            let s = surface(style, layout);
            (s.background, s.text, label_color(&s))
        })
        .collect()
}

// ---- colour ---------------------------------------------------------------------------

fn rgb(hex: &str) -> [f64; 3] {
    let hex = hex.trim_start_matches('#');
    let v = u32::from_str_radix(hex.get(..6.min(hex.len())).unwrap_or(""), 16).unwrap_or(0);
    [(v >> 16) & 255, (v >> 8) & 255, v & 255].map(|c| c as f64 / 255.0)
}

fn luminance(hex: &str) -> f64 {
    let [r, g, b] = rgb(hex).map(|c| {
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// WCAG contrast ratio between two `#RRGGBB` colours (1.0 to 21.0).
pub(super) fn contrast(a: &str, b: &str) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

// ---- text fitting ---------------------------------------------------------------------

/// Average glyph advance as a fraction of the font size (deliberately generous).
fn advance(font: &str) -> f64 {
    match font {
        "Bebas Neue" => 0.42,
        "Futura" | "Avenir Next" | "Helvetica Neue" | "Gill Sans" | "Seravek" | "Optima" => 0.54,
        // Slab serif with wide, even letters.
        "Rockwell" => 0.58,
        _ => 0.52,
    }
}

/// Lines needed to set `text` at `size` in `width` px, with `tracking` em between letters.
fn wrapped_lines(text: &str, font: &str, size: u32, width: u32, tracking: f64) -> u32 {
    // Tracked text is set in capitals, which run wider than the average glyph.
    let caps = if tracking > 0.0 { CAPS_EXTRA } else { 0.0 };
    let per_line = (width as f64 / (size as f64 * (advance(font) + caps + tracking)))
        .floor()
        .max(1.0) as usize;
    let mut lines = 0u32;
    for paragraph in text.split('\n') {
        let mut used = 0usize;
        lines += 1;
        for word in paragraph.split_whitespace() {
            let len = word.chars().count();
            if used == 0 {
                lines += (len.saturating_sub(1) / per_line) as u32;
                used = len % per_line.max(1);
            } else if used + 1 + len <= per_line {
                used += 1 + len;
            } else {
                lines += 1;
                used = len;
            }
        }
    }
    lines.max(1)
}

const LINE_HEIGHT: f64 = 1.2;
/// Extra advance of capitals over the average glyph (fraction of the font size).
const CAPS_EXTRA: f64 = 0.14;

fn text_height(text: &str, font: &str, size: u32, width: u32, tracking: f64) -> u32 {
    (wrapped_lines(text, font, size, width, tracking) as f64 * size as f64 * LINE_HEIGHT).ceil()
        as u32
}

/// Largest size from `preferred` down to `min` that fits; `None` if even `min` overflows.
fn fit(
    text: &str,
    font: &str,
    preferred: u32,
    min: u32,
    width: u32,
    height: u32,
    tracking: f64,
) -> Option<u32> {
    (min..=preferred)
        .rev()
        .step_by(2)
        .find(|&s| text_height(text, font, s, width, tracking) <= height)
}

// ---- items ----------------------------------------------------------------------------

fn text_item(
    left: u32,
    top: u32,
    width: u32,
    height: u32,
    align: &str,
    run_style: &str,
    text: &str,
) -> Item {
    let mut item = super::themes::text_item(left, top, width, height, align, run_style, "x");
    // One line per paragraph of the block; the block's own words are kept exactly.
    item.lines = Some(
        text.split('\n')
            .map(|line| {
                serde_json::from_value(serde_json::json!({
                    "align": format!("text-align:{align};"),
                    "text": [{ "value": line, "style": run_style }],
                }))
                .expect("valid line")
            })
            .collect(),
    );
    item
}

fn rect(left: u32, top: u32, width: u32, height: u32, color: &str) -> Item {
    let mut item = super::themes::text_item(left, top, width, height, "left", "", "");
    item.lines = Some(Vec::new());
    item.style.push_str(&format!("background-color:{color};"));
    item
}

/// A rectangular outline. Slide items fill but have no borders, so draw four thin bars.
fn frame(left: u32, top: u32, width: u32, height: u32, color: &str, border: u32) -> Vec<Item> {
    vec![
        rect(left, top, width, border, color),
        rect(left, top + height - border, width, border, color),
        rect(left, top, border, height, color),
        rect(left + width - border, top, border, height, color),
    ]
}

fn run(font: &str, weight: &str, italic: bool, size: u32, color: &str) -> String {
    let slant = if italic { "font-style:italic;" } else { "" };
    format!("font-family:{font};font-weight:{weight};{slant}font-size:{size}px;line-height:{LINE_HEIGHT};color:{color};")
}

struct Block<'a> {
    text: &'a str,
    font: &'a str,
    weight: &'a str,
    color: &'a str,
    preferred: u32,
    min: u32,
    align: &'a str,
    italic: bool,
    /// Letter spacing in em (0 = normal).
    tracking: f64,
}

/// Placed text: (item, block fitted?).
struct Placed {
    items: Vec<Item>,
    issues: Vec<String>,
}

/// Stack blocks vertically inside a region, fitting each to its share of the height.
fn stack(
    blocks: &[Block],
    x: u32,
    width: u32,
    top: u32,
    height: u32,
    gap: u32,
    centre: bool,
) -> Placed {
    let mut issues = Vec::new();
    let total_pref: u32 = blocks.iter().map(|b| b.preferred).sum::<u32>().max(1);
    let gaps = gap * blocks.len().saturating_sub(1) as u32;
    let available = height.saturating_sub(gaps);
    // Fit each block within a share of the height proportional to its preferred size,
    // then give leftover space back by centring.
    let mut sized: Vec<(u32, u32)> = Vec::new();
    for block in blocks {
        let natural = text_height(
            block.text,
            block.font,
            block.preferred,
            width,
            block.tracking,
        );
        let share = (available as u64 * block.preferred as u64 / total_pref as u64) as u32;
        let room = natural.min(available).max(share);
        let size = fit(
            block.text,
            block.font,
            block.preferred,
            block.min,
            width,
            room,
            block.tracking,
        )
        .or_else(|| {
            fit(
                block.text,
                block.font,
                block.preferred,
                block.min,
                width,
                available,
                block.tracking,
            )
        });
        let size = match size {
            Some(size) => size,
            None => {
                issues.push(format!(
                    "\u{201c}{}\u{201d} is too long to fit at a readable size; split it across slides.",
                    preview(block.text)
                ));
                block.min
            }
        };
        sized.push((
            size,
            text_height(block.text, block.font, size, width, block.tracking),
        ));
    }
    let used: u32 = sized.iter().map(|(_, h)| h).sum::<u32>() + gaps;
    if used > height && issues.is_empty() {
        issues.push(
            "The text on this slide is too long to fit at a readable size; split it across slides."
                .into(),
        );
    }
    let mut y = if centre {
        top + height.saturating_sub(used) / 2
    } else {
        top
    };
    let mut items = Vec::new();
    for (block, (size, h)) in blocks.iter().zip(sized) {
        let h = h.min((top + height).saturating_sub(y)).max(size);
        let mut style = run(block.font, block.weight, block.italic, size, block.color);
        // Tracking also follows the last letter, which pulls centred text left; shift it
        // back by half a letter space so the word sits on the centre line.
        let mut left = x;
        if block.tracking > 0.0 {
            style.push_str(&format!("letter-spacing:{}em;", block.tracking));
            if block.align == "center" {
                left += (block.tracking * size as f64 / 2.0).round() as u32;
            }
        }
        items.push(text_item(
            left,
            y,
            width,
            h,
            block.align,
            &style,
            block.text,
        ));
        y += h + gap;
    }
    Placed { items, issues }
}

fn preview(text: &str) -> String {
    let short: String = text.chars().take(40).collect();
    if short.len() < text.len() {
        format!("{short}…")
    } else {
        short
    }
}

fn decorations(style: &SermonStyle, layout: SermonLayout) -> Vec<Item> {
    let mut items = vec![rect(0, 0, WIDTH, HEIGHT, style.background)];
    match style.decoration {
        Decoration::None => {}
        Decoration::Rule => {}
        Decoration::Frame => items.extend(frame(
            48,
            40,
            WIDTH - 96,
            HEIGHT - 80,
            style.line,
            if style.package { 5 } else { 6 },
        )),
        Decoration::Band => items.push(rect(0, 0, WIDTH, 24, style.accent)),
        Decoration::Letterbox => {
            items.push(rect(0, 0, WIDTH, 60, "#000000"));
            items.push(rect(0, HEIGHT - 60, WIDTH, 60, "#000000"));
        }
    }
    if layout == SermonLayout::Blank {
        items.truncate(1);
    }
    items
}

/// The accent if it is readable for small text on this background, else the text colour.
fn label_color(style: &SermonStyle) -> &'static str {
    if contrast(style.accent, style.background) >= 4.5 {
        style.accent
    } else {
        style.text
    }
}

fn layout_text(style: &SermonStyle, layout: SermonLayout, blocks: &[String]) -> Placed {
    let s = style;
    let label = label_color(s);
    let display = |text, preferred, min, align| Block {
        text,
        font: s.display_font,
        weight: s.display_weight,
        color: s.text,
        preferred,
        min,
        align,
        italic: false,
        tracking: 0.0,
    };
    let body = |text, preferred, min, align| Block {
        text,
        font: s.body_font,
        weight: "normal",
        color: s.text,
        preferred,
        min,
        align,
        italic: false,
        tracking: 0.0,
    };
    let b = |i: usize| blocks.get(i).map(String::as_str);
    match layout {
        SermonLayout::Blank => Placed {
            items: Vec::new(),
            issues: Vec::new(),
        },
        SermonLayout::Welcome => {
            // Wide-tracked greeting with a small tracked line beneath, as on lobby screens.
            let mut list = vec![Block {
                tracking: WELCOME_TRACKING,
                ..display(b(0).unwrap_or(""), 150, 72, "center")
            }];
            if let Some(line) = b(1) {
                list.push(Block {
                    color: label,
                    tracking: LINE_TRACKING,
                    ..body(line, 44, MIN_BODY, "center")
                });
            }
            stack(&list, SAFE_X + 60, SAFE_W - 120, SAFE_Y, SAFE_H, 36, true)
        }
        SermonLayout::Title => {
            let split = if s.package {
                b(0).and_then(two_line_title)
            } else {
                None
            };
            let mut list = vec![display(
                split.as_deref().or(b(0)).unwrap_or(""),
                128,
                72,
                "center",
            )];
            if let Some(sub) = b(1) {
                list.push(Block {
                    color: label,
                    ..body(sub, 52, MIN_BODY, "center")
                });
            }
            list.extend(
                blocks
                    .iter()
                    .skip(2)
                    .map(|t| body(t, 44, MIN_BODY, "center")),
            );
            stack(&list, SAFE_X + 60, SAFE_W - 120, SAFE_Y, SAFE_H, 40, true)
        }
        SermonLayout::Scripture => {
            let reference = Block {
                color: label,
                ..body(b(0).unwrap_or(""), 50, MIN_LABEL, "left")
            };
            let verse = b(1).map(|v| {
                body(
                    v,
                    68,
                    40,
                    if v.chars().count() < 110 {
                        "center"
                    } else {
                        "left"
                    },
                )
            });
            match verse {
                None => stack(
                    &[Block {
                        align: "center",
                        ..display(reference.text, 120, 64, "center")
                    }],
                    SAFE_X,
                    SAFE_W,
                    SAFE_Y,
                    SAFE_H,
                    0,
                    true,
                ),
                Some(verse) => {
                    let align = verse.align;
                    let mut list = vec![Block { align, ..reference }, verse];
                    list.extend(blocks.iter().skip(2).map(|t| body(t, 48, MIN_BODY, align)));
                    stack(&list, SAFE_X + 40, SAFE_W - 80, SAFE_Y, SAFE_H, 36, true)
                }
            }
        }
        SermonLayout::MainPoint | SermonLayout::Closing | SermonLayout::Section => {
            let (preferred, min) = match layout {
                SermonLayout::Section => (140, 72),
                SermonLayout::MainPoint => (124, 64),
                _ => (110, 56),
            };
            let mut list = vec![display(b(0).unwrap_or(""), preferred, min, "center")];
            list.extend(
                blocks
                    .iter()
                    .skip(1)
                    .map(|t| body(t, 48, MIN_BODY, "center")),
            );
            stack(&list, SAFE_X + 60, SAFE_W - 120, SAFE_Y, SAFE_H, 40, true)
        }
        SermonLayout::Quote => {
            let mut list = vec![Block {
                font: s.display_font,
                weight: "normal",
                italic: s.italic_quotes,
                ..body(b(0).unwrap_or(""), 80, 44, "center")
            }];
            if let Some(who) = b(1) {
                list.push(Block {
                    color: label,
                    ..body(who, 40, MIN_LABEL, "right")
                });
            }
            stack(&list, SAFE_X + 100, SAFE_W - 200, SAFE_Y, SAFE_H, 36, true)
        }
        SermonLayout::HeadingBody => {
            let mut heading = stack(
                &[display(b(0).unwrap_or(""), 96, 56, "left")],
                SAFE_X,
                SAFE_W,
                SAFE_Y + 30,
                300,
                0,
                false,
            );
            let top = SAFE_Y + 30 + heading.items.first().map_or(120, item_height) + 50;
            let rest: Vec<_> = blocks
                .iter()
                .skip(1)
                .map(|t| body(t, 60, MIN_BODY, "left"))
                .collect();
            let body = stack(
                &rest,
                SAFE_X,
                SAFE_W,
                top,
                (SAFE_Y + SAFE_H).saturating_sub(top),
                28,
                false,
            );
            heading.items.extend(body.items);
            heading.issues.extend(body.issues);
            heading
        }
        SermonLayout::HeadingBullets => {
            let mut heading = stack(
                &[display(b(0).unwrap_or(""), 96, 56, "left")],
                SAFE_X,
                SAFE_W,
                SAFE_Y + 30,
                300,
                0,
                false,
            );
            let top = SAFE_Y + 30 + heading.items.first().map_or(120, item_height) + 50;
            let bullets: Vec<_> = blocks
                .iter()
                .skip(1)
                .map(|t| body(t, 66, MIN_BODY, "left"))
                .collect();
            let indent = 56;
            let list = stack(
                &bullets,
                SAFE_X + indent,
                SAFE_W - indent,
                top,
                (SAFE_Y + SAFE_H).saturating_sub(top),
                22,
                false,
            );
            // Accent markers are shapes beside each item, not characters in the text.
            for item in &list.items {
                let (y, size) = (item_top(item), item_font(item));
                let dot = size / 3;
                let mut marker = rect(SAFE_X + 8, y + size * 2 / 5, dot, dot, s.accent);
                marker
                    .style
                    .push_str(&format!("border-radius:{}px;", dot / 2));
                heading.items.push(marker);
            }
            heading.items.extend(list.items);
            heading.issues.extend(list.issues);
            heading
        }
    }
}

fn style_value(item: &Item, key: &str) -> u32 {
    proworship_styles::declaration(&item.style, key)
        .and_then(|v| v.trim_end_matches("px").trim().parse::<f64>().ok())
        .map_or(0, |v| v as u32)
}

fn item_top(item: &Item) -> u32 {
    style_value(item, "top")
}

fn item_height(item: &Item) -> u32 {
    style_value(item, "height")
}

fn item_font(item: &Item) -> u32 {
    item.lines
        .iter()
        .flatten()
        .flat_map(|l| &l.text)
        .find_map(|r| proworship_styles::declaration(&r.style, "font-size"))
        .and_then(|v| v.trim_end_matches("px").parse::<f64>().ok())
        .map_or(MIN_BODY, |v| v as u32)
}

fn accents(style: &SermonStyle, layout: SermonLayout, text: &[Item]) -> Vec<Item> {
    if style.package && layout == SermonLayout::Quote && !text.is_empty() {
        // An ornamental quote mark above the quote; it is decoration, not sermon text.
        let top = item_top(&text[0]).saturating_sub(170).max(SAFE_Y);
        let mark = run(style.display_font, "normal", false, 150, style.line);
        return vec![text_item(
            SAFE_X, top, SAFE_W, 180, "center", &mark, QUOTE_MARK,
        )];
    }
    if style.decoration != Decoration::Rule || text.is_empty() {
        return Vec::new();
    }
    match layout {
        SermonLayout::HeadingBullets | SermonLayout::HeadingBody if style.package => {
            let h = &text[0];
            vec![rect(
                SAFE_X,
                item_top(h) + item_height(h) + 14,
                SAFE_W,
                3,
                style.line,
            )]
        }
        SermonLayout::HeadingBullets | SermonLayout::HeadingBody => {
            let h = &text[0];
            vec![rect(
                SAFE_X,
                item_top(h) + item_height(h) + 18,
                160,
                6,
                style.accent,
            )]
        }
        SermonLayout::Title
        | SermonLayout::Section
        | SermonLayout::MainPoint
        | SermonLayout::Closing
        | SermonLayout::Welcome => {
            let top = item_top(&text[0]).saturating_sub(40).max(SAFE_Y);
            vec![rect(WIDTH / 2 - 80, top, 160, 6, style.accent)]
        }
        _ => Vec::new(),
    }
}

/// One finished, editable slide for these blocks. The caller sets `group` and `notes`.
pub(super) fn sermon_slide(style: &SermonStyle, layout: SermonLayout, blocks: &[String]) -> Slide {
    let style = &surface(style, layout);
    let mut placed = layout_text(style, layout, blocks);
    if style.package && layout == SermonLayout::Title {
        two_tone_title(style, &mut placed.items);
    }
    let mut items = decorations(style, layout);
    let accents = accents(style, layout, &placed.items);
    // Sermon text first, so the slide's label and summary come from its words.
    items.extend(placed.items);
    items.extend(accents);
    let mut slide: Slide = serde_json::from_value(serde_json::json!({
        "group": null, "notes": "", "items": [],
        "settings": {"resolution": {"width": WIDTH, "height": HEIGHT}}
    }))
    .expect("valid slide");
    slide.items = items;
    slide
}

/// Letter spacing of the welcome greeting and the line beneath it (em).
const WELCOME_TRACKING: f64 = 0.3;
const LINE_TRACKING: f64 = 0.2;

/// Ornament drawn above quotes in packages.
const QUOTE_MARK: &str = "\u{201c}";

/// A short title with its last word on its own line ("Abundant / Grace"), as packages
/// set it. Only the line break changes; the words stay exactly as written.
fn two_line_title(title: &str) -> Option<String> {
    let words: Vec<&str> = title.split(' ').collect();
    if title.contains('\n') || !(2..=4).contains(&words.len()) || words.iter().any(|w| w.is_empty())
    {
        return None;
    }
    Some(format!(
        "{}\n{}",
        words[..words.len() - 1].join(" "),
        words[words.len() - 1]
    ))
}

/// Colour the last line of a two-line package title in the accent.
fn two_tone_title(style: &SermonStyle, items: &mut [Item]) {
    let Some(lines) = items.first_mut().and_then(|title| title.lines.as_mut()) else {
        return;
    };
    if lines.len() != 2 {
        return;
    }
    for run in &mut lines[1].text {
        run.style = run.style.replace(
            &format!("color:{};", style.text),
            &format!("color:{};", style.accent),
        );
    }
}

/// Projector problems for this slide: text too long for a readable size, or low contrast.
pub(super) fn readability_issues(
    style: &SermonStyle,
    layout: SermonLayout,
    blocks: &[String],
) -> Vec<String> {
    let style = &surface(style, layout);
    let mut issues = layout_text(style, layout, blocks).issues;
    if layout != SermonLayout::Blank && contrast(style.text, style.background) < 4.5 {
        issues.push(format!(
            "{}: text colour is too close to the background (contrast {:.1}:1).",
            style.name,
            contrast(style.text, style.background)
        ));
    }
    issues
}

/// Visible text of a built slide, in item order (for tests and verification).
#[cfg(test)]
fn slide_text(slide: &Slide) -> Vec<String> {
    slide
        .items
        .iter()
        .filter_map(|item| item.lines.as_ref())
        .filter(|lines| !lines.is_empty())
        .map(|lines| {
            lines
                .iter()
                .map(|l| l.text.iter().map(|r| r.value.as_str()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocks(layout: SermonLayout) -> Vec<String> {
        let v: &[&str] = match layout {
            SermonLayout::Title => &["Abundant Grace", "Psalm 100"],
            SermonLayout::Scripture => &["Psalm 100:4 KJV", "Enter into his gates with thanksgiving, and into his courts with praise: be thankful unto him, and bless his name."],
            SermonLayout::MainPoint => &["Gratitude changes our perspective."],
            SermonLayout::HeadingBullets => &["Living with Gratitude", "Remember His goodness", "Recognize His provision", "Respond with thanksgiving"],
            SermonLayout::HeadingBody => &["Why thanks?", "Thanksgiving turns our eyes from what we lack to what we have been given."],
            SermonLayout::Quote => &["Amazing grace! how sweet the sound", "John Newton"],
            SermonLayout::Section => &["Part Two"],
            SermonLayout::Closing => &["Go in peace."],
            SermonLayout::Blank => &[],
            SermonLayout::Welcome => &["WELCOME", "THANKS FOR JOINING US"],
        };
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn every_style_and_layout_keeps_the_text_exactly_inside_the_safe_area() {
        for style in styles() {
            for layout in SermonLayout::ALL {
                let input = blocks(layout);
                let slide = sermon_slide(style, layout, &input);
                // Line breaks are layout; the words and punctuation must match exactly.
                let text: Vec<String> = slide_text(&slide)
                    .into_iter()
                    .filter(|t| t != QUOTE_MARK)
                    .map(|t| t.replace('\n', " "))
                    .collect();
                assert_eq!(text, input, "{} {:?}", style.id, layout);
                for item in slide
                    .items
                    .iter()
                    .filter(|i| i.lines.as_ref().is_some_and(|l| !l.is_empty()))
                {
                    let (l, t, w, h) = (
                        style_value(item, "left"),
                        item_top(item),
                        style_value(item, "width"),
                        item_height(item),
                    );
                    assert!(
                        l >= SAFE_X && l + w <= WIDTH - SAFE_X,
                        "{} {:?} x {l}+{w}",
                        style.id,
                        layout
                    );
                    assert!(
                        t >= SAFE_Y && t + h <= HEIGHT - SAFE_Y,
                        "{} {:?} y {t}+{h}",
                        style.id,
                        layout
                    );
                    assert!(item_font(item) >= MIN_LABEL, "{} {:?}", style.id, layout);
                }
                assert!(
                    readability_issues(style, layout, &input).is_empty(),
                    "{} {:?}: {:?}",
                    style.id,
                    layout,
                    readability_issues(style, layout, &input)
                );
            }
        }
    }

    #[test]
    fn blank_is_background_only_and_ids_are_unique() {
        let slide = sermon_slide(
            style_by_id("vintage-botanical").unwrap(),
            SermonLayout::Blank,
            &[],
        );
        assert_eq!(slide.items.len(), 1);
        assert!(slide.items[0].style.contains("background-color:#E8DBC0"));
        let ids: std::collections::HashSet<_> = styles().iter().map(|s| s.id).collect();
        assert_eq!(ids.len(), styles().len());
        assert_eq!(styles().len(), 18);
        assert_eq!(style_by_id("cinematic").unwrap().name, "Cinematic");
    }

    #[test]
    fn the_library_covers_the_reference_styles_with_macos_fonts() {
        for name in [
            "Vintage Harvest",
            "Vintage Botanical",
            "Cinematic",
            "Retro Print",
            "Classical Art",
            "Watercolour",
            "Minimal Line Art",
            "Linocut & Woodcut",
            "Modern Editorial",
            "Stained Light",
            "Nature Photography",
        ] {
            assert!(styles().iter().any(|s| s.name == name), "missing {name}");
        }
        // Fonts that ship with macOS, plus Bebas Neue, which ProWorship bundles (SIL OFL).
        const FONTS: &[&str] = &[
            "Avenir Next",
            "Baskerville",
            "Charter",
            "Cochin",
            "Didot",
            "Futura",
            "Georgia",
            "Gill Sans",
            "Helvetica Neue",
            "Hoefler Text",
            "Optima",
            "Rockwell",
            "Seravek",
            "Bebas Neue",
        ];
        for style in styles() {
            for font in [style.display_font, style.body_font] {
                assert!(
                    FONTS.contains(&font),
                    "{}: {font} is not a macOS font",
                    style.id
                );
            }
        }
    }

    #[test]
    fn swatches_show_each_surface_of_a_style() {
        assert_eq!(
            swatch(style_by_id("cinematic").unwrap()),
            [("#11161D", "#F2F2F2", "#E0B15A")]
        );
        let harvest = swatch(style_by_id("vintage-harvest").unwrap());
        assert_eq!(
            harvest.iter().map(|s| s.0).collect::<Vec<_>>(),
            [PARCHMENT, OLIVE, RUST]
        );
        for style in styles() {
            for (background, text, accent) in swatch(style) {
                assert!(
                    contrast(text, background) >= 4.5 && contrast(accent, background) >= 4.5,
                    "{}",
                    style.id
                );
            }
        }
    }

    #[test]
    fn an_overlong_block_is_reported() {
        let long = "Enter into his gates with thanksgiving, and into his courts with praise: be thankful unto him, and bless his name. ".repeat(12);
        let issues = readability_issues(&styles()[0], SermonLayout::MainPoint, &[long]);
        assert!(issues.iter().any(|i| i.contains("too long")), "{issues:?}");
    }

    #[test]
    fn contrast_matches_wcag() {
        assert!((contrast("#000000", "#FFFFFF") - 21.0).abs() < 0.01);
        assert!((contrast("#777777", "#FFFFFF") - 4.48).abs() < 0.02);
        for style in styles() {
            for layout in SermonLayout::ALL {
                let s = &surface(style, layout);
                // Packages put large display text on mid-tone surfaces (rust): AA, not AAA.
                let min = if style.package { 4.5 } else { 7.0 };
                assert!(contrast(s.text, s.background) >= min, "{} {layout:?}", s.id);
                assert!(
                    contrast(label_color(s), s.background) >= 4.5,
                    "{} {layout:?}",
                    s.id
                );
            }
        }
    }

    #[test]
    fn welcome_is_set_wide_tracked_and_keeps_the_words_as_typed() {
        for style in styles() {
            let slide = sermon_slide(style, SermonLayout::Welcome, &blocks(SermonLayout::Welcome));
            assert_eq!(
                slide_text(&slide),
                ["WELCOME", "THANKS FOR JOINING US"],
                "{}",
                style.id
            );
            let runs: Vec<&str> = slide
                .items
                .iter()
                .flat_map(|i| i.lines.iter().flatten())
                .flat_map(|l| &l.text)
                .map(|r| r.style.as_str())
                .collect();
            assert!(
                runs[0].contains("letter-spacing:0.3em;")
                    && runs[1].contains("letter-spacing:0.2em;"),
                "{runs:?}"
            );
            assert!(
                readability_issues(style, SermonLayout::Welcome, &blocks(SermonLayout::Welcome))
                    .is_empty(),
                "{}",
                style.id
            );
        }
        // A long greeting shrinks to fit the extra spacing instead of overflowing.
        let long = "WELCOME TO OUR CHRISTMAS EVE CANDLELIGHT SERVICE".to_string();
        let slide = sermon_slide(&styles()[0], SermonLayout::Welcome, &[long]);
        let greeting = slide
            .items
            .iter()
            .find(|i| i.lines.as_ref().is_some_and(|l| !l.is_empty()))
            .unwrap();
        assert!(item_font(greeting) < 150, "{}", item_font(greeting));
    }

    #[test]
    fn long_scripture_shrinks_but_stays_readable() {
        let verse = "Make a joyful noise unto the LORD, all ye lands. Serve the LORD with gladness: come before his presence with singing. Know ye that the LORD he is God: it is he that hath made us, and not we ourselves; we are his people, and the sheep of his pasture.";
        let slide = sermon_slide(
            &styles()[2],
            SermonLayout::Scripture,
            &["Psalm 100:1-3 KJV".into(), verse.into()],
        );
        let sizes: Vec<_> = slide
            .items
            .iter()
            .filter(|i| i.lines.as_ref().is_some_and(|l| !l.is_empty()))
            .map(item_font)
            .collect();
        assert!(sizes.iter().all(|&s| s >= MIN_LABEL), "{sizes:?}");
    }

    #[test]
    fn vintage_harvest_changes_surface_per_layout_and_sets_titles_in_two_tones() {
        let style = style_by_id("vintage-harvest").unwrap();
        let background = |layout| {
            sermon_slide(style, layout, &blocks(layout)).items[0]
                .style
                .clone()
        };
        assert!(background(SermonLayout::Title).contains(PARCHMENT));
        assert!(background(SermonLayout::Scripture).contains(OLIVE));
        assert!(background(SermonLayout::MainPoint).contains(RUST));
        assert!(background(SermonLayout::Quote).contains(ESPRESSO));
        let title = sermon_slide(style, SermonLayout::Title, &blocks(SermonLayout::Title));
        let lines = title
            .items
            .iter()
            .find_map(|i| i.lines.as_ref().filter(|l| l.len() == 2))
            .expect("two-line title");
        assert_eq!(lines[0].text[0].value, "Abundant");
        assert_eq!(lines[1].text[0].value, "Grace");
        assert!(lines[1].text[0].style.contains(&format!("color:{RUST};")));
        let quote = sermon_slide(style, SermonLayout::Quote, &blocks(SermonLayout::Quote));
        assert!(slide_text(&quote).contains(&QUOTE_MARK.to_string()));
        assert!(quote
            .items
            .iter()
            .flat_map(|i| i.lines.iter().flatten())
            .flat_map(|l| &l.text)
            .any(|r| r.style.contains("font-style:italic")));
        assert_eq!(styles()[0].id, "vintage-harvest", "listed first");
    }
}

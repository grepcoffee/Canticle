//! Extra pre-service checks that sit beside the missing-media scan: lyric overflow,
//! text contrast, assigned screens, and the age of the last library backup.
//!
//! Everything here is pure or reads disk once per scan. The UI thread only paints
//! cached results.

use crate::screens::{resolve_display, Display, Look, ScreenConfig};
use crate::stage_layouts::StageScreenSetup;
use canticle_compositor::background_paint::is_video_path;
use canticle_model::{Item, LayoutCursor, Project, Show, Template};
use canticle_store::DataPaths;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

/// Warn when the newest daily or manual backup is older than this (same window the
/// daily snapshot uses).
pub(super) const BACKUP_STALE: Duration = Duration::from_secs(20 * 60 * 60);
/// WCAG AA for normal text. Matches the sermon builder's projector check.
const CONTRAST_MIN: f64 = 4.5;
const DEFAULT_FONT_PX: f64 = 100.0;
/// Output windows paint black unless the Look sets a background colour.
const OUTPUT_BG: [u8; 3] = [0, 0, 0];
const DEFAULT_LINE_HEIGHT: f64 = 1.2;
const CANVAS_W: f64 = 1920.0;
const CANVAS_H: f64 = 1080.0;

/// Lyric text that will not fit its box at a readable size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OverflowIssue {
    pub show: String,
    pub slide: String,
    pub detail: String,
}

/// Text colour too close to the background. Over video this is advisory only:
/// frames change, so a still measurement cannot speak for the clip.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ContrastIssue {
    pub show: String,
    pub slide: String,
    pub ratio: f64,
    pub over_video: bool,
}

/// A configured audience or stage screen whose assigned display is not connected,
/// or a setup with no audience screen at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScreenIssue {
    pub name: String,
    pub detail: String,
}

/// How old the newest routine backup is. `None` means there is none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct BackupAge {
    pub age: Option<Duration>,
}

impl BackupAge {
    pub fn is_stale(&self) -> bool {
        self.age.is_none_or(|age| age >= BACKUP_STALE)
    }
}

/// Snapshot of screens and looks the scan thread can read without UI state.
#[derive(Clone, Default)]
pub(crate) struct OutputSetup {
    pub screens: Vec<ScreenConfig>,
    pub looks: Vec<Look>,
    pub stage: Vec<StageScreenSetup>,
}

impl OutputSetup {
    fn look_for(&self, screen: &ScreenConfig) -> Look {
        self.looks
            .iter()
            .find(|look| look.id == screen.look)
            .cloned()
            .or_else(|| self.looks.first().cloned())
            .unwrap_or_default()
    }

    fn looks_in_use(&self) -> Vec<Look> {
        if self.screens.is_empty() {
            return vec![Look::default()];
        }
        let mut looks = Vec::new();
        for screen in &self.screens {
            let look = self.look_for(screen);
            if !looks.iter().any(|seen: &Look| seen.id == look.id) {
                looks.push(look);
            }
        }
        looks
    }
}

pub(super) fn backup_age(paths: &DataPaths) -> BackupAge {
    BackupAge {
        age: canticle_store::backup::newest_backup_age(paths),
    }
}

pub(super) fn backup_text(age: &BackupAge) -> String {
    match age.age {
        None => "No library backup yet.".into(),
        Some(age) if age < Duration::from_secs(60) => "Last backup was just now.".into(),
        Some(age) if age < Duration::from_secs(60 * 60) => {
            let minutes = age.as_secs() / 60;
            if minutes == 1 {
                "Last backup was 1 minute ago.".into()
            } else {
                format!("Last backup was {minutes} minutes ago.")
            }
        }
        Some(age) if age < Duration::from_secs(48 * 60 * 60) => {
            let hours = age.as_secs() / (60 * 60);
            if hours == 1 {
                "Last backup was 1 hour ago.".into()
            } else {
                format!("Last backup was {hours} hours ago.")
            }
        }
        Some(age) => {
            let days = age.as_secs() / (24 * 60 * 60);
            if days == 1 {
                "Last backup was 1 day ago.".into()
            } else {
                format!("Last backup was {days} days ago.")
            }
        }
    }
}

/// Audience and stage screens whose assigned display is missing from `displays`.
/// Window and Virtual destinations are fine: they do not need a projector.
pub(super) fn screen_issues(setup: &OutputSetup, displays: &[Display]) -> Vec<ScreenIssue> {
    let mut issues = Vec::new();
    if setup.screens.is_empty() {
        issues.push(ScreenIssue {
            name: "Audience".into(),
            detail: "No audience screen is configured.".into(),
        });
    }
    for screen in &setup.screens {
        if screen.is_virtual() {
            continue;
        }
        let Some(assigned) = screen.display else {
            continue;
        };
        if resolve_display(Some(assigned), screen.display_key.as_ref(), displays).is_none() {
            issues.push(ScreenIssue {
                name: screen.name.clone(),
                detail: format!(
                    "{} is assigned to a display that is not connected.",
                    screen.name
                ),
            });
        }
    }
    for (index, stage) in setup.stage.iter().enumerate() {
        if stage.virtual_screen {
            continue;
        }
        let Some(assigned) = stage.display else {
            continue;
        };
        if resolve_display(Some(assigned), stage.display_key.as_ref(), displays).is_none() {
            issues.push(ScreenIssue {
                name: format!("Stage {}", index + 1),
                detail: format!(
                    "Stage screen {} is assigned to a display that is not connected.",
                    index + 1
                ),
            });
        }
    }
    issues
}

pub(super) fn overflow_and_contrast(
    plan: &Project,
    shows: &[(String, Show)],
    templates: &HashMap<String, Template>,
    setup: &OutputSetup,
) -> (Vec<OverflowIssue>, Vec<ContrastIssue>) {
    let shows_by_id: HashMap<&str, &Show> =
        shows.iter().map(|(id, show)| (id.as_str(), show)).collect();
    let looks = setup.looks_in_use();
    let mut overflow = Vec::new();
    let mut contrast = Vec::new();

    for entry in &plan.shows {
        if entry.is_header() || entry.is_placeholder() || entry.is_hidden() {
            continue;
        }
        let Some(show) = shows_by_id.get(entry.show_ref.id.as_str()) else {
            continue;
        };
        let layout_id = entry.layout_in(show);
        let Some(cursor) = LayoutCursor::for_layout(show, layout_id) else {
            continue;
        };
        for resolved in cursor.resolve_all(show) {
            if resolved.slide_data.disabled.unwrap_or(false) {
                continue;
            }
            let slide_label = resolved
                .slide
                .group
                .as_deref()
                .filter(|group| !group.is_empty())
                .unwrap_or(resolved.slide_data.id.as_str());
            let background = slide_media_background(show, &resolved);
            for look in &looks {
                if !look.slide {
                    continue;
                }
                let items = items_for_look(show, resolved.slide, look, templates);
                for item in &items {
                    if let Some(detail) = overflow_detail(item) {
                        let issue = OverflowIssue {
                            show: show.name.clone(),
                            slide: slide_label.to_string(),
                            detail,
                        };
                        if !overflow.contains(&issue) {
                            overflow.push(issue);
                        }
                    }
                    if let Some(issue) = contrast_issue(show, slide_label, item, look, &background)
                    {
                        if !contrast.iter().any(|seen: &ContrastIssue| {
                            seen.show == issue.show
                                && seen.slide == issue.slide
                                && seen.over_video == issue.over_video
                        }) {
                            contrast.push(issue);
                        }
                    }
                }
            }
        }
    }
    (overflow, contrast)
}

enum SlideBackground {
    None,
    Image(String),
    Video,
}

fn slide_media_background(
    show: &Show,
    resolved: &canticle_model::ResolvedSlide<'_>,
) -> SlideBackground {
    if let Some(id) = resolved.background {
        if let Some(path) = show.media.get(id).and_then(|media| media.path.as_deref()) {
            if is_video_path(path) {
                return SlideBackground::Video;
            }
            if !path.trim().is_empty() {
                return SlideBackground::Image(path.to_string());
            }
        }
    }
    if let Some(path) = resolved.slide.settings.background_image.as_deref() {
        if is_video_path(path) {
            return SlideBackground::Video;
        }
        if looks_like_path(path) {
            return SlideBackground::Image(path.to_string());
        }
    }
    SlideBackground::None
}

fn look_output_background(look: &Look) -> [u8; 3] {
    look.bg_color.unwrap_or(OUTPUT_BG)
}

fn looks_like_path(raw: &str) -> bool {
    let path = raw.trim();
    !path.is_empty()
        && !path.starts_with("http://")
        && !path.starts_with("https://")
        && !path.starts_with("data:")
}

fn items_for_look(
    show: &Show,
    slide: &canticle_model::Slide,
    look: &Look,
    templates: &HashMap<String, Template>,
) -> Vec<Item> {
    let mut items =
        match crate::themes::theme_id_for_output(look, show).and_then(|id| templates.get(id)) {
            Some(theme) => crate::themes::merge_with_theme(&slide.items, &theme.items),
            None => slide.items.clone(),
        };
    items = canticle_model::english_letters::compose_for_look(
        &items,
        &look.languages,
        look.english_letters,
    );
    if show_is_song(show) {
        canticle_model::chords::strip_items_inline_chords(&mut items);
    }
    crate::screens::limit_lines(&mut items, look.max_lines);
    items
}

fn show_is_song(show: &Show) -> bool {
    show.category
        .as_deref()
        .map(|category| {
            let category = category.to_ascii_lowercase();
            category.contains("song")
                || category.contains("hymn")
                || category.contains("worship")
                || category.contains("music")
        })
        .unwrap_or(true)
}

fn overflow_detail(item: &Item) -> Option<String> {
    let text = item_text(item);
    if text.trim().is_empty() {
        return None;
    }
    let box_style = canticle_styles::BoxStyle::parse(&item.style);
    let width = if box_style.width > 1.0 {
        box_style.width
    } else {
        CANVAS_W
    };
    let height = if box_style.height > 1.0 {
        box_style.height
    } else {
        CANVAS_H
    };
    let font = item_font_size(item);
    let family = item_font_family(item);
    let line_height = item_line_height(item);
    let (text_w, text_h) = measure_text(&text, family, font, width, line_height);
    if text_w > width + 1.0 || text_h > height + 1.0 {
        Some("lyrics overflow the text box".into())
    } else {
        None
    }
}

fn contrast_issue(
    show: &Show,
    slide: &str,
    item: &Item,
    look: &Look,
    background: &SlideBackground,
) -> Option<ContrastIssue> {
    let text = item_text(item);
    if text.trim().is_empty() {
        return None;
    }
    let fg = item_text_color(item).unwrap_or([255, 255, 255]);
    let output_bg = look_output_background(look);
    if !look.background {
        return low_contrast(show, slide, fg, output_bg);
    }
    match background {
        SlideBackground::Video => {
            // Frames change, so this is always advisory: check the words on the clip.
            Some(ContrastIssue {
                show: show.name.clone(),
                slide: slide.to_string(),
                ratio: contrast_ratio(fg, output_bg),
                over_video: true,
            })
        }
        SlideBackground::Image(path) => {
            let bg = average_image_color(path).unwrap_or(output_bg);
            low_contrast(show, slide, fg, bg)
        }
        SlideBackground::None => low_contrast(show, slide, fg, output_bg),
    }
}

fn low_contrast(show: &Show, slide: &str, fg: [u8; 3], bg: [u8; 3]) -> Option<ContrastIssue> {
    let ratio = contrast_ratio(fg, bg);
    (ratio + 0.05 < CONTRAST_MIN).then_some(ContrastIssue {
        show: show.name.clone(),
        slide: slide.to_string(),
        ratio,
        over_video: false,
    })
}

fn item_text(item: &Item) -> String {
    item.lines
        .as_ref()
        .map(|lines| {
            lines
                .iter()
                .map(|line| {
                    line.text
                        .iter()
                        .map(|run| run.value.as_str())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

fn item_font_size(item: &Item) -> f64 {
    let parsed = item
        .lines
        .iter()
        .flatten()
        .flat_map(|line| &line.text)
        .filter_map(|run| canticle_styles::parse_font_size_px(&run.style))
        .fold(0.0_f64, f64::max);
    let size = if parsed > 0.0 {
        parsed
    } else {
        DEFAULT_FONT_PX
    };
    size.clamp(1.0, 800.0)
}

fn item_font_family(item: &Item) -> &str {
    item.lines
        .iter()
        .flatten()
        .flat_map(|line| &line.text)
        .find_map(|run| canticle_styles::declaration(&run.style, "font-family"))
        .map(canticle_styles::first_font_family)
        .unwrap_or("")
}

fn item_line_height(item: &Item) -> f64 {
    item.lines
        .iter()
        .flatten()
        .flat_map(|line| &line.text)
        .find_map(|run| {
            let raw = canticle_styles::declaration(&run.style, "line-height")?;
            raw.trim_end_matches("px").parse::<f64>().ok().map(|value| {
                if raw.ends_with("px") {
                    let size =
                        canticle_styles::parse_font_size_px(&run.style).unwrap_or(DEFAULT_FONT_PX);
                    if size > 0.0 {
                        value / size
                    } else {
                        DEFAULT_LINE_HEIGHT
                    }
                } else {
                    value
                }
            })
        })
        .filter(|value| *value > 0.4 && *value < 3.0)
        .unwrap_or(DEFAULT_LINE_HEIGHT)
}

fn item_text_color(item: &Item) -> Option<[u8; 3]> {
    item.lines
        .iter()
        .flatten()
        .flat_map(|line| &line.text)
        .find_map(|run| canticle_styles::parse_hex_color(&run.style))
}

fn advance(font: &str) -> f64 {
    match font {
        "Bebas Neue" => 0.42,
        "Futura" | "Avenir Next" | "Helvetica Neue" | "Gill Sans" | "Seravek" | "Optima" => 0.54,
        "Rockwell" => 0.58,
        "Tahoma" => 0.56,
        _ => 0.52,
    }
}

fn measure_text(text: &str, font: &str, size: f64, width: f64, line_height: f64) -> (f64, f64) {
    let per_line = (width / (size * advance(font))).floor().max(1.0) as usize;
    let mut lines = 0usize;
    let mut widest = 0usize;
    for paragraph in text.split('\n') {
        let mut used = 0usize;
        lines += 1;
        if paragraph.trim().is_empty() {
            continue;
        }
        for word in paragraph.split_whitespace() {
            let len = word.chars().count();
            widest = widest.max(len.min(per_line).max(len));
            if used == 0 {
                let extra = len.saturating_sub(1) / per_line;
                lines += extra;
                used = if len == 0 {
                    0
                } else {
                    ((len - 1) % per_line) + 1
                };
            } else if used + 1 + len <= per_line {
                used += 1 + len;
            } else {
                lines += 1;
                used = len;
            }
        }
        widest = widest.max(used);
    }
    let text_w = (widest as f64 * size * advance(font)).min(width + size);
    let text_h = lines.max(1) as f64 * size * line_height;
    (text_w, text_h)
}

fn channel(value: u8) -> f64 {
    let c = value as f64 / 255.0;
    if c <= 0.03928 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn luminance(color: [u8; 3]) -> f64 {
    0.2126 * channel(color[0]) + 0.7152 * channel(color[1]) + 0.0722 * channel(color[2])
}

pub(super) fn contrast_ratio(a: [u8; 3], b: [u8; 3]) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

#[derive(Clone)]
struct CachedImageColor {
    mtime: SystemTime,
    color: Option<[u8; 3]>,
}

fn image_color_cache() -> &'static Mutex<HashMap<PathBuf, CachedImageColor>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedImageColor>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

fn average_image_color(path: &str) -> Option<[u8; 3]> {
    let path_buf = PathBuf::from(path);
    let mtime = file_mtime(&path_buf)?;
    {
        let cache = image_color_cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(hit) = cache.get(&path_buf) {
            if hit.mtime == mtime {
                return hit.color;
            }
        }
    }
    let color = decode_average_image_color(&path_buf);
    image_color_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(path_buf, CachedImageColor { mtime, color });
    color
}

fn decode_average_image_color(path: &Path) -> Option<[u8; 3]> {
    let image = image::open(path).ok()?.to_rgb8();
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let step_x = (width / 32).max(1);
    let step_y = (height / 32).max(1);
    let mut r = 0u64;
    let mut g = 0u64;
    let mut b = 0u64;
    let mut n = 0u64;
    let mut y = 0;
    while y < height {
        let mut x = 0;
        while x < width {
            let pixel = image.get_pixel(x, y);
            r += pixel[0] as u64;
            g += pixel[1] as u64;
            b += pixel[2] as u64;
            n += 1;
            x += step_x;
        }
        y += step_y;
    }
    (n > 0).then_some([(r / n) as u8, (g / n) as u8, (b / n) as u8])
}

pub(super) fn overflow_text(issues: &[OverflowIssue]) -> String {
    match issues.len() {
        0 => String::new(),
        1 => "1 slide has lyrics that overflow the text box.".into(),
        n => format!("{n} slides have lyrics that overflow the text box."),
    }
}

pub(super) fn contrast_text(issues: &[ContrastIssue]) -> String {
    let warnings = issues.iter().filter(|issue| !issue.over_video).count();
    let advisory = issues.iter().filter(|issue| issue.over_video).count();
    match (warnings, advisory) {
        (0, 0) => String::new(),
        (0, 1) => "1 slide has lyrics over video: check contrast before the service.".into(),
        (0, n) => format!("{n} slides have lyrics over video: check contrast before the service."),
        (1, 0) => "1 slide has low text contrast.".into(),
        (n, 0) => format!("{n} slides have low text contrast."),
        (w, a) => format!(
            "{w} slide{} with low text contrast, and {a} over video to check.",
            if w == 1 { "" } else { "s" }
        ),
    }
}

pub(super) fn screen_text(issues: &[ScreenIssue]) -> String {
    match issues.len() {
        0 => String::new(),
        1 => issues[0].detail.clone(),
        n => format!("{n} screens are missing or disconnected."),
    }
}

/// Convert live displays into the slice `screen_issues` expects. Kept here so the
/// scan tests can build the same shape.
#[cfg(test)]
pub(super) fn displays_from_ids(ids: &[(u32, bool, crate::screens::DisplayKey)]) -> Vec<Display> {
    ids.iter()
        .map(|(id, main, key)| Display {
            id: *id,
            main: *main,
            rect: eframe::egui::Rect::from_min_size(
                eframe::egui::pos2(0.0, 0.0),
                eframe::egui::vec2(key.width as f32, key.height as f32),
            ),
            key: *key,
            monitor: None,
            name: None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::DisplayKey;
    use canticle_model::{Media, MediaType};

    fn look() -> Look {
        Look::default()
    }

    fn setup_with_display(id: u32) -> OutputSetup {
        OutputSetup {
            screens: vec![ScreenConfig {
                name: "Sanctuary".into(),
                display: Some(id),
                display_key: Some(DisplayKey {
                    vendor: 1,
                    model: 2,
                    serial: 3,
                    width: 1920,
                    height: 1080,
                    origin: None,
                }),
                ..ScreenConfig::default()
            }],
            looks: vec![look()],
            stage: Vec::new(),
        }
    }

    fn lyric_item(text: &str, style: &str, run: &str) -> Item {
        let mut item = Item::text(text);
        item.style = style.into();
        if let Some(lines) = item.lines.as_mut() {
            for line in lines {
                for run_item in &mut line.text {
                    run_item.style = run.into();
                }
            }
        }
        item
    }

    fn show_with_item(name: &str, item: Item, background: Option<Media>) -> Show {
        let mut show: Show = serde_json::from_value(serde_json::json!({
            "name": name,
            "category": "song",
            "settings": { "activeLayout": "layout" },
            "timestamps": { "created": 0 },
            "slides": {
                "slide": {
                    "group": "Verse",
                    "color": null,
                    "notes": "",
                    "settings": {},
                    "items": []
                }
            },
            "layouts": {
                "layout": {
                    "name": "Default",
                    "notes": "",
                    "slides": [{ "id": "slide", "background": background.as_ref().map(|_| "bg") }]
                }
            },
            "media": {}
        }))
        .unwrap();
        show.slides.get_mut("slide").unwrap().items.push(item);
        if let Some(media) = background {
            show.media.insert("bg".into(), media);
        }
        show
    }

    fn plan_for(show_id: &str) -> Project {
        serde_json::from_value(serde_json::json!({
            "name": "Sunday",
            "created": 0,
            "parent": "default",
            "shows": [{ "id": show_id }]
        }))
        .unwrap()
    }

    #[test]
    fn short_amazing_grace_fits_the_default_lyric_box() {
        let item = lyric_item(
            "Amazing grace, how sweet the sound",
            canticle_model::lyric_style::LYRIC_ITEM_STYLE,
            canticle_model::lyric_style::LYRIC_RUN_STYLE,
        );
        assert!(overflow_detail(&item).is_none());
    }

    #[test]
    fn a_packed_verse_overflows_a_short_box() {
        let packed = "Amazing grace, how sweet the sound\nThat saved a wretch like me\nI once was lost, but now am found\nWas blind, but now I see\n'Twas grace that taught my heart to fear\nAnd grace my fears relieved";
        let item = lyric_item(
            packed,
            "left:100px;top:140px;width:1720px;height:180px;",
            "font-family:Bebas Neue;font-size:124px;color:#FFFFFF;line-height:1.12;",
        );
        let detail = overflow_detail(&item).expect("packed verse overflows");
        assert!(detail.contains("overflow"));
    }

    #[test]
    fn shrink_to_fit_does_not_hide_overflow_the_renderer_still_draws() {
        let mut item = lyric_item(
            "Amazing grace, how sweet the sound\nThat saved a wretch like me\nI once was lost, but now am found\nWas blind, but now I see",
            "left:100px;top:140px;width:1720px;height:180px;",
            "font-family:Bebas Neue;font-size:124px;color:#FFFFFF;line-height:1.12;",
        );
        item.text_fit = Some("shrinkToFit".into());
        assert!(
            overflow_detail(&item).is_some(),
            "the renderer ignores text-fit, so overflow is judged at the stored size"
        );
    }

    #[test]
    fn auto_font_size_is_ignored_when_measuring_overflow() {
        let mut item = lyric_item(
            "Amazing grace, how sweet the sound",
            canticle_model::lyric_style::LYRIC_ITEM_STYLE,
            canticle_model::lyric_style::LYRIC_RUN_STYLE,
        );
        item.auto_font_size = Some(12.0);
        assert!(overflow_detail(&item).is_none());
        item.auto_font_size = Some(400.0);
        assert!(
            overflow_detail(&item).is_none(),
            "the renderer ignores auto_font_size"
        );
    }

    #[test]
    fn white_on_black_passes_contrast_and_grey_on_grey_fails() {
        assert!(contrast_ratio([255, 255, 255], [0, 0, 0]) > 4.5);
        assert!(contrast_ratio([120, 120, 120], [130, 130, 130]) < 4.5);
    }

    #[test]
    fn group_label_colours_are_not_treated_as_the_output_background() {
        let item = lyric_item(
            "Amazing grace, how sweet the sound",
            canticle_model::lyric_style::LYRIC_ITEM_STYLE,
            canticle_model::lyric_style::LYRIC_RUN_STYLE,
        );
        let mut show = show_with_item("Amazing Grace", item, None);
        show.slides.get_mut("slide").unwrap().color = Some("#f1c40f".into());
        show.slides.get_mut("slide").unwrap().settings.color = Some("#f1c40f".into());
        let plan = plan_for("amazing");
        let setup = OutputSetup {
            screens: vec![ScreenConfig::default()],
            looks: vec![look()],
            stage: Vec::new(),
        };
        let (_, contrast) =
            overflow_and_contrast(&plan, &[("amazing".into(), show)], &HashMap::new(), &setup);
        assert!(
            contrast.is_empty(),
            "white lyrics on the default black output must not be flagged because of a group colour"
        );
    }

    #[test]
    fn low_contrast_against_the_look_background_is_a_warning() {
        let item = lyric_item(
            "How Great Thou Art",
            canticle_model::lyric_style::LYRIC_ITEM_STYLE,
            "font-size:80px;color:#777777;",
        );
        let show = show_with_item("How Great Thou Art", item, None);
        let plan = plan_for("how-great");
        let mut grey_look = look();
        grey_look.bg_color = Some([0x88, 0x88, 0x88]);
        let setup = OutputSetup {
            screens: vec![ScreenConfig::default()],
            looks: vec![grey_look],
            stage: Vec::new(),
        };
        let (_, contrast) = overflow_and_contrast(
            &plan,
            &[("how-great".into(), show)],
            &HashMap::new(),
            &setup,
        );
        assert_eq!(contrast.len(), 1);
        assert!(!contrast[0].over_video);
        assert!(contrast_text(&contrast).contains("low text contrast"));
    }

    #[test]
    fn slide_template_is_ignored_the_way_rendering_ignores_it() {
        let packed = "Amazing grace, how sweet the sound\nThat saved a wretch like me\nI once was lost, but now am found\nWas blind, but now I see\n'Twas grace that taught my heart to fear";
        let item = lyric_item(
            packed,
            "left:100px;top:140px;width:1720px;height:800px;",
            "font-family:Bebas Neue;font-size:48px;color:#FFFFFF;line-height:1.12;",
        );
        let mut show = show_with_item("Amazing Grace", item, None);
        show.slides.get_mut("slide").unwrap().settings.template = Some("tiny".into());
        let mut tiny = crate::themes::text_item(
            100,
            140,
            1720,
            120,
            "center",
            "font-family:Bebas Neue;font-size:124px;color:#FFFFFF;line-height:1.12;",
            packed,
        );
        tiny.style = "left:100px;top:140px;width:1720px;height:120px;".into();
        let mut templates = HashMap::new();
        templates.insert(
            "tiny".into(),
            Template {
                name: "Tiny".into(),
                color: None,
                category: None,
                items: vec![tiny],
                extra: Default::default(),
            },
        );
        let plan = plan_for("amazing");
        let setup = OutputSetup {
            screens: vec![ScreenConfig::default()],
            looks: vec![look()],
            stage: Vec::new(),
        };
        let (overflow, _) = overflow_and_contrast(
            &plan,
            &[("amazing".into(), show.clone())],
            &templates,
            &setup,
        );
        assert!(
            overflow.is_empty(),
            "a slide template the output never applies must not create overflow"
        );

        show.settings.template = Some("tiny".into());
        let (overflow, _) =
            overflow_and_contrast(&plan, &[("amazing".into(), show)], &templates, &setup);
        assert!(
            !overflow.is_empty(),
            "the show template is what rendering applies"
        );
    }

    #[test]
    fn image_contrast_samples_are_cached_by_path_and_mtime() {
        let dir = std::env::temp_dir().join(format!(
            "canticle-pre-service-image-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("amazing-grace-still.png");
        let mut first = image::RgbImage::new(8, 8);
        for pixel in first.pixels_mut() {
            *pixel = image::Rgb([0, 0, 0]);
        }
        first.save(&path).unwrap();
        let path_str = path.to_string_lossy();
        assert_eq!(average_image_color(&path_str), Some([0, 0, 0]));
        assert_eq!(average_image_color(&path_str), Some([0, 0, 0]));

        let mut second = image::RgbImage::new(8, 8);
        for pixel in second.pixels_mut() {
            *pixel = image::Rgb([255, 255, 255]);
        }
        second.save(&path).unwrap();
        let later = std::time::SystemTime::now() + Duration::from_secs(2);
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(later).unwrap();
        assert_eq!(average_image_color(&path_str), Some([255, 255, 255]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lyrics_over_video_are_advisory_only() {
        let item = lyric_item(
            "Amazing grace, how sweet the sound",
            canticle_model::lyric_style::LYRIC_ITEM_STYLE,
            canticle_model::lyric_style::LYRIC_RUN_STYLE,
        );
        let show = show_with_item(
            "Amazing Grace",
            item,
            Some(Media {
                id: Some("bg".into()),
                name: Some("amazing-grace-loop.mp4".into()),
                path: Some("/media/amazing-grace-loop.mp4".into()),
                camera_group: None,
                media_type: Some(MediaType::Video),
                video_type: Some("background".into()),
                muted: None,
                media_loop: None,
                filters: None,
                base64: None,
                cloud: None,
                extra: Default::default(),
            }),
        );
        let plan = plan_for("amazing");
        let setup = OutputSetup {
            screens: vec![ScreenConfig::default()],
            looks: vec![look()],
            stage: Vec::new(),
        };
        let (_, contrast) =
            overflow_and_contrast(&plan, &[("amazing".into(), show)], &HashMap::new(), &setup);
        assert_eq!(contrast.len(), 1);
        assert!(contrast[0].over_video);
        let text = contrast_text(&contrast);
        assert!(text.contains("over video"));
        assert!(!text.to_lowercase().contains("audience"));
    }

    #[test]
    fn a_disconnected_projector_is_reported_and_a_window_is_not() {
        let setup = setup_with_display(42);
        let control = DisplayKey {
            vendor: 9,
            model: 9,
            serial: 9,
            width: 1512,
            height: 982,
            origin: None,
        };
        let only_control = displays_from_ids(&[(1, true, control)]);
        let issues = screen_issues(&setup, &only_control);
        assert_eq!(issues.len(), 1);
        assert!(issues[0].detail.contains("not connected"));

        let projector = DisplayKey {
            vendor: 1,
            model: 2,
            serial: 3,
            width: 1920,
            height: 1080,
            origin: None,
        };
        let connected = displays_from_ids(&[(1, true, control), (42, false, projector)]);
        assert!(screen_issues(&setup, &connected).is_empty());

        let window = OutputSetup {
            screens: vec![ScreenConfig {
                name: "Lobby".into(),
                display: None,
                ..ScreenConfig::default()
            }],
            looks: vec![look()],
            stage: Vec::new(),
        };
        assert!(screen_issues(&window, &only_control).is_empty());
    }

    #[test]
    fn no_audience_screen_is_missing() {
        let issues = screen_issues(&OutputSetup::default(), &[]);
        assert_eq!(issues.len(), 1);
        assert!(issues[0].detail.contains("No audience screen"));
    }

    #[test]
    fn backup_age_text_covers_missing_fresh_and_stale() {
        assert_eq!(
            backup_text(&BackupAge { age: None }),
            "No library backup yet."
        );
        assert!(BackupAge { age: None }.is_stale());
        let fresh = BackupAge {
            age: Some(Duration::from_secs(90)),
        };
        assert!(!fresh.is_stale());
        assert_eq!(backup_text(&fresh), "Last backup was 1 minute ago.");
        let stale = BackupAge {
            age: Some(BACKUP_STALE),
        };
        assert!(stale.is_stale());
        assert_eq!(backup_text(&stale), "Last backup was 20 hours ago.");
    }

    #[test]
    fn scan_reads_backup_age_from_disk_once() {
        let dir = std::env::temp_dir().join(format!(
            "canticle-pre-service-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let paths = DataPaths {
            config_dir: dir.clone(),
            data_dir: dir.clone(),
        };
        assert!(backup_age(&paths).age.is_none());
        crate::library_actions::initialize(&paths).unwrap();
        canticle_store::backup::create_backup(&paths, canticle_store::backup::BackupReason::Manual)
            .unwrap();
        let age = backup_age(&paths);
        assert!(age.age.is_some_and(|age| age < Duration::from_secs(60)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

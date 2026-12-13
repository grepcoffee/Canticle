//! Styled slide text on a fixed 1920×1080 logical canvas, uniformly fitted and centered
//! in the callback rectangle. Use a distinct, stable resource key for every preview/output.
//!
//! Supports text items (including legacy items with lines and no type), box geometry,
//! wrapping, per-line alignment and per-run RGB hex color, size, font family, weight, italic and
//! single underline, line height, box-level offset text shadows and styled item/line fills.
//! Missing geometry defaults to the full canvas; explicit zero or
//! invalid boxes are skipped. Default text is white, 100px, horizontally/vertically centered.
//! Images, cropping, shapes, CSS transforms, text-fit/auto-sizing, animation and
//! dynamic-item evaluation are not implemented here. Non-text item types are skipped.

use std::collections::HashMap;

use canticle_model::{Item, ItemType};
use canticle_styles::{declaration, first_font_family, parse_hex_color, BoxStyle};
use egui_wgpu::{CallbackResources, CallbackTrait, ScreenDescriptor};
use glyphon::{
    cosmic_text::{Align, UnderlineStyle},
    Attrs, Buffer, Cache, Color, CustomGlyph, Family, FontSystem, Metrics, Resolution, Shaping,
    Style, SwashCache, TextArea, TextAtlas, TextBounds, TextRenderer, Viewport, Weight, Wrap,
};

mod decorations;
pub mod words;

const CANVAS: [f32; 2] = [1920.0, 1080.0];
const FONT_SIZE: f32 = 100.0;

struct SceneResources {
    format: wgpu::TextureFormat,
    swash: SwashCache,
    atlas: TextAtlas,
    viewport: Viewport,
    renderer: TextRenderer,
    ready: bool,
}

impl SceneResources {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let cache = Cache::new(device);
        let mut atlas = TextAtlas::with_color_mode(
            device,
            queue,
            &cache,
            format,
            crate::glyph_color_mode(format),
        );
        let viewport = Viewport::new(device, &cache);
        let renderer =
            TextRenderer::new(&mut atlas, device, wgpu::MultisampleState::default(), None);
        Self {
            format,
            swash: SwashCache::new(),
            atlas,
            viewport,
            renderer,
            ready: false,
        }
    }
}

// Font discovery is shared across all simultaneous slide surfaces. GPU buffers
// remain per surface so prepare calls cannot clobber each other's geometry.
struct SceneResourceMap {
    font_system: FontSystem,
    surfaces: HashMap<u64, SceneResources>,
}

impl Default for SceneResourceMap {
    fn default() -> Self {
        Self {
            font_system: crate::lyric_fonts::font_system(),
            surfaces: HashMap::new(),
        }
    }
}

/// Drop the text renderer, font cache and atlas belonging to a retired surface.
pub(crate) fn release(resources: &mut CallbackResources, key: u64) {
    if let Some(all) = resources.get_mut::<SceneResourceMap>() {
        all.surfaces.remove(&key);
    }
}

/// A slide's styled text layer. `size_px` is the physical size of the callback rectangle,
/// not the whole window. Custom show resolutions currently require caller normalization
/// to 1920×1080. Each simultaneously painted surface must use a different `resource_key`.
pub struct SceneOutputCallback {
    pub resource_key: u64,
    pub items: Vec<Item>,
    pub format: wgpu::TextureFormat,
    pub size_px: [u32; 2],
}

fn alignment(style: &str) -> Align {
    match declaration(style, "text-align").unwrap_or(style.trim()) {
        "left" | "start" => Align::Left,
        "right" | "end" => Align::Right,
        "justify" => Align::Justified,
        _ => Align::Center,
    }
}

fn styled_attrs<'a>(style: &'a str, mut attrs: Attrs<'a>) -> Attrs<'a> {
    let size = declaration(style, "font-size")
        .and_then(|value| value.strip_suffix("px"))
        .and_then(|value| value.trim().parse::<f32>().ok())
        .filter(|n| *n > 0.0 && *n <= 10000.0);
    let line_height = declaration(style, "line-height");
    if size.is_some() || line_height.is_some() {
        let inherited = attrs
            .metrics_opt
            .map(Metrics::from)
            .unwrap_or(Metrics::new(FONT_SIZE, FONT_SIZE * 1.2));
        let size = size.unwrap_or(inherited.font_size);
        let height = line_height
            .and_then(|value| {
                let height = if let Some(px) = value.strip_suffix("px") {
                    px.trim().parse::<f32>().ok()?
                } else {
                    value.parse::<f32>().ok()? * size
                };
                (height > 0.0 && height <= 10000.0).then_some(height)
            })
            .unwrap_or(size * inherited.line_height / inherited.font_size);
        attrs = attrs.metrics(Metrics::new(size, height));
    }
    // The shared hex parser slices byte offsets, so validate a potentially malformed
    // Unicode color token before passing it through that parser.
    if let Some(color) = declaration(style, "color").filter(|value| value.is_ascii()) {
        if let Some([r, g, b]) = parse_hex_color(&format!("color:{color}")) {
            attrs = attrs.color(Color::rgb(r, g, b));
        }
    }
    let family = declaration(style, "font-family");
    if let Some(families) = family {
        let family = match first_font_family(families) {
            "serif" => Some(Family::Serif),
            "sans-serif" => Some(Family::SansSerif),
            "monospace" => Some(Family::Monospace),
            "" => None,
            name => Some(Family::Name(name)),
        };
        if let Some(family) = family {
            attrs = attrs.family(family);
        }
    }
    if let Some(weight) = declaration(style, "font-weight") {
        attrs = attrs.weight(match weight {
            "bold" | "bolder" => Weight::BOLD,
            "normal" => Weight::NORMAL,
            _ => Weight(weight.parse::<u16>().unwrap_or(400).clamp(1, 1000)),
        });
    }
    if let Some(style) = declaration(style, "font-style") {
        attrs = attrs.style(match style {
            "italic" => Style::Italic,
            "oblique" => Style::Oblique,
            _ => Style::Normal,
        });
    }
    if let Some(decoration) =
        declaration(style, "text-decoration-line").or_else(|| declaration(style, "text-decoration"))
    {
        attrs = attrs.underline(if decoration.split_whitespace().any(|s| s == "underline") {
            UnderlineStyle::Single
        } else {
            UnderlineStyle::None
        });
    }
    if let Some(spacing) = declaration(style, "letter-spacing") {
        let font_size = attrs
            .metrics_opt
            .map(Metrics::from)
            .map_or(FONT_SIZE, |m| m.font_size);
        let em = if spacing == "normal" {
            Some(0.0)
        } else if let Some(value) = spacing.strip_suffix("em") {
            value.trim().parse::<f32>().ok()
        } else if let Some(value) = spacing.strip_suffix("px") {
            value.trim().parse::<f32>().ok().map(|px| px / font_size)
        } else {
            None
        };
        if let Some(em) = em.filter(|em| em.is_finite() && em.abs() <= 2.0) {
            attrs = attrs.letter_spacing(em);
        }
    }
    attrs
}

fn resolve_family<'a>(attrs: Attrs<'a>, families: Option<&str>) -> Attrs<'a> {
    if let Some((family, weight)) = families.and_then(crate::lyric_fonts::resolve_font) {
        attrs.family(Family::Name(family)).weight(weight)
    } else {
        attrs
    }
}

/// Supports a single CSS shadow with two offsets and an opaque hex color.
fn text_shadow(style: &str) -> Option<(f32, f32, Color)> {
    let mut tokens = declaration(style, "text-shadow")?.split_whitespace();
    let offset = |value: &str| {
        let pixels = value
            .strip_suffix("px")
            .unwrap_or(value)
            .parse::<f32>()
            .ok()?;
        pixels.is_finite().then_some(pixels)
    };
    let x = offset(tokens.next()?)?;
    let y = offset(tokens.next()?)?;
    let color = tokens.next()?.strip_prefix('#')?;
    if tokens.next().is_some() || !color.is_ascii() {
        return None;
    }
    let [r, g, b] = parse_hex_color(&format!("color:#{color}"))?;
    Some((x, y, Color::rgb(r, g, b)))
}

struct PreparedText {
    buffer: Buffer,
    /// A text-shadow copy of a line, drawn under it (`words` skips these).
    shadow: bool,
    left: f32,
    top: f32,
    bounds: TextBounds,
    decorations: Vec<CustomGlyph>,
}

// Glyphon 0.12 renders glyphs but doesn't draw cosmic-text's decoration spans. Feed
// solid underline masks through its custom-glyph path using actual shaped font metrics.
fn underlines(buffer: &Buffer, scale: f32) -> Vec<CustomGlyph> {
    let mut result = Vec::new();
    for run in buffer.layout_runs() {
        for span in run.decorations {
            if span.data.text_decoration.underline == UnderlineStyle::None {
                continue;
            }
            let metrics = span.data.underline_metrics;
            for glyph in &run.glyphs[span.glyph_range.clone()] {
                if glyph.w <= 0.0 {
                    continue;
                }
                result.push(CustomGlyph {
                    id: 0,
                    left: glyph.x,
                    top: run.line_y - metrics.offset * glyph.font_size,
                    width: glyph.w,
                    height: (metrics.thickness * glyph.font_size).max(1.0 / scale),
                    color: glyph.color_opt,
                    snap_to_physical_pixel: true,
                    metadata: 0,
                });
            }
        }
    }
    result
}

fn prepare_items(
    items: &[Item],
    fonts: &mut FontSystem,
    size: [u32; 2],
) -> (f32, Vec<PreparedText>) {
    let scale = (size[0] as f32 / CANVAS[0]).min(size[1] as f32 / CANVAS[1]);
    if scale <= 0.0 {
        return (1.0, Vec::new());
    }
    let origin = [
        (size[0] as f32 - CANVAS[0] * scale) / 2.0,
        (size[1] as f32 - CANVAS[1] * scale) / 2.0,
    ];
    let mut prepared = Vec::new();
    for item in items {
        if !matches!(item.item_type, None | Some(ItemType::Text)) {
            continue;
        }
        let lines = item.lines.as_deref().unwrap_or_default();
        // The shared parser preserves unsupported CSS as extra declarations. Reject
        // explicit malformed geometry instead of silently placing it at the origin.
        if ["left", "top", "width", "height"].iter().any(|property| {
            declaration(&item.style, property).is_some_and(|value| {
                value
                    .strip_suffix("px")
                    .and_then(|v| v.trim().parse::<f64>().ok())
                    .is_none_or(|v| !v.is_finite())
            })
        }) {
            continue;
        }
        let mut box_style = BoxStyle::parse(&item.style);
        if declaration(&item.style, "width").is_none() {
            box_style.width = CANVAS[0] as f64;
        }
        if declaration(&item.style, "height").is_none() {
            box_style.height = CANVAS[1] as f64;
        }
        let [x, y, width, height] = [
            box_style.left,
            box_style.top,
            box_style.width,
            box_style.height,
        ]
        .map(|v| v as f32);
        if ![x, y, width, height].iter().all(|v| v.is_finite()) || width <= 0.0 || height <= 0.0 {
            continue;
        }
        let left = origin[0] + x * scale;
        let top = origin[1] + y * scale;
        let rect =
            egui::Rect::from_min_size(egui::pos2(left, top), egui::vec2(width, height) * scale);
        let canvas = egui::Rect::from_min_size(
            egui::pos2(origin[0], origin[1]),
            egui::vec2(CANVAS[0], CANVAS[1]) * scale,
        );
        let clip = rect.intersect(canvas);
        let clip_bounds = |rect: egui::Rect| TextBounds {
            left: rect.left().ceil() as i32,
            top: rect.top().ceil() as i32,
            right: rect.right().floor() as i32,
            bottom: rect.bottom().floor() as i32,
        };
        if let Some(color) = decorations::background(&item.style) {
            let radius = declaration(&item.style, "border-radius")
                .and_then(decorations::pixels)
                .unwrap_or(0.0);
            let mut decorations = Vec::new();
            decorations::fill(&mut decorations, rect, clip, color, radius * scale, scale);
            if !decorations.is_empty() {
                // Round outward: a thin rule or frame edge (5px on the canvas is ~1px on a
                // thumbnail) would otherwise round to nothing. `fill` already clips tiles.
                let outward = TextBounds {
                    left: clip.left().floor() as i32,
                    top: clip.top().floor() as i32,
                    right: clip.right().ceil() as i32,
                    bottom: clip.bottom().ceil() as i32,
                };
                prepared.push(PreparedText {
                    shadow: false,
                    buffer: Buffer::new(fonts, Metrics::new(FONT_SIZE, FONT_SIZE * 1.2)),
                    left: 0.0,
                    top: 0.0,
                    bounds: outward,
                    decorations,
                });
            }
        }

        let [pad_top, pad_right, pad_bottom, pad_left] = decorations::padding(&item.style);
        let left = left + pad_left * scale;
        let top = top + pad_top * scale;
        let width = width - pad_left - pad_right;
        let height = height - pad_top - pad_bottom;
        if lines.is_empty() || width <= 0.0 || height <= 0.0 {
            continue;
        }
        let text_rect =
            egui::Rect::from_min_size(egui::pos2(left, top), egui::vec2(width, height) * scale);
        let bounds = clip_bounds(text_rect.intersect(clip));
        if bounds.right <= bounds.left || bounds.bottom <= bounds.top {
            continue;
        }
        let base = styled_attrs(
            &item.style,
            Attrs::new()
                .color(Color::rgb(255, 255, 255))
                .metrics(Metrics::new(FONT_SIZE, FONT_SIZE * 1.2)),
        );
        let box_family = declaration(&item.style, "font-family");
        let shadow = text_shadow(&item.style);
        let mut line_buffers = Vec::new();
        let mut total_height = 0.0;
        for line in lines {
            let mut shape_line = |shadow_color| {
                let mut buffer = Buffer::new(
                    fonts,
                    base.metrics_opt
                        .map(Metrics::from)
                        .unwrap_or(Metrics::new(FONT_SIZE, FONT_SIZE * 1.2)),
                );
                buffer.set_size(Some(width), None);
                buffer.set_wrap(Wrap::WordOrGlyph);
                let attrs = |style| {
                    let family = declaration(style, "font-family").or(box_family);
                    let attrs = resolve_family(styled_attrs(style, base.clone()), family);
                    if let Some(color) = shadow_color {
                        attrs.color(color)
                    } else {
                        attrs
                    }
                };
                buffer.set_rich_text(
                    line.text
                        .iter()
                        .map(|run| (run.value.as_str(), attrs(&run.style))),
                    &attrs(""),
                    Shaping::Advanced,
                    Some(alignment(&line.align)),
                );
                buffer.shape_until_scroll(fonts, false);
                buffer
            };
            let buffer = shape_line(None);
            let line_height = buffer
                .layout_runs()
                .map(|run| run.line_top + run.line_height)
                .last()
                .unwrap_or(FONT_SIZE * 1.2);
            let shadow_buffer = shadow.map(|(_, _, color)| shape_line(Some(color)));
            line_buffers.push((
                buffer,
                shadow_buffer,
                total_height,
                decorations::background(&line.align),
            ));
            total_height += line_height;
        }
        let spare = (height - total_height).max(0.0);
        let vertical = item.align.as_deref().unwrap_or("");
        let vertical = declaration(vertical, "align-items").unwrap_or(vertical.trim());
        let offset = match vertical {
            "start" | "top" | "flex-start" => 0.0,
            "end" | "bottom" | "flex-end" => spare,
            _ => spare / 2.0,
        };
        // Paint every bar before shadows and glyphs. Bars follow actual wrapped
        // rows and use their shaped widths, so short lines don't create wide boxes.
        let mut bars = Vec::new();
        for (buffer, _, line_y, color) in &line_buffers {
            let Some(color) = color else { continue };
            for row in buffer.layout_runs().filter(|row| !row.glyphs.is_empty()) {
                let x = row
                    .glyphs
                    .iter()
                    .map(|glyph| glyph.x)
                    .fold(f32::INFINITY, f32::min);
                let font_size = row
                    .glyphs
                    .iter()
                    .map(|glyph| glyph.font_size)
                    .fold(0.0, f32::max);
                let height = (font_size * 1.08).min((row.line_height - 4.0).max(0.0));
                let bar_top = row.line_top + (row.line_height - height) / 2.0;
                let bar = egui::Rect::from_min_size(
                    egui::pos2(
                        left + (x - 16.0) * scale,
                        top + (offset + line_y + bar_top) * scale,
                    ),
                    egui::vec2(row.line_w + 32.0, height) * scale,
                );
                decorations::fill(
                    &mut bars,
                    bar,
                    text_rect.intersect(clip),
                    *color,
                    0.0,
                    scale,
                );
            }
        }
        if !bars.is_empty() {
            prepared.push(PreparedText {
                shadow: false,
                buffer: Buffer::new(fonts, Metrics::new(FONT_SIZE, FONT_SIZE * 1.2)),
                left: 0.0,
                top: 0.0,
                bounds,
                decorations: bars,
            });
        }
        if let Some((x, y, _)) = shadow {
            for (_, shadow, line_y, _) in &mut line_buffers {
                if let Some(buffer) = shadow.take() {
                    prepared.push(PreparedText {
                        shadow: true,
                        buffer,
                        left: left + x * scale,
                        top: top + (offset + *line_y + y) * scale,
                        bounds,
                        decorations: Vec::new(),
                    });
                }
            }
        }
        for (buffer, _, line_y, _) in line_buffers {
            let decorations = underlines(&buffer, scale);
            prepared.push(PreparedText {
                shadow: false,
                buffer,
                left,
                top: top + (offset + line_y) * scale,
                bounds,
                decorations,
            });
        }
    }
    (scale, prepared)
}

impl CallbackTrait for SceneOutputCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen: &ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        callback_resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let all = callback_resources
            .entry::<SceneResourceMap>()
            .or_insert_with(SceneResourceMap::default);
        let resources = all
            .surfaces
            .entry(self.resource_key)
            .or_insert_with(|| SceneResources::new(device, queue, self.format));
        if resources.format != self.format {
            *resources = SceneResources::new(device, queue, self.format);
        }
        resources.ready = false;
        resources.viewport.update(
            queue,
            Resolution {
                width: self.size_px[0].max(1),
                height: self.size_px[1].max(1),
            },
        );
        let (scale, prepared) = prepare_items(&self.items, &mut all.font_system, self.size_px);
        // All buffers and decoration lists stay alive until this single prepare completes.
        // Preparing once per item would replace the renderer's vertices and lose earlier items.
        resources.ready = resources
            .renderer
            .prepare_with_custom(
                device,
                queue,
                &mut all.font_system,
                &mut resources.atlas,
                &resources.viewport,
                prepared.iter().map(|text| TextArea {
                    buffer: &text.buffer,
                    left: text.left,
                    top: text.top,
                    scale,
                    bounds: text.bounds,
                    default_color: Color::rgb(255, 255, 255),
                    custom_glyphs: &text.decorations,
                }),
                &mut resources.swash,
                |request| Some(decorations::rasterize(request)),
            )
            .is_ok();
        resources.atlas.trim();
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        callback_resources: &CallbackResources,
    ) {
        let Some(resources) = callback_resources
            .get::<SceneResourceMap>()
            .and_then(|all| all.surfaces.get(&self.resource_key))
        else {
            return;
        };
        if resources.ready && resources.format == self.format {
            let _ = resources
                .renderer
                .render(&resources.atlas, &resources.viewport, pass);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpu() -> (wgpu::Device, wgpu::Queue) {
        let instance = crate::test_instance();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
            .expect("native GPU adapter required for scene readback tests");
        #[cfg(target_os = "macos")]
        assert_eq!(adapter.get_info().backend, wgpu::Backend::Metal);
        eprintln!("scene_paint readback adapter: {:?}", adapter.get_info());
        pollster::block_on(adapter.request_device(&Default::default())).expect("GPU device")
    }

    fn item(text: &str, geometry: &str, style: &str) -> Item {
        let mut item = Item::text(text);
        item.style = geometry.into();
        item.align = Some("align-items: flex-start;".into());
        let line = &mut item.lines.as_mut().unwrap()[0];
        line.align = "text-align:left;".into();
        line.text[0].style = style.into();
        item
    }

    fn callback(key: u64, items: Vec<Item>, size_px: [u32; 2]) -> SceneOutputCallback {
        SceneOutputCallback {
            resource_key: key,
            items,
            size_px,
            format: wgpu::TextureFormat::Rgba8Unorm,
        }
    }

    fn prepare(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        callback: &SceneOutputCallback,
        resources: &mut CallbackResources,
    ) {
        let screen = ScreenDescriptor {
            size_in_pixels: callback.size_px,
            pixels_per_point: 1.0,
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        let extra = callback.prepare(device, queue, &screen, &mut encoder, resources);
        queue.submit(extra.into_iter().chain(Some(encoder.finish())));
        assert!(
            resources.get::<SceneResourceMap>().unwrap().surfaces[&callback.resource_key].ready,
            "glyphon preparation failed"
        );
    }

    fn render(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        callback: &SceneOutputCallback,
        resources: &mut CallbackResources,
    ) -> Vec<u8> {
        prepare(device, queue, callback, resources);
        paint_output(
            device,
            queue,
            callback,
            resources,
            callback.size_px[0],
            callback.size_px[1],
        )
    }

    // Return ink bounds and count for one RGB channel, excluding antialiasing fringes.
    fn ink(pixels: &[u8], width: u32, channel: usize) -> ([u32; 4], usize) {
        let mut bounds = [u32::MAX, u32::MAX, 0, 0];
        let mut count = 0;
        for (i, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
            if pixel[channel] < 64 || pixel[3] < 64 {
                continue;
            }
            let (x, y) = (i as u32 % width, i as u32 / width);
            bounds[0] = bounds[0].min(x);
            bounds[1] = bounds[1].min(y);
            bounds[2] = bounds[2].max(x);
            bounds[3] = bounds[3].max(y);
            count += 1;
        }
        assert!(
            count > 20,
            "missing channel {channel} glyphs ({count} pixels)"
        );
        (bounds, count)
    }
    fn paint_output(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        callback: &SceneOutputCallback,
        callback_resources: &CallbackResources,
        width: u32,
        height: u32,
    ) -> Vec<u8> {
        let format = callback.format;
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("scene_paint readback target"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (width * 4 * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let info = egui::PaintCallbackInfo {
                viewport: egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width as f32, height as f32),
                ),
                clip_rect: egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width as f32, height as f32),
                ),
                pixels_per_point: 1.0,
                screen_size_px: [width, height],
            };
            // `paint`'s signature demands `&mut wgpu::RenderPass<'static>`; `egui_wgpu::Renderer`
            // achieves this internally via `RenderPass::forget_lifetime()` - do the same here to
            // drive the callback exactly as the real renderer would.
            let mut pass = pass.forget_lifetime();
            callback.paint(info, &mut pass, callback_resources);
        }
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: Some(height),
                },
            },
            size,
        );
        let submission = queue.submit(Some(encoder.finish()));
        let (tx, rx) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                tx.send(result).unwrap();
            });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(std::time::Duration::from_secs(10)),
            })
            .expect("GPU completed");
        rx.recv_timeout(std::time::Duration::from_secs(10))
            .expect("map callback")
            .expect("readback map");
        let pixels = readback
            .slice(..)
            .get_mapped_range()
            .expect("mapped pixel range");
        let result = pixels.to_vec();
        drop(pixels);
        readback.unmap();
        result
    }

    #[test]
    fn metal_multiple_items_preserve_box_placement_and_run_colors() {
        let (device, queue) = gpu();
        let mut first = item(
            "RED ",
            "left:192px;top:108px;width:700px;height:300px;",
            "font-size:120px;color:#f00;",
        );
        let mut second_run = first.lines.as_ref().unwrap()[0].text[0].clone();
        second_run.value = "GREEN".into();
        second_run.style =
            "font-size:80px;color:#0f0;font-family:monospace;font-weight:bold;font-style:italic;"
                .into();
        first.lines.as_mut().unwrap()[0].text.push(second_run);
        let second = item(
            "BLUE",
            "left:1100px;top:650px;width:500px;height:220px;",
            "font-size:130px;color:#00f;",
        );
        let cb = callback(1, vec![first, second], [960, 540]);
        let pixels = render(&device, &queue, &cb, &mut CallbackResources::new());
        let (red, _) = ink(&pixels, 960, 0);
        let (green, _) = ink(&pixels, 960, 1);
        let (blue, _) = ink(&pixels, 960, 2);
        assert!(
            red[0] >= 96 && red[2] < 446 && red[1] >= 54 && red[3] < 204,
            "red: {red:?}"
        );
        assert!(
            green[0] > red[2] && green[2] < 446 && green[1] >= 54 && green[3] < 204,
            "green: {green:?}"
        );
        assert!(
            blue[0] >= 550 && blue[2] < 800 && blue[1] >= 325 && blue[3] < 435,
            "blue: {blue:?}"
        );
        assert!(
            red[3] - red[1] > green[3] - green[1],
            "per-run font sizes must differ"
        );
        // Pure primary colors should never introduce another channel.
        assert!(pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] > 64)
            .all(|p| p[..3].iter().filter(|&&v| v > 10).count() == 1));
    }

    #[test]
    fn metal_canvas_scales_uniformly_and_centers_in_letterbox() {
        let (device, queue) = gpu();
        let text = item(
            "Scale",
            "left:400px;top:200px;width:800px;height:300px;",
            "font-size:160px;color:#f00;",
        );
        let mut cb = callback(2, vec![text], [1920, 1080]);
        let mut resources = CallbackResources::new();
        let full = render(&device, &queue, &cb, &mut resources);
        cb.size_px = [960, 540];
        let half = render(&device, &queue, &cb, &mut resources);
        cb.size_px = [960, 960];
        let square = render(&device, &queue, &cb, &mut resources);
        let (a, count_a) = ink(&full, 1920, 0);
        let (b, count_b) = ink(&half, 960, 0);
        let (c, _) = ink(&square, 960, 0);
        for i in 0..4 {
            assert!(
                (a[i] as f32 * 0.5 - b[i] as f32).abs() <= 2.0,
                "full {a:?}, half {b:?}"
            );
        }
        assert!((count_a as f32 / count_b as f32 - 4.0).abs() < 0.6);
        assert_eq!(c, [b[0], b[1] + 210, b[2], b[3] + 210]);
    }

    #[test]
    fn metal_surface_resources_survive_other_prepares_and_release() {
        let (device, queue) = gpu();
        let a = callback(
            11,
            vec![item(
                "FIRST",
                "left:100px;top:100px;width:800px;height:300px;",
                "font-size:140px;color:#f00;",
            )],
            [960, 540],
        );
        let mut b = callback(
            22,
            vec![item(
                "SECOND",
                "left:1000px;top:600px;width:800px;height:300px;",
                "font-size:140px;color:#00f;",
            )],
            [1920, 1080],
        );
        let mut resources = CallbackResources::new();
        let expected_a = render(&device, &queue, &a, &mut resources);
        let expected_b = render(&device, &queue, &b, &mut resources);
        // Egui prepares every callback before it paints any callback.
        let actual_a = paint_output(&device, &queue, &a, &resources, 960, 540);
        assert_eq!(
            actual_a, expected_a,
            "another surface's preparation replaced A"
        );
        ink(&expected_b, 1920, 2);
        release(&mut resources, a.resource_key);
        assert!(!resources
            .get::<SceneResourceMap>()
            .unwrap()
            .surfaces
            .contains_key(&a.resource_key));
        assert!(paint_output(&device, &queue, &a, &resources, 960, 540)
            .iter()
            .all(|v| *v == 0));
        assert_eq!(
            paint_output(&device, &queue, &b, &resources, 1920, 1080),
            expected_b
        );
        b.items.clear();
        assert!(
            render(&device, &queue, &b, &mut resources)
                .iter()
                .all(|v| *v == 0),
            "empty scene retained stale text"
        );
        // A retired key may be reused and must rebuild clean resources.
        assert_eq!(render(&device, &queue, &a, &mut resources), expected_a);
    }

    #[test]
    fn metal_underlines_add_solid_run_colored_pixels_and_clip_to_box() {
        let (device, queue) = gpu();
        // A tall box first, so the whole underline is visible whatever the face's metrics.
        let text = item(
            "Underline",
            "left:200px;top:200px;width:500px;height:300px;",
            "font-size:100px;color:#0f0;",
        );
        let mut cb = callback(3, vec![text], [1920, 1080]);
        let mut resources = CallbackResources::new();
        let plain = render(&device, &queue, &cb, &mut resources);
        cb.items[0].lines.as_mut().unwrap()[0].text[0]
            .style
            .push_str("text-decoration:underline;");
        let decorated = render(&device, &queue, &cb, &mut resources);
        let (bounds, count) = ink(&decorated, 1920, 1);
        let (plain_bounds, plain_count) = ink(&plain, 1920, 1);
        assert!(
            count > plain_count + 200,
            "underline did not add visible pixels: plain {plain_count}, decorated {count}, bounds {bounds:?}"
        );
        assert!(
            bounds[0] >= 200 && bounds[2] < 700 && bounds[1] >= 200 && bounds[3] < 500,
            "{bounds:?}"
        );
        assert!(
            bounds[3] > plain_bounds[3],
            "underline must extend below the glyphs: {bounds:?} vs {plain_bounds:?}"
        );
        assert!(decorated
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[0] == 0 && p[2] == 0));
        // A box ending just above the underline's bottom row must clip it there.
        let bottom = bounds[3] - 1;
        cb.items[0].style = format!(
            "left:200px;top:200px;width:500px;height:{}px;",
            bottom - 200
        );
        let clipped = render(&device, &queue, &cb, &mut resources);
        let (clipped_bounds, clipped_count) = ink(&clipped, 1920, 1);
        assert!(
            clipped_bounds[3] < bottom && clipped_count < count,
            "short box must clip the underline, taller box must expose it: {clipped_bounds:?} {clipped_count} vs {bounds:?} {count}"
        );
    }

    #[test]
    fn metal_item_fill_respects_alpha_padding_and_rounded_corners() {
        let (device, queue) = gpu();
        let text = item(
            "White text",
            "left:400px;top:600px;width:1120px;height:250px;background-color:#000000B3;border-radius:40px;padding:36px;",
            "font-size:76px;color:#fff;",
        );
        let cb = callback(4, vec![text], [960, 540]);
        let pixels = render(&device, &queue, &cb, &mut CallbackResources::new());
        let pixel = |x: usize, y: usize| &pixels[(y * 960 + x) * 4..(y * 960 + x) * 4 + 4];
        assert_eq!(pixel(200, 300), &[0, 0, 0, 0]);
        assert_eq!(pixel(205, 360), &[0, 0, 0, 179]);
        assert_eq!(pixel(480, 424), &[0, 0, 0, 179]);
        assert_eq!(pixel(760, 360), &[0, 0, 0, 0]);
        let (bounds, _) = ink(&pixels, 960, 0);
        assert!(
            bounds[0] >= 218 && bounds[1] >= 318,
            "text escaped padding {bounds:?}"
        );
    }

    #[test]
    fn metal_line_fills_follow_each_rows_width_with_a_gap() {
        let (device, queue) = gpu();
        let mut text = item(
            "A much wider line",
            "left:160px;top:700px;width:1600px;height:300px;",
            "font-size:80px;line-height:1.5;color:#fff;",
        );
        let lines = text.lines.as_mut().unwrap();
        lines[0].align = "text-align:center;background-color:black;".into();
        let mut short = lines[0].clone();
        short.text[0].value = "Short".into();
        lines.push(short);
        let cb = callback(5, vec![text], [960, 540]);
        let pixels = render(&device, &queue, &cb, &mut CallbackResources::new());
        let black_width = |y: usize| {
            pixels[y * 960 * 4..(y + 1) * 960 * 4]
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|pixel| **pixel == [0, 0, 0, 255])
                .count()
        };
        assert!(black_width(361) > black_width(421) * 2);
        assert!(black_width(421) > 40);
        assert_eq!(black_width(406), 0);
    }

    #[test]
    fn wrapping_alignment_and_invalid_items_use_shaped_layout() {
        let mut fonts = FontSystem::new();
        let mut text = item(
            "one two three four five six",
            "left:100px;top:200px;width:300px;height:700px;",
            "font-size:90px;",
        );
        let (_, prepared) = prepare_items(&[text.clone()], &mut fonts, [1920, 1080]);
        assert!(
            prepared[0].buffer.layout_runs().count() >= 3,
            "text must wrap within its item box"
        );
        assert_eq!(prepared[0].top, 200.0);
        text.lines.as_mut().unwrap()[0].text[0].value = "Hi".into();
        let mut lefts = Vec::new();
        for align in ["left", "center", "right"] {
            text.lines.as_mut().unwrap()[0].align = format!("text-align:{align};");
            let (_, prepared) = prepare_items(&[text.clone()], &mut fonts, [1920, 1080]);
            lefts.push(prepared[0].buffer.layout_runs().next().unwrap().glyphs[0].x);
        }
        assert!(lefts[0] < lefts[1] && lefts[1] < lefts[2], "{lefts:?}");
        text.style = "width:0px;height:100px;".into();
        assert!(prepare_items(&[text.clone()], &mut fonts, [1920, 1080])
            .1
            .is_empty());
        text.style = "width:NaNpx;height:100px;".into();
        assert!(prepare_items(&[text.clone()], &mut fonts, [1920, 1080])
            .1
            .is_empty());
        text.style.clear();
        text.item_type = Some(ItemType::Media);
        assert!(prepare_items(&[text], &mut fonts, [1920, 1080])
            .1
            .is_empty());
    }

    #[test]
    fn letter_spacing_reads_em_and_px() {
        let spacing = |style| {
            styled_attrs(style, Attrs::new())
                .letter_spacing_opt
                .map(|s| s.0)
        };
        assert_eq!(spacing("letter-spacing:0.3em"), Some(0.3));
        assert_eq!(spacing("font-size:100px;letter-spacing:20px"), Some(0.2));
        assert_eq!(spacing("letter-spacing:normal"), Some(0.0));
        assert_eq!(spacing("letter-spacing:wide"), None);
        assert_eq!(
            spacing("letter-spacing:9em"),
            None,
            "absurd values are ignored"
        );
    }

    #[test]
    fn run_styles_override_inheritance_and_malformed_colors_are_safe() {
        let base = styled_attrs("font-family:serif;font-size:130px;color:#f00;font-weight:bold;font-style:italic;text-decoration:underline", Attrs::new());
        let attrs = styled_attrs("font-family:'Courier New',monospace;font-size:70px;color:#00f;font-weight:normal;font-style:normal;text-decoration:none", base.clone());
        assert_eq!(attrs.family, Family::Name("Courier New"));
        assert_eq!(Metrics::from(attrs.metrics_opt.unwrap()).font_size, 70.0);
        assert_eq!(attrs.color_opt, Some(Color::rgb(0, 0, 255)));
        assert_eq!(attrs.weight, Weight::NORMAL);
        assert_eq!(attrs.style, Style::Normal);
        assert_eq!(attrs.text_decoration.underline, UnderlineStyle::None);
        assert_eq!(base.weight, Weight::BOLD);
        assert_eq!(base.style, Style::Italic);
        assert_eq!(base.text_decoration.underline, UnderlineStyle::Single);
        assert_eq!(
            styled_attrs("color:#aéaaa;color:#0f0", base.clone()).color_opt,
            Some(Color::rgb(0, 255, 0))
        );
        assert_eq!(
            styled_attrs("color:#aéaaa", base.clone()).color_opt,
            base.color_opt
        );
        assert_eq!(
            styled_attrs("font-size:NaNpx", base.clone()).metrics_opt,
            base.metrics_opt
        );
    }
}

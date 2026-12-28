//! Renders a layout slide's real overlay text (watermarks, lower-thirds, etc.) into an
//! egui output viewport via `egui_wgpu::Callback` - the fourth real compositor layer
//! wired into output windows, after background (`background_paint`), particle effects
//! (`effects_paint`), and slide text (`output_paint`).
//!
//! Ground-truthed against this machine's real `overlays.json` before building: an
//! overlay (`canticle_model::Overlay` = `DrawerCollectionEntry`) is a `name`/`color`/
//! `category`/`items: Vec<Item>`, and a layout slide references active overlays by id via
//! task #11's `ResolvedSlide::overlays`. Each `Item` carries its own absolute-pixel
//! `style` box (`canticle-styles::BoxStyle`, parsed by the caller against FreeShow's
//! 1920x1080 reference canvas) and, for text items, per-run color/font-size in the same
//! inline-CSS convention (`canticle-styles::parse_hex_color`/`parse_font_size_px`).
//!
//! **Text items and plain colored/bordered boxes are both covered; gradients and
//! dynamic items are not.** The real "Recording"/"Name" overlays' plain
//! `background-color`/`border` boxes render via [`OverlayBoxItem`]; the real "rounded"
//! overlay's `background: radial-gradient(...)` corner masks and the real "Clock"
//! overlay's `type: "clock"` dynamic item are silently skipped (no fill/border
//! declaration for the caller to resolve into a box item) rather than mis-rendered - the
//! same category of exclusion as `background_paint` skipping video and `effects_paint`
//! only covering 6 of ~26 real effect types.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use egui_wgpu::{CallbackResources, CallbackTrait, ScreenDescriptor};
use glyphon::{
    Attrs, Buffer, Cache, Color as GlyphonColor, Family, FontSystem, Metrics, Resolution, Shaping,
    SwashCache, TextArea, TextAtlas, TextBounds, TextRenderer, Viewport,
};
use wgpu::util::DeviceExt;

/// One overlay text item, already resolved to plain normalized data by the caller - this
/// module stays decoupled from `canticle-model`/`canticle-styles`' raw-string convention,
/// matching `background_paint`/`effects_paint`'s existing boundary.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub struct OverlayTextItem {
    pub text: String,
    /// `(left, top, width, height)`, each a fraction of the canvas's own axis (left/width
    /// as a fraction of canvas width, top/height as a fraction of canvas height) - the
    /// real absolute-pixel `BoxStyle` box divided by FreeShow's 1920x1080 reference
    /// canvas size.
    pub box_fraction: (f32, f32, f32, f32),
    pub color: [u8; 3],
    /// The run's real font size as a fraction of canvas *height* (the real px value
    /// divided by 1080), so it scales correctly with the actual output resolution the
    /// same way `box_fraction` does.
    pub font_size_fraction: f32,
    /// Horizontal alignment of each line inside `box_fraction` (overlays from FreeShow
    /// data are left-aligned; generated captions such as the copyright line may center
    /// or right-align).
    pub align: OverlayAlign,
}

/// Line alignment for [`OverlayTextItem`].
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OverlayAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// One non-text overlay item - a plain filled and/or bordered shape, ground-truthed
/// against the real "Recording" overlay's white-framed box + red recording dot and the
/// real "Name" overlay's two solid-color bars (`canticle-styles::parse_background_color`/
/// `parse_border`/`is_circle`). At least one of `fill`/`border` should be set - an item
/// with neither renders nothing.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub struct OverlayBoxItem {
    /// Same convention as [`OverlayTextItem::box_fraction`].
    pub box_fraction: (f32, f32, f32, f32),
    pub fill: Option<[u8; 3]>,
    /// Border color plus real stroke width, as a fraction of canvas *height* (matching
    /// `OverlayTextItem::font_size_fraction`'s convention) so a constant pixel width is
    /// preserved regardless of the box's own aspect ratio.
    pub border: Option<([u8; 3], f32)>,
    /// `true` for the real `border-radius:50%` case (a perfect circle, since that real
    /// item's width/height are equal) - any other `border-radius` isn't distinguished
    /// from a plain rectangle, see `canticle-styles::is_circle`'s doc comment.
    pub is_circle: bool,
}

struct OverlayResources {
    font_system: FontSystem,
    swash_cache: SwashCache,
    #[allow(dead_code)] // kept alive: `Viewport`/`TextAtlas` borrow from it
    cache: Cache,
    atlas: TextAtlas,
    viewport: Viewport,
    text_renderer: TextRenderer,
    box_pipeline: wgpu::RenderPipeline,
    box_buffer: Option<wgpu::Buffer>,
    box_instance_count: u32,
}

impl OverlayResources {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let font_system = FontSystem::new();
        let swash_cache = SwashCache::new();
        let cache = Cache::new(device);
        let viewport = Viewport::new(device, &cache);
        let mut atlas = TextAtlas::with_color_mode(
            device,
            queue,
            &cache,
            format,
            crate::glyph_color_mode(format),
        );
        let text_renderer =
            TextRenderer::new(&mut atlas, device, wgpu::MultisampleState::default(), None);
        let box_pipeline = box_pipeline(device, format);
        Self {
            font_system,
            swash_cache,
            cache,
            atlas,
            viewport,
            text_renderer,
            box_pipeline,
            box_buffer: None,
            box_instance_count: 0,
        }
    }
}

/// Same per-output keying convention as `output_paint`/`effects_paint`/`background_paint`.
#[derive(Default)]
struct OutputOverlayResources(HashMap<u64, OverlayResources>);

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BoxInstance {
    pos: [f32; 2],
    half_size: [f32; 2],
    color: [f32; 4],
    /// `0` = filled rect, `1` = filled circle, `2` = stroke-only rect.
    shape: f32,
    /// Border thickness as a fraction of `half_size` on each axis - only meaningful when
    /// `shape == 2`; computed per-axis (not one scalar) so a real constant-pixel-width
    /// border stays constant width on a non-square box, rather than the shader needing
    /// to reason about the box's aspect ratio itself.
    border_uv: [f32; 2],
}

const BOX_SHADER: &str = r#"
struct Instance {
    @location(0) pos: vec2<f32>,
    @location(1) half_size: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) shape: f32,
    @location(4) border_uv: vec2<f32>,
};

struct VsOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) shape: f32,
    @location(3) @interpolate(flat) border_uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32, instance: Instance) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(-1.0, 1.0),
        vec2<f32>(-1.0, 1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
    );
    let corner = corners[vertex_index];
    let center_ndc = vec2<f32>(instance.pos.x * 2.0 - 1.0, 1.0 - instance.pos.y * 2.0);
    let offset = corner * instance.half_size * 2.0;

    var out: VsOut;
    out.clip_position = vec4<f32>(center_ndc + offset, 0.0, 1.0);
    out.uv = corner;
    out.color = instance.color;
    out.shape = instance.shape;
    out.border_uv = instance.border_uv;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    if (in.shape < 0.5) {
        return in.color;
    } else if (in.shape < 1.5) {
        let d = length(in.uv);
        let aa = max(fwidth(d), 0.001);
        let coverage = 1.0 - smoothstep(1.0 - aa, 1.0, d);
        return vec4<f32>(in.color.rgb, in.color.a * coverage);
    } else {
        let inner = vec2<f32>(1.0, 1.0) - in.border_uv;
        if (abs(in.uv.x) > inner.x || abs(in.uv.y) > inner.y) {
            return in.color;
        }
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
}
"#;

fn box_pipeline(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("overlay boxes"),
        source: wgpu::ShaderSource::Wgsl(BOX_SHADER.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("overlay box pipeline"), layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader, entry_point: Some("vs_main"),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<BoxInstance>() as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32, 4 => Float32x2],
            })],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader, entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState::ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState::default(), depth_stencil: None,
        multisample: wgpu::MultisampleState::default(), multiview_mask: None, cache: None,
    })
}

fn box_instances(items: &[OverlayBoxItem], size_px: [u32; 2]) -> Vec<BoxInstance> {
    let mut instances = Vec::new();
    for item in items {
        let (left, top, width, height) = item.box_fraction;
        let pos = [left + width * 0.5, top + height * 0.5];
        let half_size = [width * 0.5, height * 0.5];
        if let Some(fill) = item.fill {
            instances.push(BoxInstance {
                pos,
                half_size,
                color: [
                    fill[0] as f32 / 255.0,
                    fill[1] as f32 / 255.0,
                    fill[2] as f32 / 255.0,
                    1.0,
                ],
                shape: if item.is_circle { 1.0 } else { 0.0 },
                border_uv: [0.0, 0.0],
            });
        }
        if let Some((color, thickness_fraction)) = item.border {
            // `thickness_fraction` is a fraction of canvas height; convert to a fraction
            // of this box's own half_size on each axis so the real stroke stays a
            // constant pixel width regardless of the box's aspect ratio.
            let thickness_px = thickness_fraction * size_px[1] as f32;
            let half_width_px = (half_size[0] * size_px[0] as f32).max(1.0);
            let half_height_px = (half_size[1] * size_px[1] as f32).max(1.0);
            instances.push(BoxInstance {
                pos,
                half_size,
                color: [
                    color[0] as f32 / 255.0,
                    color[1] as f32 / 255.0,
                    color[2] as f32 / 255.0,
                    1.0,
                ],
                shape: 2.0,
                border_uv: [
                    (thickness_px / half_width_px).min(1.0),
                    (thickness_px / half_height_px).min(1.0),
                ],
            });
        }
    }
    instances
}

/// A real wgpu-rendered overlay layer (text + plain colored/bordered boxes). Plug into an
/// egui multi-viewport output window with:
/// ```ignore
/// ui.painter().add(egui_wgpu::Callback::new_paint_callback(rect, OverlayOutputCallback { .. }));
/// ```
/// Empty `text_items`/`box_items` render nothing - callers don't need to branch before
/// adding it.
pub struct OverlayOutputCallback {
    pub resource_key: u64,
    pub text_items: Vec<OverlayTextItem>,
    pub box_items: Vec<OverlayBoxItem>,
    pub format: wgpu::TextureFormat,
    pub size_px: [u32; 2],
}

impl CallbackTrait for OverlayOutputCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen_descriptor: &ScreenDescriptor,
        _egui_encoder: &mut wgpu::CommandEncoder,
        callback_resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if self.text_items.is_empty() && self.box_items.is_empty() {
            return Vec::new();
        }

        let all = callback_resources
            .entry::<OutputOverlayResources>()
            .or_insert_with(OutputOverlayResources::default);
        let resources = all
            .0
            .entry(self.resource_key)
            .or_insert_with(|| OverlayResources::new(device, queue, self.format));

        resources.viewport.update(
            queue,
            Resolution {
                width: self.size_px[0].max(1),
                height: self.size_px[1].max(1),
            },
        );

        // All items in this callback share one `prepare` call (and so one `TextRenderer`
        // vertex buffer) - unlike two *separate* output windows sharing a `TextRenderer`
        // (the real clobbering risk `output_paint` guards against), multiple text areas
        // within a single `prepare` call are exactly what glyphon's API is designed for.
        let mut buffers = Vec::with_capacity(self.text_items.len());
        for item in &self.text_items {
            let width_px = (item.box_fraction.2 * self.size_px[0] as f32).max(1.0);
            let height_px = (item.box_fraction.3 * self.size_px[1] as f32).max(1.0);
            let font_size_px = (item.font_size_fraction * self.size_px[1] as f32).max(1.0);
            let mut buffer = Buffer::new(
                &mut resources.font_system,
                Metrics::new(font_size_px, font_size_px * 1.2),
            );
            buffer.set_size(Some(width_px), Some(height_px));
            buffer.set_text(
                &item.text,
                &Attrs::new().family(Family::SansSerif),
                Shaping::Advanced,
                None,
            );
            let align = match item.align {
                OverlayAlign::Left => None,
                OverlayAlign::Center => Some(glyphon::cosmic_text::Align::Center),
                OverlayAlign::Right => Some(glyphon::cosmic_text::Align::Right),
            };
            if align.is_some() {
                for line in buffer.lines.iter_mut() {
                    line.set_align(align);
                }
            }
            buffer.shape_until_scroll(&mut resources.font_system, false);
            buffers.push(buffer);
        }

        let areas = || {
            self.text_items.iter().zip(&buffers).map(|(item, buffer)| {
                let left = item.box_fraction.0 * self.size_px[0] as f32;
                let top = item.box_fraction.1 * self.size_px[1] as f32;
                let width_px = (item.box_fraction.2 * self.size_px[0] as f32).max(1.0);
                let height_px = (item.box_fraction.3 * self.size_px[1] as f32).max(1.0);
                TextArea {
                    buffer,
                    left,
                    top,
                    scale: 1.0,
                    bounds: TextBounds {
                        left: left as i32,
                        top: top as i32,
                        right: (left + width_px) as i32,
                        bottom: (top + height_px) as i32,
                    },
                    default_color: GlyphonColor::rgb(item.color[0], item.color[1], item.color[2]),
                    custom_glyphs: &[],
                }
            })
        };

        {
            let OverlayResources {
                text_renderer,
                font_system,
                atlas,
                viewport,
                swash_cache,
                ..
            } = &mut *resources;
            crate::prepare_text_safely("overlay text", atlas, |atlas, areas_on| {
                if areas_on {
                    text_renderer.prepare(
                        device,
                        queue,
                        font_system,
                        atlas,
                        viewport,
                        areas(),
                        swash_cache,
                    )
                } else {
                    text_renderer.prepare(
                        device,
                        queue,
                        font_system,
                        atlas,
                        viewport,
                        std::iter::empty(),
                        swash_cache,
                    )
                }
            });
        }

        let instances = box_instances(&self.box_items, self.size_px);
        resources.box_instance_count = instances.len() as u32;
        resources.box_buffer = if instances.is_empty() {
            None
        } else {
            Some(
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("overlay box instances"),
                    contents: bytemuck::cast_slice(&instances),
                    usage: wgpu::BufferUsages::VERTEX,
                }),
            )
        };

        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        callback_resources: &CallbackResources,
    ) {
        let Some(all) = callback_resources.get::<OutputOverlayResources>() else {
            return;
        };
        let Some(resources) = all.0.get(&self.resource_key) else {
            return;
        };

        // Boxes first (bottom of the overlay's own stack), then text on top - matching
        // the real items' own array order (the real Recording/Name overlays declare
        // their colored boxes before their text items).
        if let Some(box_buffer) = &resources.box_buffer {
            if resources.box_instance_count > 0 {
                render_pass.set_pipeline(&resources.box_pipeline);
                render_pass.set_vertex_buffer(0, box_buffer.slice(..));
                render_pass.draw(0..6, 0..resources.box_instance_count);
            }
        }
        if let Err(e) =
            resources
                .text_renderer
                .render(&resources.atlas, &resources.viewport, render_pass)
        {
            crate::log_once("overlay-text-render", || {
                format!("could not draw overlay text: {e}")
            });
        }
    }
}

/// Release resources when a surface is removed or no longer previewed.
pub(crate) fn release(resources: &mut CallbackResources, key: u64) {
    if let Some(all) = resources.get_mut::<OutputOverlayResources>() {
        all.0.remove(&key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prepare_output(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        callback: &OverlayOutputCallback,
        callback_resources: &mut CallbackResources,
        width: u32,
        height: u32,
    ) {
        let screen_descriptor = ScreenDescriptor {
            size_in_pixels: [width, height],
            pixels_per_point: 1.0,
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        let extra = callback.prepare(
            device,
            queue,
            &screen_descriptor,
            &mut encoder,
            callback_resources,
        );
        queue.submit(extra.into_iter().chain(Some(encoder.finish())));
    }

    fn paint_output(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        callback: &OverlayOutputCallback,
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
            label: Some("overlay readback target"),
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

    fn real_device() -> (wgpu::Device, wgpu::Queue) {
        let instance = crate::test_instance();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
            .expect("GPU adapter for overlay_paint readback test");
        eprintln!("overlay_paint readback adapter: {:?}", adapter.get_info());
        pollster::block_on(adapter.request_device(&Default::default())).expect("GPU device")
    }

    #[test]
    fn empty_items_render_nothing_and_do_not_panic() {
        let (device, queue) = real_device();
        let callback = OverlayOutputCallback {
            resource_key: 1,
            text_items: Vec::new(),
            box_items: Vec::new(),
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [512, 256],
        };
        let mut callback_resources = CallbackResources::new();
        prepare_output(
            &device,
            &queue,
            &callback,
            &mut callback_resources,
            512,
            256,
        );
        let pixels = paint_output(&device, &queue, &callback, &callback_resources, 512, 256);
        assert!(
            pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 0),
            "no overlay items should mean a fully transparent target"
        );
    }

    #[test]
    fn a_real_watermark_like_overlay_item_is_rasterized_at_its_real_position() {
        // The real Watermark overlay's actual box ("top:870px;left:1248px;height:170px;
        // width:630px;") and run style ("color:#F0008C") from this machine's real
        // overlays.json, pre-converted to canvas fractions against the 1920x1080
        // reference the way `canticle-app` will.
        let item = OverlayTextItem {
            text: "FreeShow".to_string(),
            box_fraction: (
                1248.0 / 1920.0,
                870.0 / 1080.0,
                630.0 / 1920.0,
                170.0 / 1080.0,
            ),
            color: [0xF0, 0x00, 0x8C],
            font_size_fraction: 50.0 / 1080.0,
            align: OverlayAlign::Left,
        };
        let (device, queue) = real_device();
        let callback = OverlayOutputCallback {
            resource_key: 1,
            text_items: vec![item],
            box_items: Vec::new(),
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [1920, 1080],
        };
        let mut callback_resources = CallbackResources::new();
        prepare_output(
            &device,
            &queue,
            &callback,
            &mut callback_resources,
            1920,
            1080,
        );
        let pixels = paint_output(&device, &queue, &callback, &callback_resources, 1920, 1080);

        let pixel = |x: usize, y: usize| &pixels[(y * 1920 + x) * 4..(y * 1920 + x) * 4 + 4];
        let any_pink_glyph_pixel_near = |cx: usize, cy: usize, radius: usize| {
            (cy.saturating_sub(radius)..cy + radius).any(|y| {
                (cx.saturating_sub(radius)..cx + radius)
                    .any(|x| x < 1920 && y < 1080 && pixel(x, y)[3] > 10)
            })
        };
        // The text's box is left=1248,top=870,width=630,height=170 - search generously
        // within that real region for any rasterized glyph pixel.
        assert!(
            any_pink_glyph_pixel_near(1248 + 100, 870 + 85, 100),
            "expected at least one rasterized glyph inside the real Watermark box"
        );

        // Far outside the box (e.g. the top-left corner) must stay untouched.
        assert_eq!(
            pixel(10, 10)[3],
            0,
            "corner far from the overlay item should remain transparent"
        );
    }

    #[test]
    fn multiple_items_in_one_overlay_all_render_without_clobbering_each_other() {
        let left = OverlayTextItem {
            text: "Left".to_string(),
            box_fraction: (0.0, 0.4, 0.3, 0.2),
            color: [255, 255, 255],
            font_size_fraction: 60.0 / 1080.0,
            align: OverlayAlign::Left,
        };
        let right = OverlayTextItem {
            text: "Right".to_string(),
            box_fraction: (0.7, 0.4, 0.3, 0.2),
            color: [255, 255, 255],
            font_size_fraction: 60.0 / 1080.0,
            align: OverlayAlign::Left,
        };
        let (device, queue) = real_device();
        let callback = OverlayOutputCallback {
            resource_key: 1,
            text_items: vec![left, right],
            box_items: Vec::new(),
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [1920, 1080],
        };
        let mut callback_resources = CallbackResources::new();
        prepare_output(
            &device,
            &queue,
            &callback,
            &mut callback_resources,
            1920,
            1080,
        );
        let pixels = paint_output(&device, &queue, &callback, &callback_resources, 1920, 1080);

        let pixel = |x: usize, y: usize| &pixels[(y * 1920 + x) * 4..(y * 1920 + x) * 4 + 4];
        let any_glyph_in = |x0: usize, x1: usize, y0: usize, y1: usize| {
            (y0..y1).any(|y| (x0..x1).any(|x| pixel(x, y)[3] > 10))
        };
        assert!(
            any_glyph_in(0, 576, 432, 648),
            "left item's box should have rasterized glyphs"
        );
        assert!(
            any_glyph_in(1344, 1920, 432, 648),
            "right item's box should have rasterized glyphs"
        );
    }

    #[test]
    fn a_real_solid_filled_box_renders_its_exact_background_color() {
        // The real "Name" overlay's cyan accent bar: "top:875px;left:80px;height:135px;
        // width:50px;background-color: #7fdbff;" on a 1920x1080 canvas.
        let item = OverlayBoxItem {
            box_fraction: (80.0 / 1920.0, 875.0 / 1080.0, 50.0 / 1920.0, 135.0 / 1080.0),
            fill: Some([0x7f, 0xdb, 0xff]),
            border: None,
            is_circle: false,
        };
        let (device, queue) = real_device();
        let callback = OverlayOutputCallback {
            resource_key: 1,
            text_items: Vec::new(),
            box_items: vec![item],
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [1920, 1080],
        };
        let mut callback_resources = CallbackResources::new();
        prepare_output(
            &device,
            &queue,
            &callback,
            &mut callback_resources,
            1920,
            1080,
        );
        let pixels = paint_output(&device, &queue, &callback, &callback_resources, 1920, 1080);

        let pixel = |x: usize, y: usize| &pixels[(y * 1920 + x) * 4..(y * 1920 + x) * 4 + 4];
        let inside = pixel(80 + 25, 875 + 67);
        for (actual, expected) in inside.iter().zip([0x7f, 0xdb, 0xff, 255]) {
            assert!(
                actual.abs_diff(expected) <= 2,
                "expected the real #7fdbff fill color inside the box, got {inside:?}"
            );
        }
        assert_eq!(
            pixel(10, 10)[3],
            0,
            "far outside the box should stay transparent"
        );
    }

    #[test]
    fn a_circle_fill_is_round_not_a_filled_rectangle() {
        // The real "Recording" overlay's dot: "height:40px;width:40px;
        // background-color:red;border-radius:50%;" - a square box but a round result.
        let item = OverlayBoxItem {
            box_fraction: (0.4, 0.4, 0.1, 0.1),
            fill: Some([255, 0, 0]),
            border: None,
            is_circle: true,
        };
        let (device, queue) = real_device();
        let callback = OverlayOutputCallback {
            resource_key: 1,
            text_items: Vec::new(),
            box_items: vec![item],
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [1024, 1024],
        };
        let mut callback_resources = CallbackResources::new();
        prepare_output(
            &device,
            &queue,
            &callback,
            &mut callback_resources,
            1024,
            1024,
        );
        let pixels = paint_output(&device, &queue, &callback, &callback_resources, 1024, 1024);

        let pixel = |x: usize, y: usize| &pixels[(y * 1024 + x) * 4..(y * 1024 + x) * 4 + 4];
        // Box spans x:409.6..512, y:409.6..512, centered at (460.8,460.8), radius ~51.2.
        assert!(
            pixel(461, 461)[3] > 200,
            "the circle's center should be opaque red"
        );
        assert_eq!(pixel(461, 461)[0], 255);
        // A corner of the bounding box (safely outside the inscribed circle, well
        // inside the box itself) must stay transparent - the thing a filled *rectangle*
        // would have gotten wrong.
        assert_eq!(pixel(415, 415)[3], 0, "a corner of the circle's bounding box must not be filled - this would be opaque if it rendered as a rectangle instead of a circle");
    }

    #[test]
    fn a_bordered_box_is_hollow_in_the_middle() {
        // The real "Recording" overlay's frame: "border:4px solid white;" around a large
        // near-fullscreen box. Scaled down here to keep the test target small.
        let item = OverlayBoxItem {
            box_fraction: (0.05, 0.05, 0.9, 0.9),
            fill: None,
            border: Some(([255, 255, 255], 20.0 / 1080.0)),
            is_circle: false,
        };
        let (device, queue) = real_device();
        let callback = OverlayOutputCallback {
            resource_key: 1,
            text_items: Vec::new(),
            box_items: vec![item],
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [1024, 1024],
        };
        let mut callback_resources = CallbackResources::new();
        prepare_output(
            &device,
            &queue,
            &callback,
            &mut callback_resources,
            1024,
            1024,
        );
        let pixels = paint_output(&device, &queue, &callback, &callback_resources, 1024, 1024);

        let pixel = |x: usize, y: usize| &pixels[(y * 1024 + x) * 4..(y * 1024 + x) * 4 + 4];
        // Box spans roughly x:51..973, y:51..973 - right at its left edge is the stroke.
        assert!(
            pixel(55, 512)[3] > 200,
            "right at the box's edge should be the white stroke"
        );
        assert_eq!(pixel(55, 512)[0], 255);
        // Well inside the box (away from any edge) must be hollow/transparent, not filled.
        assert_eq!(
            pixel(512, 512)[3],
            0,
            "the middle of a border-only box must stay hollow, not filled"
        );
    }
}

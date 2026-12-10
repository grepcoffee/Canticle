//! Wires the real compositor text-rendering pipeline (cosmic-text/glyphon, the same stack
//! `examples/single_slide.rs` uses for a standalone window) into an egui multi-viewport
//! output window via `egui_wgpu::Callback`, so a FreeShow output window shows the actual
//! shaped/rasterized glyph atlas rather than an `egui::Label` standing in for it. Plugging
//! the particle-effects layer (`proworship-effects`) and the slide/overlay layer stack into
//! this same callback is the natural next increment - deliberately out of scope here, see
//! task `#12`'s notes.

use std::collections::HashMap;

use egui_wgpu::{CallbackResources, CallbackTrait, ScreenDescriptor};
use glyphon::{
    Attrs, Buffer, Cache, Color as GlyphonColor, Family, FontSystem, Metrics, Resolution, Shaping,
    SwashCache, TextArea, TextAtlas, TextBounds, TextRenderer, Viewport,
};

/// GPU-side resources that are genuinely expensive to recreate every frame (font shaping
/// tables, the glyph texture atlas, the render pipeline) - built once per output window and
/// reused, matching how `single_slide.rs`'s `GpuState` keeps its own `FontSystem`/`TextAtlas`
/// alive across frames rather than rebuilding them each render.
struct GlyphResources {
    font_system: FontSystem,
    swash_cache: SwashCache,
    #[allow(dead_code)] // kept alive: `Viewport`/`TextAtlas` borrow from it
    cache: Cache,
    atlas: TextAtlas,
    viewport: Viewport,
    text_renderer: TextRenderer,
}

impl GlyphResources {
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
        Self {
            font_system,
            swash_cache,
            cache,
            atlas,
            viewport,
            text_renderer,
        }
    }
}

/// One output window's resources, keyed by `resource_key` below - each real output window
/// needs its own `TextRenderer`/glyph vertex buffer, not a single shared one, otherwise two
/// output windows showing different text would clobber each other's prepared glyphs (every
/// `CallbackTrait::prepare` call across every registered callback runs before any `paint`
/// call runs, so a shared `TextRenderer` would end up painting whichever output's `prepare`
/// happened to run last into every window).
#[derive(Default)]
struct OutputGlyphResources(HashMap<u64, GlyphResources>);

/// A real wgpu-rendered output layer: the slide's text, shaped and rasterized through the
/// same cosmic-text/glyphon stack as the rest of the compositor. Plug into an egui
/// multi-viewport output window with:
/// ```ignore
/// ui.painter().add(egui_wgpu::Callback::new_paint_callback(rect, SlideOutputCallback { .. }));
/// ```
pub struct SlideOutputCallback {
    /// Distinguishes this output window's glyph resources from every other output window's -
    /// callers should pass something stable per output (e.g. a hash of its `egui::ViewportId`).
    pub resource_key: u64,
    pub text: String,
    pub text_color: [u8; 3],
    /// The render target's pixel format, so the glyph atlas is built against the right one.
    /// Assumes every output viewport shares one format (true for one adapter/one window
    /// system, which is the common case) - a documented simplification, not an oversight.
    pub format: wgpu::TextureFormat,
    /// Physical-pixel size of the region this callback paints into (`rect.size() *
    /// pixels_per_point`), needed so glyphon's internal projection matches the GPU viewport
    /// `egui_wgpu` scopes this callback's render pass to.
    pub size_px: [u32; 2],
}

impl CallbackTrait for SlideOutputCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen_descriptor: &ScreenDescriptor,
        _egui_encoder: &mut wgpu::CommandEncoder,
        callback_resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let all = callback_resources
            .entry::<OutputGlyphResources>()
            .or_insert_with(OutputGlyphResources::default);
        let resources = all
            .0
            .entry(self.resource_key)
            .or_insert_with(|| GlyphResources::new(device, queue, self.format));

        resources.viewport.update(
            queue,
            Resolution {
                width: self.size_px[0].max(1),
                height: self.size_px[1].max(1),
            },
        );

        // Use a fixed logical canvas so preview and output have identical wrapping
        // and relative text placement regardless of resolution or display scaling.
        let scale = (self.size_px[1].max(1) as f32 / 540.0).max(0.001);
        let mut buffer = Buffer::new(&mut resources.font_system, Metrics::new(48.0, 56.0));
        let width = (self.size_px[0] as f32 / scale - 100.0).max(1.0);
        let height = 440.0;
        buffer.set_size(Some(width), Some(height));
        buffer.set_text(
            &self.text,
            &Attrs::new().family(Family::SansSerif),
            Shaping::Advanced,
            None,
        );
        buffer.shape_until_scroll(&mut resources.font_system, false);

        let [r, g, b] = self.text_color;
        let area = || {
            [TextArea {
                buffer: &buffer,
                left: 50.0 * scale,
                top: 50.0 * scale,
                scale,
                bounds: TextBounds {
                    left: 0,
                    top: 0,
                    right: self.size_px[0] as i32,
                    bottom: self.size_px[1] as i32,
                },
                default_color: GlyphonColor::rgb(r, g, b),
                custom_glyphs: &[],
            }]
        };
        let GlyphResources {
            text_renderer,
            font_system,
            atlas,
            viewport,
            swash_cache,
            ..
        } = resources;
        crate::prepare_text_safely("output slide text", atlas, |atlas, areas_on| {
            if areas_on {
                text_renderer.prepare(
                    device,
                    queue,
                    font_system,
                    atlas,
                    viewport,
                    area(),
                    swash_cache,
                )
            } else {
                text_renderer.prepare(device, queue, font_system, atlas, viewport, [], swash_cache)
            }
        });

        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        callback_resources: &CallbackResources,
    ) {
        let Some(all) = callback_resources.get::<OutputGlyphResources>() else {
            return;
        };
        let Some(resources) = all.0.get(&self.resource_key) else {
            return;
        };
        if let Err(e) =
            resources
                .text_renderer
                .render(&resources.atlas, &resources.viewport, render_pass)
        {
            crate::log_once("output-text-render", || {
                format!("could not draw slide text: {e}")
            });
        }
    }
}

/// Release resources when a surface is removed or no longer previewed.
pub(crate) fn release(resources: &mut CallbackResources, key: u64) {
    if let Some(all) = resources.get_mut::<OutputGlyphResources>() {
        all.0.remove(&key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mirrors `egui_wgpu::Renderer`'s own sequencing: every registered callback's `prepare`
    /// runs before any callback's `paint` runs (see `CallbackTrait`'s doc comment). Driving
    /// prepare/paint as two separate functions, rather than one that does both back-to-back,
    /// is what lets the clobbering regression test below prepare two outputs before painting
    /// either - the actual order a real multi-output frame uses.
    fn prepare_output(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        callback: &SlideOutputCallback,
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

    /// Paints an already-`prepare`d callback into a fresh offscreen target and reads the
    /// pixels back - the real verification that the callback actually rasterizes glyphs
    /// through the compositor's text pipeline, not just that it compiles against the
    /// `CallbackTrait` signature.
    fn paint_output(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        callback: &SlideOutputCallback,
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
            label: Some("output_paint readback target"),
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
    fn real_text_glyphs_are_rasterized_into_the_output_window_render_target() {
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
            .expect("GPU adapter for output_paint readback test");
        eprintln!("output_paint readback adapter: {:?}", adapter.get_info());
        let (device, queue) =
            pollster::block_on(adapter.request_device(&Default::default())).expect("GPU device");

        let callback = SlideOutputCallback {
            resource_key: 1,
            text: "Amazing Grace".to_string(),
            text_color: [255, 255, 255],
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

        let any_opaque = pixels.as_chunks::<4>().0.iter().any(|p| p[3] > 10);
        assert!(
            any_opaque,
            "expected at least one rasterized glyph pixel, got a fully transparent target"
        );

        // The far bottom-right corner, well outside the text's left=50/top=50-anchored
        // layout area, must stay untouched - a sanity check against something that fills
        // the whole target (e.g. a broken clear or pipeline) rather than actually drawing text.
        let corner = &pixels[(255 * 512 + 511) * 4..(255 * 512 + 511) * 4 + 4];
        assert_eq!(
            corner[3], 0,
            "corner far from any glyph should remain transparent, got {corner:?}"
        );
    }

    #[test]
    fn preview_and_output_keep_the_same_text_layout_at_different_resolutions() {
        let instance = wgpu::Instance::default();
        let adapter =
            pollster::block_on(instance.request_adapter(&Default::default())).expect("GPU adapter");
        let (device, queue) =
            pollster::block_on(adapter.request_device(&Default::default())).expect("GPU device");
        let mut resources = CallbackResources::new();
        let output = SlideOutputCallback {
            resource_key: 201,
            text: "Amazing grace how sweet the sound that saved a wretch like me".into(),
            text_color: [255, 255, 255],
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [1024, 576],
        };
        let preview = SlideOutputCallback {
            resource_key: 202,
            text: output.text.clone(),
            size_px: [256, 144],
            ..output
        };
        // Both preparations precede painting, as in the real egui renderer.
        prepare_output(&device, &queue, &output, &mut resources, 1024, 576);
        prepare_output(&device, &queue, &preview, &mut resources, 256, 144);
        let large = paint_output(&device, &queue, &output, &resources, 1024, 576);
        let small = paint_output(&device, &queue, &preview, &resources, 256, 144);
        fn ink_bounds(pixels: &[u8], width: usize) -> [usize; 4] {
            let mut bounds = [usize::MAX, usize::MAX, 0, 0];
            for (i, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
                if pixel[3] > 32 {
                    let (x, y) = (i % width, i / width);
                    bounds = [
                        bounds[0].min(x),
                        bounds[1].min(y),
                        bounds[2].max(x),
                        bounds[3].max(y),
                    ];
                }
            }
            assert_ne!(bounds[0], usize::MAX, "text must be visible");
            bounds
        }
        for (large, small) in ink_bounds(&large, 1024)
            .into_iter()
            .zip(ink_bounds(&small, 256))
        {
            assert!(
                (large as f32 / 4.0 - small as f32).abs() <= 3.0,
                "preview must retain output wrapping and placement: {large}/4 vs {small}"
            );
        }
    }

    #[test]
    fn two_outputs_with_different_text_do_not_clobber_each_others_glyphs() {
        // Regression test for the exact failure mode `OutputGlyphResources` exists to avoid:
        // if resources were keyed by type alone (one shared `TextRenderer`), the second
        // `prepare` call below would overwrite the first's glyph vertices before either
        // `paint` ran, and output #1 would incorrectly render output #2's text. Both outputs
        // are prepared first (matching the real `CallbackTrait` contract: every callback's
        // `prepare` runs before any `paint`), then each is painted and read back separately.
        let one = SlideOutputCallback {
            resource_key: 101,
            text: "One".to_string(),
            text_color: [255, 255, 255],
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [512, 256],
        };
        let two = SlideOutputCallback {
            resource_key: 202,
            text: "Two".to_string(),
            text_color: [255, 255, 255],
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [512, 256],
        };

        let instance = wgpu::Instance::default();
        let adapter =
            pollster::block_on(instance.request_adapter(&Default::default())).expect("GPU adapter");
        let (device, queue) =
            pollster::block_on(adapter.request_device(&Default::default())).expect("GPU device");
        let mut callback_resources = CallbackResources::new();

        prepare_output(&device, &queue, &one, &mut callback_resources, 512, 256);
        prepare_output(&device, &queue, &two, &mut callback_resources, 512, 256);

        let all = callback_resources
            .get::<OutputGlyphResources>()
            .expect("resources inserted by prepare");
        assert_eq!(
            all.0.len(),
            2,
            "each resource_key must get its own GlyphResources, not share one"
        );

        let pixels_one = paint_output(&device, &queue, &one, &callback_resources, 512, 256);
        let pixels_two = paint_output(&device, &queue, &two, &callback_resources, 512, 256);

        assert!(
            pixels_one.as_chunks::<4>().0.iter().any(|p| p[3] > 10),
            "output 1 should have rasterized its own glyphs"
        );
        assert!(
            pixels_two.as_chunks::<4>().0.iter().any(|p| p[3] > 10),
            "output 2 should have rasterized its own glyphs"
        );
        assert_ne!(pixels_one, pixels_two, "\"One\" and \"Two\" must render as visibly different glyph shapes, not a clobbered shared buffer");
    }
}

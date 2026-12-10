//! Phase 0 task #04: a bare winit window + wgpu::Surface rendering one static slide
//! (background clear color + the slide's text item) loaded from a real .show file via
//! proworship-model - the first concrete step of the output compositor described in the
//! plan. No egui here: output windows are deliberately not built on a widget toolkit,
//! per the plan's compositor design.

use std::sync::Arc;

use glyphon::{
    Attrs, Buffer, Cache, Color, Family, FontSystem, Metrics, Resolution, Shaping, SwashCache,
    TextArea, TextAtlas, TextBounds, TextRenderer, Viewport,
};
use proworship_model::{Item, Show};
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, EventLoop},
    window::{Window, WindowId},
};

/// Pulls the first slide's first text item out of a real show file, so this renders
/// actual FreeShow content rather than hardcoded demo text.
fn load_first_text_item(fixture_path: &str) -> (String, Item) {
    let raw = std::fs::read_to_string(fixture_path).expect("read fixture");
    let value: serde_json::Value = serde_json::from_str(&raw).expect("parse fixture");
    let show_value = value.as_array().expect("show file is [id, show]")[1].clone();
    let show: Show = serde_json::from_value(show_value).expect("deserialize show");

    let (_, slide) = show
        .slides
        .iter()
        .next()
        .expect("show has at least one slide");
    let item = slide
        .items
        .iter()
        .find(|i| i.lines.is_some())
        .cloned()
        .expect("slide has a text item");

    let text = item
        .lines
        .as_ref()
        .unwrap()
        .iter()
        .map(|line| {
            line.text
                .iter()
                .map(|r| r.value.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");

    (text, item)
}

struct GpuState {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    font_system: FontSystem,
    swash_cache: SwashCache,
    viewport: Viewport,
    atlas: TextAtlas,
    text_renderer: TextRenderer,
    text_buffer: Buffer,
}

struct App {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    slide_text: String,
}

impl App {
    fn new(slide_text: String) -> Self {
        Self {
            window: None,
            gpu: None,
            slide_text,
        }
    }

    fn init_gpu(&mut self, window: Arc<Window>) {
        let size = window.inner_size();
        let instance = wgpu::Instance::default();
        let surface = instance
            .create_surface(window.clone())
            .expect("create surface");

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .expect("no suitable GPU adapter");

        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("request device");

        let format = surface.get_capabilities(&adapter).formats[0];
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .expect("surface unsupported by adapter");
        config.format = format;
        surface.configure(&device, &config);

        let mut font_system = FontSystem::new();
        let swash_cache = SwashCache::new();
        let cache = Cache::new(&device);
        let viewport = Viewport::new(&device, &cache);
        let mut atlas = TextAtlas::new(&device, &queue, &cache, format);
        let text_renderer =
            TextRenderer::new(&mut atlas, &device, wgpu::MultisampleState::default(), None);

        let mut text_buffer = Buffer::new(&mut font_system, Metrics::new(48.0, 56.0));
        text_buffer.set_size(
            Some(size.width as f32 - 100.0),
            Some(size.height as f32 - 100.0),
        );
        text_buffer.set_text(
            &self.slide_text,
            &Attrs::new().family(Family::SansSerif),
            Shaping::Advanced,
            None,
        );
        text_buffer.shape_until_scroll(&mut font_system, false);

        self.gpu = Some(GpuState {
            surface,
            device,
            queue,
            config,
            font_system,
            swash_cache,
            viewport,
            atlas,
            text_renderer,
            text_buffer,
        });
    }

    fn render(&mut self) {
        let Some(gpu) = &mut self.gpu else { return };

        gpu.viewport.update(
            &gpu.queue,
            Resolution {
                width: gpu.config.width,
                height: gpu.config.height,
            },
        );

        gpu.text_renderer
            .prepare(
                &gpu.device,
                &gpu.queue,
                &mut gpu.font_system,
                &mut gpu.atlas,
                &gpu.viewport,
                [TextArea {
                    buffer: &gpu.text_buffer,
                    left: 50.0,
                    top: 50.0,
                    scale: 1.0,
                    bounds: TextBounds {
                        left: 0,
                        top: 0,
                        right: gpu.config.width as i32,
                        bottom: gpu.config.height as i32,
                    },
                    default_color: Color::rgb(255, 255, 255),
                    custom_glyphs: &[],
                }],
                &mut gpu.swash_cache,
            )
            .expect("prepare text");

        let frame = match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            other => {
                // skip this frame for transient states (occluded/outdated/timeout/etc);
                // a real compositor would reconfigure on Outdated/Lost and retry
                eprintln!("skipping frame: {other:?}");
                return;
            }
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            // slide background: a dark indigo clear, standing in for Slide.settings.color
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("slide background + text"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.03,
                            g: 0.02,
                            b: 0.08,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            gpu.text_renderer
                .render(&gpu.atlas, &gpu.viewport, &mut pass)
                .expect("render text");
        }
        gpu.queue.submit(Some(encoder.finish()));
        gpu.queue.present(frame);
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let attrs = Window::default_attributes()
            .with_title("FreeShow compositor - single slide (Phase 0 task #04)");
        let window = Arc::new(event_loop.create_window(attrs).expect("create window"));
        self.window = Some(window.clone());
        self.init_gpu(window);
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(new_size) => {
                if let Some(gpu) = &mut self.gpu {
                    gpu.config.width = new_size.width.max(1);
                    gpu.config.height = new_size.height.max(1);
                    gpu.surface.configure(&gpu.device, &gpu.config);
                }
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                self.render();
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }
}

fn main() {
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../proworship-model/tests/fixtures/holy_holy_holy.show.json"
    );
    let (slide_text, _item) = load_first_text_item(fixture);
    println!("Rendering slide text:\n{slide_text}\n");

    let event_loop = EventLoop::new().expect("create event loop");
    let mut app = App::new(slide_text);
    event_loop.run_app(&mut app).expect("run event loop");
}

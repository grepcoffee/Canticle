//! Task #19: all 8 `proworship_model::TransitionType` variants (`none`/`fade`/`crossfade`/
//! `blur`/`fly`/`scale`/`slide`/`spin`), cycling automatically every 3 seconds so each is
//! visibly exercised. The composite shader's per-layer UV offset/scale/rotation/blur math
//! mirrors `proworship_compositor::transition_geometry::layer_transforms` exactly (that
//! module's doc comment explains why one unified compositing model covers all 8 types);
//! that module's unit tests check the math, this example proves it actually renders.

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use glyphon::{
    Attrs, Buffer, Cache, Color, Family, FontSystem, Metrics, Resolution, Shaping, SwashCache,
    TextArea, TextAtlas, TextBounds, TextRenderer, Viewport,
};
use proworship_compositor::easing::ease;
use proworship_compositor::transition_geometry::{layer_transforms, TransitionKind};
use wgpu::util::DeviceExt;
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, EventLoop},
    window::{Window, WindowId},
};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LayerUniform {
    uv_offset: [f32; 2],
    uv_scale: f32,
    uv_rotation: f32,
    blur_amount: f32,
    blend_weight: f32,
    _pad: [f32; 2],
}

const COMPOSITE_SHADER: &str = r#"
@group(0) @binding(0) var tex_a: texture_2d<f32>;
@group(0) @binding(1) var tex_b: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;

struct Layer {
    uv_offset: vec2<f32>,
    uv_scale: f32,
    uv_rotation: f32,
    blur_amount: f32,
    blend_weight: f32,
};
@group(0) @binding(3) var<uniform> layer_a: Layer;
@group(0) @binding(4) var<uniform> layer_b: Layer;

struct VsOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VsOut {
    var positions = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(-1.0, 1.0),
        vec2<f32>(-1.0, 1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
    );
    let pos = positions[vertex_index];
    var out: VsOut;
    out.clip_position = vec4<f32>(pos, 0.0, 1.0);
    out.uv = vec2<f32>((pos.x + 1.0) * 0.5, (1.0 - pos.y) * 0.5);
    return out;
}

// mirrors `layer_transforms`'s per-layer transform applied before sampling: rotate
// around the center, scale around the center, then offset.
fn transform_uv(uv: vec2<f32>, layer: Layer) -> vec2<f32> {
    var p = uv - vec2<f32>(0.5, 0.5);
    let c = cos(layer.uv_rotation);
    let s = sin(layer.uv_rotation);
    p = vec2<f32>(p.x * c - p.y * s, p.x * s + p.y * c);
    p = p / layer.uv_scale;
    p = p + vec2<f32>(0.5, 0.5) + layer.uv_offset;
    return p;
}

fn sample_blurred(tex: texture_2d<f32>, uv: vec2<f32>, blur: f32) -> vec4<f32> {
    if (blur < 0.01) {
        return textureSample(tex, samp, uv);
    }
    var sum = vec4<f32>(0.0, 0.0, 0.0, 0.0);
    let radius = blur * 0.02;
    var count = 0.0;
    for (var dx = -2; dx <= 2; dx++) {
        for (var dy = -2; dy <= 2; dy++) {
            sum = sum + textureSample(tex, samp, uv + vec2<f32>(f32(dx), f32(dy)) * radius);
            count = count + 1.0;
        }
    }
    return sum / count;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let uv_a = transform_uv(in.uv, layer_a);
    let uv_b = transform_uv(in.uv, layer_b);
    let color_a = sample_blurred(tex_a, uv_a, layer_a.blur_amount);
    let color_b = sample_blurred(tex_b, uv_b, layer_b.blur_amount);
    return color_a * layer_a.blend_weight + color_b * layer_b.blend_weight;
}
"#;

struct SlideLayer {
    #[allow(dead_code)] // kept so the view below stays backed by a live resource handle
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    text_buffer: Buffer,
    bg: wgpu::Color,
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
    slide_a: SlideLayer,
    slide_b: SlideLayer,
    composite_pipeline: wgpu::RenderPipeline,
    composite_bind_group: wgpu::BindGroup,
    layer_a_buffer: wgpu::Buffer,
    layer_b_buffer: wgpu::Buffer,
}

struct App {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    start: std::time::Instant,
}

fn to_uniform(t: &proworship_compositor::transition_geometry::LayerTransform) -> LayerUniform {
    LayerUniform {
        uv_offset: [t.uv_offset.0, t.uv_offset.1],
        uv_scale: t.uv_scale,
        uv_rotation: t.uv_rotation,
        blur_amount: t.blur_amount,
        blend_weight: t.blend_weight,
        _pad: [0.0; 2],
    }
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            start: std::time::Instant::now(),
        }
    }

    fn make_layer(
        device: &wgpu::Device,
        font_system: &mut FontSystem,
        format: wgpu::TextureFormat,
        size: winit::dpi::PhysicalSize<u32>,
        text: &str,
        bg: wgpu::Color,
    ) -> SlideLayer {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("slide layer"),
            size: wgpu::Extent3d {
                width: size.width.max(1),
                height: size.height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        let mut text_buffer = Buffer::new(font_system, Metrics::new(56.0, 64.0));
        text_buffer.set_size(
            Some(size.width as f32 - 100.0),
            Some(size.height as f32 - 100.0),
        );
        text_buffer.set_text(
            text,
            &Attrs::new().family(Family::SansSerif),
            Shaping::Advanced,
            None,
        );
        text_buffer.shape_until_scroll(font_system, false);

        SlideLayer {
            texture,
            view,
            text_buffer,
            bg,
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

        let slide_a = Self::make_layer(
            &device,
            &mut font_system,
            format,
            size,
            "Slide A",
            wgpu::Color {
                r: 0.05,
                g: 0.02,
                b: 0.18,
                a: 1.0,
            },
        );
        let slide_b = Self::make_layer(
            &device,
            &mut font_system,
            format,
            size,
            "Slide B",
            wgpu::Color {
                r: 0.02,
                g: 0.14,
                b: 0.08,
                a: 1.0,
            },
        );

        let layer_a_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("layer a uniform"),
            contents: bytemuck::cast_slice(&[to_uniform(&Default::default())]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let layer_b_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("layer b uniform"),
            contents: bytemuck::cast_slice(&[to_uniform(&Default::default())]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("composite"),
            source: wgpu::ShaderSource::Wgsl(COMPOSITE_SHADER.into()),
        });
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("composite bind group layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let composite_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("composite bind group"),
            layout: &bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&slide_a.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&slide_b.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: layer_a_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: layer_b_buffer.as_entire_binding(),
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let composite_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("composite pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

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
            slide_a,
            slide_b,
            composite_pipeline,
            composite_bind_group,
            layer_a_buffer,
            layer_b_buffer,
        });
    }

    fn render(&mut self) {
        let Some(gpu) = &mut self.gpu else { return };

        let elapsed = self.start.elapsed().as_secs_f32();
        let kinds = TransitionKind::all();
        let cycle_len = 3.0;
        let kind_index = ((elapsed / cycle_len) as usize) % kinds.len();
        let kind = kinds[kind_index];
        let raw_t = (elapsed % cycle_len) / cycle_len;
        let t = ease("cubic", raw_t);

        let (layer_a, layer_b) = layer_transforms(kind, t, raw_t);
        gpu.queue.write_buffer(
            &gpu.layer_a_buffer,
            0,
            bytemuck::cast_slice(&[to_uniform(&layer_a)]),
        );
        gpu.queue.write_buffer(
            &gpu.layer_b_buffer,
            0,
            bytemuck::cast_slice(&[to_uniform(&layer_b)]),
        );

        if kind_index == 0 && raw_t < 0.02 {
            println!("now showing: {kind:?}");
        }

        gpu.viewport.update(
            &gpu.queue,
            Resolution {
                width: gpu.config.width,
                height: gpu.config.height,
            },
        );
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());

        for (layer_idx, (view, bg, buffer)) in [
            (&gpu.slide_a.view, gpu.slide_a.bg, &gpu.slide_a.text_buffer),
            (&gpu.slide_b.view, gpu.slide_b.bg, &gpu.slide_b.text_buffer),
        ]
        .into_iter()
        .enumerate()
        {
            gpu.text_renderer
                .prepare(
                    &gpu.device,
                    &gpu.queue,
                    &mut gpu.font_system,
                    &mut gpu.atlas,
                    &gpu.viewport,
                    [TextArea {
                        buffer,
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

            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(if layer_idx == 0 {
                    "slide A layer"
                } else {
                    "slide B layer"
                }),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(bg),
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

        let frame = match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            other => {
                eprintln!("skipping frame: {other:?}");
                return;
            }
        };
        let surface_view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("composite"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &surface_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&gpu.composite_pipeline);
            pass.set_bind_group(0, &gpu.composite_bind_group, &[]);
            pass.draw(0..6, 0..1);
        }

        gpu.queue.submit(Some(encoder.finish()));
        gpu.queue.present(frame);
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let attrs = Window::default_attributes()
            .with_title("FreeShow transition vocabulary demo (task #19)");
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
    let event_loop = EventLoop::new().expect("create event loop");
    let mut app = App::new();
    event_loop.run_app(&mut app).expect("run event loop");
}

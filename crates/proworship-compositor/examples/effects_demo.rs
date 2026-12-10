//! Task #20: snow, stars, rain, bubbles and fog as a wgpu instanced-quad output layer.
//! Snow/stars/fog use soft dots (fog is just a much larger, dimmer, slower-drifting
//! dot - the real `drawFog`'s blurred white circle maps directly onto the same soft
//! radial falloff shader already built for snow/stars, no new shape needed); bubbles
//! use colored filled discs; rain uses round-ended vertical strokes. Pixel aspect is
//! preserved on resize. This remains a standalone demo, not yet the native app's
//! output compositor.

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use proworship_effects::{Bubbles, Effect, Fog, Grass, Particle, Rain, Snow, Stars};
use wgpu::util::DeviceExt;
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, EventLoop},
    window::{Window, WindowId},
};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Instance {
    pos: [f32; 2],
    half_size: [f32; 2],
    color: [f32; 4],
    shape: [f32; 2], // kind (soft dot/disc/capsule), capsule aspect ratio
    rotation: f32, // radians, applied to the quad corner before scaling; 0 for every non-grass shape
    aspect: f32, // target[1]/target[0], needed by the shader to rotate correctly despite x/y using different physical scales
}

impl Instance {
    fn dot(p: &Particle, target: [u32; 2]) -> Self {
        Self {
            pos: [p.x, p.y],
            half_size: [
                p.size * 0.5 * target[1] as f32 / target[0] as f32,
                p.size * 0.5,
            ],
            color: [1.0, 1.0, 1.0, p.alpha],
            shape: [0.0, 1.0],
            rotation: 0.0,
            aspect: target[1] as f32 / target[0] as f32,
        }
    }

    fn bubble(p: &Particle, rgb: [f32; 3], target: [u32; 2]) -> Self {
        Self {
            pos: [p.x, p.y],
            half_size: [p.size * target[1] as f32 / target[0] as f32, p.size],
            color: [rgb[0], rgb[1], rgb[2], p.alpha],
            shape: [1.0, 1.0],
            rotation: 0.0,
            aspect: target[1] as f32 / target[0] as f32,
        }
    }

    fn rain(p: &Particle, target: [u32; 2]) -> Self {
        // Fixed 2px stroke in this demo. p.size is the segment length / canvas height.
        let half_height = p.size * 0.5 + 1.0 / target[1] as f32;
        Self {
            pos: [p.x, p.y + p.size * 0.5],
            half_size: [1.0 / target[0] as f32, half_height],
            color: [173.0 / 255.0, 216.0 / 255.0, 230.0 / 255.0, p.alpha],
            shape: [2.0, half_height * target[1] as f32],
            rotation: 0.0,
            aspect: target[1] as f32 / target[0] as f32,
        }
    }

    /// Grass blade, rendered as a rounded-cap capsule leaning by `angle` (radians, 0 = straight
    /// up) around its ground anchor. Unlike `rain`, `p.size` is already HALF the full blade
    /// length (see `Grass`'s doc comment), so no extra `* 0.5` is needed here.
    fn grass(p: &Particle, angle: f32, target: [u32; 2]) -> Self {
        let half_height = p.size + 1.0 / target[1] as f32;
        Self {
            pos: [p.x, p.y],
            half_size: [1.0 / target[0] as f32, half_height],
            color: [0.25, 0.65, 0.2, p.alpha],
            shape: [2.0, half_height * target[1] as f32],
            rotation: angle,
            aspect: target[1] as f32 / target[0] as f32,
        }
    }
}

const SHADER: &str = r#"
override SRGB_TARGET: bool = false;

fn srgb_to_linear(color: vec3<f32>) -> vec3<f32> {
    return select(pow((color + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4)), color / 12.92, color <= vec3<f32>(0.04045));
}

struct Instance {
    @location(0) pos: vec2<f32>,
    @location(1) half_size: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) shape: vec2<f32>,
    @location(4) rotation: f32,
    @location(5) aspect: f32,
};

struct VsOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) shape: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32, instance: Instance) -> VsOut {
    // unit quad corners, generated from the vertex index (no vertex buffer needed)
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(-1.0, 1.0),
        vec2<f32>(-1.0, 1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
    );
    let corner = corners[vertex_index];

    // instance.pos is in [0,1] canvas space (y-down); convert to NDC (y-up)
    let center_ndc = vec2<f32>(instance.pos.x * 2.0 - 1.0, 1.0 - instance.pos.y * 2.0);

    // x and y use different physical scales (x is NDC-fraction-of-width, y is
    // NDC-fraction-of-height), so a naive rotation of `corner * half_size` would skew the
    // shape. Convert to an equal-unit space (both axes in height-fraction units) before
    // rotating, then convert the rotated x back. At rotation=0 this reduces exactly to the
    // original `corner * half_size`, so every non-grass (unrotated) shape is unaffected.
    let equal_units = vec2<f32>(instance.half_size.x / instance.aspect, instance.half_size.y) * corner;
    let s = sin(instance.rotation);
    let c = cos(instance.rotation);
    let rotated = vec2<f32>(equal_units.x * c - equal_units.y * s, equal_units.x * s + equal_units.y * c);
    let offset = vec2<f32>(rotated.x * instance.aspect, rotated.y) * 2.0;

    var out: VsOut;
    out.clip_position = vec4<f32>(center_ndc + offset, 0.0, 1.0);
    out.uv = corner;
    out.color = instance.color;
    out.shape = instance.shape;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    var distance = length(in.uv);
    if in.shape.x > 1.5 {
        // Capsule SDF in units of the stroke's radius. The middle is a straight
        // segment, not an elongated circle; only the two end caps are rounded.
        distance = length(vec2<f32>(in.uv.x, max(abs(in.uv.y) * in.shape.y - (in.shape.y - 1.0), 0.0)));
    }
    let aa = max(fwidth(distance), 0.001);
    var coverage = 1.0 - smoothstep(1.0 - aa, 1.0, distance);
    if in.shape.x < 0.5 {
        coverage = 1.0 - smoothstep(0.2, 1.0, distance);
    }
    var rgb = in.color.rgb;
    if SRGB_TARGET {
        // Canvas HSL colors are sRGB; an sRGB attachment encodes linear shader output.
        rgb = srgb_to_linear(rgb);
    }
    return vec4<f32>(rgb, in.color.a * coverage);
}
"#;

fn particle_pipeline(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("particles"),
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("particle pipeline"), layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader, entry_point: Some("vs_main"),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Instance>() as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32x2, 4 => Float32, 5 => Float32],
            })],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader, entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState::ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })],
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: &[("SRGB_TARGET", if format.is_srgb() { 1.0 } else { 0.0 })],
                ..Default::default()
            },
        }),
        primitive: wgpu::PrimitiveState::default(), depth_stencil: None,
        multisample: wgpu::MultisampleState::default(), multiview_mask: None, cache: None,
    })
}

struct GpuState {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
}

struct App {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    snow: Snow,
    stars: Stars,
    rain: Rain,
    bubbles: Bubbles,
    fog: Fog,
    grass: Grass,
    last_frame: std::time::Instant,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            snow: Snow::new(150, 42),
            stars: Stars::new(100, 7),
            rain: Rain::new(120, 99),
            bubbles: Bubbles::new(100, 24),
            fog: Fog::new(14, 51),
            grass: Grass::new(60, 13),
            last_frame: std::time::Instant::now(),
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

        let pipeline = particle_pipeline(&device, config.format);

        self.gpu = Some(GpuState {
            surface,
            device,
            queue,
            config,
            pipeline,
        });
    }

    fn render(&mut self) {
        let now = std::time::Instant::now();
        let dt = (now - self.last_frame).as_secs_f32();
        self.last_frame = now;
        self.snow.update(dt);
        self.stars.update(dt);
        self.rain.update(dt);
        self.bubbles.update(dt);
        self.fog.update(dt);
        self.grass.update(dt);

        let Some(gpu) = &mut self.gpu else { return };
        let target = [gpu.config.width, gpu.config.height];
        let instances: Vec<Instance> = self
            .bubbles
            .particles()
            .iter()
            .zip(self.bubbles.colors())
            .map(|(p, rgb)| Instance::bubble(p, *rgb, target))
            .chain(
                self.stars
                    .particles()
                    .iter()
                    .chain(self.snow.particles())
                    .chain(self.fog.particles())
                    .map(|p| Instance::dot(p, target)),
            )
            .chain(
                self.rain
                    .particles()
                    .iter()
                    .map(|p| Instance::rain(p, target)),
            )
            .chain(
                self.grass
                    .particles()
                    .iter()
                    .zip(self.grass.angles())
                    .map(|(p, angle)| Instance::grass(p, *angle, target)),
            )
            .collect();

        let instance_buffer = gpu
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("instances"),
                contents: bytemuck::cast_slice(&instances),
                usage: wgpu::BufferUsages::VERTEX,
            });

        let frame = match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            other => {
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
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("effects layer"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.01,
                            g: 0.01,
                            b: 0.04,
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
            pass.set_pipeline(&gpu.pipeline);
            pass.set_vertex_buffer(0, instance_buffer.slice(..));
            pass.draw(0..6, 0..instances.len() as u32);
        }
        gpu.queue.submit(Some(encoder.finish()));
        gpu.queue.present(frame);
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let attrs = Window::default_attributes()
            .with_title("FreeShow effects demo: bubbles + stars + snow + rain + fog + grass (#20)");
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

#[cfg(test)]
mod tests {
    use super::*;
    use proworship_effects::Particle;

    fn render_instances_sized(
        format: wgpu::TextureFormat,
        instances: &[Instance],
        width: u32,
        height: u32,
    ) -> Vec<u8> {
        // Requires an actual GPU adapter; never silently skip or substitute a mock.
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
            .expect("GPU adapter for readback test");
        eprintln!("readback adapter: {:?}", adapter.get_info());
        let (device, queue) =
            pollster::block_on(adapter.request_device(&Default::default())).expect("GPU device");
        let pipeline = particle_pipeline(&device, format);
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("effects readback target"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(instances),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let bytes_per_row = width * 4;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (bytes_per_row * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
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
            pass.set_pipeline(&pipeline);
            pass.set_vertex_buffer(0, vertices.slice(..));
            pass.draw(0..6, 0..instances.len() as u32);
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
                    bytes_per_row: Some(bytes_per_row),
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

    fn render_instances(format: wgpu::TextureFormat, instances: &[Instance]) -> Vec<u8> {
        render_instances_sized(format, instances, 128, 64)
    }

    fn render_pixels(format: wgpu::TextureFormat, bubble_alpha: f32) -> Vec<u8> {
        let bubble = Particle {
            x: 0.25,
            y: 0.5,
            size: 0.25,
            alpha: bubble_alpha,
        };
        let rain = Particle {
            x: 0.75,
            y: 0.25,
            size: 0.5,
            alpha: 1.0,
        };
        let instances = [
            Instance::bubble(&bubble, [1.0, 0.4, 0.4], [128, 64]),
            Instance::rain(&rain, [128, 64]),
        ];
        render_instances(format, &instances)
    }

    #[test]
    fn rotated_grass_capsule_renders_as_a_genuine_diagonal_stroke_not_a_vertical_or_round_shape() {
        // A real GPU regression check for the shader's rotation math (the CPU-only
        // `rotation_zero_reproduces_the_unrotated_offset_regardless_of_aspect` test above only
        // covers the rotation=0 identity case). Square target keeps aspect=1 so the expected
        // pixel geometry is simple to reason about by hand.
        let grass = Particle {
            x: 0.5,
            y: 0.5,
            size: 0.28,
            alpha: 1.0,
        };
        let instance = Instance::grass(&grass, std::f32::consts::FRAC_PI_4, [64, 64]);
        let pixels = render_instances_sized(wgpu::TextureFormat::Rgba8Unorm, &[instance], 64, 64);
        let covered = |x: usize, y: usize| pixels[(y * 64 + x) * 4 + 3] > 10;

        // On the actual 45-degree diagonal through the center, both toward one end and the other.
        assert!(
            covered(40, 40),
            "expected the diagonal stroke to cover (40,40)"
        );
        assert!(
            covered(20, 19),
            "expected the diagonal stroke to cover (20,19)"
        );
        // The anti-diagonal (same offset magnitude, opposite x sign) must stay clear - otherwise
        // this would just be a blob or an unrotated cross, not a tilted stroke.
        assert!(
            !covered(24, 40),
            "anti-diagonal point (24,40) should NOT be covered by a +45 degree stroke"
        );
        // Directly above/below center (pure vertical offset, zero rotation's own axis) must stay
        // clear - the control check that rotation actually moved the stroke off vertical.
        assert!(
            !covered(32, 20),
            "point straight above center should NOT be covered once rotated 45 degrees"
        );
        assert!(
            !covered(32, 44),
            "point straight below center should NOT be covered once rotated 45 degrees"
        );
        // Directly left/right of center (pure horizontal offset) must also stay clear - the
        // stroke is thin, not a disc or a horizontal bar.
        assert!(
            !covered(45, 32),
            "point directly right of center should NOT be covered by a thin diagonal stroke"
        );
    }

    #[test]
    fn srgb_gpu_target_preserves_the_source_hsl_color() {
        let pixels = render_pixels(wgpu::TextureFormat::Rgba8UnormSrgb, 1.0);
        let center = &pixels[(32 * 128 + 32) * 4..(32 * 128 + 32) * 4 + 4];
        for (actual, expected) in center.iter().zip([255u8, 102, 102, 255]) {
            assert!(
                actual.abs_diff(expected) <= 2,
                "sRGB bubble center: {center:?}"
            );
        }
    }

    #[test]
    fn offscreen_gpu_preserves_bubble_color_alpha_and_rain_stroke() {
        let pixels = render_pixels(wgpu::TextureFormat::Rgba8Unorm, 0.2);
        let pixel = |x: usize, y: usize| &pixels[(y * 128 + x) * 4..(y * 128 + x) * 4 + 4];
        // Red disc over transparent: straight RGB multiplied by alpha, alpha retained.
        let center = pixel(32, 32);
        for (actual, expected) in center.iter().zip([51u8, 20, 20, 51]) {
            assert!(actual.abs_diff(expected) <= 2, "bubble center: {center:?}");
        }
        // 16px radius in BOTH axes despite the 2:1 target; disc corners stay clear.
        assert!(pixel(45, 32)[3] >= 49);
        assert!(pixel(32, 45)[3] >= 49);
        assert_eq!(pixel(47, 47)[3], 0);
        // Constant-width vertical stroke, not the old radial dot/ellipse falloff.
        assert!(pixel(95, 20)[3] > 90);
        assert!(pixel(95, 44)[3] > 90);
        assert_eq!(pixel(92, 32)[3], 0);
        assert_eq!(pixel(95, 13)[3], 0);
        assert_eq!(pixel(95, 50)[3], 0);
    }

    #[test]
    fn bubble_quads_are_circular_in_pixels_on_non_square_targets() {
        let particle = Particle {
            x: 0.5,
            y: 0.25,
            size: 0.02,
            alpha: 0.2,
        };
        let instance = Instance::bubble(&particle, [0.4, 0.7, 1.0], [2000, 1000]);
        assert_eq!(instance.pos, [0.5, 0.25]);
        assert_eq!(instance.half_size, [0.01, 0.02]);
        assert_eq!(instance.color, [0.4, 0.7, 1.0, 0.2]);
        assert_eq!(instance.shape[0], 1.0); // filled disc, not snow's radial falloff
    }

    #[test]
    fn rain_quads_enclose_a_two_pixel_round_capped_vertical_stroke() {
        let particle = Particle {
            x: 0.5,
            y: 0.25,
            size: 0.02,
            alpha: 0.5,
        };
        let instance = Instance::rain(&particle, [2000, 1000]);
        assert_eq!(instance.pos, [0.5, 0.26]);
        assert!((instance.half_size[0] - 0.0005).abs() < 1e-7);
        assert!((instance.half_size[1] - 0.011).abs() < 1e-7);
        assert_eq!(instance.shape, [2.0, 11.0]); // capsule with 10px segment half-length
    }

    #[test]
    fn grass_quads_are_a_capsule_carrying_its_lean_angle_unlike_rains_always_vertical_stroke() {
        let particle = Particle {
            x: 0.5,
            y: 0.6,
            size: 0.01,
            alpha: 1.0,
        };
        let instance = Instance::grass(&particle, 0.3, [2000, 1000]);
        assert_eq!(instance.pos, [0.5, 0.6]); // unlike rain, grass's p.y is already the capsule center
        assert!((instance.half_size[0] - 0.0005).abs() < 1e-7);
        assert!((instance.half_size[1] - 0.011).abs() < 1e-7);
        assert_eq!(instance.shape, [2.0, 11.0]);
        assert_eq!(instance.rotation, 0.3);
        // a straight (unswayed) blade must carry rotation=0 despite sharing rain's geometry
        let straight = Instance::rain(&particle, [2000, 1000]);
        assert_eq!(Instance::grass(&particle, 0.0, [2000, 1000]).rotation, 0.0);
        assert_ne!(straight.pos, instance.pos); // sanity: still a distinct constructor, not an alias
    }

    #[test]
    fn rotation_zero_reproduces_the_unrotated_offset_regardless_of_aspect() {
        // Spot-check the shader's rotation math on the CPU: at rotation=0 the equal-unit
        // round-trip (divide by aspect, rotate by identity, multiply by aspect) must be a
        // no-op, otherwise every pre-existing non-grass shape would visibly shift.
        for aspect in [0.5_f32, 1.0, 2.0, 1080.0 / 1920.0] {
            let half_size = [0.004_f32, 0.011_f32];
            let equal_units = [half_size[0] / aspect, half_size[1]];
            let (s, c) = (0.0_f32.sin(), 0.0_f32.cos());
            let rotated = [
                equal_units[0] * c - equal_units[1] * s,
                equal_units[0] * s + equal_units[1] * c,
            ];
            let back = [rotated[0] * aspect, rotated[1]];
            assert!((back[0] - half_size[0]).abs() < 1e-6);
            assert!((back[1] - half_size[1]).abs() < 1e-6);
        }
    }
}

fn main() {
    let event_loop = EventLoop::new().expect("create event loop");
    let mut app = App::new();
    event_loop.run_app(&mut app).expect("run event loop");
}

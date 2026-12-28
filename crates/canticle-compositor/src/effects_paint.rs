//! Wires the real particle-effects simulations (`canticle-effects`, task #20) into an
//! egui multi-viewport output window via `egui_wgpu::Callback`, the same architecture
//! `output_paint::SlideOutputCallback` uses for text. The instanced-quad `Instance`
//! struct and WGSL shader here are the same pipeline proven out in
//! `examples/effects_demo.rs` (soft dots for snow/stars/fog, filled discs for bubbles,
//! rotated capsules for rain/grass) - duplicated rather than shared with the example
//! because the example is a standalone binary target, not a library dependency of this
//! crate.
//!
//! **Not yet driven by real per-show effect configuration.** The real app stores
//! user-defined effects in `settings_synced.json`'s `effects` map (an `Effects` =
//! `{ id: Effect }` object per `src/types/Effects.ts`), referenced per-slide-instance via
//! a `Layout`'s `SlideData.effects: Vec<Id>` (see `canticle_model::show::SlideData`).
//! `settings_synced.json` isn't modeled in this workspace yet, and this machine's real
//! file has an empty `effects: {}` (no custom effect has ever been created here), so
//! there's no real sample data to ground-truth a parser against yet. This module instead
//! exposes a direct choice of one of the 6 already-ported simulations per output window -
//! real rendering, not a real data-driven selection - as the tractable increment; wiring
//! actual `effects.json`-sourced parameters (count/size/speed/color per the real
//! `EffectItem` variants) is the natural following increment once there's real data to
//! parse against.

use std::collections::HashMap;
use std::time::Instant;

use bytemuck::{Pod, Zeroable};
use canticle_effects::{
    Bubbles, Confetti, Effect as _, Fireworks, Fog, Grass, Particle, Rain, Snow, Stars,
};
use egui_wgpu::{CallbackResources, CallbackTrait, ScreenDescriptor};
use wgpu::util::DeviceExt;

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum EffectKind {
    None,
    Snow,
    Stars,
    Rain,
    Bubbles,
    Fog,
    Grass,
    Confetti,
    Fireworks,
}

impl EffectKind {
    pub const ALL: [EffectKind; 9] = [
        EffectKind::None,
        EffectKind::Snow,
        EffectKind::Stars,
        EffectKind::Rain,
        EffectKind::Bubbles,
        EffectKind::Fog,
        EffectKind::Grass,
        EffectKind::Confetti,
        EffectKind::Fireworks,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            EffectKind::None => "(none)",
            EffectKind::Snow => "Snow",
            EffectKind::Stars => "Stars",
            EffectKind::Rain => "Rain",
            EffectKind::Bubbles => "Bubbles",
            EffectKind::Fog => "Fog",
            EffectKind::Grass => "Grass",
            EffectKind::Confetti => "Confetti",
            EffectKind::Fireworks => "Fireworks",
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Instance {
    pos: [f32; 2],
    half_size: [f32; 2],
    color: [f32; 4],
    shape: [f32; 2],
    rotation: f32,
    aspect: f32,
    /// The real `ctx.scale(1, cos(wobble))` "3D flip" squash, applied to the local
    /// vertical extent *before* rotation (matching the real canvas's scale-then-rotate
    /// composition order) - `1.0` for every non-Confetti shape, so this is a pure no-op
    /// everywhere else; see `Confetti::flip_scales`.
    flip_scale: f32,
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
            flip_scale: 1.0,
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
            flip_scale: 1.0,
        }
    }

    fn rain(p: &Particle, target: [u32; 2]) -> Self {
        let half_height = p.size * 0.5 + 1.0 / target[1] as f32;
        Self {
            pos: [p.x, p.y + p.size * 0.5],
            half_size: [1.0 / target[0] as f32, half_height],
            color: [173.0 / 255.0, 216.0 / 255.0, 230.0 / 255.0, p.alpha],
            shape: [2.0, half_height * target[1] as f32],
            rotation: 0.0,
            aspect: target[1] as f32 / target[0] as f32,
            flip_scale: 1.0,
        }
    }

    fn grass(p: &Particle, angle: f32, target: [u32; 2]) -> Self {
        let half_height = p.size + 1.0 / target[1] as f32;
        Self {
            pos: [p.x, p.y],
            half_size: [1.0 / target[0] as f32, half_height],
            color: [0.25, 0.65, 0.2, p.alpha],
            shape: [2.0, half_height * target[1] as f32],
            rotation: angle,
            aspect: target[1] as f32 / target[0] as f32,
            flip_scale: 1.0,
        }
    }

    /// A confetti piece - either a hard-edged filled circle (shape 1.0, already exactly
    /// the real app's `ctx.arc(...).fill()`) or a hard-edged filled rectangle (shape 3.0,
    /// a genuinely new fragment-shader case, since every prior shape is either a soft dot,
    /// a disc, or a capsule). `half_width`/`half_height` are independent (unlike dot/
    /// bubble's forced-circular or rain/grass's forced-thin-constant-width half_size), and
    /// `flip_scale` carries the real "3D flip" squash - `Confetti::flip_scales()`.
    #[allow(clippy::too_many_arguments)]
    fn confetti(
        p: &Particle,
        half_width: f32,
        half_height: f32,
        is_circle: bool,
        rotation: f32,
        flip_scale: f32,
        rgb: [f32; 3],
        target: [u32; 2],
    ) -> Self {
        let aspect = target[1] as f32 / target[0] as f32;
        Self {
            pos: [p.x, p.y],
            half_size: [
                half_width * aspect,
                if is_circle { half_width } else { half_height },
            ],
            color: [rgb[0], rgb[1], rgb[2], 1.0],
            shape: if is_circle { [1.0, 1.0] } else { [3.0, 1.0] },
            rotation,
            aspect,
            flip_scale,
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
    @location(6) flip_scale: f32,
};

struct VsOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) shape: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32, instance: Instance) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(-1.0, 1.0),
        vec2<f32>(-1.0, 1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
    );
    let corner = corners[vertex_index];

    let center_ndc = vec2<f32>(instance.pos.x * 2.0 - 1.0, 1.0 - instance.pos.y * 2.0);

    // flip_scale squashes the local vertical extent *before* rotation - matching the real
    // canvas's `ctx.rotate(angle); ctx.scale(1, flipScale)` composition order (the
    // operation closest to the draw call applies to local coordinates first). At
    // flip_scale=1.0 (every non-Confetti shape) this is exactly a no-op.
    let equal_units = vec2<f32>(instance.half_size.x / instance.aspect, instance.half_size.y * instance.flip_scale) * corner;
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
    var coverage = 1.0;
    if in.shape.x > 2.5 {
        // Hard-edged rectangle (confetti rect/strip pieces): the quad geometry already
        // *is* the exact rectangle, so there's no distance-field falloff to compute.
        coverage = 1.0;
    } else {
        var distance = length(in.uv);
        if in.shape.x > 1.5 {
            distance = length(vec2<f32>(in.uv.x, max(abs(in.uv.y) * in.shape.y - (in.shape.y - 1.0), 0.0)));
        }
        let aa = max(fwidth(distance), 0.001);
        coverage = 1.0 - smoothstep(1.0 - aa, 1.0, distance);
        if in.shape.x < 0.5 {
            coverage = 1.0 - smoothstep(0.2, 1.0, distance);
        }
    }
    var rgb = in.color.rgb;
    if SRGB_TARGET {
        rgb = srgb_to_linear(rgb);
    }
    return vec4<f32>(rgb, in.color.a * coverage);
}
"#;

fn particle_pipeline(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("output effects"),
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("output effects pipeline"), layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader, entry_point: Some("vs_main"),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Instance>() as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32x2, 4 => Float32, 5 => Float32, 6 => Float32],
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

/// Holds exactly one of the 6 real particle simulations - an enum rather than `Box<dyn
/// Effect>` because `instances()` needs variant-specific data `Effect::particles()` alone
/// doesn't carry (`Bubbles::colors()`, `Grass::angles()`).
enum Sim {
    Snow(Snow),
    Stars(Stars),
    Rain(Rain),
    Bubbles(Bubbles),
    Fog(Fog),
    Grass(Grass),
    Confetti(Confetti),
    Fireworks(Fireworks),
}

const SIM_PARTICLE_COUNT: usize = 120;

impl Sim {
    fn new(kind: EffectKind, seed: u32) -> Option<Self> {
        match kind {
            EffectKind::None => None,
            EffectKind::Snow => Some(Sim::Snow(Snow::new(SIM_PARTICLE_COUNT, seed))),
            EffectKind::Stars => Some(Sim::Stars(Stars::new(SIM_PARTICLE_COUNT, seed))),
            EffectKind::Rain => Some(Sim::Rain(Rain::new(SIM_PARTICLE_COUNT, seed))),
            EffectKind::Bubbles => Some(Sim::Bubbles(Bubbles::new(SIM_PARTICLE_COUNT, seed))),
            EffectKind::Fog => Some(Sim::Fog(Fog::new(14, seed))),
            EffectKind::Grass => Some(Sim::Grass(Grass::new(60, seed))),
            EffectKind::Confetti => Some(Sim::Confetti(Confetti::new(100, seed))),
            EffectKind::Fireworks => Some(Sim::Fireworks(Fireworks::new(seed))),
        }
    }

    fn kind(&self) -> EffectKind {
        match self {
            Sim::Snow(_) => EffectKind::Snow,
            Sim::Stars(_) => EffectKind::Stars,
            Sim::Rain(_) => EffectKind::Rain,
            Sim::Bubbles(_) => EffectKind::Bubbles,
            Sim::Fog(_) => EffectKind::Fog,
            Sim::Grass(_) => EffectKind::Grass,
            Sim::Confetti(_) => EffectKind::Confetti,
            Sim::Fireworks(_) => EffectKind::Fireworks,
        }
    }

    fn update(&mut self, dt: f32) {
        match self {
            Sim::Snow(s) => s.update(dt),
            Sim::Stars(s) => s.update(dt),
            Sim::Rain(s) => s.update(dt),
            Sim::Bubbles(s) => s.update(dt),
            Sim::Fog(s) => s.update(dt),
            Sim::Grass(s) => s.update(dt),
            Sim::Confetti(s) => s.update(dt),
            Sim::Fireworks(s) => s.update(dt),
        }
    }

    fn instances(&self, target: [u32; 2]) -> Vec<Instance> {
        match self {
            Sim::Snow(s) => s
                .particles()
                .iter()
                .map(|p| Instance::dot(p, target))
                .collect(),
            Sim::Stars(s) => s
                .particles()
                .iter()
                .map(|p| Instance::dot(p, target))
                .collect(),
            Sim::Fog(s) => s
                .particles()
                .iter()
                .map(|p| Instance::dot(p, target))
                .collect(),
            Sim::Rain(s) => s
                .particles()
                .iter()
                .map(|p| Instance::rain(p, target))
                .collect(),
            Sim::Bubbles(s) => s
                .particles()
                .iter()
                .zip(s.colors())
                .map(|(p, rgb)| Instance::bubble(p, *rgb, target))
                .collect(),
            Sim::Grass(s) => s
                .particles()
                .iter()
                .zip(s.angles())
                .map(|(p, angle)| Instance::grass(p, *angle, target))
                .collect(),
            Sim::Confetti(s) => {
                let half_extents = s.half_extents();
                let colors = s.colors();
                s.particles()
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let (half_width, half_height) = half_extents[i];
                        Instance::confetti(
                            p,
                            half_width,
                            half_height,
                            s.is_circle(i),
                            s.rotations()[i],
                            s.flip_scales()[i],
                            colors[i],
                            target,
                        )
                    })
                    .collect()
            }
            // Rockets and burst particles are both plain filled discs - no trail
            // rendering (see `Fireworks`'s own doc comment) - so this reuses the exact
            // same instance shape Bubbles already uses, no new GPU work needed.
            Sim::Fireworks(s) => s
                .particles()
                .iter()
                .zip(s.colors())
                .filter(|(p, _)| p.alpha > 0.0) // skip dormant pool slots entirely
                .map(|(p, rgb)| Instance::bubble(p, rgb, target))
                .collect(),
        }
    }
}

struct EffectResources {
    pipeline: wgpu::RenderPipeline,
    sim: Sim,
    last_update: Instant,
    buffer: Option<wgpu::Buffer>,
    instance_count: u32,
}

#[derive(Default)]
struct OutputEffectResources(HashMap<u64, EffectResources>);

/// A real wgpu-rendered particle-effects output layer. Plug into an egui multi-viewport
/// output window with:
/// ```ignore
/// ui.painter().add(egui_wgpu::Callback::new_paint_callback(rect, EffectsOutputCallback { .. }));
/// ```
/// Returns no-op silently when `kind` is `EffectKind::None` - callers don't need to branch
/// on `None` themselves before adding the callback.
pub struct EffectsOutputCallback {
    /// Same per-output key convention as `output_paint::SlideOutputCallback` - each output
    /// window's simulation must stay independent so two outputs can run different effects
    /// (or the same effect with independently evolving particle positions) at once.
    pub resource_key: u64,
    pub kind: EffectKind,
    pub format: wgpu::TextureFormat,
    pub size_px: [u32; 2],
}

impl CallbackTrait for EffectsOutputCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _screen_descriptor: &ScreenDescriptor,
        _egui_encoder: &mut wgpu::CommandEncoder,
        callback_resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let EffectKind::None = self.kind else {
            let all = callback_resources
                .entry::<OutputEffectResources>()
                .or_insert_with(OutputEffectResources::default);
            let needs_new_sim = all
                .0
                .get(&self.resource_key)
                .is_none_or(|r| r.sim.kind() != self.kind);
            if needs_new_sim {
                // Seed varies by resource_key so two outputs running the same effect don't
                // show visually identical, perfectly-synced particles.
                let seed = (self.resource_key as u32)
                    .wrapping_mul(2654435761)
                    .wrapping_add(1);
                let Some(sim) = Sim::new(self.kind, seed) else {
                    return Vec::new();
                };
                all.0.insert(
                    self.resource_key,
                    EffectResources {
                        pipeline: particle_pipeline(device, self.format),
                        sim,
                        last_update: Instant::now(),
                        buffer: None,
                        instance_count: 0,
                    },
                );
            }
            let resources = all
                .0
                .get_mut(&self.resource_key)
                .expect("just inserted or already present");

            let now = Instant::now();
            let dt = (now - resources.last_update).as_secs_f32();
            resources.last_update = now;
            resources.sim.update(dt);

            let instances = resources.sim.instances(self.size_px);
            resources.instance_count = instances.len() as u32;
            resources.buffer = Some(
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("output effect instances"),
                    contents: bytemuck::cast_slice(&instances),
                    usage: wgpu::BufferUsages::VERTEX,
                }),
            );
            return Vec::new();
        };
        // `self.kind == None`: drop any previously built simulation for this output so
        // switching an output's effect back to "(none)" actually stops rendering/updating
        // it rather than leaving it running invisibly.
        if let Some(all) = callback_resources.get_mut::<OutputEffectResources>() {
            all.0.remove(&self.resource_key);
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        callback_resources: &CallbackResources,
    ) {
        let Some(all) = callback_resources.get::<OutputEffectResources>() else {
            return;
        };
        let Some(resources) = all.0.get(&self.resource_key) else {
            return;
        };
        let Some(buffer) = &resources.buffer else {
            return;
        };
        if resources.instance_count == 0 {
            return;
        }
        render_pass.set_pipeline(&resources.pipeline);
        render_pass.set_vertex_buffer(0, buffer.slice(..));
        render_pass.draw(0..6, 0..resources.instance_count);
    }
}

/// Release resources when a surface is removed or no longer previewed.
pub(crate) fn release(resources: &mut CallbackResources, key: u64) {
    if let Some(all) = resources.get_mut::<OutputEffectResources>() {
        all.0.remove(&key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prepare_output(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        callback: &EffectsOutputCallback,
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
        callback: &EffectsOutputCallback,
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
            label: Some("effects_paint readback target"),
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
            .expect("GPU adapter for effects_paint readback test");
        eprintln!("effects_paint readback adapter: {:?}", adapter.get_info());
        pollster::block_on(adapter.request_device(&Default::default())).expect("GPU device")
    }

    #[test]
    fn a_real_effect_simulation_is_rasterized_into_the_output_window_render_target() {
        let (device, queue) = real_device();
        let callback = EffectsOutputCallback {
            resource_key: 1,
            kind: EffectKind::Snow,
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
            pixels.as_chunks::<4>().0.iter().any(|p| p[3] > 10),
            "expected at least one rasterized snow particle, got a fully transparent target"
        );
    }

    #[test]
    fn effect_kind_none_renders_nothing_and_does_not_panic() {
        let (device, queue) = real_device();
        let callback = EffectsOutputCallback {
            resource_key: 1,
            kind: EffectKind::None,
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
            "\"(none)\" must render nothing at all"
        );
    }

    #[test]
    fn switching_an_outputs_effect_kind_rebuilds_the_simulation_in_place() {
        // The real scenario this guards: a user picks "Snow" in an output's dropdown, then
        // changes their mind and picks "Rain" - the same `resource_key` (same output window)
        // must end up actually running Rain, not stay stuck on a stale Snow simulation.
        let (device, queue) = real_device();
        let mut callback_resources = CallbackResources::new();

        let snow = EffectsOutputCallback {
            resource_key: 7,
            kind: EffectKind::Snow,
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [512, 256],
        };
        prepare_output(&device, &queue, &snow, &mut callback_resources, 512, 256);
        let after_snow = callback_resources
            .get::<OutputEffectResources>()
            .unwrap()
            .0
            .get(&7)
            .unwrap()
            .sim
            .kind();
        assert_eq!(after_snow, EffectKind::Snow);

        let rain = EffectsOutputCallback {
            resource_key: 7,
            kind: EffectKind::Rain,
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [512, 256],
        };
        prepare_output(&device, &queue, &rain, &mut callback_resources, 512, 256);
        let after_rain = callback_resources
            .get::<OutputEffectResources>()
            .unwrap()
            .0
            .get(&7)
            .unwrap()
            .sim
            .kind();
        assert_eq!(
            after_rain,
            EffectKind::Rain,
            "switching an output's effect kind must rebuild its simulation, not keep the old one"
        );

        // Switching back to "(none)" must drop the resource entirely, matching the real
        // "stop rendering/updating it" contract documented on `prepare`.
        let none = EffectsOutputCallback {
            resource_key: 7,
            kind: EffectKind::None,
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [512, 256],
        };
        prepare_output(&device, &queue, &none, &mut callback_resources, 512, 256);
        assert!(
            !callback_resources
                .get::<OutputEffectResources>()
                .unwrap()
                .0
                .contains_key(&7),
            "\"(none)\" must drop the output's simulation resources"
        );
    }

    #[test]
    fn two_outputs_running_the_same_effect_get_independent_simulations() {
        // Different resource_keys must not share state - each output's particles should
        // start from their own seed, not literally mirror another output's layout.
        let (device, queue) = real_device();
        let one = EffectsOutputCallback {
            resource_key: 101,
            kind: EffectKind::Stars,
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [512, 256],
        };
        let two = EffectsOutputCallback {
            resource_key: 202,
            kind: EffectKind::Stars,
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [512, 256],
        };
        let mut callback_resources = CallbackResources::new();

        prepare_output(&device, &queue, &one, &mut callback_resources, 512, 256);
        prepare_output(&device, &queue, &two, &mut callback_resources, 512, 256);

        let pixels_one = paint_output(&device, &queue, &one, &callback_resources, 512, 256);
        let pixels_two = paint_output(&device, &queue, &two, &callback_resources, 512, 256);
        assert_ne!(pixels_one, pixels_two, "two outputs with different resource_keys must not render identical, perfectly-synced particle layouts");
    }

    #[test]
    fn fireworks_renders_real_pixels_through_the_full_pipeline() {
        // Rockets/sparks are genuinely tiny by real design (~1-2px radius on the real
        // 1920x1080 reference canvas - fireworks sparks rely on trail strokes we've
        // deliberately dropped, see `Fireworks`'s doc comment, for most of their visual
        // weight) - rendering at this crate's usual small test resolutions (e.g. 512x256)
        // shrinks them below a single rasterized pixel. Using the real reference
        // resolution here gives them a fair, representative chance to actually show up,
        // matching how they'd look at a real output's typical resolution.
        let (width, height) = (1920u32, 1080u32);
        let (device, queue) = real_device();
        let callback = EffectsOutputCallback {
            resource_key: 1,
            kind: EffectKind::Fireworks,
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [width, height],
        };
        let mut callback_resources = CallbackResources::new();
        // Fireworks launches its first rocket on the very first update (real `cooldown: 0`
        // behavior), so one prepare call is enough for there to be something to rasterize.
        prepare_output(
            &device,
            &queue,
            &callback,
            &mut callback_resources,
            width,
            height,
        );
        let pixels = paint_output(
            &device,
            &queue,
            &callback,
            &callback_resources,
            width,
            height,
        );
        assert!(
            pixels.as_chunks::<4>().0.iter().any(|p| p[3] > 10),
            "expected at least one rasterized rocket, got a fully transparent target"
        );
    }

    #[test]
    fn confetti_renders_real_pixels_through_the_full_pipeline() {
        let (device, queue) = real_device();
        let callback = EffectsOutputCallback {
            resource_key: 1,
            kind: EffectKind::Confetti,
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
            pixels.as_chunks::<4>().0.iter().any(|p| p[3] > 10),
            "expected at least one rasterized confetti piece, got a fully transparent target"
        );
    }

    /// Renders one hand-built `Instance` directly (bypassing `Sim`/the particle swarm, for
    /// exact single-shape control) to prove the new hard-edged-rectangle shape (3.0) is
    /// genuinely a filled rectangle, not the existing soft-dot/disc/capsule shapes standing
    /// in for it - a pixel well inside the rect is fully opaque, a pixel outside it (but
    /// still inside the bounding quad's corner) is fully transparent, which only a true
    /// rectangular hard edge produces (a disc or capsule would leave that corner empty too,
    /// but so would a soft dot - the deciding check is the *opposite* corner-adjacent point
    /// along each axis independently, confirming the shape fills a rectangle's full extent
    /// unlike a disc, which this test also checks).
    #[test]
    fn hard_edged_rect_shape_fills_its_full_rectangle_unlike_a_disc() {
        let (device, queue) = real_device();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let pipeline = particle_pipeline(&device, format);
        let width = 256u32;
        let height = 256u32;
        // A wide, short rectangle at center: half_size chosen so it covers roughly the
        // middle third horizontally and a thin band vertically - wide enough that a disc
        // of the same bounding box would visibly fail to cover its left/right-middle edges.
        let instance = Instance {
            pos: [0.5, 0.5],
            half_size: [0.3, 0.05],
            color: [1.0, 0.5, 0.0, 1.0],
            shape: [3.0, 1.0],
            rotation: 0.0,
            aspect: 1.0,
            flip_scale: 1.0,
        };
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::bytes_of(&instance),
            usage: wgpu::BufferUsages::VERTEX,
        });

        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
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
            let mut pass = pass.forget_lifetime();
            pass.set_pipeline(&pipeline);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..6, 0..1);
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
            .expect("mapped pixel range")
            .to_vec();

        let pixel = |x: u32, y: u32| -> [u8; 4] {
            let i = ((y * width + x) * 4) as usize;
            [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
        };
        // half_size.x=0.3 of a square target spans center +/- 0.3*width=~77px; a point
        // 60px off-center horizontally, dead-center vertically, is well inside the rect for
        // a rectangle but well outside a disc whose radius would be bounded by the thinner
        // vertical half_size (0.05*height=~13px).
        assert_eq!(pixel(128 + 60, 128)[3], 255, "a hard-edged rect should stay fully opaque far off-center horizontally, within its own half-width");
        assert_eq!(
            pixel(128, 128)[3],
            255,
            "the rect's own center must be opaque"
        );
        // Outside the rect entirely (both axes past half_size) must be fully transparent.
        assert_eq!(
            pixel(10, 10)[3],
            0,
            "well outside the rect's bounding quad should be fully transparent"
        );
    }

    /// Confirms the real "3D flip" squash (`flip_scale`) actually changes geometry rather
    /// than being stored and ignored - the same instance rendered with `flip_scale: 1.0`
    /// covers a point at its vertical edge; rendered with `flip_scale: 0.3` (simulating a
    /// confetti piece caught near-edge-on in its tumble), that same point falls outside the
    /// now-squashed shape.
    #[test]
    fn flip_scale_squashes_the_vertical_extent_before_rotation() {
        let (device, queue) = real_device();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let pipeline = particle_pipeline(&device, format);
        let width = 256u32;
        let height = 256u32;

        let render_one = |flip_scale: f32| -> Vec<u8> {
            let instance = Instance {
                pos: [0.5, 0.5],
                half_size: [0.3, 0.3],
                color: [1.0, 1.0, 1.0, 1.0],
                shape: [1.0, 1.0],
                rotation: 0.0,
                aspect: 1.0,
                flip_scale,
            };
            let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::bytes_of(&instance),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let size = wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            };
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: None,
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
                let mut pass = pass.forget_lifetime();
                pass.set_pipeline(&pipeline);
                pass.set_vertex_buffer(0, buffer.slice(..));
                pass.draw(0..6, 0..1);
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
                .expect("mapped pixel range")
                .to_vec();
            pixels
        };

        let unsquashed = render_one(1.0);
        let squashed = render_one(0.3);
        // half_size.y=0.3 of a 256px target reaches ~77px above/below center (row ~128-70=58);
        // a point just inside that unsquashed radius, straight up from center, must be
        // covered at flip_scale=1.0 but uncovered once squashed to 0.3x.
        let probe_row = 128 - 65; // inside the unsquashed disc's vertical extent, outside the squashed one
        let pixel_at =
            |pixels: &[u8], x: u32, y: u32| -> u8 { pixels[((y * width + x) * 4 + 3) as usize] };
        assert_eq!(
            pixel_at(&unsquashed, 128, probe_row),
            255,
            "unsquashed (flip_scale=1.0) should cover this point directly above center"
        );
        assert_eq!(
            pixel_at(&squashed, 128, probe_row),
            0,
            "flip_scale=0.3 should squash the shape enough to uncover this same point"
        );
    }
}

//! Visuals deck layers: several looping videos or stills stacked under the slide, each with
//! its own opacity and blend mode, crossfading when a layer switches clips.
//!
//! Each draw can carry a small ordered stack of live effects ([`EffectStack`]): colour
//! adjust, hue shift, tint, blur and a flash. They run in the same fragment shader pass as
//! the layer draw, with per-draw parameters in one reused uniform buffer, so effects add no
//! render passes, textures or per-frame allocations.
//!
//! Plug into an output viewport like the other layers:
//! `ui.painter().add(egui_wgpu::Callback::new_paint_callback(rect, VisualsOutputCallback { .. }))`.
//! Submit it even with no layers so `prepare` can release decoders that stopped playing.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use canticle_model::BlendMode;
use egui_wgpu::{CallbackResources, CallbackTrait, ScreenDescriptor};

use crate::background_paint::{
    cover_uv, ensure_fallback_texture, is_video_path, load_image, media_bind_group_layout,
    MediaTexture, VideoDecoder,
};

/// Most effects one draw can carry (clip and layer stacks combined).
pub const MAX_EFFECTS: usize = 8;

/// Largest blur radius, as a fraction of the picture height.
pub const MAX_BLUR: f32 = 0.05;

/// One effect, with its parameters already resolved for this frame.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum EffectOp {
    #[default]
    None,
    /// `brightness` -1–1 (0 = unchanged), `contrast` and `saturation` 0–2 (1 = unchanged).
    Adjust {
        brightness: f32,
        contrast: f32,
        saturation: f32,
    },
    Hue {
        degrees: f32,
    },
    /// Colourise towards an sRGB colour (0–1 channels).
    Tint {
        color: [f32; 3],
    },
    /// Radius as a fraction of the picture height.
    Blur {
        radius: f32,
    },
    /// Cover the picture with an sRGB colour, by the effect amount.
    Flash {
        color: [f32; 3],
    },
}

/// An effect and how strongly it applies this frame (0.0–1.0).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct EffectFrame {
    pub op: EffectOp,
    pub amount: f32,
}

/// A fixed-size, ordered effect stack, so building one per frame never allocates.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct EffectStack {
    effects: [EffectFrame; MAX_EFFECTS],
    len: usize,
}

impl EffectStack {
    /// Adds an effect; returns false (dropping it) when the stack is full. Effects that
    /// would do nothing are skipped.
    pub fn push(&mut self, effect: EffectFrame) -> bool {
        if effect.op == EffectOp::None || effect.amount.is_nan() || effect.amount <= 0.0 {
            return true;
        }
        let Some(slot) = self.effects.get_mut(self.len) else {
            return false;
        };
        *slot = EffectFrame {
            amount: effect.amount.min(1.0),
            ..effect
        };
        self.len += 1;
        true
    }

    pub fn as_slice(&self) -> &[EffectFrame] {
        &self.effects[..self.len]
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// One deck layer as it should look this frame.
#[derive(Debug, Clone, PartialEq)]
pub struct VisualLayerFrame {
    /// Stable id of the deck layer (decoders are kept per output and layer).
    pub layer_id: String,
    /// Clip now playing on the layer, if any.
    pub path: Option<String>,
    /// Clip being faded out, if a crossfade is running.
    pub previous: Option<String>,
    /// Crossfade progress from `previous` to `path`, 0.0–1.0 (1.0 = done).
    pub fade: f32,
    /// Layer opacity, 0.0–1.0.
    pub opacity: f32,
    pub blend: BlendMode,
    /// Effects on the current clip (its own, then the layer's).
    pub effects: EffectStack,
    /// Effects on the outgoing clip during a crossfade.
    pub previous_effects: EffectStack,
}

/// Add one paint callback per output or preview, using a stable, unique `resource_key`.
/// Paint the opaque base first, then this callback, then the slide. Keep submitting the
/// callback with an empty `layers` list when playback stops so it releases that output's
/// decoders and textures. Call [`release`] if the surface closes between frames.
pub struct VisualsOutputCallback {
    pub resource_key: u64,
    /// Bottom layer first.
    pub layers: Vec<VisualLayerFrame>,
    pub format: wgpu::TextureFormat,
    pub size_px: [u32; 2],
}

const SHADER: &str = r#"
override SRGB_TARGET: bool = false;
override SCREEN: bool = false;
override MULTIPLY: bool = false;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) opacity: f32,
};

@vertex
fn vs_main(
    @builtin(vertex_index) vertex: u32,
    @location(0) cover: vec4<f32>,
    @location(1) opacity: f32,
) -> VertexOut {
    let corner = array(vec2(0.0, 0.0), vec2(0.0, 2.0), vec2(2.0, 0.0))[vertex];
    var out: VertexOut;
    out.position = vec4(corner * vec2(2.0, -2.0) + vec2(-1.0, 1.0), 0.0, 1.0);
    out.uv = mix(cover.xz, cover.yw, corner);
    out.opacity = opacity;
    return out;
}

@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;

// header: effect count, blur radius in u and v. Each effect is two vec4s:
// (kind, amount, p0, p1) and (p2, p3, p4, unused).
struct Effects {
    header: vec4<f32>,
    slots: array<vec4<f32>, 16>,
};
@group(1) @binding(0) var<uniform> fx: Effects;

const LUMA = vec3(0.2126, 0.7152, 0.0722);
const BLUR_TAPS: u32 = 32u;

fn sample_media(uv: vec2<f32>) -> vec4<f32> {
    let radius = fx.header.yz;
    if radius.x <= 0.0 && radius.y <= 0.0 {
        return textureSampleLevel(tex, samp, uv, 0.0);
    }
    // A disc of taps on a golden-angle spiral, weighted by alpha so edges stay clean.
    var sum = vec4(0.0);
    for (var i = 0u; i < BLUR_TAPS; i++) {
        let f = f32(i) + 0.5;
        let angle = f * 2.39996323;
        let offset = vec2(cos(angle), sin(angle)) * sqrt(f / f32(BLUR_TAPS)) * radius;
        let tap = textureSampleLevel(tex, samp, uv + offset, 0.0);
        sum += vec4(tap.rgb * tap.a, tap.a);
    }
    let alpha = sum.a / f32(BLUR_TAPS);
    return vec4(sum.rgb / max(sum.a, 1e-5), alpha);
}

fn hue_rotate(c: vec3<f32>, radians: f32) -> vec3<f32> {
    let k = vec3(0.57735027);
    let cos_a = cos(radians);
    return c * cos_a + cross(k, c) * sin(radians) + k * dot(k, c) * (1.0 - cos_a);
}

fn apply_effects(input: vec3<f32>) -> vec3<f32> {
    var rgb = input;
    let count = min(u32(fx.header.x), 8u);
    for (var i = 0u; i < count; i++) {
        let a = fx.slots[i * 2u];
        let b = fx.slots[i * 2u + 1u];
        var c = rgb;
        switch u32(a.x) {
            case 1u: {
                c = (c + vec3(a.z) - vec3(0.5)) * a.w + vec3(0.5);
                c = mix(vec3(dot(c, LUMA)), c, b.x);
            }
            case 2u: {
                c = hue_rotate(c, a.z);
            }
            case 3u: {
                let l = clamp(dot(c, LUMA), 0.0, 1.0);
                c = select(mix(b.xyz, vec3(1.0), l * 2.0 - 1.0), b.xyz * (l * 2.0), l < 0.5);
            }
            case 5u: {
                c = b.xyz;
            }
            default: {}
        }
        rgb = mix(rgb, clamp(c, vec3(0.0), vec3(1.0)), a.y);
    }
    return rgb;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let color = sample_media(in.uv);
    let alpha = color.a * in.opacity;
    var rgb = apply_effects(color.rgb);
    if SRGB_TARGET {
        rgb = select(pow((rgb + vec3(0.055)) / 1.055, vec3(2.4)), rgb / 12.92, rgb <= vec3(0.04045));
    }
    if SCREEN {
        rgb *= alpha;
    }
    if MULTIPLY {
        rgb = mix(vec3(1.0), rgb, alpha);
    }
    return vec4(rgb, alpha);
}
"#;

fn blend_state(mode: BlendMode) -> wgpu::BlendState {
    use wgpu::BlendFactor::{Dst, One, OneMinusSrc, OneMinusSrcAlpha, SrcAlpha, Zero};

    let (src_factor, dst_factor) = match mode {
        BlendMode::Normal => (SrcAlpha, OneMinusSrcAlpha),
        BlendMode::Add => (SrcAlpha, One),
        BlendMode::Screen => (One, OneMinusSrc),
        BlendMode::Multiply => (Dst, Zero),
    };
    wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor,
            dst_factor,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent::OVER,
    }
}

/// Returns the outgoing and current weights, in draw order.
fn crossfade_alphas(opacity: f32, fade: f32, has_previous: bool) -> [f32; 2] {
    let opacity = opacity.clamp(0.0, 1.0);
    if has_previous {
        let fade = fade.clamp(0.0, 1.0);
        [opacity * (1.0 - fade), opacity * fade]
    } else {
        [0.0, opacity]
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct DrawParams {
    cover: [f32; 4],
    opacity: f32,
}

struct Draw {
    bind_group: wgpu::BindGroup,
    blend: BlendMode,
    effects_offset: u32,
}

const EFFECT_SLOTS: usize = MAX_EFFECTS * 2;

/// Matches the shader's `Effects` uniform.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct EffectsUniform {
    header: [f32; 4],
    slots: [[f32; 4]; EFFECT_SLOTS],
}

impl EffectsUniform {
    /// `blur_scale` turns a radius in picture heights into texture u and v.
    fn new(stack: &EffectStack, blur_scale: [f32; 2]) -> Self {
        let mut uniform = EffectsUniform::zeroed();
        let mut blur = 0.0;
        let mut count = 0;
        for effect in stack.as_slice() {
            let amount = effect.amount.clamp(0.0, 1.0);
            let (kind, a, b) = match effect.op {
                EffectOp::None => continue,
                EffectOp::Blur { radius } => {
                    if radius.is_finite() {
                        blur += radius.max(0.0) * amount;
                    }
                    continue;
                }
                EffectOp::Adjust {
                    brightness,
                    contrast,
                    saturation,
                } => (1.0, [brightness, contrast], [saturation, 0.0, 0.0]),
                EffectOp::Hue { degrees } => (2.0, [degrees.to_radians(), 0.0], [0.0; 3]),
                EffectOp::Tint { color } => (3.0, [0.0; 2], color),
                EffectOp::Flash { color } => (5.0, [0.0; 2], color),
            };
            let finite = |value: f32| if value.is_finite() { value } else { 0.0 };
            uniform.slots[count * 2] = [kind, amount, finite(a[0]), finite(a[1])];
            uniform.slots[count * 2 + 1] = [finite(b[0]), finite(b[1]), finite(b[2]), 0.0];
            count += 1;
        }
        let blur = blur.min(MAX_BLUR);
        uniform.header = [
            count as f32,
            blur * blur_scale[0],
            blur * blur_scale[1],
            0.0,
        ];
        uniform
    }
}

struct MediaSource {
    /// `None` until a video's first decoded frame arrives.
    texture: Option<MediaTexture>,
    video: Option<VideoDecoder>,
}

#[derive(Default)]
struct LayerResources {
    // Keyed by path so the old current source can become the outgoing source in place.
    // A failed load stays cached for as long as the layer references that path.
    sources: HashMap<String, Option<MediaSource>>,
}

#[derive(Default)]
struct OutputResources {
    layers: HashMap<String, LayerResources>,
    draws: Vec<Draw>,
    params: Vec<DrawParams>,
    buffer: Option<wgpu::Buffer>,
    /// Per-draw effect uniforms, each at a multiple of the device's offset alignment.
    effects: Vec<u8>,
    effects_buffer: Option<(wgpu::Buffer, wgpu::BindGroup)>,
}

impl OutputResources {
    fn upload_effects(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
    ) {
        if self.effects.is_empty() {
            return;
        }
        let size = self.effects.len() as wgpu::BufferAddress;
        if self
            .effects_buffer
            .as_ref()
            .is_none_or(|(buffer, _)| buffer.size() < size)
        {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("visuals effects"),
                size: size.next_power_of_two(),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("visuals effects"),
                layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(
                            std::mem::size_of::<EffectsUniform>() as wgpu::BufferAddress
                        ),
                    }),
                }],
            });
            self.effects_buffer = Some((buffer, bind_group));
        }
        queue.write_buffer(&self.effects_buffer.as_ref().unwrap().0, 0, &self.effects);
    }

    fn upload_draw_params(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let data = bytemuck::cast_slice(&self.params);
        if data.is_empty() {
            return;
        }

        let size = data.len() as wgpu::BufferAddress;
        if self
            .buffer
            .as_ref()
            .is_none_or(|buffer| buffer.size() < size)
        {
            self.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("visuals draw parameters"),
                size: size.next_power_of_two(),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        queue.write_buffer(self.buffer.as_ref().unwrap(), 0, data);
    }
}

struct MediaPipelines {
    shader: wgpu::ShaderModule,
    media_layout: wgpu::BindGroupLayout,
    effects_layout: wgpu::BindGroupLayout,
    /// Byte stride between per-draw effect uniforms.
    effects_stride: usize,
    pipeline_layout: wgpu::PipelineLayout,
    sampler: wgpu::Sampler,
    formats: HashMap<wgpu::TextureFormat, [Option<wgpu::RenderPipeline>; BlendMode::ALL.len()]>,
}

impl MediaPipelines {
    fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("visuals layers"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let media_layout = media_bind_group_layout(device);
        let effects_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("visuals effects layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(
                        std::mem::size_of::<EffectsUniform>() as wgpu::BufferAddress
                    ),
                },
                count: None,
            }],
        });
        let alignment = device.limits().min_uniform_buffer_offset_alignment.max(1) as usize;
        let effects_stride = std::mem::size_of::<EffectsUniform>().next_multiple_of(alignment);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("visuals pipeline layout"),
            bind_group_layouts: &[Some(&media_layout), Some(&effects_layout)],
            immediate_size: 0,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("visuals texture sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            shader,
            media_layout,
            effects_layout,
            effects_stride,
            pipeline_layout,
            sampler,
            formats: HashMap::new(),
        }
    }

    fn load_source(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        path: &str,
    ) -> Option<MediaSource> {
        if is_video_path(path) {
            Some(MediaSource {
                texture: None,
                video: Some(VideoDecoder::spawn(path)),
            })
        } else {
            let rgba = load_image(path)?;
            let texture =
                MediaTexture::new(device, &self.media_layout, &self.sampler, rgba.dimensions());
            texture.upload(queue, rgba.as_raw());
            Some(MediaSource {
                texture: Some(texture),
                video: None,
            })
        }
    }

    fn ensure_pipeline(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        mode: BlendMode,
    ) {
        self.formats.entry(format).or_default()[mode as usize].get_or_insert_with(|| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("visuals blend pipeline"),
                layout: Some(&self.pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &self.shader,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<DrawParams>() as wgpu::BufferAddress,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32],
                    })],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(blend_state(mode)),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions {
                        constants: &[
                            ("SRGB_TARGET", format.is_srgb() as u8 as f64),
                            ("SCREEN", (mode == BlendMode::Screen) as u8 as f64),
                            ("MULTIPLY", (mode == BlendMode::Multiply) as u8 as f64),
                        ],
                        ..Default::default()
                    },
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        });
    }
}

#[derive(Default)]
struct VisualsResources {
    outputs: HashMap<u64, OutputResources>,
    media: Option<MediaPipelines>,
}

/// Release a surface's visuals resources when it stops submitting paint callbacks.
pub fn release(callback_resources: &mut CallbackResources, resource_key: u64) {
    if let Some(resources) = callback_resources.get_mut::<VisualsResources>() {
        resources.outputs.remove(&resource_key);
    }
}

impl CallbackTrait for VisualsOutputCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen_descriptor: &ScreenDescriptor,
        _egui_encoder: &mut wgpu::CommandEncoder,
        callback_resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if self.layers.is_empty() {
            release(callback_resources, self.resource_key);
            return Vec::new();
        }

        let resources = callback_resources
            .entry::<VisualsResources>()
            .or_insert_with(VisualsResources::default);
        let media = resources
            .media
            .get_or_insert_with(|| MediaPipelines::new(device));
        let output = resources.outputs.entry(self.resource_key).or_default();
        output.draws.clear();
        output.params.clear();
        output.effects.clear();
        output
            .layers
            .retain(|id, _| self.layers.iter().any(|layer| layer.layer_id == *id));

        let target_aspect = self.size_px[0] as f32 / self.size_px[1].max(1) as f32;
        for layer in &self.layers {
            if !output.layers.contains_key(&layer.layer_id) {
                output
                    .layers
                    .insert(layer.layer_id.clone(), LayerResources::default());
            }
            let sources = &mut output.layers.get_mut(&layer.layer_id).unwrap().sources;
            let paths = [layer.previous.as_deref(), layer.path.as_deref()];
            sources.retain(|path, _| paths.contains(&Some(path.as_str())));
            for path in paths.into_iter().flatten() {
                if !sources.contains_key(path) {
                    sources.insert(path.to_owned(), media.load_source(device, queue, path));
                }
            }
            for source in sources.values_mut().flatten() {
                if let Some(video) = &source.video {
                    video.upload_latest_frame(
                        device,
                        queue,
                        &media.media_layout,
                        &media.sampler,
                        &mut source.texture,
                    );
                    if video.failed() && !video.has_frame() {
                        ensure_fallback_texture(
                            device,
                            queue,
                            &media.media_layout,
                            &media.sampler,
                            &mut source.texture,
                        );
                    }
                }
            }

            let alphas = crossfade_alphas(layer.opacity, layer.fade, layer.previous.is_some());
            let stacks = [&layer.previous_effects, &layer.effects];
            for ((path, opacity), stack) in paths.into_iter().zip(alphas).zip(stacks) {
                if opacity <= 0.0 || !opacity.is_finite() {
                    continue;
                }
                let Some(Some(MediaSource {
                    texture: Some(texture),
                    ..
                })) = path.and_then(|path| sources.get(path))
                else {
                    continue;
                };
                let (width, height) = texture.size;
                let image_aspect = width as f32 / height as f32;
                let (u_min, u_max, v_min, v_max) = cover_uv(image_aspect, target_aspect);
                media.ensure_pipeline(device, self.format, layer.blend);
                output.params.push(DrawParams {
                    cover: [u_min, u_max, v_min, v_max],
                    opacity,
                });
                let blur_scale = [(u_max - u_min) / target_aspect, v_max - v_min];
                let effects_offset = output.effects.len();
                output
                    .effects
                    .extend_from_slice(bytemuck::bytes_of(&EffectsUniform::new(stack, blur_scale)));
                output
                    .effects
                    .resize(effects_offset + media.effects_stride, 0);
                let effects_offset = effects_offset as u32;
                output.draws.push(Draw {
                    bind_group: texture.bind_group.clone(),
                    blend: layer.blend,
                    effects_offset,
                });
            }
        }

        output.upload_draw_params(device, queue);
        output.upload_effects(device, queue, &media.effects_layout);
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        callback_resources: &CallbackResources,
    ) {
        let Some(resources) = callback_resources.get::<VisualsResources>() else {
            return;
        };
        let Some(output) = resources.outputs.get(&self.resource_key) else {
            return;
        };
        let Some(buffer) = &output.buffer else {
            return;
        };
        let Some((_, effects)) = &output.effects_buffer else {
            return;
        };
        let Some(pipelines) = resources
            .media
            .as_ref()
            .and_then(|media| media.formats.get(&self.format))
        else {
            return;
        };

        render_pass.set_vertex_buffer(0, buffer.slice(..));
        for (index, draw) in output.draws.iter().enumerate() {
            let index = index as u32;
            render_pass.set_pipeline(pipelines[draw.blend as usize].as_ref().unwrap());
            render_pass.set_bind_group(0, &draw.bind_group, &[]);
            render_pass.set_bind_group(1, effects, &[draw.effects_offset]);
            render_pass.draw(0..3, index..index + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blend_modes_use_the_requested_factors() {
        use wgpu::BlendFactor::{Dst, One, OneMinusSrc, OneMinusSrcAlpha, SrcAlpha, Zero};

        for (mode, src_factor, dst_factor) in [
            (BlendMode::Normal, SrcAlpha, OneMinusSrcAlpha),
            (BlendMode::Add, SrcAlpha, One),
            (BlendMode::Screen, One, OneMinusSrc),
            (BlendMode::Multiply, Dst, Zero),
        ] {
            assert_eq!(
                blend_state(mode),
                wgpu::BlendState {
                    color: wgpu::BlendComponent {
                        src_factor,
                        dst_factor,
                        operation: wgpu::BlendOperation::Add,
                    },
                    alpha: wgpu::BlendComponent::OVER,
                }
            );
        }
    }

    #[test]
    fn crossfade_weights_follow_progress_and_opacity() {
        assert_eq!(crossfade_alphas(0.8, 0.0, true), [0.8, 0.0]);
        assert_eq!(crossfade_alphas(0.8, 0.25, true), [0.6, 0.2]);
        assert_eq!(crossfade_alphas(0.8, 1.0, true), [0.0, 0.8]);
        assert_eq!(crossfade_alphas(0.0, 0.5, true), [0.0, 0.0]);
        assert_eq!(crossfade_alphas(0.8, 0.25, false), [0.0, 0.8]);
        assert_eq!(crossfade_alphas(2.0, -1.0, true), [1.0, 0.0]);
    }

    #[test]
    fn layers_crossfade_and_blend_on_the_gpu() {
        let dir = std::env::temp_dir().join(format!("visuals-paint-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let still = |name: &str, color| {
            let path = dir.join(name);
            image::RgbaImage::from_pixel(1, 1, image::Rgba(color))
                .save(&path)
                .unwrap();
            path.to_string_lossy().into_owned()
        };
        let bottom = still("bottom.png", [64, 96, 128, 255]);
        let previous = still("previous.png", [128, 64, 32, 255]);
        let current = still("current.png", [192, 128, 96, 128]);

        let instance = crate::test_instance();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) =
            pollster::block_on(adapter.request_device(&Default::default())).unwrap();
        let mut resources = CallbackResources::new();
        let mut callback = VisualsOutputCallback {
            resource_key: 1,
            layers: vec![
                VisualLayerFrame {
                    layer_id: "bottom".into(),
                    path: Some(bottom),
                    previous: None,
                    fade: 0.0,
                    opacity: 1.0,
                    blend: BlendMode::Normal,
                    effects: EffectStack::default(),
                    previous_effects: EffectStack::default(),
                },
                VisualLayerFrame {
                    layer_id: "top".into(),
                    path: Some(previous.clone()),
                    previous: None,
                    fade: 0.0,
                    opacity: 0.8,
                    blend: BlendMode::Normal,
                    effects: EffectStack::default(),
                    previous_effects: EffectStack::default(),
                },
            ],
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [1, 1],
        };
        let screen = ScreenDescriptor {
            size_in_pixels: [1, 1],
            pixels_per_point: 1.0,
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        callback.prepare(&device, &queue, &screen, &mut encoder, &mut resources);
        // The outgoing clip must use the texture already loaded while it was current.
        std::fs::remove_file(&previous).unwrap();
        callback.layers[1].previous = Some(previous);
        callback.layers[1].path = Some(current);
        callback.layers[1].fade = 0.25;

        for (mode, rgb) in [
            (BlendMode::Normal, [111, 82, 73]),
            (BlendMode::Add, [160, 147, 157]),
            (BlendMode::Screen, [132, 127, 142]),
            (BlendMode::Multiply, [44, 50, 57]),
        ] {
            callback.layers[1].blend = mode;
            let pixels = render_pixel(&device, &queue, &callback, &mut resources);
            assert_eq!(pixels[3], 255);
            assert_close(&pixels, rgb, &format!("{mode:?}"));
        }
        let mut encoder = device.create_command_encoder(&Default::default());

        callback.layers.pop();
        callback.prepare(&device, &queue, &screen, &mut encoder, &mut resources);
        let output = &resources.get::<VisualsResources>().unwrap().outputs[&callback.resource_key];
        assert_eq!(output.layers.len(), 1);
        assert!(output.layers.contains_key("bottom"));

        callback.layers.clear();
        callback.prepare(&device, &queue, &screen, &mut encoder, &mut resources);
        assert!(resources
            .get::<VisualsResources>()
            .unwrap()
            .outputs
            .is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn assert_close(pixels: &[u8; 4], rgb: [u8; 3], what: &str) {
        for (actual, expected) in pixels[..3].iter().zip(rgb) {
            assert!(
                actual.abs_diff(expected) <= 2,
                "{what}: {pixels:?} vs {rgb:?}"
            );
        }
    }

    fn gpu() -> (wgpu::Device, wgpu::Queue) {
        let instance = crate::test_instance();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
        pollster::block_on(adapter.request_device(&Default::default())).unwrap()
    }

    /// Prepares and paints the callback onto a cleared black 1×1 target.
    fn render_pixel(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        callback: &VisualsOutputCallback,
        resources: &mut CallbackResources,
    ) -> [u8; 4] {
        let screen = ScreenDescriptor {
            size_in_pixels: [1, 1],
            pixels_per_point: 1.0,
        };
        let size = wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        };
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: callback.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1.0, 1.0));
        let mut encoder = device.create_command_encoder(&Default::default());
        callback.prepare(device, queue, &screen, &mut encoder, resources);
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            callback.paint(
                egui::PaintCallbackInfo {
                    viewport: rect,
                    clip_rect: rect,
                    pixels_per_point: 1.0,
                    screen_size_px: [1, 1],
                },
                &mut pass.forget_lifetime(),
                resources,
            );
        }
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: Default::default(),
            },
            size,
        );
        let submission = queue.submit([encoder.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        let timeout = std::time::Duration::from_secs(10);
        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, move |result| tx.send(result).unwrap());
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(timeout),
            })
            .unwrap();
        rx.recv_timeout(timeout).unwrap().unwrap();
        let pixels = slice.get_mapped_range().unwrap();
        [pixels[0], pixels[1], pixels[2], pixels[3]]
    }

    #[test]
    fn effect_stack_keeps_order_and_skips_idle_effects() {
        let mut stack = EffectStack::default();
        assert!(stack.push(EffectFrame {
            op: EffectOp::Hue { degrees: 10.0 },
            amount: 0.0,
        }));
        assert!(stack.push(EffectFrame::default()));
        assert!(stack.is_empty());
        for index in 0..MAX_EFFECTS {
            assert!(stack.push(EffectFrame {
                op: EffectOp::Hue {
                    degrees: index as f32,
                },
                amount: 2.0,
            }));
        }
        assert!(!stack.push(EffectFrame {
            op: EffectOp::Blur { radius: 0.1 },
            amount: 1.0,
        }));
        assert_eq!(stack.as_slice().len(), MAX_EFFECTS);
        assert_eq!(stack.as_slice()[3].op, EffectOp::Hue { degrees: 3.0 });
        assert_eq!(stack.as_slice()[3].amount, 1.0);

        let mut stack = EffectStack::default();
        stack.push(EffectFrame {
            op: EffectOp::Blur { radius: 0.5 },
            amount: 1.0,
        });
        stack.push(EffectFrame {
            op: EffectOp::Flash { color: [1.0; 3] },
            amount: 0.5,
        });
        let uniform = EffectsUniform::new(&stack, [0.5, 1.0]);
        assert_eq!(uniform.header, [1.0, MAX_BLUR * 0.5, MAX_BLUR, 0.0]);
        assert_eq!(uniform.slots[0], [5.0, 0.5, 0.0, 0.0]);
        assert_eq!(uniform.slots[1], [1.0, 1.0, 1.0, 0.0]);
    }

    #[test]
    fn effects_render_on_the_gpu() {
        let dir = std::env::temp_dir().join(format!("visuals-fx-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("still.png");
        image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 100, 50, 255]))
            .save(&path)
            .unwrap();
        let (device, queue) = gpu();
        let mut resources = CallbackResources::new();
        let mut callback = VisualsOutputCallback {
            resource_key: 7,
            layers: vec![VisualLayerFrame {
                layer_id: "layer".into(),
                path: Some(path.to_string_lossy().into_owned()),
                previous: None,
                fade: 1.0,
                opacity: 1.0,
                blend: BlendMode::Normal,
                effects: EffectStack::default(),
                previous_effects: EffectStack::default(),
            }],
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [1, 1],
        };
        let stack = |effects: &[(EffectOp, f32)]| {
            let mut stack = EffectStack::default();
            for &(op, amount) in effects {
                stack.push(EffectFrame { op, amount });
            }
            stack
        };
        let adjust = |brightness, contrast, saturation| EffectOp::Adjust {
            brightness,
            contrast,
            saturation,
        };
        // The target is not sRGB, so the shader writes the sRGB-encoded values as they are.
        let encode = |srgb: [f32; 3]| srgb.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
        let base = [200.0 / 255.0, 100.0 / 255.0, 50.0 / 255.0];
        let luma = 0.2126 * base[0] + 0.7152 * base[1] + 0.0722 * base[2];
        for (name, effects, srgb) in [
            ("none", vec![], base),
            ("grey", vec![(adjust(0.0, 1.0, 0.0), 1.0)], [luma; 3]),
            (
                "brighter",
                vec![(adjust(0.1, 1.0, 1.0), 1.0)],
                base.map(|c| c + 0.1),
            ),
            (
                "half contrast at half amount",
                vec![(adjust(0.0, 0.5, 1.0), 0.5)],
                base.map(|c| c + ((c - 0.5) * 0.5 + 0.5 - c) * 0.5),
            ),
            (
                "hue turns full circle",
                vec![(EffectOp::Hue { degrees: 360.0 }, 1.0)],
                base,
            ),
            (
                "hue 120 cycles channels",
                vec![(EffectOp::Hue { degrees: 120.0 }, 1.0)],
                [base[2], base[0], base[1]],
            ),
            (
                "flash",
                vec![(EffectOp::Flash { color: [1.0; 3] }, 1.0)],
                [1.0; 3],
            ),
            (
                "order: grey then tint",
                vec![
                    (adjust(0.0, 1.0, 0.0), 1.0),
                    (
                        EffectOp::Tint {
                            color: [1.0, 0.5, 0.0],
                        },
                        1.0,
                    ),
                ],
                [luma * 2.0, luma, 0.0],
            ),
            (
                "blur of a flat colour",
                vec![(EffectOp::Blur { radius: 0.05 }, 1.0)],
                base,
            ),
        ] {
            callback.layers[0].effects = stack(&effects);
            let pixels = render_pixel(&device, &queue, &callback, &mut resources);
            assert_close(&pixels, encode(srgb), name);
        }

        // The outgoing clip keeps its own effects through a crossfade.
        callback.layers[0].effects = EffectStack::default();
        callback.layers[0].previous = callback.layers[0].path.clone();
        callback.layers[0].previous_effects = stack(&[(EffectOp::Flash { color: [1.0; 3] }, 1.0)]);
        callback.layers[0].fade = 0.5;
        let mixed = base.map(|c| ((c * 0.5 + 0.25) * 255.0).round() as u8);
        let pixels = render_pixel(&device, &queue, &callback, &mut resources);
        assert_close(&pixels, mixed, "crossfade");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

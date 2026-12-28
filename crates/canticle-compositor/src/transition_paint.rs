//! Renders a real transition between two slide states in an egui output viewport -
//! generalizing `examples/transition_vocabulary_demo.rs` (task #19's proof that
//! `transition_geometry::layer_transforms` renders correctly for all 8 real
//! `TransitionType`s) from a standalone two-texture demo into a real, reusable
//! `egui_wgpu::CallbackTrait` layer.
//!
//! The key structural move: `background_paint`/`effects_paint`/`output_paint`/
//! `overlay_paint`'s `CallbackTrait` impls are ordinary structs with plain
//! `prepare`/`paint` methods - nothing requires calling them only through
//! `egui_wgpu::Renderer`'s own dispatch. `TransitionOutputCallback::prepare` instantiates
//! all four, twice (once for the outgoing slide's real content, once for the incoming
//! slide's), and drives each one's `prepare`+`paint` directly against two private
//! offscreen textures it owns - the exact same two-call pattern each module's own test
//! suite already uses to drive them without a real `egui_wgpu::Renderer` at all. The
//! final composite - sampling both offscreen textures through the real
//! `layer_transforms`-driven per-layer UV transform/blur/blend - draws into the *real*
//! shared render pass `egui_wgpu` hands to `paint`, exactly as every other callback here
//! does for its own content.
//!
//! **Deliberately simplified**: only `Transition.transition_type`/`duration`/`easing` are
//! read; `delay`/`fade_in_offset`/`custom`/the separate `in`/`out`/`between` overrides
//! aren't - a documented scope cut, the same spirit as `background_paint`'s video
//! exclusion.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use egui_wgpu::{CallbackResources, CallbackTrait, ScreenDescriptor};
use wgpu::util::DeviceExt;

use crate::background_paint::BackgroundOutputCallback;
use crate::effects_paint::{EffectKind, EffectsOutputCallback};
use crate::output_paint::SlideOutputCallback;
use crate::overlay_paint::{OverlayBoxItem, OverlayOutputCallback, OverlayTextItem};
use crate::scene_paint::SceneOutputCallback;
use crate::transition_geometry::{layer_transforms, LayerTransform, TransitionKind};

/// Everything the four existing layer callbacks need to render one slide's full real
/// content - captured once per slide (the "before" and "after" of a transition) rather
/// than re-resolved from `canticle-model` here, keeping this module decoupled from the
/// model the same way the four layers it drives already are.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq)]
pub struct SlideSnapshot {
    pub text: String,
    pub items: Vec<canticle_model::Item>,
    pub background_path: Option<String>,
    pub overlay_text_items: Vec<OverlayTextItem>,
    pub overlay_box_items: Vec<OverlayBoxItem>,
}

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

fn to_uniform(t: &LayerTransform) -> LayerUniform {
    LayerUniform {
        uv_offset: [t.uv_offset.0, t.uv_offset.1],
        uv_scale: t.uv_scale,
        uv_rotation: t.uv_rotation,
        blur_amount: t.blur_amount,
        blend_weight: t.blend_weight,
        _pad: [0.0; 2],
    }
}

// Identical composite math to `examples/transition_vocabulary_demo.rs` - see that file's
// own comments for why rotate-then-scale-then-offset matches `layer_transforms`, and why
// the blur is a small fixed-radius 5x5 box sample rather than a real gaussian.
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

struct SlideLayerTexture {
    #[allow(dead_code)] // kept alive: `view` borrows from it
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    size: (u32, u32),
}

impl SlideLayerTexture {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat, size: (u32, u32)) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("transition slide layer"),
            size: wgpu::Extent3d {
                width: size.0.max(1),
                height: size.1.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        Self {
            texture,
            view,
            size,
        }
    }
}

struct TransitionResources {
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    layer_a_buffer: wgpu::Buffer,
    layer_b_buffer: wgpu::Buffer,
    outgoing_tex: SlideLayerTexture,
    incoming_tex: SlideLayerTexture,
    bind_group: wgpu::BindGroup,
}

impl TransitionResources {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat, size: (u32, u32)) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("transition composite"),
            source: wgpu::ShaderSource::Wgsl(COMPOSITE_SHADER.into()),
        });
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("transition composite bind group layout"),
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
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let layer_a_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("transition layer a"),
            contents: bytemuck::cast_slice(&[to_uniform(&LayerTransform::default())]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let layer_b_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("transition layer b"),
            contents: bytemuck::cast_slice(&[to_uniform(&LayerTransform::default())]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let outgoing_tex = SlideLayerTexture::new(device, format, size);
        let incoming_tex = SlideLayerTexture::new(device, format, size);
        let bind_group = Self::make_bind_group(
            device,
            &bind_group_layout,
            &outgoing_tex,
            &incoming_tex,
            &sampler,
            &layer_a_buffer,
            &layer_b_buffer,
        );

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("transition composite pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            // The slide textures contain premultiplied color rendered over transparent.
            // Composite them over whatever the viewport has already painted.
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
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

        Self {
            pipeline,
            bind_group_layout,
            sampler,
            layer_a_buffer,
            layer_b_buffer,
            outgoing_tex,
            incoming_tex,
            bind_group,
        }
    }

    fn make_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        a: &SlideLayerTexture,
        b: &SlideLayerTexture,
        sampler: &wgpu::Sampler,
        layer_a_buffer: &wgpu::Buffer,
        layer_b_buffer: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("transition composite bind group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&a.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&b.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(sampler),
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
        })
    }

    fn ensure_size(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        size: (u32, u32),
    ) {
        if self.outgoing_tex.size == size && self.incoming_tex.size == size {
            return;
        }
        self.outgoing_tex = SlideLayerTexture::new(device, format, size);
        self.incoming_tex = SlideLayerTexture::new(device, format, size);
        self.bind_group = Self::make_bind_group(
            device,
            &self.bind_group_layout,
            &self.outgoing_tex,
            &self.incoming_tex,
            &self.sampler,
            &self.layer_a_buffer,
            &self.layer_b_buffer,
        );
    }
}

#[derive(Default)]
struct OutputTransitionResources(HashMap<u64, TransitionResources>);

/// Renders a real transition between `outgoing` and `incoming` slide content - driving
/// `background_paint`/`effects_paint`/`output_paint`/`overlay_paint` directly against two
/// private offscreen textures, then compositing them into the real shared output pass via
/// `transition_geometry::layer_transforms(kind, t, raw_t)` (already-eased `t`, plus the
/// pre-ease `raw_t` `None`'s hard-cut needs). Plug into an egui multi-viewport output
/// window with:
/// ```ignore
/// ui.painter().add(egui_wgpu::Callback::new_paint_callback(rect, TransitionOutputCallback { .. }));
/// ```
pub struct TransitionOutputCallback {
    pub resource_key: u64,
    pub kind: TransitionKind,
    pub t: f32,
    pub raw_t: f32,
    pub outgoing: SlideSnapshot,
    pub incoming: SlideSnapshot,
    /// Shared across both snapshots - the effect choice is an output-level setting, not a
    /// per-slide one, so it doesn't change mid-transition.
    pub effect: EffectKind,
    pub format: wgpu::TextureFormat,
    pub size_px: [u32; 2],
}

impl TransitionOutputCallback {
    fn sub_key(&self, tag: u64) -> u64 {
        self.resource_key ^ tag
    }

    /// Drives the four real layer callbacks (background/effect/text/overlay) for one
    /// slide snapshot directly against an offscreen texture - the same `prepare` then
    /// `paint`-into-its-own-pass pattern every layer module's own tests already use to
    /// exercise them without a real `egui_wgpu::Renderer`.
    #[allow(clippy::too_many_arguments)]
    fn render_slide_layer(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        callback_resources: &mut CallbackResources,
        snapshot: &SlideSnapshot,
        resource_key: u64,
        target: &wgpu::TextureView,
        clear: wgpu::Color,
    ) {
        let screen_descriptor = ScreenDescriptor {
            size_in_pixels: self.size_px,
            pixels_per_point: 1.0,
        };

        let background = snapshot
            .background_path
            .is_some()
            .then_some(BackgroundOutputCallback {
                resource_key,
                path: snapshot.background_path.clone(),
                format: self.format,
                size_px: self.size_px,
            });
        let effect = (self.effect != EffectKind::None).then_some(EffectsOutputCallback {
            resource_key,
            kind: self.effect,
            format: self.format,
            size_px: self.size_px,
        });
        let scene = (!snapshot.items.is_empty()).then_some(SceneOutputCallback {
            resource_key,
            items: snapshot.items.clone(),
            format: self.format,
            size_px: self.size_px,
        });
        let text = (snapshot.items.is_empty() && !snapshot.text.is_empty()).then_some(
            SlideOutputCallback {
                resource_key,
                text: snapshot.text.clone(),
                text_color: [255, 255, 255],
                format: self.format,
                size_px: self.size_px,
            },
        );
        let overlay = (!snapshot.overlay_text_items.is_empty()
            || !snapshot.overlay_box_items.is_empty())
        .then_some(OverlayOutputCallback {
            resource_key,
            text_items: snapshot.overlay_text_items.clone(),
            box_items: snapshot.overlay_box_items.clone(),
            format: self.format,
            size_px: self.size_px,
        });

        let mut encoder = device.create_command_encoder(&Default::default());
        for extra in [
            background.as_ref().map(|c| {
                c.prepare(
                    device,
                    queue,
                    &screen_descriptor,
                    &mut encoder,
                    callback_resources,
                )
            }),
            effect.as_ref().map(|c| {
                c.prepare(
                    device,
                    queue,
                    &screen_descriptor,
                    &mut encoder,
                    callback_resources,
                )
            }),
            scene.as_ref().map(|c| {
                c.prepare(
                    device,
                    queue,
                    &screen_descriptor,
                    &mut encoder,
                    callback_resources,
                )
            }),
            text.as_ref().map(|c| {
                c.prepare(
                    device,
                    queue,
                    &screen_descriptor,
                    &mut encoder,
                    callback_resources,
                )
            }),
            overlay.as_ref().map(|c| {
                c.prepare(
                    device,
                    queue,
                    &screen_descriptor,
                    &mut encoder,
                    callback_resources,
                )
            }),
        ]
        .into_iter()
        .flatten()
        {
            queue.submit(extra);
        }

        let info = egui::PaintCallbackInfo {
            viewport: egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(self.size_px[0] as f32, self.size_px[1] as f32),
            ),
            clip_rect: egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(self.size_px[0] as f32, self.size_px[1] as f32),
            ),
            pixels_per_point: 1.0,
            screen_size_px: self.size_px,
        };
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("transition slide layer"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let mut pass = pass.forget_lifetime();
            // Background/effect/text/overlay, same bottom-to-top order the real output
            // viewport uses in its steady-state (non-transitioning) rendering path.
            if let Some(c) = &background {
                c.paint(info, &mut pass, callback_resources);
            }
            if let Some(c) = &effect {
                c.paint(info, &mut pass, callback_resources);
            }
            if let Some(c) = &scene {
                c.paint(info, &mut pass, callback_resources);
            }
            if let Some(c) = &text {
                c.paint(info, &mut pass, callback_resources);
            }
            if let Some(c) = &overlay {
                c.paint(info, &mut pass, callback_resources);
            }
        }
        queue.submit(Some(encoder.finish()));
    }
}

impl CallbackTrait for TransitionOutputCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen_descriptor: &ScreenDescriptor,
        _egui_encoder: &mut wgpu::CommandEncoder,
        callback_resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let size = (self.size_px[0].max(1), self.size_px[1].max(1));

        let all = callback_resources
            .entry::<OutputTransitionResources>()
            .or_insert_with(OutputTransitionResources::default);
        let resources = all
            .0
            .entry(self.resource_key)
            .or_insert_with(|| TransitionResources::new(device, self.format, size));
        resources.ensure_size(device, self.format, size);

        let outgoing_view;
        let incoming_view;
        let clear = wgpu::Color::TRANSPARENT;
        {
            let Some(resources) = callback_resources
                .get::<OutputTransitionResources>()
                .and_then(|all| all.0.get(&self.resource_key))
            else {
                return Vec::new();
            };
            // SAFETY-free equivalent: clone the view handles (cheap, `wgpu::TextureView`
            // is `Clone`) so the borrow on `callback_resources` ends before the recursive
            // `render_slide_layer` calls below need to borrow it mutably again.
            outgoing_view = resources.outgoing_tex.view.clone();
            incoming_view = resources.incoming_tex.view.clone();
        }

        self.render_slide_layer(
            device,
            queue,
            callback_resources,
            &self.outgoing,
            self.sub_key(0xA17C_0001),
            &outgoing_view,
            clear,
        );
        self.render_slide_layer(
            device,
            queue,
            callback_resources,
            &self.incoming,
            self.sub_key(0xA17C_0002),
            &incoming_view,
            clear,
        );

        let (layer_a, layer_b) = layer_transforms(self.kind, self.t, self.raw_t);
        let Some(resources) = callback_resources
            .get::<OutputTransitionResources>()
            .and_then(|all| all.0.get(&self.resource_key))
        else {
            return Vec::new();
        };
        queue.write_buffer(
            &resources.layer_a_buffer,
            0,
            bytemuck::cast_slice(&[to_uniform(&layer_a)]),
        );
        queue.write_buffer(
            &resources.layer_b_buffer,
            0,
            bytemuck::cast_slice(&[to_uniform(&layer_b)]),
        );

        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        callback_resources: &CallbackResources,
    ) {
        let Some(all) = callback_resources.get::<OutputTransitionResources>() else {
            return;
        };
        let Some(resources) = all.0.get(&self.resource_key) else {
            return;
        };
        render_pass.set_pipeline(&resources.pipeline);
        render_pass.set_bind_group(0, &resources.bind_group, &[]);
        render_pass.draw(0..6, 0..1);
    }
}

/// Release resources when a surface is removed or no longer previewed.
pub(crate) fn release(resources: &mut CallbackResources, key: u64) {
    if let Some(all) = resources.get_mut::<OutputTransitionResources>() {
        all.0.remove(&key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes a real, valid solid-color 1x1 PNG to a scratch file - a genuine on-disk
    /// image, matching `background_paint`'s own test convention - so a `SlideSnapshot`'s
    /// background fills its entire slide layer with a single known color, giving each
    /// transition test an unambiguous composite pixel to assert against.
    fn solid_color_background(dir: &std::path::Path, name: &str, rgb: [u8; 3]) -> String {
        let path = dir.join(name);
        let mut img = image::RgbaImage::new(1, 1);
        img.put_pixel(0, 0, image::Rgba([rgb[0], rgb[1], rgb[2], 255]));
        img.save(&path).expect("write real scratch PNG");
        path.to_string_lossy().into_owned()
    }

    fn real_device() -> (wgpu::Device, wgpu::Queue) {
        let instance = crate::test_instance();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
            .expect("GPU adapter for transition_paint readback test");
        eprintln!(
            "transition_paint readback adapter: {:?}",
            adapter.get_info()
        );
        pollster::block_on(adapter.request_device(&Default::default())).expect("GPU device")
    }

    fn prepare_composite(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        callback: &TransitionOutputCallback,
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

    fn paint_composite(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        callback: &TransitionOutputCallback,
        callback_resources: &CallbackResources,
        width: u32,
        height: u32,
    ) -> Vec<u8> {
        paint_composite_on(
            device,
            queue,
            callback,
            callback_resources,
            [width, height],
            wgpu::Color::BLACK,
        )
    }

    fn paint_composite_on(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        callback: &TransitionOutputCallback,
        callback_resources: &CallbackResources,
        [width, height]: [u32; 2],
        background: wgpu::Color,
    ) -> Vec<u8> {
        let format = callback.format;
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("transition composite readback target"),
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
                        load: wgpu::LoadOp::Clear(background),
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

    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    fn scratch_dir(tag: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!(
            "canticle-compositor-transition-test-{tag}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        Scratch(dir)
    }

    #[test]
    fn styled_slide_items_survive_transition_composition_and_surface_cleanup() {
        let (device, queue) = real_device();
        let mut item = canticle_model::Item::text("Styled");
        item.style = "left:960px;top:100px;width:900px;height:700px;".into();
        item.align = Some("align-items:flex-start;".into());
        let line = &mut item.lines.as_mut().unwrap()[0];
        line.align = "left".into();
        line.text[0].style = "font-size:180px;color:#00ff00;font-weight:bold;".into();
        let callback = TransitionOutputCallback {
            resource_key: 9001,
            kind: TransitionKind::Crossfade,
            t: 1.0,
            raw_t: 1.0,
            outgoing: SlideSnapshot::default(),
            incoming: SlideSnapshot {
                text: "Wrong white fallback".into(),
                items: vec![item],
                ..Default::default()
            },
            effect: EffectKind::None,
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [512, 288],
        };
        let mut resources = CallbackResources::new();
        prepare_composite(&device, &queue, &callback, &mut resources, 512, 288);
        let pixels = paint_composite(&device, &queue, &callback, &resources, 512, 288);
        let green: Vec<_> = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(_, p)| p[1] > 80 && p[0] < 15 && p[2] < 15)
            .collect();
        assert!(
            !green.is_empty(),
            "styled green text must pass through the transition renderer"
        );
        assert!(
            green.iter().all(|(index, _)| index % 512 >= 255),
            "text box placement must survive composition"
        );
        assert!(
            !pixels
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0] > 80 && p[1] > 80 && p[2] > 80),
            "do not also render the flattened fallback"
        );
        crate::release_surface_resources(&mut resources, callback.resource_key);
        let cleared = paint_composite(&device, &queue, &callback, &resources, 512, 288);
        assert!(
            cleared
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| p[..3] == [0, 0, 0]),
            "removed surfaces must not retain their composite"
        );
    }

    #[test]
    fn transition_preserves_layers_under_transparent_slide_content() {
        let scratch = scratch_dir("underlay");
        let path = solid_color_background(&scratch.0, "red.png", [200, 0, 0]);
        let (device, queue) = real_device();
        let callback = TransitionOutputCallback {
            resource_key: 100,
            kind: TransitionKind::Crossfade,
            t: 0.5,
            raw_t: 0.5,
            outgoing: SlideSnapshot {
                background_path: Some(path),
                ..Default::default()
            },
            incoming: SlideSnapshot::default(),
            effect: EffectKind::None,
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [512, 256],
        };
        let mut resources = CallbackResources::new();
        prepare_composite(&device, &queue, &callback, &mut resources, 512, 256);
        let background = wgpu::Color {
            r: 0.0,
            g: 0.0,
            b: 200.0 / 255.0,
            a: 1.0,
        };
        let pixels = paint_composite_on(
            &device,
            &queue,
            &callback,
            &resources,
            [512, 256],
            background,
        );
        let pixel = &pixels[(128 * 512 + 256) * 4..(128 * 512 + 256) * 4 + 4];
        for (actual, expected) in pixel.iter().zip([100u8, 0, 100, 255]) {
            assert!(
                actual.abs_diff(expected) <= 2,
                "expected the underlying blue to show through, got {pixel:?}"
            );
        }
    }

    #[test]
    fn hard_cut_none_shows_only_outgoing_before_the_midpoint_and_only_incoming_after() {
        let scratch = scratch_dir("none");
        let outgoing_path = solid_color_background(&scratch.0, "red.png", [255, 0, 0]);
        let incoming_path = solid_color_background(&scratch.0, "blue.png", [0, 0, 255]);
        let (device, queue) = real_device();

        let make = |raw_t: f32| TransitionOutputCallback {
            resource_key: 1,
            kind: TransitionKind::None,
            t: raw_t,
            raw_t,
            outgoing: SlideSnapshot {
                background_path: Some(outgoing_path.clone()),
                ..Default::default()
            },
            incoming: SlideSnapshot {
                background_path: Some(incoming_path.clone()),
                ..Default::default()
            },
            effect: EffectKind::None,
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [512, 256],
        };
        let pixel =
            |pixels: &[u8]| pixels[(128 * 512 + 256) * 4..(128 * 512 + 256) * 4 + 4].to_vec();

        let before_cb = make(0.3);
        let mut resources = CallbackResources::new();
        prepare_composite(&device, &queue, &before_cb, &mut resources, 512, 256);
        let before = paint_composite(&device, &queue, &before_cb, &resources, 512, 256);

        let after_cb = make(0.7);
        let mut resources = CallbackResources::new();
        prepare_composite(&device, &queue, &after_cb, &mut resources, 512, 256);
        let after = paint_composite(&device, &queue, &after_cb, &resources, 512, 256);

        assert_eq!(
            pixel(&before),
            vec![255, 0, 0, 255],
            "before the midpoint, a hard-cut transition must show only the outgoing (red) slide"
        );
        assert_eq!(
            pixel(&after),
            vec![0, 0, 255, 255],
            "after the midpoint, a hard-cut transition must show only the incoming (blue) slide"
        );
    }

    #[test]
    fn crossfade_at_the_midpoint_blends_outgoing_and_incoming_evenly() {
        let scratch = scratch_dir("crossfade");
        let outgoing_path = solid_color_background(&scratch.0, "red.png", [200, 0, 0]);
        let incoming_path = solid_color_background(&scratch.0, "green.png", [0, 200, 0]);
        let (device, queue) = real_device();

        let callback = TransitionOutputCallback {
            resource_key: 2,
            kind: TransitionKind::Crossfade,
            t: 0.5,
            raw_t: 0.5,
            outgoing: SlideSnapshot {
                background_path: Some(outgoing_path),
                ..Default::default()
            },
            incoming: SlideSnapshot {
                background_path: Some(incoming_path),
                ..Default::default()
            },
            effect: EffectKind::None,
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [512, 256],
        };
        let mut resources = CallbackResources::new();
        prepare_composite(&device, &queue, &callback, &mut resources, 512, 256);
        let pixels = paint_composite(&device, &queue, &callback, &resources, 512, 256);
        let pixel = &pixels[(128 * 512 + 256) * 4..(128 * 512 + 256) * 4 + 4];
        // 0.5 * 200 + 0.5 * 0 = 100 for red; 0.5 * 0 + 0.5 * 200 = 100 for green.
        for (actual, expected) in pixel.iter().zip([100u8, 100, 0, 255]) {
            assert!(
                actual.abs_diff(expected) <= 2,
                "expected an even 50/50 red/green blend at the midpoint, got {pixel:?}"
            );
        }
    }

    #[test]
    fn slide_transition_moves_the_incoming_layer_in_from_the_edge() {
        // At raw_t=0 (the very start), `layer_transforms`'s Slide kind places the
        // incoming layer's UV offset at exactly 1.0 - fully off-screen - so the
        // composite at that instant must show only the outgoing color, proving the
        // offset actually reaches the sampler rather than being a no-op.
        let scratch = scratch_dir("slide");
        let outgoing_path = solid_color_background(&scratch.0, "red.png", [255, 0, 0]);
        let incoming_path = solid_color_background(&scratch.0, "blue.png", [0, 0, 255]);
        let (device, queue) = real_device();

        let callback = TransitionOutputCallback {
            resource_key: 3,
            kind: TransitionKind::Slide,
            t: 0.0,
            raw_t: 0.0,
            outgoing: SlideSnapshot {
                background_path: Some(outgoing_path),
                ..Default::default()
            },
            incoming: SlideSnapshot {
                background_path: Some(incoming_path),
                ..Default::default()
            },
            effect: EffectKind::None,
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [512, 256],
        };
        let mut resources = CallbackResources::new();
        prepare_composite(&device, &queue, &callback, &mut resources, 512, 256);
        let pixels = paint_composite(&device, &queue, &callback, &resources, 512, 256);
        let pixel = &pixels[(128 * 512 + 256) * 4..(128 * 512 + 256) * 4 + 4];
        assert_eq!(pixel, &[255u8, 0, 0, 255], "at the very start of a slide transition only the outgoing (red) slide should be visible");
    }

    #[test]
    fn two_outputs_transitioning_independently_do_not_clobber_each_others_textures() {
        // Regression test for the per-output keyed `OutputTransitionResources` map: both
        // outputs are prepared (sharing one `CallbackResources`, matching the real
        // multi-callback `prepare`-before-any-`paint` contract) before either is painted.
        let scratch = scratch_dir("independent");
        let one_out = solid_color_background(&scratch.0, "one_red.png", [255, 0, 0]);
        let one_in = solid_color_background(&scratch.0, "one_blue.png", [0, 0, 255]);
        let two_out = solid_color_background(&scratch.0, "two_green.png", [0, 255, 0]);
        let two_in = solid_color_background(&scratch.0, "two_yellow.png", [255, 255, 0]);
        let (device, queue) = real_device();

        let one = TransitionOutputCallback {
            resource_key: 101,
            kind: TransitionKind::None,
            t: 0.0,
            raw_t: 0.0,
            outgoing: SlideSnapshot {
                background_path: Some(one_out),
                ..Default::default()
            },
            incoming: SlideSnapshot {
                background_path: Some(one_in),
                ..Default::default()
            },
            effect: EffectKind::None,
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [512, 256],
        };
        let two = TransitionOutputCallback {
            resource_key: 202,
            kind: TransitionKind::None,
            t: 0.0,
            raw_t: 0.0,
            outgoing: SlideSnapshot {
                background_path: Some(two_out),
                ..Default::default()
            },
            incoming: SlideSnapshot {
                background_path: Some(two_in),
                ..Default::default()
            },
            effect: EffectKind::None,
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [512, 256],
        };

        let mut resources = CallbackResources::new();
        prepare_composite(&device, &queue, &one, &mut resources, 512, 256);
        prepare_composite(&device, &queue, &two, &mut resources, 512, 256);

        let pixels_one = paint_composite(&device, &queue, &one, &resources, 512, 256);
        let pixels_two = paint_composite(&device, &queue, &two, &resources, 512, 256);
        let pixel =
            |pixels: &[u8]| pixels[(128 * 512 + 256) * 4..(128 * 512 + 256) * 4 + 4].to_vec();
        assert_eq!(
            pixel(&pixels_one),
            vec![255, 0, 0, 255],
            "output 1 should show its own outgoing (red) slide"
        );
        assert_eq!(
            pixel(&pixels_two),
            vec![0, 255, 0, 255],
            "output 2 should show its own outgoing (green) slide, not output 1's"
        );
    }
}

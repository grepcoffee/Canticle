//! Visuals deck layers: several looping videos or stills stacked under the slide, each with
//! its own opacity and blend mode, crossfading when a layer switches clips.
//!
//! Plug into an output viewport like the other layers:
//! `ui.painter().add(egui_wgpu::Callback::new_paint_callback(rect, VisualsOutputCallback { .. }))`.
//! Submit it even with no layers so `prepare` can release decoders that stopped playing.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use egui_wgpu::{CallbackResources, CallbackTrait, ScreenDescriptor};
use proworship_model::BlendMode;

use crate::background_paint::{
    cover_uv, is_video_path, load_image, media_bind_group_layout, MediaTexture, VideoDecoder,
};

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

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let color = textureSample(tex, samp, in.uv);
    let alpha = color.a * in.opacity;
    var rgb = color.rgb;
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
}

impl OutputResources {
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
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("visuals pipeline layout"),
            bind_group_layouts: &[Some(&media_layout)],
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
                }
            }

            let alphas = crossfade_alphas(layer.opacity, layer.fade, layer.previous.is_some());
            for (path, opacity) in paths.into_iter().zip(alphas) {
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
                output.draws.push(Draw {
                    bind_group: texture.bind_group.clone(),
                    blend: layer.blend,
                });
            }
        }

        output.upload_draw_params(device, queue);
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

        let instance = wgpu::Instance::default();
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
                },
                VisualLayerFrame {
                    layer_id: "top".into(),
                    path: Some(previous.clone()),
                    previous: None,
                    fade: 0.0,
                    opacity: 0.8,
                    blend: BlendMode::Normal,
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

        for (mode, rgb) in [
            (BlendMode::Normal, [111, 82, 73]),
            (BlendMode::Add, [160, 147, 157]),
            (BlendMode::Screen, [132, 127, 142]),
            (BlendMode::Multiply, [44, 50, 57]),
        ] {
            callback.layers[1].blend = mode;
            let mut encoder = device.create_command_encoder(&Default::default());
            callback.prepare(&device, &queue, &screen, &mut encoder, &mut resources);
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
                    &resources,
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
            {
                let pixels = slice.get_mapped_range().unwrap();
                assert_eq!(pixels[3], 255);
                for (actual, expected) in pixels[..3].iter().zip(rgb) {
                    assert!(
                        actual.abs_diff(expected) <= 2,
                        "{mode:?}: {pixels:?} vs {rgb:?}"
                    );
                }
            }
            readback.unmap();
        }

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
}

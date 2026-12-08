//! Visuals deck layers: several looping videos or stills stacked under the slide, each with
//! its own opacity and blend mode, crossfading when a layer switches clips.
//!
//! Plug into an output viewport like the other layers:
//! `ui.painter().add(egui_wgpu::Callback::new_paint_callback(rect, VisualsOutputCallback { .. }))`.
//! Submit it even with no layers so `prepare` can release decoders that stopped playing.

use egui_wgpu::{CallbackResources, CallbackTrait, ScreenDescriptor};
use freeshow_model::BlendMode;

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

pub struct VisualsOutputCallback {
    pub resource_key: u64,
    /// Bottom layer first.
    pub layers: Vec<VisualLayerFrame>,
    pub format: wgpu::TextureFormat,
    pub size_px: [u32; 2],
}

impl CallbackTrait for VisualsOutputCallback {
    fn prepare(
        &self,
        _device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _screen_descriptor: &ScreenDescriptor,
        _egui_encoder: &mut wgpu::CommandEncoder,
        _callback_resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        Vec::new() // visuals-deck: agent V1 implements
    }

    fn paint(&self, _info: egui::PaintCallbackInfo, _render_pass: &mut wgpu::RenderPass<'static>, _callback_resources: &CallbackResources) {}
}

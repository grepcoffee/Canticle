//! Render one output's text layer (the slide's lyrics and text boxes) offscreen over a
//! transparent background, for feeds that key the lyrics over someone else's video
//! (Syphon into Resolume Arena). Uses the same callbacks the output windows paint with,
//! so wrapping, fonts and styles match what the audience screen shows.

use egui_wgpu::{CallbackResources, CallbackTrait, ScreenDescriptor};

use crate::output_paint::SlideOutputCallback;
use crate::overlay_paint::{OverlayOutputCallback, OverlayTextItem};
use crate::scene_paint::SceneOutputCallback;

/// Pixel format of captured frames: RGBA, 8 bits per channel, top row first.
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// What the text layer shows: styled text boxes when the slide has them, else plain
/// text, plus the song credits (copyright / CCLI line) drawn over them.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TextLayer {
    pub text: String,
    pub items: Vec<canticle_model::Item>,
    pub credits: Vec<OverlayTextItem>,
}

impl TextLayer {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.text.trim().is_empty() && self.credits.is_empty()
    }
}

/// Render `layer` at `size` and read it back as premultiplied RGBA (`width * height * 4`
/// bytes, top row first). Blocks until the GPU finishes, so call it when the layer
/// changes rather than every frame. `resource_key` must not alias an on-screen surface;
/// release it with [`crate::release_surface_resources`] when the feed stops.
pub fn render_text_layer(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    resources: &mut CallbackResources,
    resource_key: u64,
    layer: &TextLayer,
    size: [u32; 2],
) -> Result<Vec<u8>, String> {
    let [width, height] = size;
    if width == 0 || height == 0 {
        return Err("empty capture size".into());
    }
    let callback: Option<Box<dyn CallbackTrait>> = if !layer.items.is_empty() {
        Some(Box::new(SceneOutputCallback {
            resource_key,
            items: layer.items.clone(),
            format: FORMAT,
            size_px: size,
        }))
    } else if !layer.text.trim().is_empty() {
        Some(Box::new(SlideOutputCallback {
            resource_key,
            text: layer.text.clone(),
            text_color: [255, 255, 255],
            format: FORMAT,
            size_px: size,
        }))
    } else {
        None
    };
    let credits: Option<Box<dyn CallbackTrait>> = (!layer.credits.is_empty()).then(|| {
        Box::new(OverlayOutputCallback {
            resource_key,
            text_items: layer.credits.clone(),
            box_items: Vec::new(),
            format: FORMAT,
            size_px: size,
        }) as Box<dyn CallbackTrait>
    });
    let callbacks: Vec<&dyn CallbackTrait> = callback
        .iter()
        .chain(credits.iter())
        .map(|callback| &**callback)
        .collect();

    let screen = ScreenDescriptor {
        size_in_pixels: size,
        pixels_per_point: 1.0,
    };
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("text layer capture"),
    });
    let extra: Vec<wgpu::CommandBuffer> = callbacks
        .iter()
        .flat_map(|callback| callback.prepare(device, queue, &screen, &mut encoder, resources))
        .collect();

    let extent = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("text layer capture target"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    // Rows in a buffer copy must be a multiple of 256 bytes.
    let row = width as usize * 4;
    let padded_row = row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize)
        * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("text layer readback"),
        size: (padded_row * height as usize) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    {
        let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("text layer capture"),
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
        if !callbacks.is_empty() {
            let rect = egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width as f32, height as f32),
            );
            let mut pass = pass.forget_lifetime();
            for callback in &callbacks {
                let info = egui::PaintCallbackInfo {
                    viewport: rect,
                    clip_rect: rect,
                    pixels_per_point: 1.0,
                    screen_size_px: size,
                };
                callback.paint(info, &mut pass, resources);
            }
        }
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
                bytes_per_row: Some(padded_row as u32),
                rows_per_image: Some(height),
            },
        },
        extent,
    );
    let submission = queue.submit(extra.into_iter().chain(Some(encoder.finish())));
    let (tx, rx) = std::sync::mpsc::channel();
    readback
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
    let timeout = std::time::Duration::from_secs(5);
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(timeout),
        })
        .map_err(|error| format!("GPU did not finish the text layer ({error})"))?;
    rx.recv_timeout(timeout)
        .map_err(|_| "text layer readback timed out".to_owned())?
        .map_err(|error| format!("text layer readback failed ({error})"))?;
    let mapped = readback
        .slice(..)
        .get_mapped_range()
        .map_err(|error| error.to_string())?;
    let mut pixels = Vec::with_capacity(row * height as usize);
    for line in mapped.chunks_exact(padded_row) {
        pixels.extend_from_slice(&line[..row]);
    }
    drop(mapped);
    readback.unmap();
    Ok(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpu() -> Option<(wgpu::Device, wgpu::Queue)> {
        let instance = crate::test_instance();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).ok()?;
        pollster::block_on(adapter.request_device(&Default::default())).ok()
    }

    #[test]
    fn renders_lyrics_over_a_transparent_background() {
        let Some((device, queue)) = gpu() else {
            eprintln!("skipping: no GPU adapter");
            return;
        };
        let mut resources = CallbackResources::new();
        // A public-domain hymn (John Newton, 1779).
        let layer = TextLayer {
            text: "Amazing grace! How sweet the sound\nThat saved a wretch like me!".into(),
            ..Default::default()
        };
        let size = [480, 270];
        let pixels = render_text_layer(&device, &queue, &mut resources, 7, &layer, size).unwrap();
        assert_eq!(pixels.len(), 480 * 270 * 4);
        let alpha = |x: usize, y: usize| pixels[(y * 480 + x) * 4 + 3];
        assert_eq!(alpha(0, 0), 0, "corner stays transparent");
        assert_eq!(alpha(479, 269), 0, "corner stays transparent");
        let opaque = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] == 255)
            .count();
        assert!(opaque > 100, "glyphs are drawn ({opaque} opaque pixels)");
        // Premultiplied: colour never exceeds alpha.
        assert!(pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]));

        let blank = render_text_layer(
            &device,
            &queue,
            &mut resources,
            7,
            &TextLayer::default(),
            size,
        )
        .unwrap();
        assert!(
            blank.iter().all(|&byte| byte == 0),
            "a cleared slide is fully transparent"
        );
    }

    #[test]
    fn draws_the_song_credits_with_the_lyrics() {
        let Some((device, queue)) = gpu() else {
            eprintln!("skipping: no GPU adapter");
            return;
        };
        let mut resources = CallbackResources::new();
        let (width, height) = (480usize, 270usize);
        let credit = OverlayTextItem {
            text: "Words: John Newton (1779). Public domain.".into(),
            box_fraction: (0.05, 0.85, 0.9, 0.1),
            color: [255, 255, 255],
            font_size_fraction: 0.05,
            align: crate::overlay_paint::OverlayAlign::Center,
        };
        let layer = TextLayer {
            credits: vec![credit],
            ..Default::default()
        };
        assert!(!layer.is_empty());
        let pixels = render_text_layer(
            &device,
            &queue,
            &mut resources,
            11,
            &layer,
            [width as u32, height as u32],
        )
        .unwrap();
        let drawn = |rows: std::ops::Range<usize>| {
            rows.flat_map(|y| (0..width).map(move |x| (y * width + x) * 4 + 3))
                .filter(|&i| pixels[i] > 0)
                .count()
        };
        assert!(
            drawn(height * 85 / 100..height) > 50,
            "credit line is drawn at the bottom"
        );
        assert_eq!(drawn(0..height / 2), 0, "nothing else is drawn");
    }

    #[test]
    fn rows_are_unpadded_for_widths_off_the_copy_alignment() {
        let Some((device, queue)) = gpu() else {
            eprintln!("skipping: no GPU adapter");
            return;
        };
        let mut resources = CallbackResources::new();
        let layer = TextLayer {
            text: "Holy, holy, holy".into(),
            ..Default::default()
        };
        let pixels =
            render_text_layer(&device, &queue, &mut resources, 9, &layer, [100, 60]).unwrap();
        assert_eq!(pixels.len(), 100 * 60 * 4);
    }
}

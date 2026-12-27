//! Golden-image checks for the compositor. Frames are rendered offscreen with the
//! bundled Bebas Neue face and compared to committed PNGs with per-scene tolerances so
//! Metal, Vulkan (including Mesa lavapipe) and DX12 stay within the same bounds.

use std::path::{Path, PathBuf};

use canticle_model::Item;
use egui_wgpu::{CallbackResources, CallbackTrait, ScreenDescriptor};

use crate::effects_paint::EffectKind;
use crate::lyric_fonts::DEFAULT_FONT;
use crate::overlay_paint::{OverlayBoxItem, OverlayOutputCallback};
use crate::scene_paint::SceneOutputCallback;
use crate::transition_geometry::TransitionKind;
use crate::transition_paint::{SlideSnapshot, TransitionOutputCallback};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const SIZE: [u32; 2] = [512, 288];

/// Public-domain hymn lines used as slide text. Bebas Neue is the bundled lyric face.
const AMAZING_GRACE: &str = "Amazing grace, how sweet the sound";
const HOLY_HOLY: &str = "Holy, holy, holy";
const LORD_GOD: &str = "Lord God Almighty";

struct Tolerance {
    /// Mean absolute error across every RGBA channel.
    max_mae: f32,
    /// A pixel is an outlier when any channel differs by more than this.
    outlier_delta: u8,
    /// Fraction of pixels allowed to be outliers.
    max_outlier_fraction: f32,
}

const BOX_TOLERANCE: Tolerance = Tolerance {
    max_mae: 1.5,
    outlier_delta: 16,
    max_outlier_fraction: 0.01,
};

/// Compared on the golden's ink crop, not the mostly black full frame. A blank
/// lyric frame has full-frame MAE ~2.1, which a loose full-frame limit would miss.
const TEXT_TOLERANCE: Tolerance = Tolerance {
    max_mae: 12.0,
    outlier_delta: 40,
    max_outlier_fraction: 0.22,
};

const INK_THRESHOLD: u8 = 12;
const INK_PAD: u32 = 6;

fn gpu() -> (wgpu::Device, wgpu::Queue) {
    let instance = crate::test_instance();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
        .expect("GPU adapter required for compositor golden-image tests");
    eprintln!("golden-image adapter: {:?}", adapter.get_info());
    pollster::block_on(adapter.request_device(&Default::default())).expect("GPU device")
}

fn goldens_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("goldens")
}

fn lyric_item(text: &str, geometry: &str) -> Item {
    let mut item = Item::text(text);
    item.style = format!("{geometry}font-family:{DEFAULT_FONT};");
    item.align = Some("align-items:center;".into());
    let line = &mut item.lines.as_mut().unwrap()[0];
    line.align = "text-align:center;".into();
    line.text[0].style = format!("font-size:72px;color:#ffffff;font-family:{DEFAULT_FONT};");
    item
}

fn prepare(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    callback: &dyn CallbackTrait,
    resources: &mut CallbackResources,
    size: [u32; 2],
) {
    let screen = ScreenDescriptor {
        size_in_pixels: size,
        pixels_per_point: 1.0,
    };
    let mut encoder = device.create_command_encoder(&Default::default());
    let extra = callback.prepare(device, queue, &screen, &mut encoder, resources);
    queue.submit(extra.into_iter().chain(Some(encoder.finish())));
}

fn paint_stack(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    callbacks: &[&dyn CallbackTrait],
    resources: &CallbackResources,
    size: [u32; 2],
    clear: wgpu::Color,
) -> Vec<u8> {
    let [width, height] = size;
    let extent = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("golden-image target"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    let unpadded_row = width * 4;
    let padded_row = unpadded_row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
        * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("golden-image readback"),
        size: u64::from(padded_row) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let mut encoder = device.create_command_encoder(&Default::default());
    for (index, callback) in callbacks.iter().enumerate() {
        let load = if index == 0 {
            wgpu::LoadOp::Clear(clear)
        } else {
            wgpu::LoadOp::Load
        };
        let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("golden-image pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load,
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
        callback.paint(info, &mut pass, resources);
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
                bytes_per_row: Some(padded_row),
                rows_per_image: Some(height),
            },
        },
        extent,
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
    let mapped = readback
        .slice(..)
        .get_mapped_range()
        .expect("mapped pixel range");
    let mut pixels = Vec::with_capacity((unpadded_row * height) as usize);
    for row in 0..height {
        let start = (row * padded_row) as usize;
        pixels.extend_from_slice(&mapped[start..start + unpadded_row as usize]);
    }
    drop(mapped);
    readback.unmap();
    pixels
}

fn render_callbacks(callbacks: &[&dyn CallbackTrait], clear: wgpu::Color) -> Vec<u8> {
    let (device, queue) = gpu();
    let mut resources = CallbackResources::new();
    for callback in callbacks {
        prepare(&device, &queue, *callback, &mut resources, SIZE);
    }
    paint_stack(&device, &queue, callbacks, &resources, SIZE, clear)
}

fn solid_png(dir: &Path, name: &str, rgb: [u8; 3]) -> String {
    let path = dir.join(name);
    let mut image = image::RgbaImage::new(8, 8);
    for pixel in image.pixels_mut() {
        *pixel = image::Rgba([rgb[0], rgb[1], rgb[2], 255]);
    }
    image.save(&path).expect("write scratch background PNG");
    path.to_string_lossy().into_owned()
}

fn scratch_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "canticle-golden-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

fn load_rgba(path: &Path) -> (u32, u32, Vec<u8>) {
    let image = image::open(path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
        .into_rgba8();
    let (width, height) = image.dimensions();
    (width, height, image.into_raw())
}

fn write_rgba(path: &Path, width: u32, height: u32, pixels: &[u8]) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create golden directory");
    }
    image::save_buffer(path, pixels, width, height, image::ColorType::Rgba8)
        .unwrap_or_else(|error| panic!("write {}: {error}", path.display()));
}

fn ink_bounds(pixels: &[u8], width: u32, height: u32) -> Option<[u32; 4]> {
    let mut min_x = width;
    let mut min_y = height;
    let mut max_x = 0;
    let mut max_y = 0;
    let mut found = false;
    for (i, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
        if pixel[0] <= INK_THRESHOLD && pixel[1] <= INK_THRESHOLD && pixel[2] <= INK_THRESHOLD {
            continue;
        }
        let x = i as u32 % width;
        let y = i as u32 / width;
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
        found = true;
    }
    if !found {
        return None;
    }
    Some([
        min_x.saturating_sub(INK_PAD),
        min_y.saturating_sub(INK_PAD),
        (max_x + 1 + INK_PAD).min(width),
        (max_y + 1 + INK_PAD).min(height),
    ])
}

fn crop_rgba(pixels: &[u8], width: u32, [x0, y0, x1, y1]: [u32; 4]) -> Vec<u8> {
    let crop_width = (x1 - x0) as usize;
    let mut cropped = Vec::with_capacity(crop_width * (y1 - y0) as usize * 4);
    for y in y0..y1 {
        let start = ((y * width + x0) * 4) as usize;
        cropped.extend_from_slice(&pixels[start..start + crop_width * 4]);
    }
    cropped
}

fn compare_content(
    actual: &[u8],
    golden: &[u8],
    width: u32,
    height: u32,
    tolerance: &Tolerance,
) -> Result<(), String> {
    if actual.len() != golden.len() {
        return Err(format!(
            "pixel buffer length {} != golden {}",
            actual.len(),
            golden.len()
        ));
    }
    let bounds = ink_bounds(golden, width, height)
        .ok_or_else(|| "golden image has no visible content".to_string())?;
    compare(
        &crop_rgba(actual, width, bounds),
        &crop_rgba(golden, width, bounds),
        tolerance,
    )
}

fn compare(actual: &[u8], golden: &[u8], tolerance: &Tolerance) -> Result<(), String> {
    if actual.len() != golden.len() {
        return Err(format!(
            "pixel buffer length {} != golden {}",
            actual.len(),
            golden.len()
        ));
    }
    let mut abs_sum = 0u64;
    let mut outliers = 0u64;
    let pixels = (actual.len() / 4) as u64;
    for (a, g) in actual
        .as_chunks::<4>()
        .0
        .iter()
        .zip(golden.as_chunks::<4>().0.iter())
    {
        let mut worst = 0u8;
        for channel in 0..4 {
            let delta = a[channel].abs_diff(g[channel]);
            abs_sum += u64::from(delta);
            worst = worst.max(delta);
        }
        if worst > tolerance.outlier_delta {
            outliers += 1;
        }
    }
    let mae = abs_sum as f32 / actual.len() as f32;
    let outlier_fraction = outliers as f32 / pixels as f32;
    if mae > tolerance.max_mae || outlier_fraction > tolerance.max_outlier_fraction {
        Err(format!(
            "mae {mae:.3} (limit {}), outlier fraction {outlier_fraction:.4} (limit {}, delta > {})",
            tolerance.max_mae, tolerance.max_outlier_fraction, tolerance.outlier_delta
        ))
    } else {
        Ok(())
    }
}

fn assert_golden(name: &str, pixels: &[u8], tolerance: &Tolerance) {
    let [width, height] = SIZE;
    let path = goldens_dir().join(format!("{name}.png"));
    if std::env::var_os("CANTICLE_UPDATE_GOLDENS").is_some() {
        write_rgba(&path, width, height, pixels);
        return;
    }
    assert!(
        path.is_file(),
        "missing golden {}; re-run with CANTICLE_UPDATE_GOLDENS=1",
        path.display()
    );
    let (golden_width, golden_height, golden) = load_rgba(&path);
    assert_eq!(
        [golden_width, golden_height],
        SIZE,
        "{name} golden size changed"
    );
    if let Err(detail) = compare_content(pixels, &golden, width, height, tolerance) {
        let fail_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/golden-failures")
            .join(name);
        write_rgba(&fail_dir.join("actual.png"), width, height, pixels);
        write_rgba(&fail_dir.join("golden.png"), width, height, &golden);
        panic!("{name} drifted from its golden image: {detail}");
    }
}

fn blank_frame() -> Vec<u8> {
    let [width, height] = SIZE;
    [0, 0, 0, 255].repeat((width * height) as usize)
}

fn load_golden(name: &str) -> Vec<u8> {
    let path = goldens_dir().join(format!("{name}.png"));
    let (width, height, pixels) = load_rgba(&path);
    assert_eq!([width, height], SIZE, "{name} golden size changed");
    pixels
}

#[test]
fn overlay_boxes_match_golden() {
    let callback = overlay_boxes(true);
    let pixels = render_callbacks(&[&callback], wgpu::Color::BLACK);
    assert_golden("overlay-boxes", &pixels, &BOX_TOLERANCE);
}

fn overlay_boxes(with_border: bool) -> OverlayOutputCallback {
    OverlayOutputCallback {
        resource_key: if with_border { 11 } else { 12 },
        text_items: Vec::new(),
        box_items: vec![
            OverlayBoxItem {
                box_fraction: (0.08, 0.72, 0.84, 0.18),
                fill: Some([180, 32, 40]),
                border: None,
                is_circle: false,
            },
            OverlayBoxItem {
                box_fraction: (0.10, 0.10, 0.28, 0.22),
                fill: Some([32, 64, 140]),
                border: with_border.then_some(([240, 240, 240], 0.012)),
                is_circle: false,
            },
        ],
        format: FORMAT,
        size_px: SIZE,
    }
}

#[test]
fn bundled_font_lyrics_match_golden() {
    assert!(
        crate::lyric_fonts::font_data(DEFAULT_FONT, false).is_some(),
        "golden lyric tests need the bundled {DEFAULT_FONT} face"
    );
    let callback = SceneOutputCallback {
        resource_key: 21,
        items: vec![lyric_item(
            AMAZING_GRACE,
            "left:160px;top:360px;width:1600px;height:360px;",
        )],
        format: FORMAT,
        size_px: SIZE,
    };
    let pixels = render_callbacks(&[&callback], wgpu::Color::BLACK);
    assert_golden("bundled-font-lyrics", &pixels, &TEXT_TOLERANCE);
}

#[test]
fn filled_lyric_box_match_golden() {
    let mut item = lyric_item(
        HOLY_HOLY,
        "left:240px;top:340px;width:1440px;height:400px;background-color:#102038;padding:36px;",
    );
    item.lines.as_mut().unwrap()[0].text[0].style =
        format!("font-size:96px;color:#f4e4c4;font-family:{DEFAULT_FONT};");
    let callback = SceneOutputCallback {
        resource_key: 31,
        items: vec![item],
        format: FORMAT,
        size_px: SIZE,
    };
    let pixels = render_callbacks(&[&callback], wgpu::Color::BLACK);
    assert_golden("filled-lyric-box", &pixels, &TEXT_TOLERANCE);
}

#[test]
fn crossfade_midpoint_matches_golden() {
    let scratch = scratch_dir("crossfade");
    let outgoing_bg = solid_png(&scratch, "outgoing.png", [120, 24, 32]);
    let incoming_bg = solid_png(&scratch, "incoming.png", [20, 48, 120]);
    let callback = TransitionOutputCallback {
        resource_key: 41,
        kind: TransitionKind::Crossfade,
        t: 0.5,
        raw_t: 0.5,
        outgoing: SlideSnapshot {
            items: vec![lyric_item(
                HOLY_HOLY,
                "left:160px;top:380px;width:1600px;height:280px;",
            )],
            background_path: Some(outgoing_bg),
            ..SlideSnapshot::default()
        },
        incoming: SlideSnapshot {
            items: vec![lyric_item(
                LORD_GOD,
                "left:160px;top:380px;width:1600px;height:280px;",
            )],
            background_path: Some(incoming_bg),
            ..SlideSnapshot::default()
        },
        effect: EffectKind::None,
        format: FORMAT,
        size_px: SIZE,
    };
    let pixels = render_callbacks(&[&callback], wgpu::Color::BLACK);
    let _ = std::fs::remove_dir_all(&scratch);
    assert_golden("crossfade-midpoint", &pixels, &TEXT_TOLERANCE);
}

#[test]
fn identical_buffers_are_within_tolerance() {
    let pixels = vec![12u8, 34, 56, 255, 0, 0, 0, 255];
    compare(&pixels, &pixels, &BOX_TOLERANCE).unwrap();
}

#[test]
fn large_channel_drift_fails_the_box_tolerance() {
    let golden = vec![0u8, 0, 0, 255, 0, 0, 0, 255];
    let actual = vec![255u8, 255, 255, 255, 255, 255, 255, 255];
    assert!(compare(&actual, &golden, &BOX_TOLERANCE).is_err());
}

#[test]
fn blank_text_fails_the_lyric_golden() {
    let [width, height] = SIZE;
    let golden = load_golden("bundled-font-lyrics");
    let blank = blank_frame();
    assert!(
        compare_content(&blank, &golden, width, height, &TEXT_TOLERANCE).is_err(),
        "a blank frame must not match the lyric golden"
    );
}

#[test]
fn missing_overlay_border_fails_the_golden() {
    let callback = overlay_boxes(false);
    let pixels = render_callbacks(&[&callback], wgpu::Color::BLACK);
    let [width, height] = SIZE;
    let golden = load_golden("overlay-boxes");
    assert!(
        compare_content(&pixels, &golden, width, height, &BOX_TOLERANCE).is_err(),
        "overlay boxes without the white border must not match the golden"
    );
}

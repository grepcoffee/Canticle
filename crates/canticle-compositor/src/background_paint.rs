//! Renders a slide's real background image or video into an egui output viewport via
//! `egui_wgpu::Callback` - the third real compositor layer wired into output windows
//! after text (`output_paint`) and particle effects (`effects_paint`).
//!
//! Ground-truthed against the real model before building: a layout slide's background
//! comes from `canticle_model::nav::ResolvedSlide::background` (a `Media` id, resolved
//! from that slide's `SlideData.background` per-instance override), which looks up
//! `Show.media[id].path` - a real filesystem path. Static images (png/jpeg/gif/webp/bmp,
//! per this crate's enabled `image` feature flags) decode once into a texture via the
//! `image` crate. **Video backgrounds** (`Media.media_type == MediaType::Video`, detected
//! here by file extension since this module only ever sees a resolved path) shell out to
//! the real `ffmpeg`/`ffprobe` CLIs - the same "use the real battle-tested external tool
//! instead of binding/reimplementing a complex subsystem" approach
//! `canticle_remote_server::mdns` already takes for Bonjour - rather than vendoring a video
//! decode pipeline. `ffmpeg -stream_loop -1 ... -f rawvideo -pix_fmt rgba` streams
//! infinitely-looping raw RGBA frames over a pipe into a background reader thread; `prepare`
//! uploads whatever the latest decoded frame is into the same cover-fit textured-quad
//! pipeline the image path already uses. No audio is read back or played (`-an`) - this is
//! a silent background layer, matching the real app's own background-video behavior.
//! If the decoder dies, the last good frame stays on screen (or a neutral fallback
//! colour if none arrived). Failures are recorded for the control window only.

use std::collections::HashMap;
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

use crate::video_health::{
    drain_stderr_bounded, note_decoder_failed, note_decoder_frame, register_decoder, stderr_reason,
    unregister_decoder, FALLBACK_RGBA,
};

use bytemuck::{Pod, Zeroable};
use egui_wgpu::{CallbackResources, CallbackTrait, ScreenDescriptor};
use wgpu::util::DeviceExt;

/// Pure, GPU-independent "object-fit: cover" UV-cropping math - kept separate from
/// rendering and unit-testable without a GPU, matching this crate's `easing`/
/// `transition_geometry` convention. Returns `(u_min, u_max, v_min, v_max)`: the
/// sub-rectangle of the source image's `[0,1]` UV space that exactly fills the target rect
/// with no letterboxing, cropping whichever axis the image is "too wide"/"too tall" on.
pub fn cover_uv(image_aspect: f32, target_aspect: f32) -> (f32, f32, f32, f32) {
    if !image_aspect.is_finite()
        || !target_aspect.is_finite()
        || image_aspect <= 0.0
        || target_aspect <= 0.0
    {
        return (0.0, 1.0, 0.0, 1.0);
    }
    if image_aspect > target_aspect {
        // Image is relatively wider than the target - crop its left/right edges.
        let visible = target_aspect / image_aspect;
        let inset = (1.0 - visible) / 2.0;
        (inset, 1.0 - inset, 0.0, 1.0)
    } else {
        // Image is relatively taller than the target - crop its top/bottom edges.
        let visible = image_aspect / target_aspect;
        let inset = (1.0 - visible) / 2.0;
        (0.0, 1.0, inset, 1.0 - inset)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    pos: [f32; 2],
    uv: [f32; 2],
}

fn cover_quad(image_size: (u32, u32), target: [u32; 2]) -> [Vertex; 6] {
    let image_aspect = image_size.0 as f32 / image_size.1.max(1) as f32;
    let target_aspect = target[0] as f32 / target[1].max(1) as f32;
    let (u_min, u_max, v_min, v_max) = cover_uv(image_aspect, target_aspect);
    let tl = Vertex {
        pos: [-1.0, 1.0],
        uv: [u_min, v_min],
    };
    let tr = Vertex {
        pos: [1.0, 1.0],
        uv: [u_max, v_min],
    };
    let bl = Vertex {
        pos: [-1.0, -1.0],
        uv: [u_min, v_max],
    };
    let br = Vertex {
        pos: [1.0, -1.0],
        uv: [u_max, v_max],
    };
    [tl, bl, tr, bl, br, tr]
}

const SHADER: &str = r#"
override SRGB_TARGET: bool = false;

fn srgb_to_linear(color: vec3<f32>) -> vec3<f32> {
    return select(pow((color + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4)), color / 12.92, color <= vec3<f32>(0.04045));
}

struct VertexIn {
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
};

struct VsOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(in: VertexIn) -> VsOut {
    var out: VsOut;
    out.clip_position = vec4<f32>(in.pos, 0.0, 1.0);
    out.uv = in.uv;
    return out;
}

@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    var color = textureSample(tex, samp, in.uv);
    if SRGB_TARGET {
        color = vec4<f32>(srgb_to_linear(color.rgb), color.a);
    }
    return color;
}
"#;

pub(crate) fn media_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("output media bind group layout"),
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
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    })
}

fn background_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
) -> (wgpu::RenderPipeline, wgpu::BindGroupLayout) {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("output background"),
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let bind_group_layout = media_bind_group_layout(device);
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&bind_group_layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("output background pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Vertex>() as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2],
            })],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: &[("SRGB_TARGET", if format.is_srgb() { 1.0 } else { 0.0 })],
                ..Default::default()
            },
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    });
    (pipeline, bind_group_layout)
}

/// Exposed so callers (the output-viewport render loop) can tell a video background apart
/// from a static image without duplicating this extension list - a video background needs
/// the viewport to keep requesting repaints to actually show motion, a static image doesn't.
pub fn is_video_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".mp4", ".mov", ".webm", ".mkv", ".avi", ".m4v"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

/// `ffmpeg` or `ffprobe`: next to this process first (Linux tar.gz/AppImage and Windows zip
/// release builds ship them there), then `PATH`, then Homebrew folders and
/// `~/.local/bin`, since Finder-launched apps get a minimal `PATH`.
pub fn video_tool(name: &str) -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    video_tool_candidates(name, exe.as_deref(), &path, home.as_deref(), cfg!(windows))
        .into_iter()
        .find(|candidate| candidate.is_file())
}

/// Where [`video_tool`] looks, in order.
fn video_tool_candidates(
    name: &str,
    exe: Option<&std::path::Path>,
    path: &std::ffi::OsStr,
    home: Option<&std::path::Path>,
    windows: bool,
) -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = exe.and_then(std::path::Path::parent) {
        dirs.push(dir.to_path_buf());
        // `Contents/MacOS` → `Contents/Resources/ffmpeg` (optional layout).
        if let Some(contents) = dir.parent() {
            dirs.push(contents.join("Resources"));
            dirs.push(contents.join("Resources/ffmpeg"));
        }
    }
    dirs.extend(std::env::split_paths(path));
    dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(std::path::PathBuf::from));
    if let Some(home) = home {
        dirs.push(home.join(".local/bin"));
    }
    let file = if windows {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    dirs.into_iter().map(|dir| dir.join(&file)).collect()
}

/// Raw RGB frames of a video scaled to `width`×`height`: one per second for the first
/// `seconds` seconds (at least one frame). `None` without `ffmpeg` or for an unreadable file.
pub fn sample_video_frames(
    path: &str,
    width: u32,
    height: u32,
    seconds: u32,
) -> Option<Vec<Vec<u8>>> {
    let filter = format!("fps=1,scale={width}:{height}");
    let duration = seconds.max(1).to_string();
    let output = Command::new(video_tool("ffmpeg")?)
        .args([
            "-v", "error", "-t", &duration, "-i", path, "-an", "-vf", &filter, "-f", "rawvideo",
            "-pix_fmt", "rgb24", "pipe:1",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let frame = width as usize * height as usize * 3;
    if !output.status.success() || frame == 0 || output.stdout.len() < frame {
        return None;
    }
    Some(
        output
            .stdout
            .chunks_exact(frame)
            .map(<[u8]>::to_vec)
            .collect(),
    )
}

/// A video's still frame for slide thumbnails.
#[derive(Debug, Clone, PartialEq)]
pub enum Poster {
    /// Being extracted in the background.
    Pending,
    Ready(std::path::PathBuf),
    /// No `ffmpeg`, or the video couldn't be read.
    Unavailable,
}

/// A still frame of a video for slide thumbnails, extracted once per video in the background
/// into a cache folder.
pub fn video_poster(path: &str) -> Poster {
    use std::hash::{Hash, Hasher};
    static POSTERS: std::sync::OnceLock<Mutex<HashMap<String, Poster>>> =
        std::sync::OnceLock::new();
    let posters = POSTERS.get_or_init(Default::default);
    if let Some(found) = posters
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(path)
    {
        return found.clone();
    }
    posters
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(path.to_owned(), Poster::Pending);
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .hash(&mut hasher);
    let poster = std::env::temp_dir()
        .join("canticle-posters")
        .join(format!("{:016x}.png", hasher.finish()));
    let path = path.to_owned();
    std::thread::spawn(move || {
        let made = poster.is_file()
            || (|| {
                std::fs::create_dir_all(poster.parent()?).ok()?;
                let status = Command::new(video_tool("ffmpeg")?)
                    .args([
                        "-v",
                        "error",
                        "-y",
                        "-ss",
                        "1",
                        "-i",
                        &path,
                        "-frames:v",
                        "1",
                        "-vf",
                        "scale=640:-2",
                    ])
                    .arg(&poster)
                    .stdin(Stdio::null())
                    .status()
                    .ok()?;
                Some(status.success() && poster.is_file())
            })() == Some(true);
        posters
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                path,
                if made {
                    Poster::Ready(poster)
                } else {
                    Poster::Unavailable
                },
            );
    });
    Poster::Pending
}

/// Native frame dimensions via `ffprobe` - needed up front because `ffmpeg`'s raw-RGBA pipe
/// output carries no per-frame header, so the reader thread must already know exactly how
/// many bytes make up one frame.
fn probe_video_dimensions(path: &str) -> Option<(u32, u32)> {
    let output = Command::new(video_tool("ffprobe")?)
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=p=0:s=x",
            path,
        ])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let (w, h) = text.trim().split_once('x')?;
    let width: u32 = w.trim().parse().ok()?;
    let height: u32 = h.trim().parse().ok()?;
    (width > 0 && height > 0).then_some((width, height))
}

/// Frame rate every decoded video is resampled to (`-r`) and played back at. `ffmpeg`
/// emits constant-rate output even across `-stream_loop` seams, so pacing the reader to
/// this rate plays the source at real-time speed.
const PLAYBACK_FPS: u32 = 30;

/// A live `ffmpeg` decode of one video, looping forever (`-stream_loop -1`) and streaming
/// raw RGBA frames over its stdout pipe into `latest_frame`. Everything slow - the `ffprobe`
/// size probe, spawning `ffmpeg`, decoding - happens on a background thread, so creating a
/// decoder never blocks a frame. Until the first frame arrives callers draw nothing; if the
/// decoder then dies, the last good frame stays uploaded, or a neutral fallback is shown
/// when no frame ever arrived. The reader thread hands frames over at [`PLAYBACK_FPS`]
/// wall-clock pace (the full pipe then throttles `ffmpeg`), and `prepare` uploads the latest
/// one at most once per call - if the window repaints slower than that, intermediate frames
/// are simply skipped.
pub(crate) struct VideoDecoder {
    process: Arc<Mutex<DecoderProcess>>,
    latest_frame: Arc<Mutex<Option<DecodedFrame>>>,
    health_id: Option<u64>,
}

#[derive(Default)]
struct DecoderProcess {
    child: Option<Child>,
    stderr_thread: Option<std::thread::JoinHandle<Vec<u8>>>,
    /// Set on drop so a decoder still probing never starts `ffmpeg`.
    stopped: bool,
}

struct DecodedFrame {
    rgba: Vec<u8>,
    size: (u32, u32),
    pending: bool,
    /// Frames handed over so far (pacing is asserted against this in tests).
    #[cfg_attr(not(test), allow(dead_code))]
    count: u64,
}

impl VideoDecoder {
    pub(crate) fn spawn(path: &str) -> Self {
        let process = Arc::new(Mutex::new(DecoderProcess::default()));
        let latest_frame = Arc::new(Mutex::new(None));
        let Some(id) = register_decoder(path) else {
            return Self {
                process,
                latest_frame,
                health_id: None,
            };
        };
        let (thread_process, thread_latest, path) = (
            Arc::clone(&process),
            Arc::clone(&latest_frame),
            path.to_owned(),
        );
        std::thread::spawn(move || {
            run_video_decoder(&path, &thread_process, &thread_latest, id);
        });
        Self {
            process,
            latest_frame,
            health_id: Some(id),
        }
    }

    pub(crate) fn failed(&self) -> bool {
        self.health_id
            .is_none_or(crate::video_health::decoder_failed)
    }

    pub(crate) fn has_frame(&self) -> bool {
        self.latest_frame
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
    }

    #[cfg(test)]
    fn inject_frame_for_test(&self, rgba: Vec<u8>, size: (u32, u32)) {
        *self
            .latest_frame
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(DecodedFrame {
            rgba,
            size,
            pending: true,
            count: 1,
        });
        if let Some(id) = self.health_id {
            note_decoder_frame(id);
        }
    }

    #[cfg(test)]
    fn mark_failed_for_test(&self, reason: &str) {
        if let Some(id) = self.health_id {
            note_decoder_failed(id, reason);
        }
    }

    /// Uploads a newly decoded frame, creating `texture` (at the video's size) on the first.
    pub(crate) fn upload_latest_frame(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        texture: &mut Option<MediaTexture>,
    ) {
        let mut latest = self
            .latest_frame
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(frame) = latest.as_mut().filter(|frame| frame.pending) else {
            return;
        };
        if texture
            .as_ref()
            .is_none_or(|texture| texture.size != frame.size)
        {
            *texture = Some(MediaTexture::new(device, layout, sampler, frame.size));
        }
        texture.as_ref().unwrap().upload(queue, &frame.rgba);
        frame.pending = false;
    }
}

impl Drop for VideoDecoder {
    fn drop(&mut self) {
        if let Some(id) = self.health_id.take() {
            unregister_decoder(id);
        }
        let mut process = self
            .process
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        process.stopped = true;
        // Never join the stderr drain on the UI/render thread that drops us.
        reap_decoder_child(&mut process, false);
    }
}

fn kill_decoder_child(process: &mut DecoderProcess) {
    // `Child::kill` (SIGKILL on Unix) is fine here, unlike `mdns::unpublish`'s SIGTERM
    // - there's no graceful-shutdown protocol to honor, just a live transcode to end.
    // The reader thread then sees EOF and exits.
    if let Some(mut child) = process.child.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn reap_decoder_child(process: &mut DecoderProcess, join_stderr: bool) {
    kill_decoder_child(process);
    if let Some(handle) = process.stderr_thread.take() {
        if join_stderr {
            let _ = handle.join();
        }
        // Dropping the handle detaches the drain thread. After the child is
        // killed, stderr hits EOF and the thread exits without touching the UI.
    }
}

fn fail_decoder(id: u64, process: &Mutex<DecoderProcess>, reason: impl Into<String>) {
    let stderr_thread = {
        let mut process = process
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if process.stopped {
            reap_decoder_child(&mut process, false);
            return;
        }
        kill_decoder_child(&mut process);
        process.stderr_thread.take()
    };
    // Join off the UI thread: this runs on the decoder worker.
    let stderr = stderr_thread
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    let fallback = reason.into();
    note_decoder_failed(id, stderr_reason(&stderr, &fallback));
}

fn run_video_decoder(
    path: &str,
    process: &Mutex<DecoderProcess>,
    latest_frame: &Mutex<Option<DecodedFrame>>,
    id: u64,
) {
    if video_tool("ffmpeg").is_none() || video_tool("ffprobe").is_none() {
        fail_decoder(id, process, "FFmpeg is missing");
        return;
    }
    let Some((width, height)) = probe_video_dimensions(path) else {
        fail_decoder(id, process, "this video could not be probed");
        return;
    };
    let Some(ffmpeg) = video_tool("ffmpeg") else {
        fail_decoder(id, process, "FFmpeg is missing");
        return;
    };
    let Ok(mut child) = Command::new(ffmpeg)
        .args([
            "-v",
            "error",
            "-stream_loop",
            "-1",
            "-i",
            path,
            "-an",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-r",
        ])
        .arg(PLAYBACK_FPS.to_string())
        .arg("pipe:1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    else {
        fail_decoder(id, process, "FFmpeg could not be started");
        return;
    };
    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        fail_decoder(id, process, "FFmpeg produced no video pipe");
        return;
    };
    let stderr_thread = child.stderr.take().map(drain_stderr_bounded);
    {
        let mut process = process
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if process.stopped {
            let _ = child.kill();
            let _ = child.wait();
            drop(stderr_thread);
            return;
        }
        process.child = Some(child);
        process.stderr_thread = stderr_thread;
    }

    let frame_bytes = width as usize * height as usize * 4;
    if frame_bytes == 0 {
        fail_decoder(id, process, "this video has an empty frame size");
        return;
    }
    let interval = std::time::Duration::from_secs(1) / PLAYBACK_FPS;
    let mut buffer = vec![0u8; frame_bytes];
    let mut due = std::time::Instant::now();
    let mut saw_frame = false;
    while stdout.read_exact(&mut buffer).is_ok() {
        let now = std::time::Instant::now();
        if due > now {
            std::thread::sleep(due - now);
        } else if now - due > interval * 4 {
            // Decoding fell behind (slow disk, heavy codec): resume from now, don't sprint.
            due = now;
        }
        due += interval;
        let mut latest = latest_frame
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let frame = latest.get_or_insert_with(|| DecodedFrame {
            rgba: vec![0; frame_bytes],
            size: (width, height),
            pending: false,
            count: 0,
        });
        std::mem::swap(&mut buffer, &mut frame.rgba);
        frame.pending = true;
        frame.count += 1;
        saw_frame = true;
        note_decoder_frame(id);
    }
    let stopped = process
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .stopped;
    if stopped {
        let mut process = process
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        reap_decoder_child(&mut process, true);
        return;
    }
    if saw_frame {
        fail_decoder(id, process, "the video decoder stopped");
    } else {
        fail_decoder(id, process, "the video decoder produced no frames");
    }
}

/// Upload a 1×1 neutral fallback when a decoder failed before any frame arrived.
pub(crate) fn ensure_fallback_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    texture: &mut Option<MediaTexture>,
) {
    if texture.is_some() {
        return;
    }
    let fallback = MediaTexture::new(device, layout, sampler, (1, 1));
    fallback.upload(queue, &FALLBACK_RGBA);
    *texture = Some(fallback);
}

pub(crate) fn load_image(path: &str) -> Option<image::RgbaImage> {
    image::open(path).ok().map(|image| image.into_rgba8())
}

pub(crate) struct MediaTexture {
    texture: wgpu::Texture,
    pub(crate) bind_group: wgpu::BindGroup,
    pub(crate) size: (u32, u32),
}

impl MediaTexture {
    pub(crate) fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        size: (u32, u32),
    ) -> Self {
        let (width, height) = size;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("output media texture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("output media bind group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        Self {
            texture,
            bind_group,
            size,
        }
    }

    pub(crate) fn upload(&self, queue: &wgpu::Queue, rgba: &[u8]) {
        let (width, height) = self.size;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * width),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }
}

struct BackgroundResources {
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    loaded_path: Option<String>,
    texture: Option<MediaTexture>,
    vertex_buffer: Option<wgpu::Buffer>,
    video: Option<VideoDecoder>,
}

#[derive(Default)]
struct OutputBackgroundResources(HashMap<u64, BackgroundResources>);

/// A real wgpu-rendered slide background image. Plug into an egui multi-viewport output
/// window with:
/// ```ignore
/// ui.painter().add(egui_wgpu::Callback::new_paint_callback(rect, BackgroundOutputCallback { .. }));
/// ```
/// `path: None` (nothing assigned, or the real `Media` lookup failed) renders nothing -
/// callers don't need to branch before adding the callback.
pub struct BackgroundOutputCallback {
    /// Same per-output key convention as `output_paint`/`effects_paint` - independent
    /// loaded-texture state per output window.
    pub resource_key: u64,
    pub path: Option<String>,
    pub format: wgpu::TextureFormat,
    pub size_px: [u32; 2],
}

impl CallbackTrait for BackgroundOutputCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen_descriptor: &ScreenDescriptor,
        _egui_encoder: &mut wgpu::CommandEncoder,
        callback_resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let Some(path) = &self.path else {
            // Nothing assigned: drop any previously loaded texture for this output so
            // switching a background off actually stops rendering the old one.
            if let Some(all) = callback_resources.get_mut::<OutputBackgroundResources>() {
                all.0.remove(&self.resource_key);
            }
            return Vec::new();
        };

        let all = callback_resources
            .entry::<OutputBackgroundResources>()
            .or_insert_with(OutputBackgroundResources::default);
        let resources = all.0.entry(self.resource_key).or_insert_with(|| {
            let (pipeline, bind_group_layout) = background_pipeline(device, self.format);
            let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            });
            BackgroundResources {
                pipeline,
                bind_group_layout,
                sampler,
                loaded_path: None,
                texture: None,
                vertex_buffer: None,
                video: None,
            }
        });

        if resources.loaded_path.as_deref() != Some(path.as_str()) {
            // Switching away from a previous video (or to a different one) drops and kills
            // its `ffmpeg` child via `VideoDecoder`'s `Drop` before anything else happens.
            resources.video = None;
            resources.texture = None;
            if is_video_path(path) {
                // The texture is created when the decoder's first frame arrives.
                resources.video = Some(VideoDecoder::spawn(path));
            } else if let Some(rgba) = load_image(path) {
                let texture = MediaTexture::new(
                    device,
                    &resources.bind_group_layout,
                    &resources.sampler,
                    rgba.dimensions(),
                );
                texture.upload(queue, rgba.as_raw());
                resources.texture = Some(texture);
            }
            resources.loaded_path = Some(path.clone());
        }

        if let Some(decoder) = &resources.video {
            decoder.upload_latest_frame(
                device,
                queue,
                &resources.bind_group_layout,
                &resources.sampler,
                &mut resources.texture,
            );
            if decoder.failed() && !decoder.has_frame() {
                ensure_fallback_texture(
                    device,
                    queue,
                    &resources.bind_group_layout,
                    &resources.sampler,
                    &mut resources.texture,
                );
            }
        }
        if let Some(texture) = &resources.texture {
            let vertices = cover_quad(texture.size, self.size_px);
            resources.vertex_buffer = Some(device.create_buffer_init(
                &wgpu::util::BufferInitDescriptor {
                    label: Some("output background quad"),
                    contents: bytemuck::cast_slice(&vertices),
                    usage: wgpu::BufferUsages::VERTEX,
                },
            ));
        }

        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        callback_resources: &CallbackResources,
    ) {
        let Some(all) = callback_resources.get::<OutputBackgroundResources>() else {
            return;
        };
        let Some(resources) = all.0.get(&self.resource_key) else {
            return;
        };
        let (Some(texture), Some(vertex_buffer)) = (&resources.texture, &resources.vertex_buffer)
        else {
            return;
        };
        render_pass.set_pipeline(&resources.pipeline);
        render_pass.set_bind_group(0, &texture.bind_group, &[]);
        render_pass.set_vertex_buffer(0, vertex_buffer.slice(..));
        render_pass.draw(0..6, 0..1);
    }
}

/// Release resources when a surface is removed or no longer previewed.
pub(crate) fn release(resources: &mut CallbackResources, key: u64) {
    if let Some(all) = resources.get_mut::<OutputBackgroundResources>() {
        all.0.remove(&key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_uv_does_not_crop_when_aspect_ratios_match() {
        let (u_min, u_max, v_min, v_max) = cover_uv(16.0 / 9.0, 16.0 / 9.0);
        assert_eq!((u_min, u_max, v_min, v_max), (0.0, 1.0, 0.0, 1.0));
    }

    #[test]
    fn cover_uv_crops_left_and_right_when_the_image_is_wider_than_the_target() {
        // A 2:1 image into a 1:1 target - only the horizontal center half is visible.
        let (u_min, u_max, v_min, v_max) = cover_uv(2.0, 1.0);
        assert!((u_min - 0.25).abs() < 1e-6);
        assert!((u_max - 0.75).abs() < 1e-6);
        assert_eq!(
            (v_min, v_max),
            (0.0, 1.0),
            "a horizontally-cropped image must show its full vertical extent"
        );
    }

    #[test]
    fn cover_uv_crops_top_and_bottom_when_the_image_is_taller_than_the_target() {
        // A 1:2 image (tall) into a 1:1 target - only the vertical center half is visible.
        let (u_min, u_max, v_min, v_max) = cover_uv(1.0, 2.0);
        assert_eq!(
            (u_min, u_max),
            (0.0, 1.0),
            "a vertically-cropped image must show its full horizontal extent"
        );
        assert!((v_min - 0.25).abs() < 1e-6);
        assert!((v_max - 0.75).abs() < 1e-6);
    }

    #[test]
    fn cover_uv_never_panics_or_produces_nan_on_degenerate_input() {
        for (image_aspect, target_aspect) in [
            (0.0, 1.0),
            (1.0, 0.0),
            (f32::NAN, 1.0),
            (1.0, f32::INFINITY),
            (-1.0, 1.0),
        ] {
            let (u_min, u_max, v_min, v_max) = cover_uv(image_aspect, target_aspect);
            for v in [u_min, u_max, v_min, v_max] {
                assert!(
                    v.is_finite(),
                    "cover_uv({image_aspect}, {target_aspect}) produced a non-finite value"
                );
            }
        }
    }

    /// Writes a real, valid 2x1 PNG (left pixel red, right pixel blue) to a scratch file -
    /// a genuine on-disk image, not an in-memory fixture - and drives
    /// `BackgroundOutputCallback::prepare`/`paint` against a real GPU adapter exactly as
    /// `egui_wgpu::Renderer` would, then reads the rendered pixels back to confirm the real
    /// `image` crate decode -> texture upload -> textured-quad draw pipeline actually works
    /// end to end, not just that it compiles against the `CallbackTrait` signature.
    #[test]
    fn a_real_image_file_is_decoded_and_rendered_as_the_output_background() {
        let dir = std::env::temp_dir().join(format!(
            "canticle-compositor-background-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        let path = dir.join("two_pixel.png");
        let mut img = image::RgbaImage::new(2, 1);
        img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        img.put_pixel(1, 0, image::Rgba([0, 0, 255, 255]));
        img.save(&path).expect("write real scratch PNG");

        let instance = crate::test_instance();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
            .expect("GPU adapter for background_paint readback test");
        eprintln!(
            "background_paint readback adapter: {:?}",
            adapter.get_info()
        );
        let (device, queue) =
            pollster::block_on(adapter.request_device(&Default::default())).expect("GPU device");

        let callback = BackgroundOutputCallback {
            resource_key: 1,
            path: Some(path.to_string_lossy().into_owned()),
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [512, 256],
        };
        let mut callback_resources = CallbackResources::new();
        let screen_descriptor = ScreenDescriptor {
            size_in_pixels: [512, 256],
            pixels_per_point: 1.0,
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        let extra = callback.prepare(
            &device,
            &queue,
            &screen_descriptor,
            &mut encoder,
            &mut callback_resources,
        );
        queue.submit(extra.into_iter().chain(Some(encoder.finish())));

        let size = wgpu::Extent3d {
            width: 512,
            height: 256,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("background readback target"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 512 * 4 * 256,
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
                viewport: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(512.0, 256.0)),
                clip_rect: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(512.0, 256.0)),
                pixels_per_point: 1.0,
                screen_size_px: [512, 256],
            };
            let mut pass = pass.forget_lifetime();
            callback.paint(info, &mut pass, &callback_resources);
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
                    bytes_per_row: Some(512 * 4),
                    rows_per_image: Some(256),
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
        let pixels = pixels.to_vec();

        std::fs::remove_dir_all(&dir).ok();

        let pixel = |x: usize, y: usize| &pixels[(y * 512 + x) * 4..(y * 512 + x) * 4 + 4];
        // A 2:1 source image into a 2:1 (512x256) target needs no cropping at all - left
        // half of the output must be the source's red pixel, right half its blue pixel.
        assert_eq!(
            pixel(10, 128),
            &[255, 0, 0, 255],
            "left half of a 2:1-into-2:1 background should be the source's red pixel"
        );
        assert_eq!(
            pixel(500, 128),
            &[0, 0, 255, 255],
            "right half of a 2:1-into-2:1 background should be the source's blue pixel"
        );
    }

    /// Real end-to-end verification of the video path, not a mock: generates a genuine
    /// solid-red 4x4 `.mp4` via the real `ffmpeg` binary (a looping `lavfi` color source,
    /// x264-encoded), points `BackgroundOutputCallback` at it, waits for the real
    /// `ffmpeg`-subprocess decode (spawned by `VideoDecoder::spawn`) to land a real decoded
    /// frame in `latest_frame`, then paints and reads back actual GPU pixels to confirm the
    /// decode -> texture upload -> textured-quad draw pipeline works for video exactly like
    /// it already does for images - not just that it compiles against the same shape.
    /// Skips (rather than fails) if `ffmpeg`/`ffprobe` aren't on `PATH` in this environment,
    /// matching `canticle_remote_server::mdns`'s convention for an optional external tool.
    #[test]
    fn a_video_poster_is_extracted_once_in_the_background() {
        assert_eq!(video_poster("/nonexistent/clip.mp4"), Poster::Pending);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while video_poster("/nonexistent/clip.mp4") == Poster::Pending
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(
            video_poster("/nonexistent/clip.mp4"),
            Poster::Unavailable,
            "a missing file never retries"
        );
    }

    /// Background videos play at real-time speed: unpaced, `ffmpeg` decodes a short clip
    /// hundreds of frames per second and the output shows it fast-forwarded.
    #[test]
    fn a_looping_video_is_decoded_at_real_time_pace() {
        if Command::new("ffmpeg").arg("-version").output().is_err()
            || Command::new("ffprobe").arg("-version").output().is_err()
        {
            eprintln!("skipping: ffmpeg/ffprobe not on PATH in this environment");
            return;
        }
        let dir = std::env::temp_dir().join(format!(
            "canticle-compositor-video-pacing-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        let path = dir.join("testsrc.mp4");
        let status = Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=64x36:rate=30",
                "-t",
                "1",
                "-pix_fmt",
                "yuv420p",
                path.to_str().unwrap(),
            ])
            .status()
            .expect("run real ffmpeg to encode a scratch test clip");
        assert!(
            status.success(),
            "ffmpeg failed to encode the scratch test clip"
        );

        let decoder = VideoDecoder::spawn(path.to_str().unwrap());
        let count = || {
            decoder
                .latest_frame
                .lock()
                .unwrap()
                .as_ref()
                .map_or(0, |frame| frame.count)
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while count() == 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "no decoded video frame arrived within 10s"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let (first, started) = (count(), std::time::Instant::now());
        std::thread::sleep(std::time::Duration::from_secs(1));
        let frames = count() - first;
        let elapsed = started.elapsed().as_secs_f64();
        drop(decoder);
        std::fs::remove_dir_all(&dir).ok();

        let rate = frames as f64 / elapsed;
        eprintln!("decoded {frames} frames in {elapsed:.3}s ({rate:.1} fps)");
        assert!(
            rate < 2.0 * PLAYBACK_FPS as f64,
            "video decoded faster than real time: {rate:.1} fps"
        );
        assert!(
            rate > 0.5 * PLAYBACK_FPS as f64,
            "video decoded far slower than real time: {rate:.1} fps"
        );
    }

    #[test]
    fn a_missing_or_undecodable_clip_marks_the_decoder_failed_without_needing_ffmpeg() {
        let decoder = VideoDecoder::spawn("/no/such/amazing-grace-loop.mp4");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !decoder.failed() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            decoder.failed(),
            "a decoder that cannot start must become failed"
        );
        assert!(
            !decoder.has_frame(),
            "a clip that never decoded must not invent a frame"
        );
        let failures = crate::video_health::live_video_failures();
        assert!(
            failures
                .iter()
                .any(|failure| failure.filename == "amazing-grace-loop.mp4"),
            "the control window must be able to see the failed clip, got {failures:?}"
        );
        drop(decoder);
    }

    #[test]
    fn a_failed_decoder_keeps_the_last_good_frame() {
        let decoder = VideoDecoder::spawn("/no/such/kept-frame-loop.mp4");
        decoder.inject_frame_for_test(vec![10, 20, 30, 255], (1, 1));
        decoder.mark_failed_for_test("the video decoder stopped");
        assert!(decoder.failed());
        assert!(
            decoder.has_frame(),
            "a decoder that dies after a frame must keep that last good frame"
        );
        drop(decoder);
    }

    #[test]
    fn dropping_a_failed_decoder_clears_live_failures_and_reaps_the_child() {
        let decoder = VideoDecoder::spawn("/no/such/holy-holy-holy.mp4");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !decoder.failed() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(decoder.failed());
        drop(decoder);
        assert!(
            !crate::video_health::live_video_failures()
                .iter()
                .any(|failure| failure.filename == "holy-holy-holy.mp4"),
            "dropping the decoder must clear the operator warning"
        );
    }

    #[test]
    fn video_tools_next_to_the_executable_come_before_path() {
        use std::path::{Path, PathBuf};
        let path = std::env::join_paths([Path::new("/usr/bin"), Path::new("/bin")]).unwrap();
        let found = video_tool_candidates(
            "ffprobe",
            Some(Path::new("/opt/Canticle/canticle")),
            &path,
            Some(Path::new("/home/me")),
            false,
        );
        assert_eq!(found[0], PathBuf::from("/opt/Canticle/ffprobe"));
        let on_path = found
            .iter()
            .position(|p| p == Path::new("/usr/bin/ffprobe"))
            .unwrap();
        let homebrew = found
            .iter()
            .position(|p| p == Path::new("/opt/homebrew/bin/ffprobe"))
            .unwrap();
        assert!(on_path < homebrew);
        assert_eq!(
            found.last().unwrap(),
            &PathBuf::from("/home/me/.local/bin/ffprobe")
        );

        let windows = video_tool_candidates(
            "ffmpeg",
            Some(Path::new("C:/Canticle/Canticle.exe")),
            std::ffi::OsStr::new(""),
            None,
            true,
        );
        assert_eq!(windows[0], PathBuf::from("C:/Canticle/ffmpeg.exe"));
    }

    #[test]
    fn a_real_mp4_is_decoded_by_ffmpeg_and_rendered_as_the_output_background() {
        if Command::new("ffmpeg").arg("-version").output().is_err()
            || Command::new("ffprobe").arg("-version").output().is_err()
        {
            eprintln!("skipping: ffmpeg/ffprobe not on PATH in this environment");
            return;
        }

        let dir = std::env::temp_dir().join(format!(
            "canticle-compositor-video-background-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        let path = dir.join("red.mp4");
        let status = Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=red:size=4x4:rate=10",
                "-frames:v",
                "10",
                "-pix_fmt",
                "yuv420p",
                path.to_str().unwrap(),
            ])
            .status()
            .expect("run real ffmpeg to encode a scratch test clip");
        assert!(
            status.success(),
            "ffmpeg failed to encode the scratch test clip"
        );

        let instance = crate::test_instance();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
            .expect("GPU adapter for video background readback test");
        eprintln!(
            "background_paint video readback adapter: {:?}",
            adapter.get_info()
        );
        let (device, queue) =
            pollster::block_on(adapter.request_device(&Default::default())).expect("GPU device");

        let resource_key = 1;
        let callback = BackgroundOutputCallback {
            resource_key,
            path: Some(path.to_string_lossy().into_owned()),
            format: wgpu::TextureFormat::Rgba8Unorm,
            size_px: [256, 256],
        };
        let mut callback_resources = CallbackResources::new();
        let screen_descriptor = ScreenDescriptor {
            size_in_pixels: [256, 256],
            pixels_per_point: 1.0,
        };

        // First `prepare` call: starts the real background probe + `ffmpeg` decode (via
        // `VideoDecoder::spawn`) and returns at once, before any frame or texture exists.
        let mut encoder = device.create_command_encoder(&Default::default());
        let extra = callback.prepare(
            &device,
            &queue,
            &screen_descriptor,
            &mut encoder,
            &mut callback_resources,
        );
        queue.submit(extra.into_iter().chain(Some(encoder.finish())));

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let has_frame = callback_resources
                .get::<OutputBackgroundResources>()
                .and_then(|all| all.0.get(&resource_key))
                .and_then(|r| r.video.as_ref())
                .map(|v| v.latest_frame.lock().unwrap().is_some())
                .unwrap_or(false);
            if has_frame {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "no real ffmpeg-decoded video frame arrived within 10s"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }

        // Second `prepare` call: `loaded_path` already matches, so this just drains the
        // now-ready real decoded frame into a texture created at the video's size.
        let mut encoder = device.create_command_encoder(&Default::default());
        let extra = callback.prepare(
            &device,
            &queue,
            &screen_descriptor,
            &mut encoder,
            &mut callback_resources,
        );
        queue.submit(extra.into_iter().chain(Some(encoder.finish())));

        let size = wgpu::Extent3d {
            width: 256,
            height: 256,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("video background readback target"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 256 * 4 * 256,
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
                viewport: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(256.0, 256.0)),
                clip_rect: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(256.0, 256.0)),
                pixels_per_point: 1.0,
                screen_size_px: [256, 256],
            };
            let mut pass = pass.forget_lifetime();
            callback.paint(info, &mut pass, &callback_resources);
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
                    bytes_per_row: Some(256 * 4),
                    rows_per_image: Some(256),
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
        let pixels = pixels.to_vec();

        std::fs::remove_dir_all(&dir).ok();

        let center = &pixels[(128 * 256 + 128) * 4..(128 * 256 + 128) * 4 + 4];
        // Allow slack for x264's YUV<->RGB round trip on a nominally pure-red source -
        // this must be a real decoded video frame, not an exact synthetic color match.
        assert!(
            center[0] > 200,
            "expected a strongly red decoded video frame, got {center:?}"
        );
        assert!(
            center[1] < 40,
            "expected near-zero green in a red video frame, got {center:?}"
        );
        assert!(
            center[2] < 40,
            "expected near-zero blue in a red video frame, got {center:?}"
        );
        assert_eq!(center[3], 255, "video background should be fully opaque");
    }
}

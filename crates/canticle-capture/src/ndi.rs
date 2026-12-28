//! NDI 5/6 video sending through a user-installed NDI runtime (macOS, Windows, Linux).

use libloading::Library;
use std::ffi::{c_char, c_float, c_int, c_void, CString, OsStr};
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};

#[cfg(target_os = "macos")]
const LIBRARY_NAME: &str = "libndi.dylib";
#[cfg(target_os = "macos")]
const INSTALL_PATHS: &[&str] = &[
    "/usr/local/lib/libndi.dylib",
    "/Library/NDI SDK for Apple/lib/macOS/libndi.dylib",
    "/Library/Application Support/NewTek/NDI/libndi.dylib",
];

// The NDI 6/5 runtime installers set NDI_RUNTIME_DIR_V6/V5 to the folder holding this DLL.
#[cfg(windows)]
const LIBRARY_NAME: &str = "Processing.NDI.Lib.x64.dll";
#[cfg(windows)]
const INSTALL_PATHS: &[&str] = &[
    r"C:\Program Files\NDI\NDI 6 Runtime\v6\Processing.NDI.Lib.x64.dll",
    r"C:\Program Files\NDI\NDI 5 Runtime\v5\Processing.NDI.Lib.x64.dll",
];

#[cfg(not(any(target_os = "macos", windows)))]
const LIBRARY_NAME: &str = "libndi.so.6";
#[cfg(not(any(target_os = "macos", windows)))]
const INSTALL_PATHS: &[&str] = &[
    "/usr/lib/libndi.so.6",
    "/usr/local/lib/libndi.so.6",
    "/usr/lib/x86_64-linux-gnu/libndi.so.6",
    "/usr/lib/libndi.so.5",
    "/usr/local/lib/libndi.so.5",
    "/usr/lib/x86_64-linux-gnu/libndi.so.5",
];

const FOURCC_RGBA: c_int = i32::from_le_bytes(*b"RGBA");
const PROGRESSIVE: c_int = 1;
const SYNTHESIZE_TIMECODE: i64 = i64::MAX;

// NDIlib_send_create_t from Processing.NDI.Send.h.
#[repr(C)]
struct SendCreate {
    p_ndi_name: *const c_char,
    p_groups: *const c_char,
    clock_video: bool,
    clock_audio: bool,
}

// NDIlib_video_frame_v2_t from Processing.NDI.structs.h. The stride member
// occupies the int union shared with data_size_in_bytes for compressed frames.
#[repr(C)]
struct VideoFrameV2 {
    xres: c_int,
    yres: c_int,
    fourcc: c_int,
    frame_rate_n: c_int,
    frame_rate_d: c_int,
    picture_aspect_ratio: c_float,
    frame_format_type: c_int,
    timecode: i64,
    p_data: *mut u8,
    line_stride_in_bytes: c_int,
    p_metadata: *const c_char,
    timestamp: i64,
}

impl VideoFrameV2 {
    fn rgba(width: usize, height: usize, data: &[u8], fps: u32) -> Result<Self, NdiError> {
        let xres = c_int::try_from(width).ok();
        let yres = c_int::try_from(height).ok();
        let stride = width.checked_mul(4).and_then(|n| c_int::try_from(n).ok());
        let rate = c_int::try_from(fps).ok();
        let (Some(xres), Some(yres), Some(stride), Some(rate)) = (xres, yres, stride, rate) else {
            return Err(NdiError::InvalidFrame);
        };
        if width == 0
            || !width.is_multiple_of(2)
            || height == 0
            || fps == 0
            || (stride as usize).checked_mul(height) != Some(data.len())
        {
            return Err(NdiError::InvalidFrame);
        }
        Ok(Self {
            xres,
            yres,
            fourcc: FOURCC_RGBA,
            frame_rate_n: rate,
            frame_rate_d: 1,
            picture_aspect_ratio: xres as f32 / yres as f32,
            frame_format_type: PROGRESSIVE,
            timecode: SYNTHESIZE_TIMECODE,
            // The ABI uses a mutable pointer for both send and receive, but
            // synchronous sending only reads these pixels during the call.
            p_data: data.as_ptr().cast_mut(),
            line_stride_in_bytes: stride,
            p_metadata: ptr::null(),
            timestamp: 0,
        })
    }
}

type SendInstance = *mut c_void;
type Initialize = unsafe extern "C" fn() -> bool;
type Destroy = unsafe extern "C" fn();
type SendCreateFn = unsafe extern "C" fn(*const SendCreate) -> SendInstance;
type SendVideoV2 = unsafe extern "C" fn(SendInstance, *const VideoFrameV2);
type SendConnections = unsafe extern "C" fn(SendInstance, u32) -> c_int;
type SendDestroy = unsafe extern "C" fn(SendInstance);

#[derive(Clone, Debug, thiserror::Error, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum NdiError {
    #[error("NDI output is not available on this platform")]
    UnsupportedPlatform,
    #[error("Install NDI Tools to enable NDI output")]
    NotInstalled,
    #[error("Could not load the NDI runtime at {path} ({detail})")]
    RuntimeUnavailable { path: PathBuf, detail: String },
    #[error("The NDI source name contains a null character")]
    InvalidName,
    #[error("Could not create the NDI source")]
    CreateSender,
    #[error("Invalid RGBA frame size, buffer length, or frame rate")]
    InvalidFrame,
}

pub(crate) fn runtime_paths(
    v6_dir: Option<&OsStr>,
    v5_dir: Option<&OsStr>,
    exe: Option<&Path>,
) -> Vec<PathBuf> {
    let mut paths = Vec::with_capacity(6);
    for dir in [v6_dir, v5_dir]
        .into_iter()
        .flatten()
        .filter(|dir| !dir.is_empty())
    {
        paths.push(Path::new(dir).join(LIBRARY_NAME));
    }
    paths.extend(INSTALL_PATHS.iter().map(PathBuf::from));
    #[cfg(not(target_os = "macos"))]
    if let Some(dir) = exe.and_then(Path::parent) {
        // Windows/Linux packages may ship the runtime next to the executable.
        paths.push(dir.join(LIBRARY_NAME));
    }
    #[cfg(target_os = "macos")]
    if let Some(contents) = exe
        .and_then(Path::parent)
        .filter(|bin| bin.ends_with("Contents/MacOS"))
        .and_then(Path::parent)
        .filter(|contents| contents.parent().and_then(Path::extension) == Some(OsStr::new("app")))
    {
        paths.push(contents.join("Frameworks").join(LIBRARY_NAME));
        if let Some(outer) = crate::outer_app_contents(contents) {
            paths.push(outer.join("Frameworks").join(LIBRARY_NAME));
        }
    }
    paths
}

/// Owns the initialized runtime and keeps its dynamically loaded symbols valid.
pub struct NdiRuntime {
    path: PathBuf,
    destroy: Destroy,
    send_create: SendCreateFn,
    send_video: SendVideoV2,
    send_connections: SendConnections,
    send_destroy: SendDestroy,
    _library: Library,
}

impl NdiRuntime {
    pub fn load() -> Result<Self, NdiError> {
        let v6 = std::env::var_os("NDI_RUNTIME_DIR_V6");
        let v5 = std::env::var_os("NDI_RUNTIME_DIR_V5");
        let exe = std::env::current_exe().ok();
        let mut first_error = None;
        for path in runtime_paths(v6.as_deref(), v5.as_deref(), exe.as_deref()) {
            if matches!(path.try_exists(), Ok(false)) {
                continue;
            }
            match Self::load_path(&path) {
                Ok(runtime) => return Ok(runtime),
                Err(detail) => {
                    first_error.get_or_insert(NdiError::RuntimeUnavailable { path, detail });
                }
            }
        }
        Err(first_error.unwrap_or(NdiError::NotInstalled))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn load_path(path: &Path) -> Result<Self, String> {
        // SAFETY: Load the installed NDI runtime and resolve the documented C
        // exports. The Library remains alive through all use of the symbols.
        unsafe {
            let library = Library::new(path).map_err(|error| error.to_string())?;
            let initialize: Initialize = *library
                .get(b"NDIlib_initialize\0")
                .map_err(|e| e.to_string())?;
            let destroy = *library
                .get(b"NDIlib_destroy\0")
                .map_err(|e| e.to_string())?;
            let send_create = *library
                .get(b"NDIlib_send_create\0")
                .map_err(|e| e.to_string())?;
            let send_video = *library
                .get(b"NDIlib_send_send_video_v2\0")
                .map_err(|e| e.to_string())?;
            let send_connections = *library
                .get(b"NDIlib_send_get_no_connections\0")
                .map_err(|e| e.to_string())?;
            let send_destroy = *library
                .get(b"NDIlib_send_destroy\0")
                .map_err(|e| e.to_string())?;
            if !initialize() {
                return Err("NDIlib_initialize returned false".to_owned());
            }
            Ok(Self {
                path: path.to_path_buf(),
                destroy,
                send_create,
                send_video,
                send_connections,
                send_destroy,
                _library: library,
            })
        }
    }
}

impl Drop for NdiRuntime {
    fn drop(&mut self) {
        // SAFETY: This runtime was initialized successfully and every sender
        // borrows it. The library remains loaded until after this call.
        unsafe { (self.destroy)() };
    }
}

/// An NDI video source. Its caller controls frame pacing.
pub struct NdiSender<'a> {
    runtime: &'a NdiRuntime,
    instance: NonNull<c_void>,
    _name: CString,
}

impl<'a> NdiSender<'a> {
    pub fn new(runtime: &'a NdiRuntime, name: &str) -> Result<Self, NdiError> {
        let name = CString::new(name).map_err(|_| NdiError::InvalidName)?;
        let settings = SendCreate {
            p_ndi_name: name.as_ptr(),
            p_groups: ptr::null(),
            clock_video: false,
            clock_audio: false,
        };
        // SAFETY: The settings and NUL-terminated name are valid, and the
        // borrowed runtime is initialized. Keep the name alive with the source.
        let instance = unsafe { (runtime.send_create)(&settings) };
        Ok(Self {
            runtime,
            instance: NonNull::new(instance).ok_or(NdiError::CreateSender)?,
            _name: name,
        })
    }

    /// Send tightly packed straight-alpha RGBA pixels synchronously. NDI requires an even width.
    pub fn send_rgba(
        &self,
        width: usize,
        height: usize,
        data: &[u8],
        fps: u32,
    ) -> Result<(), NdiError> {
        let frame = VideoFrameV2::rgba(width, height, data, fps)?;
        // SAFETY: The sender, frame, and pixel buffer remain valid through the
        // synchronous call. The SDK finishes reading the buffer before returning.
        unsafe { (self.runtime.send_video)(self.instance.as_ptr(), &frame) };
        Ok(())
    }

    pub fn connections(&self) -> u32 {
        // SAFETY: The sender instance is live. A zero timeout never waits for a receiver.
        unsafe { (self.runtime.send_connections)(self.instance.as_ptr(), 0).max(0) as u32 }
    }
}

impl Drop for NdiSender<'_> {
    fn drop(&mut self) {
        // SAFETY: This instance was created successfully and is destroyed once,
        // before the borrowed runtime can be destroyed.
        unsafe { (self.runtime.send_destroy)(self.instance.as_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, offset_of, size_of};

    #[test]
    #[cfg(target_os = "macos")]
    fn searches_v6_then_v5_then_system_then_bundle() {
        let paths = runtime_paths(
            Some(OsStr::new("/tmp/NDI 6")),
            Some(OsStr::new("/tmp/NDI 5")),
            Some(Path::new(
                "/Applications/Canticle.app/Contents/MacOS/Canticle",
            )),
        );
        assert_eq!(
            paths,
            [
                "/tmp/NDI 6/libndi.dylib",
                "/tmp/NDI 5/libndi.dylib",
                "/usr/local/lib/libndi.dylib",
                "/Library/NDI SDK for Apple/lib/macOS/libndi.dylib",
                "/Library/Application Support/NewTek/NDI/libndi.dylib",
                "/Applications/Canticle.app/Contents/Frameworks/libndi.dylib",
            ]
            .map(PathBuf::from)
        );
        assert_eq!(
            runtime_paths(
                Some(OsStr::new("")),
                None,
                Some(Path::new("/tmp/debug/canticle"))
            ),
            INSTALL_PATHS.iter().map(PathBuf::from).collect::<Vec<_>>()
        );
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn searches_runtime_dirs_then_system_then_next_to_exe() {
        let exe = std::env::temp_dir().join("canticle").join("canticle");
        let paths = runtime_paths(Some(OsStr::new("ndi6")), None, Some(&exe));
        assert_eq!(paths.first(), Some(&Path::new("ndi6").join(LIBRARY_NAME)));
        assert_eq!(
            paths.last(),
            Some(&exe.parent().unwrap().join(LIBRARY_NAME))
        );
        assert_eq!(paths.len(), INSTALL_PATHS.len() + 2);
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn matches_ndi_sdk_struct_layouts() {
        // The header layouts on macOS arm64 and x86_64.
        assert_eq!(size_of::<SendCreate>(), 24);
        assert_eq!(align_of::<SendCreate>(), 8);
        assert_eq!(offset_of!(SendCreate, p_ndi_name), 0);
        assert_eq!(offset_of!(SendCreate, p_groups), 8);
        assert_eq!(offset_of!(SendCreate, clock_video), 16);
        assert_eq!(offset_of!(SendCreate, clock_audio), 17);

        assert_eq!(size_of::<VideoFrameV2>(), 72);
        assert_eq!(align_of::<VideoFrameV2>(), 8);
        assert_eq!(offset_of!(VideoFrameV2, xres), 0);
        assert_eq!(offset_of!(VideoFrameV2, yres), 4);
        assert_eq!(offset_of!(VideoFrameV2, fourcc), 8);
        assert_eq!(offset_of!(VideoFrameV2, frame_rate_n), 12);
        assert_eq!(offset_of!(VideoFrameV2, frame_rate_d), 16);
        assert_eq!(offset_of!(VideoFrameV2, picture_aspect_ratio), 20);
        assert_eq!(offset_of!(VideoFrameV2, frame_format_type), 24);
        assert_eq!(offset_of!(VideoFrameV2, timecode), 32);
        assert_eq!(offset_of!(VideoFrameV2, p_data), 40);
        assert_eq!(offset_of!(VideoFrameV2, line_stride_in_bytes), 48);
        assert_eq!(offset_of!(VideoFrameV2, p_metadata), 56);
        assert_eq!(offset_of!(VideoFrameV2, timestamp), 64);
    }

    #[test]
    fn describes_and_validates_rgba_frames() {
        let pixels = [10, 20, 30, 40, 50, 60, 70, 80];
        let frame = VideoFrameV2::rgba(2, 1, &pixels, 30).unwrap();
        assert_eq!(frame.p_data.cast_const(), pixels.as_ptr());
        assert_eq!(frame.fourcc.to_le_bytes(), *b"RGBA");
        assert_eq!(
            (frame.xres, frame.yres, frame.line_stride_in_bytes),
            (2, 1, 8)
        );
        assert_eq!((frame.frame_rate_n, frame.frame_rate_d), (30, 1));
        assert_eq!(frame.picture_aspect_ratio, 2.0);
        assert_eq!(frame.frame_format_type, 1);
        assert_eq!(frame.timecode, i64::MAX);
        assert!(VideoFrameV2::rgba(1, 2, &pixels, 30).is_err());
        assert!(VideoFrameV2::rgba(2, 2, &pixels, 30).is_err());
        assert!(VideoFrameV2::rgba(2, 1, &pixels, 0).is_err());
        assert!(VideoFrameV2::rgba(usize::MAX, 1, &pixels, 30).is_err());
    }

    #[test]
    #[ignore = "requires the user-installed NDI runtime"]
    fn initializes_installed_runtime() {
        let runtime = NdiRuntime::load().expect("install NDI Tools or the NDI SDK");
        assert!(runtime.path().is_file());
    }
}

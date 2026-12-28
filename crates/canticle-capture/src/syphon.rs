//! Syphon video sending on macOS, so apps on the same Mac (Resolume Arena, OBS, VDMX…)
//! can take Canticle's frames as a source with their alpha channel.
//!
//! Syphon is an open-source (BSD-2-Clause-style) framework. Canticle does not link it:
//! `cargo run -p xtask -- syphon` builds it from the pinned upstream source and `bundle`
//! places it in `Canticle.app/Contents/Frameworks`. At run time [`SyphonRuntime::load`]
//! opens it if it is there, so a build without it still runs and simply reports
//! Syphon as unavailable.
//!
//! The OpenGL server is used because Syphon's Metal server needs a precompiled
//! shader library that only a full Xcode install can build. Frames arrive as CPU
//! RGBA (one upload per slide change), so OpenGL costs nothing extra here.

use std::path::{Path, PathBuf};

/// Where the framework binary sits inside `Syphon.framework`.
const FRAMEWORK_BINARY: &str = "Syphon.framework/Versions/A/Syphon";
/// Overrides the search, e.g. for tests or a custom build.
pub const FRAMEWORK_ENV: &str = "PROWORSHIP_SYPHON_FRAMEWORK";

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SyphonError {
    #[error("Syphon output is available on macOS")]
    UnsupportedPlatform,
    #[error("Syphon framework not found (build it with `cargo run -p xtask -- syphon`)")]
    NotInstalled,
    #[error("Could not load Syphon at {path} ({detail})")]
    RuntimeUnavailable { path: PathBuf, detail: String },
    #[error("Could not create an OpenGL context for Syphon")]
    Context,
    #[error("Could not create the Syphon server")]
    CreateServer,
    #[error("Invalid RGBA frame size or buffer length")]
    InvalidFrame,
}

/// The workspace this crate was built from, where `xtask syphon` puts the framework
/// (`<root>/target/syphon`) whatever `CARGO_TARGET_DIR` says. Only searched if present.
pub fn build_workspace_root() -> Option<&'static Path> {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent()?.parent()
}

/// Candidate framework binaries, most specific first: the override, the app bundle's
/// `Contents/Frameworks`, the xtask dev build next to `target/<profile>/`, the xtask
/// build in the workspace (for a custom `CARGO_TARGET_DIR`), then the system-wide
/// install locations.
pub fn framework_paths(
    override_path: Option<&Path>,
    exe: Option<&Path>,
    workspace: Option<&Path>,
    home: Option<&Path>,
) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(path) = override_path.filter(|path| !path.as_os_str().is_empty()) {
        // Accept the .framework directory or the binary itself.
        if path.extension().is_some_and(|ext| ext == "framework") {
            paths.push(path.join("Versions/A/Syphon"));
        } else {
            paths.push(path.to_path_buf());
        }
    }
    if let Some(bin) = exe.and_then(Path::parent) {
        if bin.ends_with("Contents/MacOS") {
            if let Some(contents) = bin.parent() {
                paths.push(contents.join("Frameworks").join(FRAMEWORK_BINARY));
                if let Some(outer) = crate::outer_app_contents(contents) {
                    paths.push(outer.join("Frameworks").join(FRAMEWORK_BINARY));
                }
            }
        }
        // A dev build (target/<profile>/canticle, or a test binary deeper inside
        // target/) uses the framework `xtask syphon` built in target/syphon/.
        if let Some(target) = bin
            .ancestors()
            .find(|dir| dir.file_name().is_some_and(|name| name == "target"))
        {
            paths.push(target.join("syphon").join(FRAMEWORK_BINARY));
        }
    }
    if let Some(root) = workspace {
        let path = root.join("target").join("syphon").join(FRAMEWORK_BINARY);
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths.push(Path::new("/Library/Frameworks").join(FRAMEWORK_BINARY));
    if let Some(home) = home {
        paths.push(home.join("Library/Frameworks").join(FRAMEWORK_BINARY));
    }
    paths
}

#[cfg(target_os = "macos")]
pub use imp::{SyphonRuntime, SyphonServer};

#[cfg(not(target_os = "macos"))]
pub use stub::{SyphonRuntime, SyphonServer};

/// Undo premultiplied alpha in place (GPU blending writes premultiplied colour over a
/// transparent clear). Syphon receivers expect straight RGBA like NDI's.
pub fn unpremultiply(rgba: &mut [u8]) {
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let alpha = u32::from(pixel[3]);
        if alpha == 0 {
            pixel[..3].fill(0);
        } else if alpha < 255 {
            for channel in &mut pixel[..3] {
                *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod stub {
    use super::SyphonError;
    use std::path::Path;

    pub struct SyphonRuntime;

    impl SyphonRuntime {
        pub fn load() -> Result<&'static Self, SyphonError> {
            Err(SyphonError::UnsupportedPlatform)
        }

        pub fn path(&self) -> &Path {
            Path::new("")
        }
    }

    pub struct SyphonServer;

    impl SyphonServer {
        pub fn new(_: &SyphonRuntime, _: &str) -> Result<Self, SyphonError> {
            Err(SyphonError::UnsupportedPlatform)
        }

        pub fn publish_rgba(&mut self, _: usize, _: usize, _: &[u8]) -> Result<(), SyphonError> {
            Err(SyphonError::UnsupportedPlatform)
        }

        pub fn has_clients(&self) -> bool {
            false
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{framework_paths, SyphonError, FRAMEWORK_ENV};
    use libloading::Library;
    use objc2::encode::{Encode, Encoding, RefEncode};
    use objc2::msg_send;
    use objc2::rc::{Allocated, Retained};
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use std::ffi::{c_int, c_void, CString};
    use std::path::{Path, PathBuf};
    use std::ptr;
    use std::sync::OnceLock;

    // CGL / OpenGL, from <OpenGL/CGLTypes.h> and <OpenGL/gl.h>. Deprecated by Apple but
    // still shipped, and what Syphon's servers are built on.
    type CglPixelFormat = *mut c_void;
    type CglContext = *mut c_void;
    const KCGLPFA_ACCELERATED: c_int = 73;
    const KCGLPFA_ALLOW_OFFLINE_RENDERERS: c_int = 96;
    const KCGLPFA_RENDERER_ID: c_int = 70;
    /// Apple's software renderer (`kCGLRendererGenericFloatID`).
    const KCGL_RENDERER_GENERIC_FLOAT_ID: c_int = 0x0002_0400;
    const GL_TEXTURE_RECTANGLE: u32 = 0x84F5;
    const GL_RGBA8: c_int = 0x8058;
    const GL_RGBA: u32 = 0x1908;
    const GL_UNSIGNED_BYTE: u32 = 0x1401;
    const GL_UNPACK_ALIGNMENT: u32 = 0x0CF5;
    const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
    const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
    const GL_LINEAR: c_int = 0x2601;

    #[link(name = "OpenGL", kind = "framework")]
    extern "C" {
        fn CGLChoosePixelFormat(
            attribs: *const c_int,
            pix: *mut CglPixelFormat,
            npix: *mut c_int,
        ) -> c_int;
        fn CGLDestroyPixelFormat(pix: CglPixelFormat) -> c_int;
        fn CGLCreateContext(pix: CglPixelFormat, share: CglContext, ctx: *mut CglContext) -> c_int;
        fn CGLDestroyContext(ctx: CglContext) -> c_int;
        fn CGLGetCurrentContext() -> CglContext;
        fn CGLSetCurrentContext(ctx: CglContext) -> c_int;
        fn glGenTextures(n: c_int, textures: *mut u32);
        fn glDeleteTextures(n: c_int, textures: *const u32);
        fn glBindTexture(target: u32, texture: u32);
        fn glTexParameteri(target: u32, name: u32, param: c_int);
        fn glPixelStorei(name: u32, param: c_int);
        fn glTexImage2D(
            target: u32,
            level: c_int,
            internal: c_int,
            width: c_int,
            height: c_int,
            border: c_int,
            format: u32,
            kind: u32,
            pixels: *const c_void,
        );
        fn glFinish();
    }

    /// `CGLContextObj` with the Objective-C type encoding Syphon declares, so objc2's
    /// debug-build message verification accepts it.
    #[repr(transparent)]
    #[derive(Clone, Copy)]
    struct CglContextArg(CglContext);

    struct CglContextObject;
    // SAFETY: Only used behind a pointer, matching `struct _CGLContextObject *`.
    unsafe impl RefEncode for CglContextObject {
        const ENCODING_REF: Encoding =
            Encoding::Pointer(&Encoding::Struct("_CGLContextObject", &[]));
    }
    // SAFETY: A transparent wrapper over the context pointer.
    unsafe impl Encode for CglContextArg {
        const ENCODING: Encoding = CglContextObject::ENCODING_REF;
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CgPoint {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CgSize {
        width: f64,
        height: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CgRect {
        origin: CgPoint,
        size: CgSize,
    }
    // SAFETY: Same layout and field encodings as CoreGraphics' structs (64-bit CGFloat).
    unsafe impl Encode for CgPoint {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }
    unsafe impl Encode for CgSize {
        const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
    }
    unsafe impl Encode for CgRect {
        const ENCODING: Encoding =
            Encoding::Struct("CGRect", &[CgPoint::ENCODING, CgSize::ENCODING]);
    }

    /// The loaded framework. Objective-C images can't be unloaded safely, so it stays
    /// loaded for the life of the process once found.
    pub struct SyphonRuntime {
        path: PathBuf,
    }

    static RUNTIME: OnceLock<Result<SyphonRuntime, SyphonError>> = OnceLock::new();

    impl SyphonRuntime {
        pub fn load() -> Result<&'static Self, SyphonError> {
            RUNTIME
                .get_or_init(|| {
                    let override_path = std::env::var_os(FRAMEWORK_ENV).map(PathBuf::from);
                    let exe = std::env::current_exe().ok();
                    let home = std::env::var_os("HOME").map(PathBuf::from);
                    let mut first_error = None;
                    let paths = framework_paths(
                        override_path.as_deref(),
                        exe.as_deref(),
                        super::build_workspace_root(),
                        home.as_deref(),
                    );
                    for path in paths {
                        if matches!(path.try_exists(), Ok(false)) {
                            continue;
                        }
                        match Self::load_path(&path) {
                            Ok(runtime) => return Ok(runtime),
                            Err(detail) => {
                                first_error.get_or_insert(SyphonError::RuntimeUnavailable {
                                    path,
                                    detail,
                                });
                            }
                        }
                    }
                    Err(first_error.unwrap_or(SyphonError::NotInstalled))
                })
                .as_ref()
                .map_err(Clone::clone)
        }

        fn load_path(path: &Path) -> Result<Self, String> {
            // SAFETY: Loading the framework runs its Objective-C class registration only.
            let library = unsafe { Library::new(path) }.map_err(|error| error.to_string())?;
            if AnyClass::get(c"SyphonOpenGLServer").is_none() {
                return Err("SyphonOpenGLServer class is missing".to_owned());
            }
            std::mem::forget(library);
            Ok(Self {
                path: path.to_path_buf(),
            })
        }

        pub fn path(&self) -> &Path {
            &self.path
        }
    }

    fn ns_string(text: &str) -> Option<Retained<AnyObject>> {
        let text = CString::new(text.replace('\0', "")).ok()?;
        let class = AnyClass::get(c"NSString")?;
        // SAFETY: +stringWithUTF8String: copies the NUL-terminated UTF-8 buffer.
        unsafe { msg_send![class, stringWithUTF8String: text.as_ptr()] }
    }

    /// Restores whatever OpenGL context was current, so publishing never disturbs
    /// another user of OpenGL on this thread.
    struct CurrentContext(CglContext);

    impl CurrentContext {
        fn enter(context: CglContext) -> Self {
            // SAFETY: Plain CGL calls on a context this process owns.
            unsafe {
                let previous = CGLGetCurrentContext();
                CGLSetCurrentContext(context);
                Self(previous)
            }
        }
    }

    impl Drop for CurrentContext {
        fn drop(&mut self) {
            // SAFETY: Restores the context that was current before `enter`.
            unsafe { CGLSetCurrentContext(self.0) };
        }
    }

    /// One named Syphon source. Create, publish and drop it on one thread (the UI
    /// thread: Syphon answers discovery requests from that thread's run loop).
    pub struct SyphonServer {
        server: Retained<AnyObject>,
        context: CglContext,
        texture: u32,
    }

    impl SyphonServer {
        pub fn new(_runtime: &SyphonRuntime, name: &str) -> Result<Self, SyphonError> {
            let class = AnyClass::get(c"SyphonOpenGLServer").ok_or(SyphonError::CreateServer)?;
            let context = create_context()?;
            let name = ns_string(name).ok_or(SyphonError::CreateServer)?;
            // SAFETY: -initWithName:context:options: per SyphonOpenGLServer.h; nil options.
            let server: Option<Retained<AnyObject>> = unsafe {
                let allocated: Allocated<AnyObject> = msg_send![class, alloc];
                msg_send![
                    allocated,
                    initWithName: &*name,
                    context: CglContextArg(context),
                    options: ptr::null_mut::<AnyObject>()
                ]
            };
            let Some(server) = server else {
                // SAFETY: Created above and not shared.
                unsafe { CGLDestroyContext(context) };
                return Err(SyphonError::CreateServer);
            };
            let mut texture = 0;
            {
                let _current = CurrentContext::enter(context);
                // SAFETY: A texture name on the server's own context.
                unsafe { glGenTextures(1, &mut texture) };
            }
            Ok(Self {
                server,
                context,
                texture,
            })
        }

        /// Publish one straight-alpha RGBA frame, top row first.
        pub fn publish_rgba(
            &mut self,
            width: usize,
            height: usize,
            rgba: &[u8],
        ) -> Result<(), SyphonError> {
            let (Ok(w), Ok(h)) = (c_int::try_from(width), c_int::try_from(height)) else {
                return Err(SyphonError::InvalidFrame);
            };
            if width == 0
                || height == 0
                || width.checked_mul(height).and_then(|n| n.checked_mul(4)) != Some(rgba.len())
            {
                return Err(SyphonError::InvalidFrame);
            }
            let _current = CurrentContext::enter(self.context);
            // SAFETY: Uploads `rgba` (validated length) into this server's texture on its
            // context, then hands Syphon the texture name per SyphonOpenGLServer.h.
            unsafe {
                glBindTexture(GL_TEXTURE_RECTANGLE, self.texture);
                glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
                glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
                glPixelStorei(GL_UNPACK_ALIGNMENT, 4);
                glTexImage2D(
                    GL_TEXTURE_RECTANGLE,
                    0,
                    GL_RGBA8,
                    w,
                    h,
                    0,
                    GL_RGBA,
                    GL_UNSIGNED_BYTE,
                    rgba.as_ptr().cast(),
                );
                glBindTexture(GL_TEXTURE_RECTANGLE, 0);
                let size = CgSize {
                    width: width as f64,
                    height: height as f64,
                };
                let region = CgRect {
                    origin: CgPoint { x: 0.0, y: 0.0 },
                    size,
                };
                // Row 0 of the upload is the image's top; OpenGL's origin is the bottom.
                let _: () = msg_send![
                    &*self.server,
                    publishFrameTexture: self.texture,
                    textureTarget: GL_TEXTURE_RECTANGLE,
                    imageRegion: region,
                    textureDimensions: size,
                    flipped: Bool::YES
                ];
                glFinish();
            }
            Ok(())
        }

        /// True while at least one receiver (e.g. Arena) is connected.
        pub fn has_clients(&self) -> bool {
            // SAFETY: `hasClients` is a readonly BOOL property.
            let clients: Bool = unsafe { msg_send![&*self.server, hasClients] };
            clients.as_bool()
        }
    }

    impl Drop for SyphonServer {
        fn drop(&mut self) {
            // SAFETY: Stop announces the source's retirement; the texture and context
            // belong to this server alone and are released after it stops using them.
            unsafe {
                let _: () = msg_send![&*self.server, stop];
                let _current = CurrentContext::enter(self.context);
                glDeleteTextures(1, &self.texture);
            }
            // SAFETY: No longer current (restored above) and no longer used by Syphon.
            unsafe { CGLDestroyContext(self.context) };
        }
    }

    /// An OpenGL context for Syphon. Real Macs get the hardware renderer; machines
    /// without hardware OpenGL (such as virtualised CI runners) fall back to whatever
    /// renderer CGL offers, and finally to Apple's software renderer.
    fn create_context() -> Result<CglContext, SyphonError> {
        const ATTEMPTS: [&[c_int]; 3] = [
            &[KCGLPFA_ACCELERATED, KCGLPFA_ALLOW_OFFLINE_RENDERERS, 0],
            &[KCGLPFA_ALLOW_OFFLINE_RENDERERS, 0],
            &[KCGLPFA_RENDERER_ID, KCGL_RENDERER_GENERIC_FLOAT_ID, 0],
        ];
        ATTEMPTS
            .iter()
            .find_map(|attributes| context_with(attributes))
            .ok_or(SyphonError::Context)
    }

    fn context_with(attributes: &[c_int]) -> Option<CglContext> {
        let mut format: CglPixelFormat = ptr::null_mut();
        let mut count = 0;
        let mut context: CglContext = ptr::null_mut();
        // SAFETY: Zero-terminated attribute list; out-pointers are valid locals.
        unsafe {
            if CGLChoosePixelFormat(attributes.as_ptr(), &mut format, &mut count) != 0
                || format.is_null()
            {
                return None;
            }
            let error = CGLCreateContext(format, ptr::null_mut(), &mut context);
            CGLDestroyPixelFormat(format);
            if error != 0 || context.is_null() {
                return None;
            }
        }
        Some(context)
    }

    #[cfg(test)]
    pub(super) mod probe {
        //! Test-only Syphon client: find a server through the directory and read back
        //! its current frame with OpenGL.
        use super::*;

        #[link(name = "CoreFoundation", kind = "framework")]
        extern "C" {
            static kCFRunLoopDefaultMode: *const c_void;
            fn CFRunLoopRunInMode(
                mode: *const c_void,
                seconds: f64,
                return_after_source: u8,
            ) -> i32;
        }

        #[link(name = "OpenGL", kind = "framework")]
        extern "C" {
            fn glGenFramebuffers(n: c_int, ids: *mut u32);
            fn glDeleteFramebuffers(n: c_int, ids: *const u32);
            fn glBindFramebuffer(target: u32, id: u32);
            fn glFramebufferTexture2D(
                target: u32,
                attachment: u32,
                textarget: u32,
                texture: u32,
                level: c_int,
            );
            fn glReadPixels(
                x: c_int,
                y: c_int,
                w: c_int,
                h: c_int,
                format: u32,
                kind: u32,
                pixels: *mut c_void,
            );
        }

        pub fn pump(seconds: f64) {
            // SAFETY: Runs this thread's run loop so distributed notifications arrive.
            unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, seconds, 0) };
        }

        /// The description a client connects with (what the Syphon directory would list).
        pub fn description(server: &SyphonServer) -> Retained<AnyObject> {
            // SAFETY: `serverDescription` is a readonly NSDictionary property.
            unsafe { msg_send![&*server.server, serverDescription] }
        }

        /// The server's current frame as RGBA rows, bottom row first (OpenGL order).
        pub fn read_frame(description: &AnyObject, width: usize, height: usize) -> Option<Vec<u8>> {
            let class = AnyClass::get(c"SyphonOpenGLClient")?;
            let context = create_context().ok()?;
            let _current = CurrentContext::enter(context);
            let mut pixels = vec![0u8; width * height * 4];
            // SAFETY: Documented SyphonOpenGLClient / SyphonOpenGLImage API on our own context.
            unsafe {
                let allocated: Allocated<AnyObject> = msg_send![class, alloc];
                let client: Option<Retained<AnyObject>> = msg_send![
                    allocated,
                    initWithServerDescription: description,
                    context: CglContextArg(context),
                    options: ptr::null_mut::<AnyObject>(),
                    newFrameHandler: ptr::null_mut::<AnyObject>()
                ];
                let client = client?;
                let mut image: Option<Retained<AnyObject>> = None;
                for _ in 0..60 {
                    image = msg_send![&*client, newFrameImage];
                    if image.is_some() {
                        break;
                    }
                    pump(0.05);
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                let image = image?;
                let texture: u32 = msg_send![&*image, textureName];
                let mut framebuffer = 0;
                glGenFramebuffers(1, &mut framebuffer);
                glBindFramebuffer(0x8D40, framebuffer);
                glFramebufferTexture2D(0x8D40, 0x8CE0, GL_TEXTURE_RECTANGLE, texture, 0);
                glReadPixels(
                    0,
                    0,
                    width as c_int,
                    height as c_int,
                    GL_RGBA,
                    GL_UNSIGNED_BYTE,
                    pixels.as_mut_ptr().cast(),
                );
                glBindFramebuffer(0x8D40, 0);
                glDeleteFramebuffers(1, &framebuffer);
                drop(image);
                let _: () = msg_send![&*client, stop];
            }
            drop(_current);
            // SAFETY: Our context, no longer current.
            unsafe { CGLDestroyContext(context) };
            Some(pixels)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_prefers_override_then_bundle_then_dev_build_then_system() {
        let paths = framework_paths(
            Some(Path::new("/opt/Syphon.framework")),
            Some(Path::new(
                "/Applications/Canticle.app/Contents/MacOS/canticle",
            )),
            None,
            Some(Path::new("/Users/me")),
        );
        assert_eq!(
            paths[0],
            Path::new("/opt/Syphon.framework/Versions/A/Syphon")
        );
        assert_eq!(
            paths[1],
            Path::new(
                "/Applications/Canticle.app/Contents/Frameworks/Syphon.framework/Versions/A/Syphon"
            )
        );
        assert_eq!(
            paths.last().unwrap(),
            Path::new("/Users/me/Library/Frameworks/Syphon.framework/Versions/A/Syphon")
        );

        let dev = framework_paths(
            None,
            Some(Path::new("/src/target/debug/canticle")),
            Some(Path::new("/src")),
            None,
        );
        assert_eq!(
            dev[0],
            Path::new("/src/target/syphon/Syphon.framework/Versions/A/Syphon")
        );
        assert_eq!(
            dev[1],
            Path::new("/Library/Frameworks/Syphon.framework/Versions/A/Syphon"),
            "no duplicate"
        );
        let test = framework_paths(
            None,
            Some(Path::new("/src/target/debug/deps/capture-1234")),
            None,
            None,
        );
        assert_eq!(
            test[0],
            Path::new("/src/target/syphon/Syphon.framework/Versions/A/Syphon")
        );
    }

    #[test]
    fn custom_target_dir_still_finds_the_workspace_build() {
        // CARGO_TARGET_DIR=/build/out: no ancestor is called `target`.
        let paths = framework_paths(
            None,
            Some(Path::new("/build/out/debug/deps/capture-1234")),
            Some(Path::new("/src")),
            None,
        );
        assert_eq!(
            paths[0],
            Path::new("/src/target/syphon/Syphon.framework/Versions/A/Syphon")
        );
        let root = build_workspace_root().unwrap();
        assert!(
            root.join("Cargo.toml").is_file() && root.join("xtask").is_dir(),
            "{}",
            root.display()
        );
    }

    #[test]
    fn unpremultiply_restores_straight_colour() {
        let mut pixels = [128, 64, 0, 128, 10, 20, 30, 0, 1, 2, 3, 255];
        unpremultiply(&mut pixels);
        assert_eq!(pixels, [255, 128, 0, 128, 0, 0, 0, 0, 1, 2, 3, 255]);
    }

    /// Round trip through a real Syphon server and client in this process. Runs when the
    /// framework is available (after `cargo run -p xtask -- syphon`, or via
    /// `PROWORSHIP_SYPHON_FRAMEWORK`); otherwise reports the skip and passes locally.
    /// On CI (`CI` set), where the workflow builds the framework first, a missing
    /// framework fails the test instead of skipping it. A machine with no OpenGL renderer
    /// at all (not even Apple's software one) skips it, CI included.
    #[cfg(target_os = "macos")]
    #[test]
    fn publishes_a_transparent_frame_a_client_can_read() {
        let runtime = match SyphonRuntime::load() {
            Ok(runtime) => runtime,
            Err(error) if std::env::var_os("CI").is_some() => {
                panic!("Syphon framework is required on CI (run `cargo run -p xtask -- syphon` first): {error}");
            }
            Err(error) => {
                eprintln!("skipping Syphon round trip: {error}");
                return;
            }
        };
        let name = format!("Canticle test {}", std::process::id());
        let mut server = match SyphonServer::new(runtime, &name) {
            Ok(server) => server,
            // No usable OpenGL renderer at all (not even software): nothing to test here,
            // even on CI. A missing framework still fails above.
            Err(SyphonError::Context) => {
                eprintln!(
                    "skipping Syphon round trip: no OpenGL context available on this machine"
                );
                return;
            }
            Err(error) => panic!("Syphon server: {error:?}"),
        };
        // 16×8: an opaque white top half with one half-transparent red pixel, and a
        // fully transparent bottom half.
        let (width, height) = (16, 8);
        let mut frame = vec![0u8; width * height * 4];
        for pixel in frame[..width * height * 2].as_chunks_mut::<4>().0 {
            pixel.copy_from_slice(&[255, 255, 255, 255]);
        }
        frame[(width + 8) * 4..(width + 9) * 4].copy_from_slice(&[255, 0, 0, 128]);
        server.publish_rgba(width, height, &frame).unwrap();
        let description = imp::probe::description(&server);
        let pixels = imp::probe::read_frame(&description, width, height).expect("client frame");
        let at = |x: usize, row_from_top: usize| {
            // OpenGL rows come bottom first.
            let row = height - 1 - row_from_top;
            &pixels[(row * width + x) * 4..(row * width + x) * 4 + 4]
        };
        assert_eq!(
            at(2, 0),
            [255, 255, 255, 255],
            "top stays opaque white and upright"
        );
        assert_eq!(at(8, 1), [255, 0, 0, 128], "straight alpha survives");
        assert_eq!(at(2, 6), [0, 0, 0, 0], "bottom stays transparent");
        drop(server);
    }
}

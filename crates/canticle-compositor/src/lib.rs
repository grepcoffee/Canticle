//! wgpu renderer for slides and outputs: background, slide, overlay and effects layers,
//! transitions and easing curves. Each `*_paint` module is drawn through an
//! `egui_wgpu` paint callback, so the same code renders the operator preview and the
//! output windows. `easing` is pure math, unit-testable without a GPU.

pub mod background_paint;
pub mod easing;
pub mod effects_paint;
pub mod layer_capture;
pub mod lyric_fonts;
pub mod output_paint;
pub mod overlay_paint;
pub mod scene_paint;
pub mod transition_geometry;
pub mod transition_paint;
pub mod video_health;
pub mod visuals_paint;

/// Drop a surface's resources, including both offscreen transition snapshots.
/// Dropping background resources terminates their video decoder and reader thread.
pub fn release_surface_resources(resources: &mut egui_wgpu::CallbackResources, key: u64) {
    for key in [key, key ^ 0xA17C_0001, key ^ 0xA17C_0002] {
        background_paint::release(resources, key);
        effects_paint::release(resources, key);
        output_paint::release(resources, key);
        scene_paint::release(resources, key);
        overlay_paint::release(resources, key);
        transition_paint::release(resources, key);
        visuals_paint::release(resources, key);
    }
}

/// Retire active media from completed/cancelled transition snapshots. Keep the
/// bounded GPU text/composite caches until the surface closes, avoiding font scans
/// and pipeline creation on every new transition.
pub fn release_transition_resources(resources: &mut egui_wgpu::CallbackResources, key: u64) {
    for child_key in [key ^ 0xA17C_0001, key ^ 0xA17C_0002] {
        background_paint::release(resources, child_key);
        effects_paint::release(resources, child_key);
    }
}

/// How glyphon should treat item colours. Style colours are sRGB hex values. On an sRGB
/// target the GPU encodes linear output, so glyphon must linearize first (Accurate). On
/// egui's usual non-sRGB target that would darken every colour (#E4D6BA drew as #C6AB7D),
/// so pass the sRGB values straight through (Web).
pub(crate) fn glyph_color_mode(format: wgpu::TextureFormat) -> glyphon::ColorMode {
    if format.is_srgb() {
        glyphon::ColorMode::Accurate
    } else {
        glyphon::ColorMode::Web
    }
}

/// Log a recoverable rendering problem once per process per `key`, instead of crashing
/// mid-service (a panic in a paint callback takes the whole app down) or flooding the
/// log every frame.
pub(crate) fn log_once(key: &'static str, message: impl FnOnce() -> String) {
    use std::sync::{Mutex, OnceLock};
    static SEEN: OnceLock<Mutex<std::collections::HashSet<&'static str>>> = OnceLock::new();
    let mut seen = SEEN
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if seen.insert(key) {
        eprintln!("Canticle: {}", message());
    }
}

/// Prepare a frame's text without ever leaving glyphon half-prepared. A failed prepare
/// (usually a full glyph atlas after a long service) leaves glyphon holding part of the new
/// frame's glyphs against the old vertex buffer, which draws garbled text or trips a wgpu
/// validation panic. So: drop unused glyphs and try once more; if that fails too, prepare
/// an empty frame so nothing is drawn rather than something wrong. Unused glyphs are
/// dropped after every frame as well, so the atlas does not fill up in the first place.
pub(crate) fn prepare_text_safely<E: std::fmt::Display>(
    what: &'static str,
    atlas: &mut glyphon::TextAtlas,
    mut prepare: impl FnMut(&mut glyphon::TextAtlas, bool) -> Result<(), E>,
) {
    let result = prepare(atlas, true).or_else(|_| {
        atlas.trim();
        prepare(atlas, true)
    });
    if let Err(e) = result {
        log_once(what, || {
            format!("could not lay out {what}, so it is hidden for now: {e}")
        });
        let _ = prepare(atlas, false);
    }
    atlas.trim();
}

/// The wgpu instance every GPU test renders through.
///
/// Only the primary native backend (Metal, Vulkan or DX12), the one the app renders with,
/// never the OpenGL fallback that `Backends::all()` adds. `WGPU_BACKEND` still overrides it.
#[cfg(test)]
pub(crate) fn test_instance() -> wgpu::Instance {
    #[allow(unused_mut)]
    let mut desc = wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY.with_env(),
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    };
    // Debug builds turn on VK_EXT_debug_utils object labels. The Linux Vulkan loader's
    // vkSetDebugUtilsObjectNameEXT is not safe while other threads create devices on other
    // instances, and crashed the tests (seen with Mesa lavapipe on CI). Tests need no labels.
    #[cfg(target_os = "linux")]
    desc.flags.remove(wgpu::InstanceFlags::DEBUG);
    wgpu::Instance::new(desc)
}

#[cfg(test)]
mod golden_tests;

#[cfg(test)]
mod color_mode_tests {
    #[test]
    fn only_srgb_targets_linearize_glyph_colours() {
        use wgpu::TextureFormat;
        assert_eq!(
            super::glyph_color_mode(TextureFormat::Bgra8Unorm),
            glyphon::ColorMode::Web
        );
        assert_eq!(
            super::glyph_color_mode(TextureFormat::Bgra8UnormSrgb),
            glyphon::ColorMode::Accurate
        );
    }
}

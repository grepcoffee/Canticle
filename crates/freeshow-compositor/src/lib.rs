//! wgpu scene-graph/layer renderer: background/slide/overlay/effects layers, transition shaders, easing curves
//!
//! Scaffolded in Phase 0 - see the original rewrite plan for
//! this crate's role in the overall rewrite plan. Task #13 fills in the first real piece:
//! easing curves + the fade/crossfade composite shader (see `examples/transition_demo.rs`
//! for the actual wgpu rendering; this lib only holds the pure, GPU-independent easing
//! math so it's unit-testable without a GPU context).

pub mod background_paint;
pub mod easing;
pub mod effects_paint;
pub mod lyric_fonts;
pub mod output_paint;
pub mod overlay_paint;
pub mod scene_paint;
pub mod transition_geometry;
pub mod transition_paint;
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

#[cfg(test)]
mod color_mode_tests {
    #[test]
    fn only_srgb_targets_linearize_glyph_colours() {
        use wgpu::TextureFormat;
        assert_eq!(super::glyph_color_mode(TextureFormat::Bgra8Unorm), glyphon::ColorMode::Web);
        assert_eq!(super::glyph_color_mode(TextureFormat::Bgra8UnormSrgb), glyphon::ColorMode::Accurate);
    }
}

/// Log a recoverable rendering problem once per process per `key`, instead of crashing
/// mid-service (a panic in a paint callback takes the whole app down) or flooding the
/// log every frame.
pub(crate) fn log_once(key: &'static str, message: impl FnOnce() -> String) {
    use std::sync::{Mutex, OnceLock};
    static SEEN: OnceLock<Mutex<std::collections::HashSet<&'static str>>> = OnceLock::new();
    let mut seen = SEEN.get_or_init(Default::default).lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if seen.insert(key) {
        eprintln!("ProWorship: {}", message());
    }
}

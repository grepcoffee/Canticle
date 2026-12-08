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

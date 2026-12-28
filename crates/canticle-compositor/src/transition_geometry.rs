//! Task #19: per-type transform parameters for every `canticle_model::TransitionType`,
//! kept as pure (GPU-independent) math so it's unit-testable, then mirrored exactly by
//! the WGSL in `examples/transition_vocabulary_demo.rs`'s composite shader. Each named
//! transition is realized as a per-layer UV transform (offset/scale/rotation) plus a
//! blur amount, sampled for both the outgoing and incoming layer and blended by the
//! eased progress - one unified compositing model covering all 8 types rather than 8
//! independent shaders, since every real transition here *is* fundamentally "where do
//! the two layers sample from, and how much do they blend" once you don't need
//! DOM-exact hard-edge compositing (see task #13's note on why `fade`/`crossfade` don't
//! need separate algorithms either).

use crate::easing::ease;

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionKind {
    None,
    Fade,
    Crossfade,
    Blur,
    Fly,
    Scale,
    Slide,
    Spin,
}

impl TransitionKind {
    pub fn from_model(t: canticle_model::TransitionType) -> Self {
        use canticle_model::TransitionType as T;
        match t {
            T::None => Self::None,
            T::Fade => Self::Fade,
            T::Crossfade => Self::Crossfade,
            T::Blur => Self::Blur,
            T::Fly => Self::Fly,
            T::Scale => Self::Scale,
            T::Slide => Self::Slide,
            T::Spin => Self::Spin,
            // A transition from a newer version: a plain fade is the safe stand-in.
            T::Other(_) => Self::Fade,
        }
    }

    pub fn all() -> [Self; 8] {
        [
            Self::None,
            Self::Fade,
            Self::Crossfade,
            Self::Blur,
            Self::Fly,
            Self::Scale,
            Self::Slide,
            Self::Spin,
        ]
    }
}

/// The per-layer transform to apply before sampling that layer's texture, plus how much
/// weight it contributes to the final blend.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerTransform {
    pub uv_offset: (f32, f32),
    pub uv_scale: f32,
    pub uv_rotation: f32,
    pub blur_amount: f32,
    pub blend_weight: f32,
}

impl Default for LayerTransform {
    fn default() -> Self {
        Self {
            uv_offset: (0.0, 0.0),
            uv_scale: 1.0,
            uv_rotation: 0.0,
            blur_amount: 0.0,
            blend_weight: 1.0,
        }
    }
}

/// Computes layer A (outgoing) and layer B (incoming)'s transforms for `kind` at eased
/// progress `t` (`t=0`: fully A, `t=1`: fully B). `raw_t` (pre-easing) is used only where
/// a mode needs a non-blend signal (e.g. `None`'s hard cut, which an eased curve would
/// otherwise visibly round off).
pub fn layer_transforms(
    kind: TransitionKind,
    t: f32,
    raw_t: f32,
) -> (LayerTransform, LayerTransform) {
    match kind {
        TransitionKind::None => {
            let a_weight = if raw_t < 0.5 { 1.0 } else { 0.0 };
            (
                LayerTransform {
                    blend_weight: a_weight,
                    ..Default::default()
                },
                LayerTransform {
                    blend_weight: 1.0 - a_weight,
                    ..Default::default()
                },
            )
        }
        TransitionKind::Fade | TransitionKind::Crossfade => (
            LayerTransform {
                blend_weight: 1.0 - t,
                ..Default::default()
            },
            LayerTransform {
                blend_weight: t,
                ..Default::default()
            },
        ),
        TransitionKind::Blur => {
            // blurs in at the start of the transition and out by the end, peaking at the midpoint
            let blur = (std::f32::consts::PI * t).sin();
            (
                LayerTransform {
                    blur_amount: blur,
                    blend_weight: 1.0 - t,
                    ..Default::default()
                },
                LayerTransform {
                    blur_amount: blur,
                    blend_weight: t,
                    ..Default::default()
                },
            )
        }
        TransitionKind::Fly => (
            LayerTransform {
                uv_offset: (t * 0.3, 0.0),
                blend_weight: 1.0 - t,
                ..Default::default()
            },
            LayerTransform {
                uv_offset: (-(1.0 - t) * 0.3, 0.0),
                blend_weight: t,
                ..Default::default()
            },
        ),
        TransitionKind::Scale => (
            LayerTransform {
                uv_scale: 1.0 + t * 0.4,
                blend_weight: 1.0 - t,
                ..Default::default()
            },
            LayerTransform {
                uv_scale: 0.6 + t * 0.4,
                blend_weight: t,
                ..Default::default()
            },
        ),
        TransitionKind::Slide => (
            LayerTransform {
                uv_offset: (-t, 0.0),
                blend_weight: 1.0 - t,
                ..Default::default()
            },
            LayerTransform {
                uv_offset: (1.0 - t, 0.0),
                blend_weight: t,
                ..Default::default()
            },
        ),
        TransitionKind::Spin => (
            LayerTransform {
                uv_rotation: t * std::f32::consts::PI * 0.5,
                blend_weight: 1.0 - t,
                ..Default::default()
            },
            LayerTransform {
                uv_rotation: -(1.0 - t) * std::f32::consts::PI * 0.5,
                blend_weight: t,
                ..Default::default()
            },
        ),
    }
}

/// Convenience: resolves `canticle_model::Transition.easing` + eased progress for a kind
/// in one call, mirroring the demo's per-frame update.
pub fn eased_progress(easing_name: &str, raw_t: f32) -> f32 {
    ease(easing_name, raw_t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_transition_type_in_the_model_maps_to_a_kind() {
        for t in [
            canticle_model::TransitionType::None,
            canticle_model::TransitionType::Fade,
            canticle_model::TransitionType::Crossfade,
            canticle_model::TransitionType::Blur,
            canticle_model::TransitionType::Fly,
            canticle_model::TransitionType::Scale,
            canticle_model::TransitionType::Slide,
            canticle_model::TransitionType::Spin,
        ] {
            let _ = TransitionKind::from_model(t);
        }
        assert_eq!(TransitionKind::all().len(), 8);
    }

    #[test]
    fn blend_weights_always_sum_to_one_for_every_kind() {
        for kind in TransitionKind::all() {
            for i in 0..=10 {
                let t = i as f32 / 10.0;
                let (a, b) = layer_transforms(kind, t, t);
                assert!(
                    (a.blend_weight + b.blend_weight - 1.0).abs() < 0.0001,
                    "{kind:?} at t={t}: weights {} + {} != 1",
                    a.blend_weight,
                    b.blend_weight
                );
            }
        }
    }

    #[test]
    fn none_is_a_hard_cut_not_a_blend() {
        let (a, b) = layer_transforms(TransitionKind::None, 0.4, 0.4);
        assert_eq!(a.blend_weight, 1.0);
        assert_eq!(b.blend_weight, 0.0);
        let (a, b) = layer_transforms(TransitionKind::None, 0.6, 0.6);
        assert_eq!(a.blend_weight, 0.0);
        assert_eq!(b.blend_weight, 1.0);
    }

    #[test]
    fn fade_and_crossfade_are_identical_linear_blends() {
        let fade = layer_transforms(TransitionKind::Fade, 0.3, 0.3);
        let crossfade = layer_transforms(TransitionKind::Crossfade, 0.3, 0.3);
        assert_eq!(fade, crossfade);
    }

    #[test]
    fn blur_peaks_at_the_midpoint_and_is_zero_at_both_ends() {
        let (start, _) = layer_transforms(TransitionKind::Blur, 0.0, 0.0);
        let (mid, _) = layer_transforms(TransitionKind::Blur, 0.5, 0.5);
        let (end, _) = layer_transforms(TransitionKind::Blur, 1.0, 1.0);
        assert!((start.blur_amount - 0.0).abs() < 0.001);
        assert!((end.blur_amount - 0.0).abs() < 0.001);
        assert!(
            mid.blur_amount > 0.9,
            "blur should peak near the midpoint, got {}",
            mid.blur_amount
        );
    }

    #[test]
    fn slide_offsets_move_in_opposite_directions_and_reach_zero_at_their_own_end() {
        let (a_start, b_start) = layer_transforms(TransitionKind::Slide, 0.0, 0.0);
        assert_eq!(a_start.uv_offset, (0.0, 0.0), "outgoing starts in place");
        assert_eq!(b_start.uv_offset.0, 1.0, "incoming starts fully offset");

        let (a_end, b_end) = layer_transforms(TransitionKind::Slide, 1.0, 1.0);
        assert_eq!(
            a_end.uv_offset.0, -1.0,
            "outgoing ends fully offset the other way"
        );
        assert_eq!(b_end.uv_offset, (0.0, 0.0), "incoming ends in place");
    }

    #[test]
    fn scale_incoming_grows_from_smaller_to_full_size() {
        let (_, b_start) = layer_transforms(TransitionKind::Scale, 0.0, 0.0);
        let (_, b_end) = layer_transforms(TransitionKind::Scale, 1.0, 1.0);
        assert!(
            b_start.uv_scale < b_end.uv_scale,
            "incoming layer should grow over the transition"
        );
        assert_eq!(
            b_end.uv_scale, 1.0,
            "incoming must land at exactly full scale"
        );
    }

    #[test]
    fn spin_rotation_reaches_zero_at_each_layers_own_endpoint() {
        let (a_start, _) = layer_transforms(TransitionKind::Spin, 0.0, 0.0);
        let (_, b_end) = layer_transforms(TransitionKind::Spin, 1.0, 1.0);
        assert_eq!(a_start.uv_rotation, 0.0, "outgoing starts unrotated");
        assert_eq!(b_end.uv_rotation, 0.0, "incoming ends unrotated");
    }
}

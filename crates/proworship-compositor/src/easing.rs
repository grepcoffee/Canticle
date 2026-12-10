//! Task #13/#19: easing curves, ported exactly from the real app's own dependency -
//! `svelte/easing`'s `*InOut` functions (`node_modules/svelte/easing/index.js` in the
//! FreeShow repo) - since `src/frontend/utils/transitions.ts`'s `easings` array uses
//! these directly, byte-for-byte matching formulas, not just "an in-out curve with the
//! same name." Only the seven named in that `easings` array are ported (`linear` plus six
//! `*InOut` curves); the real file also exports `*In`/`*Out` one-sided variants that
//! nothing in the real transition system actually uses.

use std::f32::consts::PI;

/// Applies the named easing curve to `t` (expected in `[0, 1]`). Unknown names fall back
/// to `linear`, matching `easings.find(...) || linear` in the real `custom()` function.
pub fn ease(name: &str, t: f32) -> f32 {
    match name {
        "back" => back_in_out(t),
        "sine" => sine_in_out(t),
        "circ" => circ_in_out(t),
        "cubic" => cubic_in_out(t),
        "elastic" => elastic_in_out(t),
        "bounce" => bounce_in_out(t),
        _ => t,
    }
}

fn back_in_out(t: f32) -> f32 {
    let s = 1.70158 * 1.525;
    let t = t * 2.0;
    if t < 1.0 {
        0.5 * (t * t * ((s + 1.0) * t - s))
    } else {
        let t = t - 2.0;
        0.5 * (t * t * ((s + 1.0) * t + s) + 2.0)
    }
}

fn bounce_out(t: f32) -> f32 {
    let a = 4.0 / 11.0;
    let b = 8.0 / 11.0;
    let c = 9.0 / 10.0;
    let ca = 4356.0 / 361.0;
    let cb = 35442.0 / 1805.0;
    let cc = 16061.0 / 1805.0;
    let t2 = t * t;
    if t < a {
        7.5625 * t2
    } else if t < b {
        9.075 * t2 - 9.9 * t + 3.4
    } else if t < c {
        ca * t2 - cb * t + cc
    } else {
        10.8 * t * t - 20.52 * t + 10.72
    }
}

fn bounce_in_out(t: f32) -> f32 {
    if t < 0.5 {
        0.5 * (1.0 - bounce_out(1.0 - t * 2.0))
    } else {
        0.5 * bounce_out(t * 2.0 - 1.0) + 0.5
    }
}

fn circ_in_out(t: f32) -> f32 {
    let t = t * 2.0;
    if t < 1.0 {
        -0.5 * ((1.0 - t * t).sqrt() - 1.0)
    } else {
        let t = t - 2.0;
        0.5 * ((1.0 - t * t).sqrt() + 1.0)
    }
}

fn cubic_in_out(t: f32) -> f32 {
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        0.5 * (2.0 * t - 2.0).powf(3.0) + 1.0
    }
}

fn elastic_in_out(t: f32) -> f32 {
    if t < 0.5 {
        0.5 * (((13.0 * PI) / 2.0) * 2.0 * t).sin() * 2.0_f32.powf(10.0 * (2.0 * t - 1.0))
    } else {
        0.5 * (((-13.0 * PI) / 2.0) * (2.0 * t - 1.0 + 1.0)).sin()
            * 2.0_f32.powf(-10.0 * (2.0 * t - 1.0))
            + 1.0
    }
}

fn sine_in_out(t: f32) -> f32 {
    -0.5 * ((PI * t).cos() - 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_named_easing_starts_at_zero_and_ends_at_one() {
        for name in [
            "linear", "back", "sine", "circ", "cubic", "elastic", "bounce",
        ] {
            let start = ease(name, 0.0);
            let end = ease(name, 1.0);
            assert!(
                (start - 0.0).abs() < 0.001,
                "{name}(0) should be ~0, got {start}"
            );
            assert!(
                (end - 1.0).abs() < 0.001,
                "{name}(1) should be ~1, got {end}"
            );
        }
    }

    #[test]
    fn unknown_easing_name_falls_back_to_linear() {
        assert_eq!(ease("not_a_real_easing", 0.25), 0.25);
        assert_eq!(ease("not_a_real_easing", 0.75), 0.75);
    }

    #[test]
    fn linear_is_the_identity_function() {
        for i in 0..=10 {
            let t = i as f32 / 10.0;
            assert_eq!(ease("linear", t), t);
        }
    }

    #[test]
    fn sine_in_out_matches_the_real_svelte_formula_at_the_midpoint() {
        // sineInOut(0.5) = -0.5 * (cos(PI * 0.5) - 1) = -0.5 * (0 - 1) = 0.5
        assert!((ease("sine", 0.5) - 0.5).abs() < 0.0001);
    }

    #[test]
    fn cubic_in_out_matches_the_real_svelte_formula_at_a_quarter() {
        // cubicInOut(0.25) = 4 * 0.25^3 = 0.0625 (t < 0.5 branch)
        assert!((ease("cubic", 0.25) - 0.0625).abs() < 0.0001);
    }

    #[test]
    fn bounce_in_out_is_symmetric_around_its_midpoint() {
        let a = ease("bounce", 0.3);
        let b = ease("bounce", 0.7);
        assert!(
            (a + b - 1.0).abs() < 0.001,
            "bounceInOut(t) + bounceInOut(1-t) should be ~1, got {a} + {b}"
        );
    }
}

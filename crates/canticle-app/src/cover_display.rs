//! macOS: make a "fill display" output window really cover its display.
//!
//! winit cannot do it alone when the display has its own menu bar ("Displays have
//! separate Spaces"):
//! - `Window::is_maximized` (eframe calls it on every new window) makes a borderless
//!   window titled for a moment, and AppKit squeezes a titled window in below the menu
//!   bar: it came out 62 pt down (30 pt menu bar + 32 pt title bar) and 62 pt short.
//! - Turning a titled window borderless and moving it in the same pass leaves it below
//!   the menu bar, hanging off the bottom of the display.
//! - The menu bar draws over ordinary windows even when the frame is right.
//!
//! So once per frame the filled windows get the display's frame and a level above the
//! menu bar. Other platforms use winit's borderless fullscreen and need none of this.
//!
//! The display the control window is on keeps its filled window at its usual level, so
//! an output cannot bury the controls.

use crate::screens::Placement;

/// A rectangle in AppKit screen coordinates (origin bottom left of the main display, y
/// up): x, y, width, height.
type Frame = [f64; 4];

/// The frame a window filling `target` (CoreGraphics points: origin top left of the main
/// display, y down) must have. `screens` are the connected screens' frames, main first.
/// `None` when `target` is not a connected screen other than the main one, so a window
/// is never held above the menu bar of the operator's display or of one that has gone.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn cover_frame(target: egui::Rect, screens: &[Frame]) -> Option<Frame> {
    let main_height = screens.first()?[3];
    let frame = [
        f64::from(target.min.x),
        main_height - f64::from(target.max.y),
        f64::from(target.width()),
        f64::from(target.height()),
    ];
    screens[1..]
        .iter()
        .any(|s| s.iter().zip(frame).all(|(a, b)| (a - b).abs() < 1.0))
        .then_some(frame)
}

/// Whether the operator's window, centred at `operator` (CoreGraphics points), is on
/// the display `frame`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn holds_operator(frame: Frame, screens: &[Frame], operator: Option<egui::Pos2>) -> bool {
    let (Some(main), Some(p)) = (screens.first(), operator) else {
        return false;
    };
    let (x, y) = (f64::from(p.x), main[3] - f64::from(p.y));
    (frame[0]..frame[0] + frame[2]).contains(&x) && (frame[1]..frame[1] + frame[3]).contains(&y)
}

/// The centre of `ctx`'s window in CoreGraphics points. Call it from the control
/// window's own pass.
pub fn operator_position(ctx: &egui::Context) -> Option<egui::Pos2> {
    let center = ctx.input(|i| i.viewport().outer_rect)?.center();
    Some((center.to_vec2() * ctx.zoom_factor()).to_pos2())
}

/// Apply `windows` (title and placement of every open output window) to this process's
/// windows. `operator` is where the control window is, from [`operator_position`].
#[cfg(target_os = "macos")]
pub fn apply(windows: &[(String, Placement)], operator: Option<egui::Pos2>) {
    use objc2_app_kit::{
        NSApplication, NSFloatingWindowLevel, NSMainMenuWindowLevel, NSNormalWindowLevel, NSScreen,
        NSWindowStyleMask,
    };
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return;
    };
    let array = |r: NSRect| [r.origin.x, r.origin.y, r.size.width, r.size.height];
    let screens: Vec<Frame> = NSScreen::screens(mtm)
        .iter()
        .map(|s| array(s.frame()))
        .collect();
    let above_menu_bar = NSMainMenuWindowLevel + 1;
    for window in NSApplication::sharedApplication(mtm).windows().iter() {
        let title = window.title().to_string();
        let current = array(window.frame());
        let center = [current[0] + current[2] / 2.0, current[1] + current[3] / 2.0];
        let matching = || windows.iter().filter(|(t, _)| *t == title);
        let frames = || {
            matching()
                .filter(|(_, p)| p.borderless)
                .filter_map(|(_, p)| cover_frame(p.rect?, &screens))
        };
        // Screens may share a title: take the display the window is already on.
        let frame = frames()
            .find(|f| {
                (f[0]..f[0] + f[2]).contains(&center[0]) && (f[1]..f[1] + f[3]).contains(&center[1])
            })
            .or_else(|| frames().next());
        // Still titled: the decorations command has not run yet. The next frame will.
        if frame.is_some() && window.styleMask().contains(NSWindowStyleMask::Titled) {
            continue;
        }
        if frame.is_some_and(|f| !holds_operator(f, &screens, operator)) {
            if window.level() != above_menu_bar {
                window.setLevel(above_menu_bar);
            }
        } else if window.level() == above_menu_bar {
            // No longer filling a display, or the operator is on it: give back the
            // level it asked for.
            if let Some((_, placement)) = matching().next() {
                window.setLevel(if placement.on_top {
                    NSFloatingWindowLevel
                } else {
                    NSNormalWindowLevel
                });
            }
        }
        if let Some(f) = frame.filter(|f| *f != current) {
            let rect = NSRect::new(NSPoint::new(f[0], f[1]), NSSize::new(f[2], f[3]));
            window.setFrame_display(rect, true);
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn apply(_windows: &[(String, Placement)], _operator: Option<egui::Pos2>) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn cg(x: f32, y: f32, w: f32, h: f32) -> egui::Rect {
        egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h))
    }

    #[test]
    fn a_projector_frame_flips_into_appkit_coordinates() {
        // 1440x900 laptop, 1080p display to its right, tops aligned.
        let screens = [[0.0, 0.0, 1440.0, 900.0], [1440.0, -180.0, 1920.0, 1080.0]];
        assert_eq!(
            cover_frame(cg(1440.0, 0.0, 1920.0, 1080.0), &screens),
            Some([1440.0, -180.0, 1920.0, 1080.0])
        );
        // Above the laptop: negative CoreGraphics y, positive AppKit y.
        let above = [[0.0, 0.0, 1440.0, 900.0], [0.0, 900.0, 1920.0, 1080.0]];
        assert_eq!(
            cover_frame(cg(0.0, -1080.0, 1920.0, 1080.0), &above),
            Some([0.0, 900.0, 1920.0, 1080.0])
        );
    }

    #[test]
    fn the_display_with_the_control_window_is_known() {
        let screens = [[0.0, 0.0, 1440.0, 900.0], [1440.0, -180.0, 1920.0, 1080.0]];
        let on = |p| holds_operator(screens[1], &screens, p);
        assert!(on(Some(egui::pos2(2000.0, 500.0))));
        assert!(!on(Some(egui::pos2(700.0, 500.0))));
        assert!(!on(None));
    }

    #[test]
    fn the_main_display_and_a_missing_display_are_never_covered() {
        let screens = [[0.0, 0.0, 1440.0, 900.0]];
        assert_eq!(cover_frame(cg(0.0, 0.0, 1440.0, 900.0), &screens), None);
        assert_eq!(cover_frame(cg(1440.0, 0.0, 1920.0, 1080.0), &screens), None);
        assert_eq!(cover_frame(cg(0.0, 0.0, 1440.0, 900.0), &[]), None);
    }
}

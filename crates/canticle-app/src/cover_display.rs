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

/// Apply `windows` (title and placement of every open output window) to this process's
/// windows.
#[cfg(target_os = "macos")]
pub fn apply(windows: &[(String, Placement)]) {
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
        match frame {
            // Still titled: the decorations command has not run yet. The next frame will.
            Some(_) if window.styleMask().contains(NSWindowStyleMask::Titled) => {}
            Some(f) => {
                if window.level() != above_menu_bar {
                    window.setLevel(above_menu_bar);
                }
                if current != f {
                    let rect = NSRect::new(NSPoint::new(f[0], f[1]), NSSize::new(f[2], f[3]));
                    window.setFrame_display(rect, true);
                }
            }
            // No longer filling a display: give back the level it asked for.
            None if window.level() == above_menu_bar => {
                if let Some((_, placement)) = matching().next() {
                    window.setLevel(if placement.on_top {
                        NSFloatingWindowLevel
                    } else {
                        NSNormalWindowLevel
                    });
                }
            }
            None => {}
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn apply(_windows: &[(String, Placement)]) {}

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
    fn the_main_display_and_a_missing_display_are_never_covered() {
        let screens = [[0.0, 0.0, 1440.0, 900.0]];
        assert_eq!(cover_frame(cg(0.0, 0.0, 1440.0, 900.0), &screens), None);
        assert_eq!(cover_frame(cg(1440.0, 0.0, 1920.0, 1080.0), &screens), None);
        assert_eq!(cover_frame(cg(0.0, 0.0, 1440.0, 900.0), &[]), None);
    }
}

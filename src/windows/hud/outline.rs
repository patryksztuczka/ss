//! The accent outline around the window the HUD's Window mode will capture.
//! A click-through borderless AppKit window of its own, so it can sit on
//! whichever display the target window is on, one level below the HUD's
//! panel and above everything else.
//!
//! It stays AppKit rather than a second Rune overlay: an `NSWindow` with two
//! boxes shows and moves at once, where a window-sized overlay that gives
//! its GPU surface back while hidden (as display-sized panels must on macOS
//! 27, see `overlay::full_display`) is made again for every hover.

use objc2::MainThreadOnly;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSBackingStoreType, NSBox, NSBoxType, NSColor, NSScreenSaverWindowLevel, NSTitlePosition,
    NSView, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize};

use crate::desktop_ui::{ACCENT, ACCENT_GLOW_ALPHA};
use crate::displays::{self, Rect};

/// From the window's edge to the outer edge of the 2 pt line.
const GAP: f64 = 4.0;
const LINE_WIDTH: f64 = 2.0;
const GLOW_WIDTH: f64 = 5.0;
/// macOS window corners plus the gap, like the design's 15 pt.
const LINE_RADIUS: f64 = 15.0;

/// The outline's rectangle around a window, in the same coordinates.
pub fn outline_rect(window: Rect) -> Rect {
    Rect::new(
        window.x - GAP,
        window.y - GAP,
        window.width + 2.0 * GAP,
        window.height + 2.0 * GAP,
    )
}

/// The window the outline is drawn in: [`outline_rect`] and the glow around
/// it.
fn frame_rect(window: Rect) -> Rect {
    let line = outline_rect(window);
    Rect::new(
        line.x - GLOW_WIDTH,
        line.y - GLOW_WIDTH,
        line.width + 2.0 * GLOW_WIDTH,
        line.height + 2.0 * GLOW_WIDTH,
    )
}

pub struct Outline {
    window: Retained<NSWindow>,
    glow: Retained<NSBox>,
    line: Retained<NSBox>,
    shown: Option<Rect>,
}

impl Outline {
    pub fn new(mtm: MainThreadMarker) -> Self {
        let rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
        // SAFETY: a plain borderless window; ss keeps the only reference and
        // closes it on drop, so it must not release itself when closed.
        let window = unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                rect,
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                false,
            );
            window.setReleasedWhenClosed(false);
            window
        };
        window.setOpaque(false);
        window.setBackgroundColor(Some(&NSColor::clearColor()));
        window.setHasShadow(false);
        window.setIgnoresMouseEvents(true);
        // The HUD's panel is at `NSScreenSaverWindowLevel`
        // (`overlay::full_display`).
        window.setLevel(NSScreenSaverWindowLevel - 1);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        let content = NSView::new(mtm);
        window.setContentView(Some(&content));
        let accent = |alpha: f64| {
            let channel = |shift: u32| f64::from((ACCENT >> shift) & 0xff) / 255.0;
            NSColor::colorWithSRGBRed_green_blue_alpha(channel(16), channel(8), channel(0), alpha)
        };
        let make_box = |width: f64, radius: f64, color: &NSColor| {
            let view = NSBox::new(mtm);
            view.setBoxType(NSBoxType::Custom);
            view.setTitlePosition(NSTitlePosition::NoTitle);
            view.setBorderWidth(width);
            view.setCornerRadius(radius);
            view.setBorderColor(color);
            view.setFillColor(&NSColor::clearColor());
            content.addSubview(&view);
            view
        };
        let glow = make_box(
            GLOW_WIDTH,
            LINE_RADIUS + GLOW_WIDTH,
            &accent(f64::from(ACCENT_GLOW_ALPHA)),
        );
        let line = make_box(LINE_WIDTH, LINE_RADIUS, &accent(1.0));
        Self {
            window,
            glow,
            line,
            shown: None,
        }
    }

    /// Outlines `target`, a window's bounds in top-left global points.
    pub fn show(&mut self, target: Rect) {
        if self.shown == Some(target) {
            return;
        }
        let Ok(primary_height) = displays::primary_height() else {
            return;
        };
        let line = outline_rect(target);
        let outer = frame_rect(target);
        let frame = displays::flip(outer, primary_height);
        self.window.setFrame_display(
            NSRect::new(
                NSPoint::new(frame.x, frame.y),
                NSSize::new(frame.width, frame.height),
            ),
            true,
        );
        self.glow.setFrame(NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(outer.width, outer.height),
        ));
        self.line.setFrame(NSRect::new(
            NSPoint::new(GLOW_WIDTH, GLOW_WIDTH),
            NSSize::new(line.width, line.height),
        ));
        // ss is not the active app while the HUD is up.
        self.window.orderFrontRegardless();
        self.shown = Some(target);
    }

    pub fn hide(&mut self) {
        if self.shown.take().is_some() {
            self.window.orderOut(None);
        }
    }
}

impl Drop for Outline {
    fn drop(&mut self) {
        self.window.orderOut(None);
        self.window.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_outline_sits_just_outside_the_window() {
        let window = Rect::new(150.0, 84.0, 900.0, 600.0);
        assert_eq!(outline_rect(window), Rect::new(146.0, 80.0, 908.0, 608.0));
        // Its window also holds the 5 pt glow around the line.
        assert_eq!(frame_rect(window), Rect::new(141.0, 75.0, 918.0, 618.0));
    }
}

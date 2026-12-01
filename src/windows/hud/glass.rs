//! The real macOS material under the HUD's GPUI content: `NSGlassEffectView`
//! on macOS 26, and on macOS 15 an `NSVisualEffectView` whose layer is
//! masked to the same rounded shape. The views are siblings placed below
//! GPUI's content view, so its transparent Metal layer draws on top of them.

use objc2::rc::Retained;
use objc2::runtime::AnyClass;
use objc2::{MainThreadOnly, msg_send};
use objc2_app_kit::{
    NSColor, NSGlassEffectView, NSView, NSVisualEffectBlendingMode, NSVisualEffectMaterial,
    NSVisualEffectState, NSVisualEffectView, NSWindowOrderingMode,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};

use crate::displays::Rect;

/// White mixed into the macOS 26 glass so it reads as the design's frosted
/// light disc rather than clear glass.
const GLASS_TINT_ALPHA: f64 = 0.28;

/// One rounded glass shape in the window's top-left local points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub rect: Rect,
    pub radius: f64,
}

/// The glass views of one window, in the order they were created.
pub struct Glass {
    frame_view: Retained<NSView>,
    views: Vec<(Retained<NSView>, Option<Shape>)>,
    liquid: bool,
}

impl Glass {
    /// Adds `count` glass views below `content`, GPUI's view. `None` if the
    /// view is not in a window.
    pub fn install(content: &NSView, count: usize) -> Option<Self> {
        // SAFETY: plain AppKit getter on the main thread.
        let frame_view = unsafe { content.superview() }?;
        let liquid = AnyClass::get(c"NSGlassEffectView").is_some();
        let views = (0..count)
            .map(|_| {
                let view = make_view(content, liquid);
                view.setHidden(true);
                frame_view.addSubview_positioned_relativeTo(
                    &view,
                    NSWindowOrderingMode::Below,
                    Some(content),
                );
                (view, None)
            })
            .collect();
        tracing::debug!(liquid, "capture HUD glass installed");
        Some(Self {
            frame_view,
            views,
            liquid,
        })
    }

    /// Moves view `index` to `shape`; `None` hides it. Only touches AppKit
    /// when the shape changed.
    pub fn set(&mut self, index: usize, shape: Option<Shape>) {
        let height = self.frame_view.bounds().size.height;
        let flipped = self.frame_view.isFlipped();
        let liquid = self.liquid;
        let Some((view, current)) = self.views.get_mut(index) else {
            return;
        };
        if *current == shape {
            return;
        }
        *current = shape;
        let Some(shape) = shape else {
            view.setHidden(true);
            return;
        };
        let Rect {
            x,
            y,
            width,
            height: shape_height,
        } = shape.rect;
        let y = if flipped {
            y
        } else {
            height - y - shape_height
        };
        view.setFrame(NSRect::new(
            NSPoint::new(x, y),
            NSSize::new(width, shape_height),
        ));
        set_radius(view, shape.radius, liquid);
        view.setHidden(false);
    }
}

impl Glass {
    /// Fades every glass view with the GPUI content drawn on it.
    pub fn set_opacity(&self, opacity: f64) {
        for (view, _) in &self.views {
            view.setAlphaValue(opacity);
        }
    }
}

impl Drop for Glass {
    fn drop(&mut self) {
        for (view, _) in &self.views {
            view.removeFromSuperview();
        }
    }
}

fn make_view(content: &NSView, liquid: bool) -> Retained<NSView> {
    let mtm = content.mtm();
    if liquid {
        let glass = NSGlassEffectView::new(mtm);
        glass.setTintColor(Some(&NSColor::colorWithWhite_alpha(1.0, GLASS_TINT_ALPHA)));
        return Retained::into_super(glass);
    }
    // macOS 15: not verified on hardware (the development Mac runs 26).
    let effect = NSVisualEffectView::new(mtm);
    effect.setMaterial(NSVisualEffectMaterial::Popover);
    effect.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    // ss never activates for the HUD; keep the material vivid anyway.
    effect.setState(NSVisualEffectState::Active);
    effect.setWantsLayer(true);
    Retained::into_super(effect)
}

fn set_radius(view: &NSView, radius: f64, liquid: bool) {
    if liquid {
        if let Some(glass) = view.downcast_ref::<NSGlassEffectView>() {
            glass.setCornerRadius(radius);
        }
        return;
    }
    // SAFETY: the effect view is layer-backed (`setWantsLayer`), and these
    // are plain CALayer setters.
    unsafe {
        let layer: *mut objc2::runtime::AnyObject = msg_send![view, layer];
        if let Some(layer) = layer.as_ref() {
            let _: () = msg_send![layer, setCornerRadius: radius];
            let _: () = msg_send![layer, setMasksToBounds: true];
        }
    }
}

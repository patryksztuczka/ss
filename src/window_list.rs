//! The windows on screen, front to back, which one has focus and which one is
//! under a point: what window capture, the HUD's target outline and Pick
//! window aim at.
//!
//! Bounds are in top-left global points, the space [`crate::displays`] uses.
//! `CGWindowListCopyWindowInfo` already reports `kCGWindowBounds` in it (origin
//! at the top-left of the menu-bar display, y down), so no flip is needed.
//!
//! Take one [`Snapshot`] when an overlay opens and hit-test it with
//! [`Snapshot::at`] on every mouse move; never call CoreGraphics per move.

use crate::displays::Rect;

/// Windows smaller than this in either dimension (points) are not capturable:
/// they are slivers, tooltips or invisible helper windows.
pub const MIN_SIZE: f64 = 40.0;

/// A capturable window.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowInfo {
    /// The `CGWindowID`, as `screencapture -l` takes it.
    pub id: u32,
    pub pid: i32,
    pub app_name: String,
    /// Empty without Screen Recording access, and for untitled windows.
    pub title: String,
    /// Top-left global points.
    pub bounds: Rect,
}

/// One entry of `CGWindowListCopyWindowInfo`, before filtering.
#[derive(Clone, Debug, PartialEq)]
pub struct RawWindow {
    pub window: WindowInfo,
    /// `kCGWindowLayer`; ordinary app windows are on layer 0.
    pub layer: i64,
    /// `kCGWindowAlpha`.
    pub alpha: f64,
    /// `kCGWindowIsOnscreen`; false for minimised and other-Space windows.
    pub on_screen: bool,
}

/// Why a [`RawWindow`] is not capturable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejection {
    OffScreen,
    Layer,
    Transparent,
    TooSmall,
    OwnWindow,
}

impl Rejection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OffScreen => "off screen",
            Self::Layer => "not layer 0",
            Self::Transparent => "alpha 0",
            Self::TooSmall => "smaller than 40×40 pt",
            Self::OwnWindow => "owned by ss",
        }
    }
}

/// Why `raw` cannot be captured, or `None` if it can. `own_pid` is ss's pid.
pub fn rejection(raw: &RawWindow, own_pid: i32) -> Option<Rejection> {
    let bounds = raw.window.bounds;
    if !raw.on_screen {
        Some(Rejection::OffScreen)
    } else if raw.layer != 0 {
        Some(Rejection::Layer)
    } else if raw.alpha <= 0.0 {
        Some(Rejection::Transparent)
    } else if bounds.width < MIN_SIZE || bounds.height < MIN_SIZE {
        Some(Rejection::TooSmall)
    } else if raw.window.pid == own_pid {
        Some(Rejection::OwnWindow)
    } else {
        None
    }
}

/// The capturable windows of a CoreGraphics list, keeping its front-to-back order.
pub fn capturable(raw: Vec<RawWindow>, own_pid: i32) -> Vec<WindowInfo> {
    raw.into_iter()
        .filter(|raw| rejection(raw, own_pid).is_none())
        .map(|raw| raw.window)
        .collect()
}

/// The frontmost window containing the point (top-left global points).
/// `windows` is front to back.
pub fn hit_test(windows: &[WindowInfo], x: f64, y: f64) -> Option<&WindowInfo> {
    windows.iter().find(|window| window.bounds.contains(x, y))
}

/// The focused window of a front-to-back list. With a frontmost app (`Some`
/// pid, a regular app other than ss), its frontmost window, or `None` if it
/// has none on screen. Without one (ss or a background app is frontmost),
/// the frontmost window of any regular app.
pub fn focused(
    windows: &[WindowInfo],
    frontmost_pid: Option<i32>,
    is_regular: impl Fn(i32) -> bool,
) -> Option<&WindowInfo> {
    match frontmost_pid {
        Some(pid) => windows.iter().find(|window| window.pid == pid),
        None => windows.iter().find(|window| is_regular(window.pid)),
    }
}

/// The capturable windows at one moment, front to back, and which has focus.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub windows: Vec<WindowInfo>,
    /// The `id` of the focused window.
    pub focused_id: Option<u32>,
}

impl Snapshot {
    pub fn focused(&self) -> Option<&WindowInfo> {
        let id = self.focused_id?;
        self.windows.iter().find(|window| window.id == id)
    }

    /// The frontmost window under a point in top-left global points.
    pub fn at(&self, x: f64, y: f64) -> Option<&WindowInfo> {
        hit_test(&self.windows, x, y)
    }
}

/// Lists windows and finds the focused one. Thread-safe: callable on the
/// background executor. Costs a few milliseconds, so take one per overlay.
pub fn snapshot() -> Snapshot {
    let windows = windows_on_screen();
    let frontmost = frontmost_pid();
    let focused_id = focused(&windows, frontmost, is_regular_app).map(|window| window.id);
    Snapshot {
        windows,
        focused_id,
    }
}

/// All capturable windows, front to back.
pub fn windows_on_screen() -> Vec<WindowInfo> {
    use objc2_core_graphics::CGWindowListOption;
    capturable(
        raw_windows(
            CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        ),
        own_pid(),
    )
}

/// The frontmost window of the frontmost regular app (never ss).
pub fn focused_window() -> Option<WindowInfo> {
    let snapshot = snapshot();
    snapshot.focused().cloned()
}

/// The frontmost capturable window under a point in top-left global points.
pub fn window_at(x: f64, y: f64) -> Option<WindowInfo> {
    hit_test(&windows_on_screen(), x, y).cloned()
}

pub fn own_pid() -> i32 {
    std::process::id() as i32
}

/// `NSWorkspace.frontmostApplication` when it is a regular app other than ss.
pub fn frontmost_pid() -> Option<i32> {
    use objc2_app_kit::{NSApplicationActivationPolicy, NSWorkspace};
    let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    let pid = app.processIdentifier();
    (pid != own_pid() && app.activationPolicy() == NSApplicationActivationPolicy::Regular)
        .then_some(pid)
}

/// Whether the process is a running app with a Dock icon.
pub fn is_regular_app(pid: i32) -> bool {
    use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication};
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
        .is_some_and(|app| app.activationPolicy() == NSApplicationActivationPolicy::Regular)
}

/// `CGWindowListCopyWindowInfo` as plain structs, front to back.
pub fn raw_windows(option: objc2_core_graphics::CGWindowListOption) -> Vec<RawWindow> {
    use objc2::rc::Retained;
    use objc2_core_foundation::CFRetained;
    use objc2_core_graphics::{CGWindowListCopyWindowInfo, kCGNullWindowID};
    use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};

    type Info = NSDictionary<NSString, objc2::runtime::AnyObject>;

    let Some(list) = CGWindowListCopyWindowInfo(option, kCGNullWindowID) else {
        return Vec::new();
    };
    // SAFETY: the result is a CFArray of CFDictionary with CFString keys,
    // toll-free bridged to NSArray<NSDictionary<NSString, id>>.
    let Some(list): Option<Retained<NSArray<Info>>> =
        (unsafe { Retained::retain(CFRetained::as_ptr(&list).as_ptr().cast()) })
    else {
        return Vec::new();
    };

    let get = |info: &Info, key: &str| info.objectForKey(&NSString::from_str(key));
    let number =
        |info: &Info, key: &str| get(info, key).and_then(|value| value.downcast::<NSNumber>().ok());
    let string = |info: &Info, key: &str| {
        get(info, key)
            .and_then(|value| value.downcast::<NSString>().ok())
            .map(|value| value.to_string())
            .unwrap_or_default()
    };
    let bounds = |info: &Info| {
        let bounds = get(info, "kCGWindowBounds")?
            .downcast::<NSDictionary>()
            .ok()?;
        let field = |key: &str| {
            Some(
                bounds
                    .objectForKey(&NSString::from_str(key))?
                    .downcast::<NSNumber>()
                    .ok()?
                    .doubleValue(),
            )
        };
        Some(Rect::new(
            field("X")?,
            field("Y")?,
            field("Width")?,
            field("Height")?,
        ))
    };

    list.iter()
        .filter_map(|info| {
            Some(RawWindow {
                window: WindowInfo {
                    id: number(&info, "kCGWindowNumber")?.unsignedIntValue(),
                    pid: number(&info, "kCGWindowOwnerPID")?.intValue(),
                    app_name: string(&info, "kCGWindowOwnerName"),
                    title: string(&info, "kCGWindowName"),
                    bounds: bounds(&info)?,
                },
                layer: number(&info, "kCGWindowLayer").map_or(0, |n| n.longLongValue()),
                alpha: number(&info, "kCGWindowAlpha").map_or(1.0, |n| n.doubleValue()),
                on_screen: number(&info, "kCGWindowIsOnscreen").is_some_and(|n| n.boolValue()),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: i32 = 100;

    fn window(id: u32, pid: i32, bounds: Rect) -> WindowInfo {
        WindowInfo {
            id,
            pid,
            app_name: format!("App {pid}"),
            title: format!("Window {id}"),
            bounds,
        }
    }

    fn raw(id: u32, pid: i32, bounds: Rect) -> RawWindow {
        RawWindow {
            window: window(id, pid, bounds),
            layer: 0,
            alpha: 1.0,
            on_screen: true,
        }
    }

    fn big() -> Rect {
        Rect::new(100.0, 100.0, 800.0, 600.0)
    }

    fn ids(windows: &[WindowInfo]) -> Vec<u32> {
        windows.iter().map(|window| window.id).collect()
    }

    #[test]
    fn keeps_ordinary_windows_front_to_back() {
        let list = vec![raw(3, 1, big()), raw(1, 2, big()), raw(2, 1, big())];
        assert_eq!(ids(&capturable(list, OWN)), vec![3, 1, 2]);
    }

    #[test]
    fn drops_windows_off_layer_zero() {
        let mut menu_bar = raw(1, 1, big());
        menu_bar.layer = 25;
        let mut below = raw(2, 1, big());
        below.layer = -1;
        let list = vec![menu_bar, raw(3, 1, big()), below];
        assert_eq!(ids(&capturable(list, OWN)), vec![3]);
    }

    #[test]
    fn drops_transparent_windows() {
        let mut clear = raw(1, 1, big());
        clear.alpha = 0.0;
        let mut faint = raw(2, 1, big());
        faint.alpha = 0.05;
        assert_eq!(
            rejection(&clear, OWN),
            Some(Rejection::Transparent),
            "alpha 0 is invisible"
        );
        assert_eq!(ids(&capturable(vec![clear, faint], OWN)), vec![2]);
    }

    #[test]
    fn drops_windows_under_forty_points() {
        let list = vec![
            raw(1, 1, Rect::new(0.0, 0.0, 39.9, 600.0)),
            raw(2, 1, Rect::new(0.0, 0.0, 600.0, 39.0)),
            raw(3, 1, Rect::new(0.0, 0.0, 40.0, 40.0)),
        ];
        assert_eq!(ids(&capturable(list, OWN)), vec![3]);
    }

    #[test]
    fn drops_windows_owned_by_ss() {
        let list = vec![raw(1, OWN, big()), raw(2, 1, big())];
        assert_eq!(rejection(&list[0], OWN), Some(Rejection::OwnWindow));
        assert_eq!(ids(&capturable(list, OWN)), vec![2]);
    }

    #[test]
    fn drops_off_screen_windows() {
        let mut minimised = raw(1, 1, big());
        minimised.on_screen = false;
        assert_eq!(rejection(&minimised, OWN), Some(Rejection::OffScreen));
        assert_eq!(capturable(vec![minimised], OWN), Vec::new());
    }

    #[test]
    fn hit_test_finds_the_frontmost_window_under_the_point() {
        let windows = vec![
            window(1, 1, Rect::new(0.0, 0.0, 200.0, 200.0)),
            window(2, 2, Rect::new(100.0, 100.0, 400.0, 400.0)),
            // A window on a display left of the primary.
            window(3, 3, Rect::new(-1920.0, -98.0, 800.0, 600.0)),
        ];
        assert_eq!(hit_test(&windows, 150.0, 150.0).map(|w| w.id), Some(1));
        assert_eq!(hit_test(&windows, 250.0, 250.0).map(|w| w.id), Some(2));
        assert_eq!(hit_test(&windows, -1500.0, 0.0).map(|w| w.id), Some(3));
        // Right and bottom edges are exclusive, as in `displays`.
        assert_eq!(hit_test(&windows, 500.0, 300.0), None);
        assert_eq!(hit_test(&windows, 1000.0, 1000.0), None);
        assert_eq!(hit_test(&[], 0.0, 0.0), None);
    }

    #[test]
    fn focus_is_the_frontmost_apps_frontmost_window() {
        let windows = vec![
            window(1, 1, big()),
            window(2, 2, big()),
            window(3, 2, big()),
        ];
        let regular = |_| true;
        assert_eq!(focused(&windows, Some(2), regular).map(|w| w.id), Some(2));
        // The frontmost app has no window on screen (e.g. Finder, or all minimised).
        assert_eq!(focused(&windows, Some(9), regular), None);
    }

    #[test]
    fn without_a_frontmost_app_focus_falls_back_to_a_regular_app() {
        // ss itself or an accessory app is frontmost.
        let windows = vec![window(1, 7, big()), window(2, 2, big())];
        let regular = |pid| pid != 7;
        assert_eq!(focused(&windows, None, regular).map(|w| w.id), Some(2));
        assert_eq!(focused(&windows, None, |_| false), None);
        assert_eq!(focused(&[], None, regular), None);
    }

    #[test]
    fn snapshot_resolves_focus_and_hit_tests() {
        let snapshot = Snapshot {
            windows: vec![window(5, 1, big()), window(6, 2, big())],
            focused_id: Some(6),
        };
        assert_eq!(snapshot.focused().map(|w| w.id), Some(6));
        assert_eq!(snapshot.at(200.0, 200.0).map(|w| w.id), Some(5));
        assert_eq!(Snapshot::default().focused(), None);
        assert_eq!(Snapshot::default().at(0.0, 0.0), None);
    }
}

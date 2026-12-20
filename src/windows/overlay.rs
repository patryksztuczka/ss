//! What ss's overlays share. Region, the HUD, Pick window and the capture
//! preview are Rune overlays, not windows: transparent, non-activating
//! panels over other apps. `windows::region` is the reference.
//!
//! An overlay is not a `SharedWindowSpec<Root>`. Rune gives it a state of its
//! own, `T`: its view reads `&T` and its handlers get `&mut T`, never `Root`.
//! So each overlay module has two halves:
//!
//! - `T`, the panel's state: what is on screen and what the pointer and keys
//!   are doing to it. It holds an `AppHandle<Root>` and reports what happened
//!   with `app.update(move |root, tx| ..)`, sending plain `Send` values (a
//!   request id, a rectangle), never a callback.
//! - `State`, its field in `Windows`: the `OverlayHandle<T>`, whether it is
//!   open, and whatever the caller is waiting with (a `then` is not `Send`,
//!   so it stays here). Everything that shows, hides or times the panel is
//!   done from `Root` through the handle, and timers are `Root::after`.
//!
//! The handle is made the first time the overlay opens
//! (`root.app.overlay(|| (spec, T::new(app)))`) and kept: an overlay is shown
//! and hidden, not closed. Each open sends the new state with
//! `handle.update(..)`, then `show()` or `fade_in(..)`. Give every open an id
//! and drop reports that carry another: a hidden panel still delivers what
//! was queued, and hiding a key overlay runs its `on_focus(false)`.
//!
//! Quitting needs nothing from an overlay: the panels go with the process.
//! One that takes keys passes them to [`key`] first, so ⌘Q works.
//!
//! `ss preview <target>` reaches an overlay by its `OverlaySpec` name: the
//! module's `preview` hook opens it on fixture state and returns
//! `preview::Surface::Overlay`.
//!
//! Tests drive `T` and its view on a runtime of their own ([`test::runtime`])
//! beside an `app::test::Fixture`, whose `AppHandle` the overlay reports to;
//! the fixture's next frame runs those reports. The `OverlayHandle` in a
//! fixture's `Root` never connects, so calls on it do nothing there.

use rune::{
    AppHandle, Cx, DisplayTarget, El, Key, KeyEvent, KeyPolicy, NativeDisplayId, OverlayInput,
    OverlayLevel, OverlayOptions, OverlayPlacement, OverlaySpec, SystemMaterial, el,
};

use crate::app::Root;
use crate::desktop_ui::{GLASS_TINT_ALPHA, WHITE, alpha};
use crate::displays::Display;

/// `NSScreenSaverWindowLevel`: above the menu bar, the Dock and full-screen
/// apps. Rune's own levels stop at 27.
const ABOVE_EVERYTHING: isize = 1000;

/// A panel over one whole display, menu bar and Dock included, above
/// everything else: Region, the HUD and Pick window. It takes every click on
/// that display, and the keys when asked (`OverlayHandle::request_keys`),
/// without activating ss. Aim it with [`on_display`] before each show.
///
/// It gives its GPU surface back while hidden: on macOS 27 a hidden
/// display-sized panel that keeps one costs Mission Control its thumbnails.
pub fn full_display<T: 'static>(
    name: &'static str,
    view: fn(&T, &mut Cx<T>) -> El,
) -> OverlaySpec<T> {
    // The placement decides the size.
    OverlaySpec::new(name, (1.0, 1.0), view)
        .options(OverlayOptions {
            placement: Some(OverlayPlacement::FullScreen),
            level: OverlayLevel::AboveOverlays,
            input: OverlayInput::All,
            keys: KeyPolicy::OnDemand,
            ..OverlayOptions::default()
        })
        .macos_level(ABOVE_EVERYTHING)
        .release_gpu_when_hidden()
}

/// `display` for `OverlayHandle::set_display`. With it, the overlay's points
/// are `displays`' global points less `display.bounds`' origin.
pub fn on_display(display: &Display) -> DisplayTarget {
    DisplayTarget::Native(NativeDisplayId::MacOS(display.number))
}

/// `shape` as a piece of the system's glass, `radius` at its corners: the
/// HUD's disc and legend, Pick window's label. The material is native and
/// sits under everything the panel draws: `NSGlassEffectView` on macOS 26, a
/// popover `NSVisualEffectView` before (`RUNE_SYSTEM_MATERIAL=legacy` shows
/// that one on 26). It follows the element's place, size, scale and opacity,
/// and fades with the panel (`OverlayHandle::fade_in` / `fade_out`).
///
/// Give `shape` its place and size, no fill, and add what goes on the glass
/// as children: the first child here is ss's frost, white at
/// [`GLASS_TINT_ALPHA`], which stands in for the `tintColor` Rune does not
/// set. A panel shows at most four pieces. A headless picture has no
/// material: Rune draws a flat near-white in its place.
pub fn glass(shape: El, radius: f32) -> El {
    shape
        .radius(radius)
        .system_material(SystemMaterial::Glass)
        .child(
            el().key("glass-tint")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .radius(radius)
                .fill(alpha(WHITE, GLASS_TINT_ALPHA))
                .a11y_hidden(),
        )
}

/// The app-wide key every overlay that takes keys honours: ⌘Q quits. Call it
/// first in the overlay's `on_key`; `true` means the key is spent.
pub fn key(app: &AppHandle<Root>, event: &KeyEvent) -> bool {
    let mods = event.mods;
    if mods.shift || mods.alt || mods.ctrl || event.key != Key::Command('q') {
        return false;
    }
    app.update(crate::app::quit);
    true
}

#[cfg(test)]
pub mod test {
    //! An overlay's state and view under a headless runtime.

    use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime, Tx};

    /// `view` over `state` at `size` points, as `app::test::Fixture` draws:
    /// light, at Retina scale. The first frame is built.
    pub fn runtime<T: 'static>(
        state: T,
        view: fn(&T, &mut Cx<T>) -> El,
        size: (f32, f32),
    ) -> Runtime<T> {
        let mut runtime = Runtime::new(state, view, size, Env::new(false, 2.0));
        runtime.frame(0.0);
        runtime
    }

    /// Sends `key` to the overlay's `on_key`, as its panel does while it has
    /// the keys, and builds the next frame. Returns whether it was handled.
    pub fn press<T: 'static>(
        runtime: &mut Runtime<T>,
        on_key: fn(&mut T, &KeyEvent, &mut Tx) -> bool,
        key: Key,
    ) -> bool {
        let mods = Mods {
            cmd: matches!(key, Key::Command(_)),
            ..Mods::default()
        };
        let mut handled = false;
        runtime.update(|state, tx| handled = on_key(state, &KeyEvent { key, mods }, tx));
        runtime.frame(1.0 / 60.0);
        handled
    }
}

#[cfg(test)]
mod tests {
    use rune::{Cx, El, el};

    use super::*;

    #[test]
    fn glass_is_one_piece_of_material_under_its_frost() {
        fn view(_: &(), _: &mut Cx<()>) -> El {
            el().w_full().h_full().child(glass(
                el().key("pill").absolute(20.0, 30.0).size(180.0, 36.0),
                18.0,
            ))
        }
        let runtime = test::runtime((), view, (400.0, 200.0));
        let pieces = runtime.system_materials();
        assert_eq!(pieces.len(), 1);
        assert_eq!(pieces[0].material, SystemMaterial::Glass);
        assert_eq!(
            pieces[0].points(runtime.window_scale()),
            ([20.0, 30.0, 180.0, 36.0], 18.0)
        );
        // The frost covers exactly the material.
        let (frost, _) = runtime.presented("pill/glass-tint").unwrap();
        assert_eq!(frost, [20.0, 30.0, 180.0, 36.0]);
    }
}

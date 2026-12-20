//! ss's windows on Rune. Every window is a `SharedWindowSpec<Root>` over the
//! one shared state; each module owns its own `State` (a field of
//! [`Windows`]) and a few entry points that `actions`, `app` and `preview`
//! call. Nothing else reaches into a window.
//!
//! Region, the HUD, Pick window and the capture preview are not windows but
//! Rune overlays, each with a state of its own beside its `State` here:
//! [`overlay`] has what they share and how they are built.

use std::collections::HashMap;

use rune::{Cx, El, SharedWindowSpec, Tx, WindowHandle};

use crate::app::Root;

pub mod keys;
pub mod overlay;
#[cfg(test)]
pub mod test;

pub mod settings;

pub mod onboarding;

pub mod preview;

pub mod editor;

pub mod hud;

pub mod pick;

pub mod region;

/// Every window's state, in `Root`.
#[derive(Default)]
pub struct Windows {
    pub settings: settings::State,
    pub onboarding: onboarding::State,
    pub preview: preview::State,
    pub editor: editor::State,
    pub hud: hud::State,
    pub pick: pick::State,
    pub region: region::State,
    /// The open windows, by key.
    open: HashMap<String, WindowHandle>,
}

/// A window spec with what every ss window shares: ⌘W, ⌘Q and ⌘H
/// ([`crate::app::on_key`]) and being forgotten when it closes ([`closed`]).
/// A window with an `on_key` or `on_close` of its own ends it with those.
pub fn spec(
    key: impl Into<String>,
    title: impl Into<String>,
    size: (f32, f32),
    view: fn(&Root, &mut Cx<Root>) -> El,
) -> SharedWindowSpec<Root> {
    SharedWindowSpec::new(key, title, size, view)
        .on_key(crate::app::on_key)
        .on_close(closed)
}

/// [`spec`] as a standard ss window (Settings, the setup guide, the editor):
/// fixed size, the 48 pt transparent titlebar and the traffic lights at
/// (18, 18), all from `desktop_ui::standard_window`. Its view is
/// `desktop_ui::window_frame()` with `titlebar(..)` as the first child.
pub fn standard(
    key: impl Into<String>,
    title: impl Into<String>,
    size: (f32, f32),
    view: fn(&Root, &mut Cx<Root>) -> El,
) -> SharedWindowSpec<Root> {
    crate::desktop_ui::standard_window(spec(key, title, size, view))
}

/// Opens the window `spec` makes under `key`, or shows and activates the one
/// already open: every ss window is single-instance per key. Returns whether
/// it opened.
pub fn open_or_focus(
    root: &mut Root,
    tx: &mut Tx,
    key: &str,
    spec: impl FnOnce() -> SharedWindowSpec<Root>,
) -> bool {
    if let Some(window) = handle(root, key) {
        window.open();
        return false;
    }
    let window = tx.open_shared_window(spec());
    debug_assert_eq!(window.key(), key);
    root.windows.open.insert(key.to_owned(), window);
    true
}

#[cfg(test)]
pub fn is_open(root: &Root, key: &str) -> bool {
    handle(root, key).is_some()
}

/// The window under `key` while it is open: to place, show or hide it.
pub fn handle<'a>(root: &'a Root, key: &str) -> Option<&'a WindowHandle> {
    root.windows
        .open
        .get(key)
        .filter(|window| !window.is_closed())
}

/// Closes the window under `key`; its `on_close` runs.
pub fn close(root: &mut Root, key: &str) {
    if let Some(window) = root.windows.open.remove(key) {
        window.close();
    }
}

/// Every window's `on_close`: forgets the window, so its key can open again.
pub fn closed(root: &mut Root, tx: &mut Tx) {
    if let Some(key) = tx.window_key() {
        root.windows.open.remove(key);
    }
}

#[cfg(test)]
mod tests {
    use rune::{Key, KeyEvent, Mods, Shell, el};

    use super::*;
    use crate::app::test::{Fixture, settle};

    fn open(root: &mut Root, tx: &mut Tx) -> bool {
        open_or_focus(root, tx, "test", || {
            spec("test", "Test", (320.0, 120.0), view)
        })
    }

    fn view(_: &Root, _: &mut Cx<Root>) -> El {
        el().key("test-body").w_full().h_full()
    }

    fn command(key: char) -> KeyEvent {
        KeyEvent {
            key: Key::Command(key),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        }
    }

    #[test]
    fn a_window_opens_once_per_key_and_again_after_it_closed() {
        let mut runtime = Fixture::new().runtime();
        runtime.update(|root, tx| assert!(open(root, tx)));
        settle(&mut runtime);
        assert_eq!(runtime.shared_window_keys(), ["test"]);
        assert!(is_open(&runtime.state, "test"));

        runtime.update(|root, tx| assert!(!open(root, tx)));
        settle(&mut runtime);
        assert_eq!(runtime.shared_window_keys(), ["test"]);

        // The close button.
        assert!(runtime.request_close_window("test"));
        settle(&mut runtime);
        assert!(runtime.shared_window_keys().is_empty());
        assert!(!is_open(&runtime.state, "test"));

        runtime.update(|root, tx| assert!(open(root, tx)));
        settle(&mut runtime);
        assert_eq!(runtime.shared_window_keys(), ["test"]);

        runtime.update(|root, _| close(root, "test"));
        settle(&mut runtime);
        assert!(runtime.shared_window_keys().is_empty());
        assert!(!is_open(&runtime.state, "test"));
    }

    #[test]
    fn every_window_draws_closes_on_cmd_w_and_quits_on_cmd_q() {
        let mut runtime = Fixture::new().runtime();
        runtime.update(|root, tx| assert!(open(root, tx)));
        settle(&mut runtime);

        let drawn = runtime.with_window("test", |window| {
            window.frame(0.0);
            window.find("test-body").is_some()
        });
        assert_eq!(drawn, Some(true));

        // Keys are handled in the next frame.
        runtime.with_window("test", |window| {
            window.key(command('w'));
            window.frame(1.0 / 60.0);
        });
        settle(&mut runtime);
        assert!(runtime.shared_window_keys().is_empty());
        assert!(!is_open(&runtime.state, "test"));

        runtime.update(|root, tx| assert!(open(root, tx)));
        settle(&mut runtime);
        let request = runtime.with_window("test", |window| {
            window.key(command('q'));
            window.frame(1.0 / 60.0);
            window.take_shell_request()
        });
        assert_eq!(request, Some(Some(Shell::Quit)));
        assert!(runtime.state.is_shut_down());
    }
}

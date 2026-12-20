//! Pick window under headless runtimes: `Root` on a [`Fixture`] and one
//! runtime per display's [`Panel`]. A fixture's overlay handles never
//! connect, so [`Rig::sync`] hands each panel the scene its handle would
//! have, and [`Rig::hidden`] is a panel's `after_hidden`.

use std::time::Instant;

use rune::rune_json::Value;
use rune::{Mods, Runtime};

use super::*;
use crate::app::test::{Fixture, settle};
use crate::windows::overlay::test::{press, runtime};

const FRAME: f64 = 1.0 / 60.0;

const DISPLAY: Rect = Rect {
    x: 0.0,
    y: 0.0,
    width: 1200.0,
    height: 800.0,
};

/// A second display to the right of [`DISPLAY`], smaller and lower.
const RIGHT: Rect = Rect {
    x: 1200.0,
    y: 100.0,
    width: 1000.0,
    height: 700.0,
};

fn display(bounds: Rect, number: u32) -> Display {
    Display {
        bounds,
        work_area: bounds,
        number,
    }
}

fn one() -> Vec<Display> {
    vec![display(DISPLAY, 1)]
}

fn two() -> Vec<Display> {
    vec![display(DISPLAY, 1), display(RIGHT, 2)]
}

/// Front to back.
fn windows() -> Vec<WindowInfo> {
    vec![
        WindowInfo {
            id: 1,
            pid: 1,
            app_name: "Notes".into(),
            title: "Release checklist".into(),
            bounds: Rect::new(700.0, 100.0, 420.0, 520.0),
        },
        WindowInfo {
            id: 2,
            pid: 2,
            app_name: "Paper".into(),
            title: "Landing · v3".into(),
            // Partly off the display's left edge.
            bounds: Rect::new(-200.0, 84.0, 900.0, 600.0),
        },
    ]
}

/// Where the HUD was when Pick window was chosen.
fn place() -> Place {
    Place {
        bounds: DISPLAY,
        display: 1,
        centre: (640.0, 380.0),
    }
}

struct Rig {
    app: Runtime<Root>,
    /// One per display; the first has the keys.
    panels: Vec<Runtime<Panel>>,
}

impl Rig {
    /// Pick window over `displays` once its window list has arrived.
    fn open(displays: Vec<Display>, pointer: Option<(f64, f64)>) -> Self {
        Self::with_windows(displays, pointer, windows())
    }

    fn with_windows(
        displays: Vec<Display>,
        pointer: Option<(f64, f64)>,
        windows: Vec<WindowInfo>,
    ) -> Self {
        let mut app = Fixture::new().runtime();
        let sizes: Vec<(f32, f32)> = displays
            .iter()
            .map(|display| (display.bounds.width as f32, display.bounds.height as f32))
            .collect();
        let panels = sizes
            .iter()
            .enumerate()
            .map(|(index, size)| {
                let mut panel = runtime(Panel::new(app.state.app.clone(), index), view, *size);
                // Keys go the way the overlay's do: to `on_key` first.
                panel.on_key = Some(on_key);
                panel
            })
            .collect();
        app.update(move |root, _| {
            let request = show(
                root,
                Opening {
                    place: place(),
                    pick: Pick::new(displays, pointer),
                    keys: Some(0),
                },
            );
            set_snapshot(
                root,
                request,
                Snapshot {
                    windows,
                    focused_id: Some(2),
                },
            );
        });
        let mut rig = Self { app, panels };
        rig.sync();
        rig
    }

    fn state(&self) -> &State {
        &self.app.state.windows.pick
    }

    fn request(&self) -> u64 {
        self.state().requests
    }

    /// Runs what the panels reported in `Root`, then hands every panel the
    /// scene its handle would have.
    fn sync(&mut self) {
        self.app.frame(FRAME);
        let slots = &self.app.state.windows.pick.panels;
        for (slot, panel) in slots.iter().zip(&mut self.panels) {
            if let Some(scene) = slot.shown.clone()
                && panel.state.scene.as_ref() != Some(&scene)
            {
                panel.update(move |panel, _| panel.show(scene));
            }
            panel.frame(FRAME);
        }
    }

    fn highlighted(&self) -> Option<u32> {
        let open = self.state().open.as_ref()?;
        open.pick.picker.highlighted().map(|window| window.id)
    }

    fn scene(&self, panel: usize) -> &Scene {
        self.panels[panel].state.scene.as_ref().unwrap()
    }

    /// Where `key` is drawn on a panel, in its points.
    fn frame(&self, panel: usize, key: &str) -> Option<[f32; 4]> {
        self.panels[panel].presented(key).map(|(frame, _)| frame)
    }

    fn hover(&mut self, panel: usize, at: (f32, f32)) {
        self.panels[panel].pointer_move(at.0, at.1);
        self.panels[panel].frame(FRAME);
        self.sync();
    }

    fn click(&mut self, panel: usize, at: (f32, f32)) {
        let runtime = &mut self.panels[panel];
        runtime.pointer_move(at.0, at.1);
        runtime.pointer_down(at.0, at.1);
        runtime.frame(FRAME);
        runtime.pointer_up(at.0, at.1);
        runtime.frame(FRAME);
        self.sync();
    }

    /// A key on the panel that has the keys, through the runtime: what the
    /// overlay's `on_key` does not take goes on to focus traversal.
    fn press(&mut self, key: Key, shift: bool) {
        self.panels[0].key(KeyEvent {
            key,
            mods: Mods {
                shift,
                ..Mods::default()
            },
        });
        self.panels[0].frame(FRAME);
        self.sync();
    }

    /// A panel's `after_hidden`: its fade is over and it is off screen.
    fn hidden(&mut self, panel: usize) {
        let request = self.scene(panel).request;
        self.panels[panel].update(move |panel, _| panel.hidden(request));
        self.panels[panel].frame(FRAME);
        self.app.frame(FRAME);
    }

    fn fading(&self) -> bool {
        self.state().open.is_none() && self.state().panels.iter().all(|slot| slot.shown.is_none())
    }

    fn notes(&self) -> &[String] {
        &self.app.state.test_notes
    }
}

fn ran(step: Step) -> Vec<String> {
    vec![format!("{step:?}")]
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.5
}

fn centre(frame: [f32; 4]) -> (f32, f32) {
    (frame[0] + frame[2] / 2.0, frame[1] + frame[3] / 2.0)
}

#[test]
fn outlines_and_labels_the_window_under_the_pointer() {
    let rig = Rig::open(one(), Some((900.0, 300.0)));
    assert_eq!(rig.highlighted(), Some(1));

    let line = rig.frame(0, "outline-line").unwrap();
    assert_eq!(line, [698.0, 98.0, 424.0, 524.0]);
    let glow = rig.frame(0, "outline-glow").unwrap();
    assert_eq!(glow, [693.0, 93.0, 434.0, 534.0]);

    let label = rig.frame(0, "label").unwrap();
    assert!(close(label[3], LABEL_HEIGHT));
    assert!(close(centre(label).0, 910.0) && close(centre(label).1, 360.0));

    let legend = rig.frame(0, "legend").unwrap();
    assert!(close(legend[3], LEGEND_HEIGHT));
    assert!(close(centre(legend).0, 600.0));
    assert!(close(legend[1] + legend[3], 800.0 - LEGEND_BOTTOM));

    // The dim covers the display; the window is cut out of it.
    assert_eq!(rig.frame(0, "dim").unwrap(), [0.0, 0.0, 1200.0, 800.0]);
    assert_eq!(rig.scene(0).hole, Some(windows()[0].bounds));
}

/// Everything a panel says to assistive technology, in order.
fn said(panel: &Runtime<Panel>) -> Vec<String> {
    fn collect(node: &Value, said: &mut Vec<String>) {
        said.extend(node.get("name").and_then(Value::as_str).map(str::to_owned));
        let children = node.get("children").and_then(Value::as_array);
        for child in children.into_iter().flatten() {
            collect(child, said);
        }
    }
    let mut said = Vec::new();
    collect(&panel.accessibility_json(), &mut said);
    said
}

#[test]
fn the_label_names_the_app_and_the_window_in_pixels() {
    let rig = Rig::open(one(), Some((900.0, 300.0)));
    let said = said(&rig.panels[0]);
    // The fixture runtime is at Retina scale.
    for copy in [
        "Notes",
        "Release checklist · 840 × 1040",
        "Click",
        "Capture",
        "⇥",
        "Next window",
        "Esc",
        "Back",
    ] {
        assert!(said.iter().any(|name| name == copy), "{copy}: {said:?}");
    }
}

#[test]
fn the_label_centres_on_the_visible_part_of_the_window() {
    let rig = Rig::open(one(), Some((100.0, 300.0)));
    assert_eq!(rig.highlighted(), Some(2));
    let label = rig.frame(0, "label").unwrap();
    // 700 pt of the window are on screen, from x 0.
    assert!(close(centre(label).0, 350.0) && close(centre(label).1, 384.0));
    // The outline follows the whole window, past the display's edge.
    assert_eq!(
        rig.frame(0, "outline-line").unwrap(),
        [-202.0, 82.0, 904.0, 604.0]
    );
}

#[test]
fn nothing_is_outlined_over_the_desktop() {
    let mut rig = Rig::open(one(), Some((1150.0, 750.0)));
    assert_eq!(rig.highlighted(), None);
    assert!(rig.frame(0, "outline-line").is_none());
    assert!(rig.frame(0, "label").is_none());
    assert!(rig.frame(0, "legend").is_some());
    assert_eq!(rig.scene(0).hole, None);

    // A click on the desktop does nothing, and neither does Return.
    rig.click(0, (1150.0, 750.0));
    rig.press(Key::Enter, false);
    settle(&mut rig.app);
    assert!(rig.state().open.is_some());
    assert!(rig.state().ending.is_none());
    assert!(rig.notes().is_empty());
}

#[test]
fn moving_the_pointer_and_tab_change_the_highlight() {
    let mut rig = Rig::open(one(), None);
    assert_eq!(rig.highlighted(), None);
    rig.hover(0, (100.0, 300.0));
    assert_eq!(rig.highlighted(), Some(2));
    rig.press(Key::Tab, false);
    assert_eq!(rig.highlighted(), Some(1), "wraps to the front");
    assert!(rig.frame(0, "label").is_some());
    assert_eq!(
        rig.frame(0, "outline-line").unwrap(),
        [698.0, 98.0, 424.0, 524.0]
    );
}

#[test]
fn tab_and_shift_tab_walk_the_windows_front_to_back_and_back() {
    let mut rig = Rig::open(one(), None);
    // From nothing, ⇥ starts at the front and ⇧⇥ at the back.
    rig.press(Key::Tab, false);
    assert_eq!(rig.highlighted(), Some(1));
    rig.press(Key::Tab, false);
    assert_eq!(rig.highlighted(), Some(2));
    rig.press(Key::Tab, false);
    assert_eq!(rig.highlighted(), Some(1), "wraps");
    rig.press(Key::Tab, true);
    assert_eq!(rig.highlighted(), Some(2), "and back");
    rig.press(Key::Tab, true);
    assert_eq!(rig.highlighted(), Some(1));

    let mut rig = Rig::open(one(), None);
    rig.press(Key::Tab, true);
    assert_eq!(rig.highlighted(), Some(2));

    // Moving within the window ⇥ chose keeps it; another window takes over.
    rig.hover(0, (900.0, 300.0));
    assert_eq!(rig.highlighted(), Some(1));
    rig.press(Key::Tab, false);
    assert_eq!(rig.highlighted(), Some(2));
    rig.hover(0, (902.0, 300.0));
    assert_eq!(rig.highlighted(), Some(2));
    rig.hover(0, (1150.0, 750.0));
    assert_eq!(rig.highlighted(), None);
}

#[test]
fn only_its_own_keys_are_the_overlays() {
    let mut rig = Rig::open(one(), Some((900.0, 300.0)));
    for key in [
        Key::Text("a".into()),
        Key::Text("3".into()),
        Key::Left,
        Key::Backspace,
    ] {
        assert!(!press(&mut rig.panels[0], on_key, key));
    }
    rig.sync();
    assert_eq!(rig.highlighted(), Some(1));
    assert!(rig.state().open.is_some());

    for key in [Key::Tab, Key::Enter, Key::Escape] {
        let mut rig = Rig::open(one(), Some((900.0, 300.0)));
        assert!(press(&mut rig.panels[0], on_key, key));
    }
}

#[test]
fn a_click_captures_once_the_overlays_are_off_screen() {
    let mut rig = Rig::open(one(), None);
    rig.hover(0, (900.0, 300.0));
    rig.click(0, (900.0, 300.0));
    assert!(rig.fading(), "the overlays fade out first");
    assert!(rig.notes().is_empty());
    assert!(
        is_open(&rig.app.state),
        "the shortcut is still Pick window's"
    );
    assert_eq!(rig.app.state.jobs(), 0);

    // The panel is off screen: the window server gets AFTER_CLOSE.
    let hidden = Instant::now();
    rig.hidden(0);
    assert!(rig.notes().is_empty());
    assert_eq!(rig.app.state.jobs(), 1);
    assert!(rig.panels[0].state.scene.is_none(), "nothing left to draw");
    settle(&mut rig.app);
    assert!(hidden.elapsed() >= AFTER_CLOSE);
    assert_eq!(
        rig.notes(),
        ran(Step::Capture(WindowTarget::Chosen(windows()[0].clone())))
    );
    assert!(!is_open(&rig.app.state));

    // A late or repeated report runs nothing more.
    let request = rig.request();
    rig.panels[0].update(move |panel, _| panel.hidden(request));
    settle(&mut rig.app);
    assert_eq!(rig.notes().len(), 1);
}

#[test]
fn a_press_captures_before_the_button_is_let_go_and_through_the_label() {
    // ⇥ highlights the front window; the pointer has not been anywhere.
    let mut rig = Rig::open(one(), None);
    rig.press(Key::Tab, false);
    assert_eq!(rig.highlighted(), Some(1));
    // The label is over the window's middle: a press on it is a press on
    // the window.
    let label = centre(rig.frame(0, "label").unwrap());
    rig.panels[0].pointer_down(label.0, label.1);
    rig.panels[0].frame(FRAME);
    rig.sync();
    assert!(rig.fading());
    rig.hidden(0);
    settle(&mut rig.app);
    assert_eq!(
        rig.notes(),
        ran(Step::Capture(WindowTarget::Chosen(windows()[0].clone())))
    );
}

#[test]
fn a_click_captures_what_tab_chose_wherever_the_pointer_is() {
    let mut rig = Rig::open(one(), Some((1150.0, 750.0)));
    rig.press(Key::Tab, false);
    rig.press(Key::Tab, false);
    assert_eq!(rig.highlighted(), Some(2));
    // Over the desktop, where a click alone would do nothing.
    rig.click(0, (1150.0, 750.0));
    assert!(rig.fading());
    rig.hidden(0);
    settle(&mut rig.app);
    assert_eq!(
        rig.notes(),
        ran(Step::Capture(WindowTarget::Chosen(windows()[1].clone())))
    );
}

#[test]
fn return_captures_the_highlighted_window() {
    let mut rig = Rig::open(one(), None);
    rig.press(Key::Enter, false);
    assert!(rig.state().open.is_some(), "nothing is highlighted yet");
    rig.press(Key::Tab, false);
    rig.press(Key::Tab, false);
    rig.press(Key::Enter, false);
    assert!(rig.fading());
    assert!(rig.notes().is_empty());
    rig.hidden(0);
    assert!(rig.notes().is_empty(), "not before AFTER_CLOSE");
    settle(&mut rig.app);
    assert_eq!(
        rig.notes(),
        ran(Step::Capture(WindowTarget::Chosen(windows()[1].clone())))
    );
}

#[test]
fn a_capture_waits_for_every_display() {
    let mut rig = Rig::open(two(), Some((900.0, 300.0)));
    rig.press(Key::Enter, false);
    assert!(rig.fading());
    assert_eq!(rig.state().ending.as_ref().unwrap().waiting, [0, 1]);

    rig.hidden(1);
    settle(&mut rig.app);
    assert!(rig.notes().is_empty(), "the first display still shows its");
    assert_eq!(rig.app.state.jobs(), 0);
    // The same panel twice is still one panel.
    let request = rig.request();
    rig.panels[1].update(move |panel, _| panel.hidden(request));
    settle(&mut rig.app);
    assert!(rig.notes().is_empty());

    rig.hidden(0);
    assert!(rig.notes().is_empty());
    assert_eq!(rig.app.state.jobs(), 1);
    settle(&mut rig.app);
    assert_eq!(
        rig.notes(),
        ran(Step::Capture(WindowTarget::Chosen(windows()[0].clone())))
    );
}

#[test]
fn escape_goes_back_to_the_hud_where_it_was() {
    let mut rig = Rig::open(two(), Some((900.0, 300.0)));
    rig.press(Key::Escape, false);
    assert!(rig.fading());
    assert!(rig.notes().is_empty(), "the overlays fade out first");
    rig.hidden(0);
    assert!(rig.notes().is_empty());
    rig.hidden(1);
    // No capture follows, so nothing waits for the window server.
    assert_eq!(
        rig.notes(),
        ran(Step::Reopen {
            place: place(),
            // The HUD comes back aiming at the focused window, not the
            // highlighted one.
            focused: Some(windows()[1].clone()),
        })
    );
    assert!(!is_open(&rig.app.state));
    // The ring is open again: the shortcut closes it, as it does a ring.
    rig.app.update(hud::toggle);
    settle(&mut rig.app);
    assert!(!is_open(&rig.app.state));
    assert_eq!(rig.notes().len(), 1);
}

#[test]
fn the_hud_shortcut_dismisses() {
    let mut rig = Rig::open(two(), Some((900.0, 300.0)));
    assert!(is_open(&rig.app.state));
    rig.app.update(hud::toggle);
    rig.sync();
    assert!(rig.fading());
    // Nothing follows, so nothing waits for the panels.
    assert!(!is_open(&rig.app.state));
    rig.hidden(0);
    rig.hidden(1);
    settle(&mut rig.app);
    assert!(!is_open(&rig.app.state));
    assert!(rig.notes().is_empty(), "no capture and no ring");
}

#[test]
fn the_keys_go_to_the_pointers_display() {
    assert_eq!(key_panel(&two(), Some((900.0, 300.0))), 0);
    assert_eq!(key_panel(&two(), Some((1500.0, 300.0))), 1);
    // Between displays (above the lower, right one): the nearest.
    assert_eq!(key_panel(&two(), Some((1900.0, 40.0))), 1);
    // The pointer could not be read: some panel still has to hear Esc.
    assert_eq!(key_panel(&two(), None), 0);
}

#[test]
fn the_hud_shortcut_drops_a_capture_that_has_not_started() {
    // While the overlays fade.
    let mut rig = Rig::open(one(), Some((900.0, 300.0)));
    rig.press(Key::Enter, false);
    rig.app.update(hud::toggle);
    assert!(!is_open(&rig.app.state));
    rig.hidden(0);
    settle(&mut rig.app);
    assert!(rig.notes().is_empty());

    // While the window server drops them.
    let mut rig = Rig::open(one(), Some((900.0, 300.0)));
    rig.press(Key::Enter, false);
    rig.hidden(0);
    assert_eq!(rig.app.state.jobs(), 1);
    rig.app.update(hud::toggle);
    settle(&mut rig.app);
    assert!(rig.notes().is_empty());
    assert!(!is_open(&rig.app.state));

    // And an Esc on its way back to the ring.
    let mut rig = Rig::open(one(), Some((900.0, 300.0)));
    rig.press(Key::Escape, false);
    rig.app.update(hud::toggle);
    rig.hidden(0);
    settle(&mut rig.app);
    assert!(rig.notes().is_empty());
}

#[test]
fn opening_over_an_open_pick_does_nothing() {
    let mut rig = Rig::open(one(), Some((900.0, 300.0)));
    let request = rig.request();
    rig.app.update(|root, tx| open(root, place(), tx));
    settle(&mut rig.app);
    assert_eq!(rig.request(), request);
    assert_eq!(rig.highlighted(), Some(1));
    // Nor over one that is ending.
    rig.press(Key::Enter, false);
    rig.app.update(|root, tx| open(root, place(), tx));
    assert_eq!(rig.request(), request);
    assert!(rig.state().open.is_none());
}

#[test]
fn reports_from_a_pick_that_ended_are_ignored() {
    let mut rig = Rig::open(one(), Some((1150.0, 750.0)));
    let old = rig.request();
    rig.press(Key::Escape, false);
    assert!(rig.fading());

    // Another pick, before the first one's panel said it had gone.
    rig.app.update(|root, _| {
        let request = show(
            root,
            Opening {
                place: place(),
                pick: Pick::new(one(), None),
                keys: Some(0),
            },
        );
        set_snapshot(
            root,
            request,
            Snapshot {
                windows: windows(),
                focused_id: None,
            },
        );
    });
    let new = rig.request();
    assert_ne!(old, new);

    // The panel still holds the old scene: what it reports is the old pick's.
    assert_eq!(rig.scene(0).request, old);
    let panel = &mut rig.panels[0];
    panel.pointer_move(900.0, 300.0);
    panel.frame(FRAME);
    panel.pointer_down(900.0, 300.0);
    panel.frame(FRAME);
    panel.pointer_up(900.0, 300.0);
    assert!(press(panel, on_key, Key::Tab));
    assert!(press(panel, on_key, Key::Enter));
    assert!(press(panel, on_key, Key::Escape));
    panel.update(move |panel, _| panel.hidden(old));
    rig.app.update(move |root, _| {
        set_snapshot(root, old, Snapshot::default());
        displays_changed(root, old, &[]);
        finish(root, old, Outcome::Dismiss);
    });
    settle(&mut rig.app);

    assert!(rig.notes().is_empty(), "the old Esc reopens no ring");
    let open = rig.state().open.as_ref().unwrap();
    assert_eq!(open.id, new);
    assert_eq!(open.pick.picker.windows().len(), 2);
    assert_eq!(rig.highlighted(), None);
    assert!(rig.state().ending.is_none());

    // The new scene reaches the panel and its reports count again.
    rig.sync();
    assert_eq!(rig.scene(0).request, new);
    rig.hover(0, (900.0, 300.0));
    assert_eq!(rig.highlighted(), Some(1));
}

/// A window on both displays: 200 pt of its width on the left one, 400 pt
/// on the right one.
fn spanning() -> WindowInfo {
    WindowInfo {
        id: 7,
        pid: 7,
        app_name: "Figma".into(),
        title: "Board".into(),
        bounds: Rect::new(1000.0, 200.0, 600.0, 400.0),
    }
}

#[test]
fn a_window_on_two_displays_is_cut_out_of_both_and_labelled_on_one() {
    let rig = Rig::with_windows(two(), Some((1100.0, 300.0)), vec![spanning()]);
    assert_eq!(rig.highlighted(), Some(7));

    // Each panel in its own points: the right display starts at (1200, 100).
    assert_eq!(
        rig.scene(0).hole,
        Some(Rect::new(1000.0, 200.0, 600.0, 400.0))
    );
    assert_eq!(
        rig.scene(1).hole,
        Some(Rect::new(-200.0, 100.0, 600.0, 400.0))
    );
    assert_eq!(
        rig.frame(0, "outline-line").unwrap(),
        [998.0, 198.0, 604.0, 404.0]
    );
    assert_eq!(
        rig.frame(1, "outline-line").unwrap(),
        [-202.0, 98.0, 604.0, 404.0]
    );

    // The label is on the display showing most of the window, in the middle
    // of what that display shows of it; the legend is where the pointer is.
    assert!(rig.frame(0, "label").is_none());
    let label = rig.frame(1, "label").unwrap();
    assert!(close(centre(label).0, 200.0) && close(centre(label).1, 300.0));
    assert!(rig.frame(0, "legend").is_some());
    assert!(rig.frame(1, "legend").is_none());
}

#[test]
fn the_label_goes_where_most_of_the_window_is() {
    // 500 of its 600 pt on the left display.
    let mut window = spanning();
    window.bounds = Rect::new(700.0, 200.0, 600.0, 400.0);
    let rig = Rig::with_windows(two(), Some((1250.0, 300.0)), vec![window]);
    assert_eq!(rig.highlighted(), Some(7));
    let label = rig.frame(0, "label").unwrap();
    assert!(close(centre(label).0, 950.0) && close(centre(label).1, 400.0));
    assert!(rig.frame(1, "label").is_none());
    // The pointer is on the right display: its legend is there.
    assert!(rig.frame(0, "legend").is_none());
    let legend = rig.frame(1, "legend").unwrap();
    assert!(close(centre(legend).0, 500.0));
    assert!(close(legend[1] + legend[3], 700.0 - LEGEND_BOTTOM));
}

#[test]
fn a_window_on_one_display_leaves_the_other_dimmed_whole() {
    let rig = Rig::open(two(), Some((900.0, 300.0)));
    assert_eq!(rig.highlighted(), Some(1));
    assert!(rig.frame(0, "outline-line").is_some());
    assert_eq!(rig.scene(1).hole, None);
    assert!(rig.frame(1, "outline-line").is_none());
    assert!(rig.frame(1, "label").is_none());
    assert_eq!(rig.frame(1, "dim").unwrap(), [0.0, 0.0, 1000.0, 700.0]);
}

#[test]
fn every_display_shows_the_same_pick() {
    let safari = WindowInfo {
        id: 3,
        pid: 3,
        app_name: "Safari".into(),
        title: "ss — GitHub".into(),
        bounds: Rect::new(1400.0, 200.0, 600.0, 400.0),
    };
    let mut windows = windows();
    windows.push(safari.clone());
    let mut rig = Rig::with_windows(two(), Some((900.0, 300.0)), windows);
    assert_eq!(rig.highlighted(), Some(1));
    assert!(rig.scene(0).legend && !rig.scene(1).legend);

    // The pointer on the second display, in that panel's points.
    rig.hover(1, (500.0, 300.0));
    assert_eq!(rig.highlighted(), Some(3), "(1700, 400) in global points");
    assert_eq!(rig.scene(0).hole, None);
    assert_eq!(
        rig.scene(1).hole,
        Some(Rect::new(200.0, 100.0, 600.0, 400.0))
    );
    assert!(rig.frame(0, "outline-line").is_none());
    assert!(rig.frame(1, "label").is_some());
    assert!(!rig.scene(0).legend && rig.scene(1).legend);
    assert!(rig.frame(0, "legend").is_none());

    // Over the second display's desktop: its legend stays, nothing is cut.
    rig.hover(1, (50.0, 650.0));
    assert_eq!(rig.highlighted(), None);
    assert!(rig.scene(1).legend);
    assert_eq!(rig.scene(1).hole, None);

    // The keys are the first panel's, and what they choose shows on both.
    rig.press(Key::Tab, true);
    assert_eq!(rig.highlighted(), Some(3));
    assert!(rig.frame(1, "outline-line").is_some());
    rig.press(Key::Tab, false);
    assert_eq!(rig.highlighted(), Some(1));
    assert!(rig.frame(0, "outline-line").is_some());
    assert!(rig.frame(1, "outline-line").is_none());
    assert!(rig.scene(1).legend, "the pointer has not moved");

    // A click on the second display captures the window under it.
    rig.hover(1, (500.0, 300.0));
    assert_eq!(rig.highlighted(), Some(3));
    rig.click(1, (500.0, 300.0));
    assert!(rig.fading());
    rig.hidden(0);
    rig.hidden(1);
    settle(&mut rig.app);
    assert_eq!(
        rig.notes(),
        ran(Step::Capture(WindowTarget::Chosen(safari)))
    );
}

#[test]
fn only_the_scenes_that_changed_are_sent() {
    let mut rig = Rig::open(two(), Some((900.0, 300.0)));
    let before = rig.scene(1).clone();
    // Tab moves the hole on the first display only.
    rig.press(Key::Tab, false);
    assert_eq!(rig.highlighted(), Some(2));
    assert_eq!(rig.scene(1), &before);
    assert_ne!(rig.scene(0).hole, Some(windows()[0].bounds));
    // A move inside the same window changes nothing anywhere.
    let shown: Vec<Option<Scene>> = rig.state().panels.iter().map(|s| s.shown.clone()).collect();
    rig.hover(0, (120.0, 320.0));
    rig.hover(0, (130.0, 330.0));
    let now: Vec<Option<Scene>> = rig.state().panels.iter().map(|s| s.shown.clone()).collect();
    assert_eq!(shown, now);
}

#[test]
fn with_no_windows_there_is_only_the_dim_and_the_legend() {
    let mut rig = Rig::with_windows(two(), Some((900.0, 300.0)), Vec::new());
    assert_eq!(rig.highlighted(), None);
    for panel in 0..2 {
        assert_eq!(rig.scene(panel).hole, None);
        assert!(rig.frame(panel, "outline").is_none());
        assert!(rig.frame(panel, "label").is_none());
        assert!(rig.frame(panel, "dim").is_some());
    }
    assert!(rig.frame(0, "legend").is_some());
    assert!(rig.frame(1, "legend").is_none());

    // Nothing to walk and nothing to capture.
    rig.press(Key::Tab, false);
    rig.press(Key::Tab, true);
    rig.press(Key::Enter, false);
    rig.click(0, (900.0, 300.0));
    settle(&mut rig.app);
    assert_eq!(rig.highlighted(), None);
    assert!(rig.state().open.is_some());

    // Esc still goes back, to a ring with no window to aim at.
    rig.press(Key::Escape, false);
    rig.hidden(0);
    rig.hidden(1);
    assert_eq!(
        rig.notes(),
        ran(Step::Reopen {
            place: place(),
            focused: None,
        })
    );
}

#[test]
fn before_the_window_list_arrives_the_displays_are_dimmed() {
    let mut app = Fixture::new().runtime();
    app.update(|root, _| {
        show(
            root,
            Opening {
                place: place(),
                pick: Pick::new(two(), Some((1500.0, 300.0))),
                keys: Some(1),
            },
        );
    });
    let state = &app.state.windows.pick;
    assert_eq!(state.panels.len(), 2);
    let scenes: Vec<&Scene> = state
        .panels
        .iter()
        .map(|slot| slot.shown.as_ref().unwrap())
        .collect();
    assert!(scenes.iter().all(|scene| scene.hole.is_none()));
    assert_eq!(scenes[0].origin, (0.0, 0.0));
    assert_eq!(scenes[1].origin, (1200.0, 100.0));
    assert!(
        !scenes[0].legend && scenes[1].legend,
        "the pointer's display"
    );

    // A pick over fewer displays leaves the spare panel hidden.
    app.update(|root, _| {
        root.windows.pick.open = None;
        show(
            root,
            Opening {
                place: place(),
                pick: Pick::new(one(), None),
                keys: Some(0),
            },
        );
    });
    let state = &app.state.windows.pick;
    assert_eq!(state.panels.len(), 2, "panels are kept, not closed");
    assert!(state.panels[0].shown.is_some());
    assert!(state.panels[1].shown.is_none());
    // With no pointer the legend is on the first display.
    assert!(state.panels[0].shown.as_ref().unwrap().legend);
}

#[test]
fn the_glass_is_the_label_and_the_legend() {
    let rig = Rig::open(one(), Some((900.0, 300.0)));
    let panel = &rig.panels[0];
    let glass: Vec<([f32; 4], f32)> = panel
        .system_materials()
        .iter()
        .map(|draw| {
            let (rect, radius) = draw.points(panel.window_scale());
            (rect.map(|side| side as f32), radius as f32)
        })
        .collect();
    assert_eq!(glass.len(), 2, "{glass:?}");
    // The material is on whole pixels: within half a point of the element,
    // whose width follows its text.
    let near = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 0.5);
    let (label, legend) = (
        rig.frame(0, "label").unwrap(),
        rig.frame(0, "legend").unwrap(),
    );
    assert!(near(glass[0].0, label), "{glass:?} {label:?}");
    assert_eq!(glass[0].1, LABEL_HEIGHT / 2.0);
    assert!(near(glass[1].0, legend), "{glass:?} {legend:?}");
    assert_eq!(glass[1].1, LEGEND_HEIGHT / 2.0);

    // Over the desktop only the legend is left.
    let rig = Rig::open(one(), Some((1150.0, 750.0)));
    assert_eq!(rig.panels[0].system_materials().len(), 1);
}

#[test]
fn the_icon_is_a_placeholder_until_it_arrives() {
    let mut rig = Rig::open(one(), Some((900.0, 300.0)));
    // Every app in the list was asked for once.
    let mut asked: Vec<i32> = rig.state().icons.keys().copied().collect();
    asked.sort_unstable();
    assert_eq!(asked, [1, 2]);
    assert!(rig.scene(0).label.as_ref().unwrap().icon.is_none());
    assert!(rig.panels[0].state.icon.is_none());
    let placeholder = rig.frame(0, "label-icon").unwrap();
    assert_eq!((placeholder[2], placeholder[3]), (ICON_SIZE, ICON_SIZE));

    let icon = Rgba {
        width: 2,
        height: 2,
        pixels: vec![255; 16].into(),
    };
    // An app without an icon keeps the placeholder.
    rig.app.update(|root, _| icon_loaded(root, 1, None));
    rig.sync();
    assert!(rig.panels[0].state.icon.is_none());
    let arrived = icon.clone();
    rig.app
        .update(move |root, _| icon_loaded(root, 1, Some(arrived)));
    rig.sync();
    assert_eq!(
        rig.scene(0).label.as_ref().unwrap().icon,
        Some(icon.clone())
    );
    let uploaded = rig.panels[0].state.icon.as_ref().unwrap().0.clone();
    assert!(Arc::ptr_eq(&uploaded, &icon.pixels));
    // The icon takes the placeholder's place, and nothing else moves.
    assert_eq!(rig.frame(0, "label-icon").unwrap(), placeholder);

    // Another window of another app: its icon has not arrived.
    rig.press(Key::Tab, false);
    assert_eq!(rig.highlighted(), Some(2));
    assert!(rig.panels[0].state.icon.is_none());
    // Back: the same image is not asked for again.
    rig.press(Key::Tab, false);
    assert!(rig.panels[0].state.icon.is_some());
    assert_eq!(rig.state().icons.len(), 2);
}

#[test]
fn a_change_of_displays_dismisses() {
    let mut rig = Rig::open(two(), Some((900.0, 300.0)));
    let request = rig.request();
    // The same displays, reported again (a wake, a resolution check).
    rig.app
        .update(move |root, _| displays_changed(root, request, &two()));
    assert!(rig.state().open.is_some());

    // One was unplugged.
    rig.app
        .update(move |root, _| displays_changed(root, request, &one()));
    assert!(rig.fading());
    rig.hidden(0);
    rig.hidden(1);
    settle(&mut rig.app);
    assert!(!is_open(&rig.app.state));
    assert!(rig.notes().is_empty());

    // One was moved.
    let mut rig = Rig::open(two(), None);
    let request = rig.request();
    let mut moved = two();
    moved[1].bounds.y = 0.0;
    rig.app
        .update(move |root, _| displays_changed(root, request, &moved));
    assert!(rig.fading());
}

#[test]
fn command_q_quits() {
    let mut rig = Rig::open(one(), Some((900.0, 300.0)));
    assert!(press(&mut rig.panels[0], on_key, Key::Command('q')));
    settle(&mut rig.app);
    assert!(rig.app.state.is_shut_down());
    assert!(rig.notes().is_empty());
}

#[test]
fn the_preview_draws_fixture_windows_and_ends_on_a_click() {
    let mut app = Fixture::new().runtime();
    let mut options = Options::none();
    options.hover = Some("2".into());
    let surface = preview(&mut app.state, &options).unwrap();
    assert!(matches!(
        surface,
        Surface::Overlay {
            name: NAME,
            display: PREVIEW_DISPLAY
        }
    ));
    assert_eq!(PREVIEW_DISPLAY, (1280.0, 800.0));
    assert_eq!(app.state.jobs(), 0, "nothing is fetched behind the picture");
    let state = &app.state.windows.pick;
    assert_eq!(state.panels.len(), 1);
    let scene = state.panels[0].shown.clone().unwrap();
    assert!(scene.preview && scene.legend);
    assert_eq!(scene.fixtures.len(), 3);
    assert_eq!(scene.fixtures[2].title, "Release checklist", "front last");
    assert_eq!(scene.hole, Some(Rect::new(150.0, 84.0, 900.0, 600.0)));
    assert_eq!(scene.label.as_ref().unwrap().window.app_name, "Preview");

    // What the preview's panel draws on the headless display.
    let draw = |scene: Scene, size: (f32, f32)| {
        let mut panel = Panel::new(app.state.app.clone(), 0);
        panel.show(scene);
        runtime(panel, view, size)
    };
    let mut panel = draw(scene.clone(), PREVIEW_DISPLAY);
    let frame = |panel: &Runtime<Panel>, key: &str| panel.presented(key).unwrap().0;
    assert_eq!(frame(&panel, "pick"), [0.0, 0.0, 1280.0, 800.0]);
    assert_eq!(frame(&panel, "outline-line"), [148.0, 82.0, 904.0, 604.0]);
    let label = frame(&panel, "label");
    assert!(close(centre(label).0, 600.0) && close(centre(label).1, 384.0));
    // GPUI's stand-in for the glass had a 1 pt border that took room.
    assert!(close(label[3], LABEL_HEIGHT));
    let legend = frame(&panel, "legend");
    assert!(close(centre(legend).0, 640.0));
    assert!(close(legend[1] + legend[3], 800.0 - LEGEND_BOTTOM));
    assert!(
        panel.system_materials().is_empty(),
        "the stand-in is drawn, over the fixture windows"
    );

    // On a real display the fixture display stays in the middle.
    let wide = draw(scene, (1920.0, 1080.0));
    assert_eq!(frame(&wide, "pick"), [320.0, 140.0, 1280.0, 800.0]);
    assert_eq!(frame(&wide, "outline-line"), [468.0, 222.0, 904.0, 604.0]);

    // Nothing is captured: any click ends the preview.
    panel.pointer_move(600.0, 300.0);
    panel.pointer_down(600.0, 300.0);
    panel.frame(FRAME);
    panel.pointer_up(600.0, 300.0);
    panel.frame(FRAME);
    app.frame(FRAME);
    assert!(app.state.windows.pick.ending.is_none());
    settle(&mut app);
    assert!(app.state.is_shut_down());
    assert!(app.state.test_notes.is_empty());
}

#[test]
fn the_preview_flags_choose_the_fixture_window() {
    let highlighted = |hover: Option<&str>, no_window: bool| {
        let mut app = Fixture::new().runtime();
        let mut options = Options::none();
        options.hover = hover.map(str::to_owned);
        options.no_window = no_window;
        preview(&mut app.state, &options).unwrap();
        let scene = app.state.windows.pick.panels[0].shown.clone().unwrap();
        scene.label.map(|label| label.window.app_name)
    };
    assert_eq!(highlighted(None, false).as_deref(), Some("Notes"));
    assert_eq!(highlighted(Some("1"), false).as_deref(), Some("Notes"));
    assert_eq!(highlighted(Some("3"), false).as_deref(), Some("Safari"));
    assert_eq!(highlighted(Some("2"), true), None);

    let mut app = Fixture::new().runtime();
    let mut options = Options::none();
    options.hover = Some("4".into());
    assert!(preview(&mut app.state, &options).is_err());
    assert!(!is_open(&app.state));
}

#[test]
fn a_changed_display_layout_does_not_end_the_preview() {
    let mut app = Fixture::new().runtime();
    preview(&mut app.state, &Options::none()).unwrap();
    let request = app.state.windows.pick.requests;
    app.update(move |root, _| displays_changed(root, request, &two()));
    assert!(app.state.windows.pick.open.is_some());
}

#[test]
fn the_dim_reaches_around_a_window_that_leaves_the_display() {
    let size = [1200.0, 800.0];
    // Inside the display: the dim is the display, a point over.
    assert_eq!(
        dim_edges(size, Rect::new(700.0, 100.0, 420.0, 520.0)),
        [-1.0, -1.0, 1201.0, 801.0]
    );
    // Off the left and the bottom: the hole stays strictly inside the dim,
    // or the fill would not be drawn at all.
    assert_eq!(
        dim_edges(size, Rect::new(-200.0, 500.0, 900.0, 600.0)),
        [-201.0, -1.0, 1201.0, 1101.0]
    );
    // On the next display entirely to the right and above.
    assert_eq!(
        dim_edges(size, Rect::new(1000.0, -300.0, 600.0, 400.0)),
        [-1.0, -301.0, 1601.0, 801.0]
    );
    // Flush with the display, as a zoomed window is.
    assert_eq!(
        dim_edges(size, Rect::new(0.0, 0.0, 1200.0, 800.0)),
        [-1.0, -1.0, 1201.0, 801.0]
    );
}

#[test]
fn the_glow_over_the_dim_shows_what_gpui_showed() {
    // GPUI's transparent panel held the dim and, over it, the accent at
    // ACCENT_GLOW_ALPHA: colour blended, coverage added (0.28 + 0.22, the
    // half-covered glow pixels of the reference pictures).
    let (hex, opacity) = over_dim_paint(ACCENT, ACCENT_GLOW_ALPHA);
    assert!((opacity - 0.3056).abs() < 0.001, "{opacity}");
    for shift in [16, 8, 0] {
        let channel = |hex: u32| ((hex >> shift) & 0xff) as f32;
        let dim = channel(SCRIM) * SCRIM_ALPHA;
        // Over any desktop, light or dark.
        for desktop in [0.0, 128.0, 255.0] {
            let gpui = channel(ACCENT) * ACCENT_GLOW_ALPHA
                + dim * (1.0 - ACCENT_GLOW_ALPHA)
                + desktop * (1.0 - SCRIM_ALPHA - ACCENT_GLOW_ALPHA);
            let dimmed = dim + desktop * (1.0 - SCRIM_ALPHA);
            let rune = channel(hex) * opacity + dimmed * (1.0 - opacity);
            assert!((rune - gpui).abs() < 1.0, "{rune} {gpui}");
        }
    }
    // Coverage never adds up past opaque.
    assert_eq!(over_dim_paint(ACCENT, 0.9).1, 1.0);
}

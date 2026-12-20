//! Pick window (#11): the HUD's third mode. An overlay on every display dims
//! the screen; the window under the pointer is cut out of the dim, outlined
//! in the accent and named by a glass label (app icon, app name, "title ·
//! W × H"). Click captures it through [`actions::capture_window`], ⇥ walks
//! the windows front to back, Esc goes back to the HUD.
//!
//! It follows the overlay pattern in `windows::overlay`, with several panels
//! over one state. [`Pick`], in `Root`, is the one pick: the window list,
//! the highlight, the pointer and the displays. Every display has a
//! [`Panel`] (an overlay like the HUD's, kept and reused), which only draws
//! the [`Scene`] `Root` hands it and reports what the pointer and the keys
//! did there. `Root` changes the pick and hands every panel its new scene
//! ([`sync`]), so all of them always show the same pick: a window spanning
//! displays is cut out and outlined on each.
//!
//! One window list is read off the UI thread when Pick window opens and
//! hit-tested in Rust ([`picker`]); CoreGraphics is never asked per mouse
//! move. Choosing fades the panels out and only when every one of them has
//! left the screen, plus [`AFTER_CLOSE`], does the capture run ([`finish`],
//! [`hidden`]).

pub mod picker;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use color_eyre::eyre::{Result, eyre};
use rune::{
    AppHandle, Color, Cx, DisplayEvent, Drag, El, FillRule, Key, KeyEvent, OverlayHandle,
    OverlaySpec, Phase, Pixels, Shape, TextStyle, Tx, col, el, row, text,
};

use crate::actions::{self, WindowTarget};
use crate::app::Root;
use crate::desktop_ui::{
    ACCENT, ACCENT_GLOW_ALPHA, FADE_IN, FADE_OUT, INK, PANEL, RADIUS_FULL, RADIUS_LG, REGULAR,
    SCRIM, SCRIM_ALPHA, SEMIBOLD, Symbol, SymbolRendering, TEXT_BASE, TEXT_XS, WHITE, alpha,
    key_hint, label, line, rgb,
};
use crate::displays::{self, Display, Rect};
use crate::preview::{Options, Surface};
use crate::thumbnail::Rgba;
use crate::window_list::{self, Snapshot, WindowInfo};
use crate::windows::hud::{self, Place};
use crate::windows::overlay;
use picker::{KeyCommand, Picker};

/// The first display's overlay: `ss preview pick-window -- --window pick-0`.
pub const NAME: &str = "pick-0";

/// Let the window server drop the overlays before a capture starts.
const AFTER_CLOSE: Duration = Duration::from_millis(120);
/// The cut-out's corners, like a macOS window's.
const WINDOW_RADIUS: f32 = 12.0;
/// The accent line hugs the window; the glow reaches this far out.
const LINE_WIDTH: f32 = 2.0;
const GLOW_WIDTH: f32 = 7.0;
const LABEL_HEIGHT: f32 = 48.0;
const ICON_SIZE: f32 = 32.0;
/// App icons are fetched at 2× the label's 32 pt.
const ICON_PIXELS: u32 = 64;
const LEGEND_HEIGHT: f32 = 36.0;
/// From the display's bottom edge to the legend's.
const LEGEND_BOTTOM: f32 = 124.0;
/// The fixture display `ss preview pick-window` draws, in points: the size
/// of the window the GPUI reference pictures were taken of.
const PREVIEW_DISPLAY: (f32, f32) = (1280.0, 800.0);

/// How Pick window ended.
#[derive(Clone, Debug, PartialEq)]
enum Outcome {
    Capture(WindowInfo),
    /// Esc: back to the HUD.
    Back,
    /// The HUD shortcut: nothing.
    Dismiss,
}

/// The overlays' side in `Root`.
#[derive(Default)]
pub struct State {
    /// One panel per display, by its index in [`Pick::displays`]: made the
    /// first time that many displays are connected, then shown and hidden.
    panels: Vec<Slot>,
    /// The pick on screen.
    open: Option<Open>,
    /// A pick that ended, until its panels have left the screen and what it
    /// ended with has run.
    ending: Option<Ending>,
    requests: u64,
    /// App icons by pid, for the process's lifetime. A pid is here once its
    /// icon was asked for; `None` until it arrives, or if it has none.
    icons: HashMap<i32, Option<Rgba>>,
}

struct Slot {
    handle: OverlayHandle<Panel>,
    /// What the panel was last told to draw; `None` while it is hidden.
    shown: Option<Scene>,
}

struct Open {
    id: u64,
    /// Where the HUD was, for Esc.
    place: Place,
    pick: Pick,
}

struct Ending {
    id: u64,
    /// What follows once the panels are gone.
    step: Step,
    /// The panels still on screen, by index.
    waiting: Vec<usize>,
    /// Every panel has left the screen and the outcome is under way.
    off_screen: bool,
}

/// Open, or ending in a capture or the HUD: until that has started the HUD
/// shortcut belongs to Pick window, so no ring can open into the capture.
pub fn is_open(root: &Root) -> bool {
    let state = &root.windows.pick;
    state.open.is_some() || state.ending.is_some()
}

/// Leaves Pick window without going back to the HUD. Over a pick that is
/// already ending it drops what that ended with: nothing is captured and no
/// ring opens.
pub fn dismiss(root: &mut Root, _: &mut Tx) {
    match root.windows.pick.open.as_ref().map(|open| open.id) {
        Some(request) => finish(root, request, Outcome::Dismiss),
        None => root.windows.pick.ending = None,
    }
}

/// Opens an overlay on every display. `place` is where the HUD was: Esc
/// calls `hud::reopen` with it. A click or Return closes the overlays and
/// then calls `actions::capture_window` with the chosen window.
pub fn open(root: &mut Root, place: Place, _: &mut Tx) {
    if is_open(root) {
        return;
    }
    if let Err(error) = open_on_every_display(root, place) {
        tracing::error!(%error, "could not show Pick window");
    }
}

fn open_on_every_display(root: &mut Root, place: Place) -> Result<()> {
    // The displays as they are now: one may have come or gone since the last
    // pick.
    let displays = displays::all()?;
    if displays.is_empty() {
        return Err(eyre!("no displays are connected"));
    }
    let pointer = displays::cursor().ok();
    let keys = Some(key_panel(&displays, pointer));
    let request = show(
        root,
        Opening {
            place,
            pick: Pick::new(displays, pointer),
            keys,
        },
    );
    // One window list per Pick window, read off the UI thread.
    root.spawn(
        "pick-windows",
        window_list::snapshot,
        move |root, snapshot, _| set_snapshot(root, request, snapshot),
    );
    Ok(())
}

/// The display whose panel takes the keys: the pointer's (the nearest one
/// when it is between displays), else the first.
fn key_panel(displays: &[Display], pointer: Option<(f64, f64)>) -> usize {
    pointer
        .and_then(|(x, y)| displays::nearest(displays, x, y))
        .and_then(|nearest| displays.iter().position(|display| *display == nearest))
        .unwrap_or(0)
}

/// `ss preview pick-window`: one overlay over fixture windows on a fixture
/// display, the highlighted one outlined, without taking the keys. A click
/// ends the preview. Flags: `--hover <1..3>`, `--no-window`.
pub fn preview(root: &mut Root, options: &Options) -> Result<Surface> {
    let highlight = options.pick_highlight()?;
    let bounds = Rect::new(
        0.0,
        0.0,
        f64::from(PREVIEW_DISPLAY.0),
        f64::from(PREVIEW_DISPLAY.1),
    );
    // Front to back. Notes and Safari reach past the fixture display's
    // edges, as a window partly off screen does.
    let fixtures = [
        (
            -1,
            "Notes",
            "Release checklist",
            Rect::new(840.0, 110.0, 420.0, 520.0),
        ),
        (
            -2,
            "Preview",
            "Landing · v3.png",
            Rect::new(150.0, 84.0, 900.0, 600.0),
        ),
        (
            -3,
            "Safari",
            "ss — GitHub",
            Rect::new(-120.0, 360.0, 640.0, 520.0),
        ),
    ];
    let windows: Vec<WindowInfo> = fixtures
        .iter()
        .enumerate()
        .map(|(index, (pid, app, title, bounds))| WindowInfo {
            id: index as u32 + 1,
            pid: *pid,
            app_name: (*app).into(),
            title: (*title).into(),
            bounds: *bounds,
        })
        .collect();
    // What the overlay would wait for is filled in at once, so a headless
    // picture never races a job.
    for (pid, app, ..) in fixtures {
        let system = std::path::PathBuf::from(format!("/System/Applications/{app}.app"));
        let path = if system.exists() {
            system
        } else {
            std::path::PathBuf::from(format!("/Applications/{app}.app"))
        };
        let icon = crate::app_icon::for_path(&path, ICON_PIXELS).and_then(|png| decode(&png));
        root.windows.pick.icons.insert(pid, icon);
    }
    // Live, the fixture display is drawn in the middle of the display under
    // the pointer; a headless run has none and draws exactly it.
    let number = displays::under_cursor().map_or(0, |display| display.number);
    let display = Display {
        bounds,
        work_area: bounds,
        number,
    };
    let mut pick = Pick::new(vec![display], None);
    pick.preview = true;
    pick.set_snapshot(Snapshot {
        windows,
        focused_id: None,
    });
    for _ in 0..highlight.unwrap_or(0) {
        pick.picker.next();
    }
    show(
        root,
        Opening {
            // Nothing goes back to a HUD from here.
            place: Place {
                bounds,
                display: number,
                centre: (0.0, 0.0),
            },
            pick,
            keys: None,
        },
    );
    Ok(Surface::Overlay {
        name: NAME,
        display: PREVIEW_DISPLAY,
    })
}

/// An app icon's PNG as pixels a panel can draw.
fn decode(png: &[u8]) -> Option<Rgba> {
    let image = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?;
    Some(image.into_rgba8().into())
}

struct Opening {
    place: Place,
    pick: Pick,
    /// The display whose panel takes the keys: the pointer's.
    keys: Option<usize>,
}

/// Puts a pick on screen as the open one, a panel on each of its displays,
/// and returns its request id.
fn show(root: &mut Root, opening: Opening) -> u64 {
    let Opening { place, pick, keys } = opening;
    let app = root.app.clone();
    let state = &mut root.windows.pick;
    state.requests += 1;
    let request = state.requests;
    state.ending = None;
    while state.panels.len() < pick.displays.len() {
        let (index, handle) = (state.panels.len(), app.clone());
        state.panels.push(Slot {
            handle: app.overlay(move || (spec(index), Panel::new(handle, index))),
            shown: None,
        });
    }
    for (index, slot) in state.panels.iter_mut().enumerate() {
        slot.shown = None;
        match pick.displays.get(index) {
            Some(display) => slot.handle.set_display(overlay::on_display(display)),
            // A panel of a display that is gone.
            None => slot.handle.hide(),
        }
    }
    let displays = pick.displays.len();
    state.open = Some(Open {
        id: request,
        place,
        pick,
    });
    sync(root);
    for (index, slot) in root.windows.pick.panels[..displays].iter().enumerate() {
        slot.handle.fade_in(FADE_IN);
        // One panel owns the keys, without ss becoming the active app.
        if keys == Some(index) {
            slot.handle.request_keys();
        }
    }
    request
}

/// Hands every panel whose scene changed its new one. Everything that
/// changes the open pick ends here, so the panels never disagree.
fn sync(root: &mut Root) {
    let State {
        open: Some(open),
        panels,
        icons,
        ..
    } = &mut root.windows.pick
    else {
        return;
    };
    for (index, slot) in panels.iter_mut().enumerate() {
        let Some(scene) = open.pick.scene(open.id, index, icons) else {
            continue;
        };
        if slot.shown.as_ref() == Some(&scene) {
            continue;
        }
        slot.shown = Some(scene.clone());
        slot.handle.update(move |panel, _| panel.show(scene));
    }
}

/// The open pick, if it is `request`: reports that carry another id come
/// from a pick that already ended.
fn pick(root: &mut Root, request: u64) -> Option<&mut Pick> {
    let open = root.windows.pick.open.as_mut()?;
    (open.id == request).then_some(&mut open.pick)
}

/// The window list arrived for pick `request`.
fn set_snapshot(root: &mut Root, request: u64, snapshot: Snapshot) {
    let Some(pick) = pick(root, request) else {
        return;
    };
    pick.set_snapshot(snapshot);
    sync(root);
    load_icons(root, request);
}

/// Fetches the icon of every app in the window list not asked for yet, the
/// highlighted window's first, off the UI thread.
fn load_icons(root: &mut Root, request: u64) {
    let Some(pick) = pick(root, request) else {
        return;
    };
    let mut pids: Vec<i32> = pick
        .picker
        .highlighted()
        .map(|window| window.pid)
        .into_iter()
        .collect();
    for window in pick.picker.windows() {
        if !pids.contains(&window.pid) {
            pids.push(window.pid);
        }
    }
    let icons = &mut root.windows.pick.icons;
    pids.retain(|pid| !icons.contains_key(pid));
    for pid in &pids {
        icons.insert(*pid, None);
    }
    // Tests ask AppKit for nothing: they say which icon arrived.
    if cfg!(test) {
        return;
    }
    for pid in pids {
        root.spawn(
            "pick-icon",
            move || crate::app_icon::for_pid(pid, ICON_PIXELS).and_then(|png| decode(&png)),
            move |root, icon, _| icon_loaded(root, pid, icon),
        );
    }
}

fn icon_loaded(root: &mut Root, pid: i32, icon: Option<Rgba>) {
    if icon.is_none() {
        return;
    }
    root.windows.pick.icons.insert(pid, icon);
    sync(root);
}

/// The pointer is at a point (global points) of pick `request`. What a
/// [`Panel`] reports.
fn pointer_moved(root: &mut Root, request: u64, x: f64, y: f64) {
    if pick(root, request).is_some_and(|pick| pick.pointer_at(x, y)) {
        sync(root);
    }
}

/// A press at a point (global points) of pick `request` captures the
/// highlighted window; over the desktop it does nothing.
fn pressed(root: &mut Root, request: u64, x: f64, y: f64) {
    let Some(pick) = pick(root, request) else {
        return;
    };
    // The preview has nothing to capture: any click ends it.
    if pick.preview {
        return finish(root, request, Outcome::Dismiss);
    }
    if pick.picker.highlighted().is_none() && pick.pointer_at(x, y) {
        sync(root);
    }
    capture(root, request);
}

fn capture(root: &mut Root, request: u64) {
    let window = pick(root, request).and_then(|pick| pick.picker.highlighted().cloned());
    if let Some(window) = window {
        finish(root, request, Outcome::Capture(window));
    }
}

/// A key of pick `request`, from the panel that has the keys.
fn key(root: &mut Root, request: u64, command: KeyCommand) {
    let Some(pick) = pick(root, request) else {
        return;
    };
    match command {
        KeyCommand::Next => pick.picker.next(),
        KeyCommand::Previous => pick.picker.previous(),
        KeyCommand::Capture => return capture(root, request),
        KeyCommand::Back => return finish(root, request, Outcome::Back),
    }
    sync(root);
}

/// The connected displays changed under pick `request`. If they are no
/// longer the ones its panels were laid out on, the window list is stale
/// and a panel may have lost its display: the pick is dismissed.
fn displays_changed(root: &mut Root, request: u64, now: &[Display]) {
    let same = |pick: &Pick| {
        pick.displays.len() == now.len()
            && pick
                .displays
                .iter()
                .zip(now)
                .all(|(was, is)| was.number == is.number && was.bounds == is.bounds)
    };
    if pick(root, request).is_some_and(|pick| !pick.preview && !same(pick)) {
        finish(root, request, Outcome::Dismiss);
    }
}

/// Ends pick `request` with `outcome`: fades every panel out and keeps what
/// follows until all of them have said they left the screen ([`hidden`]).
/// Nothing follows a dismissal.
fn finish(root: &mut Root, request: u64, outcome: Outcome) {
    let state = &mut root.windows.pick;
    let Some(open) = state.open.take_if(|open| open.id == request) else {
        return;
    };
    let mut waiting = Vec::new();
    for (index, slot) in state.panels.iter_mut().enumerate() {
        if slot.shown.take().is_none() {
            continue;
        }
        // The fade stops the panel's input at once and hides it at its end.
        slot.handle.fade_out(FADE_OUT);
        slot.handle
            .after_hidden(move |panel, _| panel.hidden(request));
        waiting.push(index);
    }
    if open.pick.preview {
        let job = root.job();
        return root.after("pick-preview", FADE_OUT, move |root, tx| {
            crate::app::quit(root, tx);
            drop(job);
        });
    }
    let step = match outcome {
        Outcome::Capture(window) => Step::Capture(WindowTarget::Chosen(window)),
        Outcome::Back => Step::Reopen {
            place: open.place,
            focused: open.pick.focused,
        },
        Outcome::Dismiss => return,
    };
    state.ending = Some(Ending {
        id: request,
        step,
        waiting,
        off_screen: false,
    });
}

/// Panel `index` of pick `request` has left the screen. Once every panel
/// has, the pick's outcome runs: a capture after the window server has had
/// [`AFTER_CLOSE`] to drop them. What a [`Panel`] reports from its
/// `after_hidden`.
fn hidden(root: &mut Root, request: u64, index: usize, tx: &mut Tx) {
    let state = &mut root.windows.pick;
    let Some(ending) = state.ending.as_mut().filter(|ending| ending.id == request) else {
        return;
    };
    ending.waiting.retain(|waiting| *waiting != index);
    if ending.off_screen || !ending.waiting.is_empty() {
        return;
    }
    ending.off_screen = true;
    if matches!(ending.step, Step::Capture(_)) {
        // Counted as work in flight, so tests can wait for the capture.
        let job = root.job();
        return root.after("pick-capture", AFTER_CLOSE, move |root, tx| {
            end(root, request, tx);
            drop(job);
        });
    }
    end(root, request, tx);
}

/// Runs what pick `request` ended with, unless it was dropped since
/// ([`dismiss`]).
fn end(root: &mut Root, request: u64, tx: &mut Tx) {
    let Some(ending) = root
        .windows
        .pick
        .ending
        .take_if(|ending| ending.id == request)
    else {
        return;
    };
    let step = ending.step;
    // Tests capture nothing: they read what would have run.
    #[cfg(test)]
    root.test_notes.push(format!("{step:?}"));
    match step {
        Step::Capture(_) if cfg!(test) => {}
        Step::Capture(target) => actions::capture_window(root, target, tx),
        Step::Reopen { place, focused } => hud::reopen(root, place, focused, tx),
    }
}

/// What a pick's end does.
#[derive(Clone, Debug, PartialEq)]
enum Step {
    Capture(WindowTarget),
    /// The HUD again, where it was, aiming at the snapshot's focused window.
    Reopen {
        place: Place,
        focused: Option<WindowInfo>,
    },
}

/// One pick: what every panel shows, in top-left global points.
struct Pick {
    picker: Picker,
    /// The focused window of the snapshot, for the HUD Esc goes back to.
    focused: Option<WindowInfo>,
    /// Every panel's display, as they were when the pick opened.
    displays: Vec<Display>,
    /// The pointer, once known.
    pointer: Option<(f64, f64)>,
    /// `ss preview pick-window`: the window list is drawn as fixture
    /// windows under the dim, and closing ends the preview.
    preview: bool,
}

impl Pick {
    fn new(displays: Vec<Display>, pointer: Option<(f64, f64)>) -> Self {
        Self {
            picker: Picker::default(),
            focused: None,
            displays,
            pointer,
            preview: false,
        }
    }

    fn set_snapshot(&mut self, snapshot: Snapshot) {
        self.focused = snapshot.focused().cloned();
        self.picker = Picker::new(snapshot.windows);
        if let Some((x, y)) = self.pointer {
            self.picker.pointer_at(x, y);
        }
    }

    /// Returns whether what the panels show changed.
    fn pointer_at(&mut self, x: f64, y: f64) -> bool {
        let moved_display = self.display_at(self.pointer) != self.display_at(Some((x, y)));
        self.pointer = Some((x, y));
        self.picker.pointer_at(x, y) || moved_display
    }

    fn display_at(&self, pointer: Option<(f64, f64)>) -> Option<usize> {
        let (x, y) = pointer?;
        self.displays
            .iter()
            .position(|display| display.bounds.contains(x, y))
    }

    /// The display showing the legend: the pointer's, else the first.
    fn legend_display(&self) -> usize {
        self.display_at(self.pointer).unwrap_or(0)
    }

    /// What the panel of display `index` draws.
    fn scene(
        &self,
        request: u64,
        index: usize,
        icons: &HashMap<i32, Option<Rgba>>,
    ) -> Option<Scene> {
        let display = self.displays.get(index)?.bounds;
        let target = self
            .picker
            .highlighted()
            .and_then(|target| Some((target, picker::intersection(target.bounds, display)?)));
        let bounds: Vec<Rect> = self.displays.iter().map(|display| display.bounds).collect();
        let label = target
            .filter(|(target, _)| picker::label_display(target.bounds, &bounds) == Some(index))
            .map(|(target, visible)| Label {
                window: target.clone(),
                visible: picker::local(visible, display),
                icon: icons.get(&target.pid).cloned().flatten(),
            });
        let fixtures = if self.preview {
            let windows = self.picker.windows().iter().rev();
            windows
                .map(|window| Fixture {
                    title: window.title.clone(),
                    bounds: picker::local(window.bounds, display),
                })
                .collect()
        } else {
            Vec::new()
        };
        Some(Scene {
            request,
            origin: (display.x, display.y),
            hole: target.map(|(target, _)| picker::local(target.bounds, display)),
            label,
            legend: self.legend_display() == index,
            preview: self.preview,
            fixtures,
        })
    }
}

/// What one panel draws, in its own points (the display's, from its
/// top-left).
#[derive(Clone, Debug, PartialEq)]
struct Scene {
    request: u64,
    /// The display's top-left corner in global points.
    origin: (f64, f64),
    /// The highlighted window, where any of it is on this display.
    hole: Option<Rect>,
    /// Its label, on the display that shows most of it.
    label: Option<Label>,
    /// The legend is on the pointer's display.
    legend: bool,
    preview: bool,
    /// The preview's fixture windows, back to front.
    fixtures: Vec<Fixture>,
}

#[derive(Clone, Debug, PartialEq)]
struct Label {
    window: WindowInfo,
    /// The part of the window on this display: the label sits in its middle.
    visible: Rect,
    icon: Option<Rgba>,
}

#[derive(Clone, Debug, PartialEq)]
struct Fixture {
    title: String,
    bounds: Rect,
}

fn spec(index: usize) -> OverlaySpec<Panel> {
    overlay::full_display(name(index), view)
        .on_key(on_key)
        .on_displays(on_displays)
}

/// The name of the overlay on display `index`. An overlay's name lives as
/// long as the process; so does its panel, which is made once per index.
fn name(index: usize) -> &'static str {
    const NAMES: [&str; 4] = [NAME, "pick-1", "pick-2", "pick-3"];
    NAMES
        .get(index)
        .copied()
        .unwrap_or_else(|| Box::leak(format!("pick-{index}").into_boxed_str()))
}

/// The overlay on one display.
pub struct Panel {
    /// Where reports go.
    app: AppHandle<Root>,
    /// Its place in [`State::panels`].
    index: usize,
    /// What `Root` last handed it; `None` while hidden.
    scene: Option<Scene>,
    /// The label's icon, uploaded once per image.
    icon: Option<(Arc<[u8]>, Pixels)>,
}

impl Panel {
    fn new(app: AppHandle<Root>, index: usize) -> Self {
        Self {
            app,
            index,
            scene: None,
            icon: None,
        }
    }

    /// `Root`'s new scene for this panel.
    fn show(&mut self, scene: Scene) {
        let icon = scene.label.as_ref().and_then(|label| label.icon.as_ref());
        self.icon = icon.map(|icon| match self.icon.take() {
            Some(shown) if Arc::ptr_eq(&shown.0, &icon.pixels) => shown,
            _ => (
                icon.pixels.clone(),
                Pixels::from_shared(icon.width, icon.height, icon.pixels.clone()),
            ),
        });
        self.scene = Some(scene);
    }

    /// `at`, in this panel's points, as the scene's pick and global points.
    fn global(&self, at: (f32, f32)) -> Option<(u64, f64, f64)> {
        let scene = self.scene.as_ref()?;
        Some((
            scene.request,
            scene.origin.0 + f64::from(at.0),
            scene.origin.1 + f64::from(at.1),
        ))
    }

    fn pointer_moved(&mut self, at: (f32, f32)) {
        if let Some((request, x, y)) = self.global(at) {
            self.app
                .update(move |root, _| pointer_moved(root, request, x, y));
        }
    }

    fn pressed(&mut self, at: (f32, f32)) {
        if let Some((request, x, y)) = self.global(at) {
            self.app.update(move |root, _| pressed(root, request, x, y));
        }
    }

    fn key(&mut self, command: KeyCommand) {
        if let Some(scene) = &self.scene {
            let request = scene.request;
            self.app.update(move |root, _| key(root, request, command));
        }
    }

    /// The panel has left the screen with pick `request` on it: nothing is
    /// left to draw, and `Root` may run what the pick ended with.
    fn hidden(&mut self, request: u64) {
        self.scene.take_if(|scene| scene.request == request);
        let index = self.index;
        self.app
            .update(move |root, tx| hidden(root, request, index, tx));
    }
}

/// ⇥ / ⇧⇥, Return and Esc. Neither they nor anything else typed reaches the
/// app in front while a panel has the keys.
fn on_key(panel: &mut Panel, event: &KeyEvent, _: &mut Tx) -> bool {
    if overlay::key(&panel.app, event) {
        return true;
    }
    let name = match event.key {
        Key::Tab => "tab",
        Key::Enter => "enter",
        Key::Escape => "escape",
        _ => return false,
    };
    let Some(command) = picker::key_command(name, event.mods.shift) else {
        return false;
    };
    panel.key(command);
    true
}

/// A press captures as it lands, before the button is let go.
fn on_drag(panel: &mut Panel, drag: &mut Drag, _: &mut Tx) {
    if drag.phase == Phase::Down {
        panel.pressed((drag.x, drag.y));
    }
}

/// A display was connected, removed or rearranged: `Root` compares the new
/// layout with the pick's.
fn on_displays(panel: &mut Panel, _: &DisplayEvent, _: &[rune::Display], _: &mut Tx) {
    if let Some(scene) = &panel.scene {
        let request = scene.request;
        panel.app.update(move |root, _| {
            let now = displays::all().unwrap_or_default();
            displays_changed(root, request, &now);
        });
    }
}

fn view(panel: &Panel, cx: &mut Cx<Panel>) -> El {
    let Some(scene) = &panel.scene else {
        return el().key("pick");
    };
    let scale = f64::from(cx.env().scale);
    let icon = panel.icon.as_ref().map(|(_, pixels)| pixels);
    // The glass comes first, under the dim, as the material itself is; what
    // is written on it is raised over everything.
    let stage = el()
        .key("pick")
        .hit()
        // Like GPUI, nothing here moves by itself: the highlight jumps.
        .instant_changes()
        .on_pointer_move_local(|panel: &mut Panel, at, _| panel.pointer_moved((at.x, at.y)))
        .on_drag(on_drag)
        .children(scene.fixtures.iter().map(fixture_window))
        .children(
            scene
                .label
                .as_ref()
                .map(|label| label_pill(label, icon, scale, scene.preview)),
        )
        .children(scene.legend.then(|| legend(scene.preview)))
        .child(dim(scene.hole))
        .children(scene.hole.map(|hole| outline(hole, scene.preview)));
    if !scene.preview {
        return stage.w_full().h_full();
    }
    // The fixture display, in the middle of whatever the panel covers.
    let (width, height) = cx.window_size();
    el().key("pick-preview").w_full().h_full().child(
        stage
            .absolute(
                ((width - PREVIEW_DISPLAY.0) / 2.0).round(),
                ((height - PREVIEW_DISPLAY.1) / 2.0).round(),
            )
            .size(PREVIEW_DISPLAY.0, PREVIEW_DISPLAY.1)
            .clip_rounded(0.0),
    )
}

/// The display's dim with a rounded hole where the highlighted window is.
fn dim(hole: Option<Rect>) -> El {
    el().key("dim")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .a11y_hidden()
        .shape_with(move |size, _| dim_shape(size, hole))
}

fn dim_shape([width, height]: [f32; 2], hole: Option<Rect>) -> Shape {
    let Some(hole) = hole else {
        return Shape::new().rect([0.0, 0.0, width, height], alpha(SCRIM, SCRIM_ALPHA));
    };
    let (left, top) = (hole.x as f32, hole.y as f32);
    let (right, bottom) = ((hole.x + hole.width) as f32, (hole.y + hole.height) as f32);
    let [x0, y0, x1, y1] = dim_edges([width, height], hole);
    let radius = WINDOW_RADIUS
        .min((right - left) / 2.0)
        .min((bottom - top) / 2.0);
    let corner = |x: f32, y: f32| format!("A{radius} {radius} 0 0 1 {x} {y}");
    let path = [
        format!("M{x0} {y0}H{x1}V{y1}H{x0}Z"),
        format!("M{} {top}H{}", left + radius, right - radius),
        corner(right, top + radius),
        format!("V{}", bottom - radius),
        corner(right - radius, bottom),
        format!("H{}", left + radius),
        corner(left, bottom - radius),
        format!("V{}", top + radius),
        corner(left + radius, top),
        "Z".to_owned(),
    ]
    .concat();
    // Even-odd filling leaves the hole undimmed.
    Shape::new().fill_svg_with(&path, FillRule::EvenOdd, alpha(SCRIM, SCRIM_ALPHA))
}

/// The dim's left, top, right and bottom edges around `hole`. A fill whose
/// hole touches or crosses its outline is not drawn at all, and a window
/// partly off the display (or on the next one) reaches past the panel. So
/// the dim reaches past it too, around the whole window; only what is on the
/// panel shows.
fn dim_edges([width, height]: [f32; 2], hole: Rect) -> [f32; 4] {
    let (right, bottom) = ((hole.x + hole.width) as f32, (hole.y + hole.height) as f32);
    [
        (hole.x as f32).min(0.0) - 1.0,
        (hole.y as f32).min(0.0) - 1.0,
        right.max(width) + 1.0,
        bottom.max(height) + 1.0,
    ]
}

/// The accent line around the hole and the glow around that.
fn outline(hole: Rect, preview: bool) -> El {
    let glow = if preview {
        // Over the fixture windows, which are in the same picture.
        alpha(ACCENT, ACCENT_GLOW_ALPHA)
    } else {
        over_dim(ACCENT, ACCENT_GLOW_ALPHA)
    };
    el().key("outline")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .a11y_hidden()
        .child(ring(hole, GLOW_WIDTH, GLOW_WIDTH - LINE_WIDTH, glow).key("outline-glow"))
        .child(ring(hole, LINE_WIDTH, LINE_WIDTH, rgb(ACCENT)).key("outline-line"))
}

/// A `width` ring whose outer edge is `outset` outside `rect`, following
/// its rounded corners.
fn ring(rect: Rect, outset: f32, width: f32, color: Color) -> El {
    el().absolute(rect.x as f32 - outset, rect.y as f32 - outset)
        .size(
            rect.width as f32 + 2.0 * outset,
            rect.height as f32 + 2.0 * outset,
        )
        .radius(WINDOW_RADIUS + outset)
        .border(width, color)
}

/// What to paint over the dim for the screen to show what GPUI showed for
/// `hex` at `opacity` there. In its transparent window GPUI blended colour
/// but added coverage (see `region::hint`), so the glow came out more
/// opaque than written and let less of the desktop through.
fn over_dim(hex: u32, opacity: f32) -> Color {
    let (hex, opacity) = over_dim_paint(hex, opacity);
    alpha(hex, opacity)
}

/// [`over_dim`]'s colour and opacity.
fn over_dim_paint(hex: u32, opacity: f32) -> (u32, f32) {
    let covered = (SCRIM_ALPHA + opacity).min(1.0);
    let own = (covered - SCRIM_ALPHA) / (1.0 - SCRIM_ALPHA);
    let channel = |shift: u32| {
        let color = ((hex >> shift) & 0xff) as f32;
        let dim = ((SCRIM >> shift) & 0xff) as f32 * SCRIM_ALPHA;
        // GPUI's premultiplied colour, less what the dim adds under this paint.
        let drawn = color * opacity + dim * (1.0 - opacity);
        let value = (drawn - dim * (1.0 - own)) / own;
        (value.round().clamp(0.0, 255.0) as u32) << shift
    };
    (channel(16) | channel(8) | channel(0), own)
}

/// A piece of glass `height` tall that hugs `content`. The glass and its
/// frost are under the dim, as the native material is; `content` is raised
/// over it. The preview's fixture windows would cover the material, so there
/// a flat stand-in is drawn over them instead, as GPUI's preview did.
fn pill(key: &'static str, height: f32, preview: bool, content: El) -> El {
    let shape = row().key(key).h(height).items_center();
    if preview {
        return shape
            .radius(height / 2.0)
            .fill(alpha(WHITE, 0.72))
            .border(1.0, alpha(WHITE, 0.8))
            .raise()
            .child(content);
    }
    overlay::glass(shape, height / 2.0).child(content.raise())
}

/// GPUI's stand-in had a 1 pt border, which took room there.
fn stand_in_border(preview: bool) -> f32 {
    if preview { 1.0 } else { 0.0 }
}

/// The highlighted window's label, in the middle of the part of the window
/// this display shows.
fn label_pill(label: &Label, icon: Option<&Pixels>, scale: f64, preview: bool) -> El {
    let icon = match icon {
        Some(pixels) => el()
            .key("label-icon")
            .size(ICON_SIZE, ICON_SIZE)
            .pixels(pixels),
        // Until the icon arrives, and for an app without one.
        None => el()
            .key("label-icon")
            .size(ICON_SIZE, ICON_SIZE)
            .radius(RADIUS_LG)
            .fill(rgb(WHITE))
            .center()
            .child(
                Symbol::new("macwindow")
                    .size(16.0)
                    .rendering(SymbolRendering::Monochrome)
                    .color(alpha(INK, 0.6))
                    .el(),
            ),
    };
    let copy = col()
        .child(
            text(label.window.app_name.clone())
                .key("label-app")
                .font(TextStyle::new(TEXT_BASE, SEMIBOLD).lh(17.0))
                .color(rgb(INK)),
        )
        .child(
            text(picker::detail(&label.window, scale))
                .key("label-detail")
                .font(TextStyle::new(TEXT_XS, REGULAR).lh(15.0))
                .color(alpha(INK, 0.6)),
        );
    let edge = stand_in_border(preview);
    let content = row()
        .pl(8.0 + edge)
        .pr(16.0 + edge)
        .items_center()
        .gap(10.0)
        .child(icon.a11y_hidden())
        .child(copy);
    let visible = label.visible;
    row()
        .key("label-place")
        .absolute(visible.x as f32, visible.y as f32)
        .size(visible.width as f32, visible.height as f32)
        .center()
        .child(pill("label", LABEL_HEIGHT, preview, content))
}

/// The keys, on the pointer's display.
fn legend(preview: bool) -> El {
    let keys = row()
        .px(14.0 + stand_in_border(preview))
        .items_center()
        .gap(16.0)
        .child(key_hint("Click", "Capture"))
        .child(key_hint("⇥", "Next window"))
        .child(key_hint("Esc", "Back"));
    row()
        .key("legend-place")
        .pin(Some(0.0), None, Some(0.0), Some(LEGEND_BOTTOM))
        .justify_center()
        .child(pill("legend", LEGEND_HEIGHT, preview, keys))
}

/// A fixture window for `ss preview`: a white card with a titlebar. GPUI's
/// borders took room: the card's is its padding here, the titlebar's a line
/// of its own.
fn fixture_window(fixture: &Fixture) -> El {
    let bounds = fixture.bounds;
    let lights = [0xff5f57, 0xfebc2e, 0x28c840]
        .map(|color| el().size(12.0, 12.0).radius(RADIUS_FULL).fill(rgb(color)));
    col()
        .absolute(bounds.x as f32, bounds.y as f32)
        .size(bounds.width as f32, bounds.height as f32)
        .radius(WINDOW_RADIUS)
        .fill(rgb(PANEL))
        .border(1.0, line())
        .px(1.0)
        .py(1.0)
        .clip_rounded(WINDOW_RADIUS)
        .a11y_hidden()
        .child(
            row()
                .h(43.0)
                .px(16.0)
                .items_center()
                .gap(8.0)
                .children(lights)
                .child(el().pl(12.0).child(label(
                    fixture.title.clone(),
                    TEXT_BASE,
                    SEMIBOLD,
                    rgb(INK),
                ))),
        )
        .child(el().h(1.0).fill(line()))
}

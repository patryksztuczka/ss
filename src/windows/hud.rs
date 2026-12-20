//! The capture HUD (#10): a glass ring at the pointer with every capture
//! mode. It covers the display under the pointer like the record-area
//! overlay, but ss is never activated for it: the panel takes the keys
//! without becoming the active app's, so the app the person was using stays
//! frontmost and its window stays the one "Window" captures.
//!
//! It follows the overlay pattern in `windows::overlay`. [`Hud`] is the
//! panel's own state: the ring on screen, what the pointer is over and how
//! far the ring has grown. [`State`], in `Root`, holds what outlives it: the
//! overlay's handle, the ring's [`Place`], whether the shortcut was let go,
//! the mode waiting to run and the outline's AppKit window.
//!
//! Choosing fades the panel out and only then runs the existing action, so
//! the HUD never appears in a capture: [`Hud`] reports the choice
//! ([`close`]), `Root` fades the panel, the panel says when it has left the
//! screen ([`hidden`]) and [`AFTER_CLOSE`] later the action runs. Pick window
//! opens its own overlays ([`crate::windows::pick`]), whose Esc brings the
//! ring back here ([`reopen`]).

mod outline;
pub mod ring;

use std::time::Duration;

use color_eyre::eyre::Result;
use rune::{
    Anim, AppHandle, Color, Cx, DisplayTarget, Drag, Easing, El, Key, KeyEvent, LineCap,
    NativeDisplayId, OverlayHandle, OverlaySpec, Phase, Shape, TextStyle, Tx, col, el, row, text,
};

use crate::actions::{self, Action, WindowTarget};
use crate::app::Root;
use crate::desktop_ui::{
    DISABLED_ALPHA, FADE_IN, FADE_OUT, GLASS_DIVIDER_ALPHA, GLASS_HOVER_ALPHA, GLASS_HUB_ALPHA,
    INK, KeyCapSize, MEDIUM, RADIUS_FULL, RED_500, REGULAR, RISE_IN, SEMIBOLD, Symbol,
    SymbolRendering, TEXT_EMPHASIS, TEXT_SM, TEXT_XS, WHITE, alpha, ease_spring, key_caps,
    key_hint, mix_color, rgb, tween,
};
use crate::displays::{self, Rect};
use crate::preview::{Options, Surface};
use crate::window_list::{self, WindowInfo};
use crate::windows::overlay;
use ring::{Hit, KeyCommand, Mode, PathStep};

/// The overlay's name: `ss preview hud -- --window hud`.
pub const NAME: &str = "hud";

/// Let the window server drop the HUD before a capture starts.
const AFTER_CLOSE: Duration = Duration::from_millis(120);
/// The ring grows from this to full size as it opens.
const START_SCALE: f32 = 0.9;
/// …and shrinks this much as it fades out.
const CLOSE_SHRINK: f32 = 0.04;
/// Longest window title the hub shows before eliding it.
const TARGET_CHARS: usize = 18;
/// Room around the ring in what a headless `ss preview hud` draws.
const PREVIEW_MARGIN: f64 = 20.0;
/// What a headless `ss preview hud` draws on, in points: the size of the
/// window the GPUI reference pictures were taken of.
const PREVIEW_DISPLAY: (f32, f32) = (
    (2.0 * (ring::FRAME_RADIUS + PREVIEW_MARGIN)) as f32,
    (ring::FRAME_RADIUS + ring::LEGEND_OFFSET + ring::LEGEND_HEIGHT + 2.0 * PREVIEW_MARGIN) as f32,
);

/// The window "Window" will capture, as far as the HUD knows.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// The window list is still being read; choosing falls back to the
    /// focused window at capture time.
    Pending,
    Window(WindowInfo),
    /// Nothing focused: the Window segment is greyed out.
    None,
}

impl Target {
    fn window(&self) -> Option<&WindowInfo> {
        match self {
            Self::Window(window) => Some(window),
            Self::Pending | Self::None => None,
        }
    }

    fn focused(window: Option<WindowInfo>) -> Self {
        window.map_or(Self::None, Self::Window)
    }
}

/// A chosen mode and, for Window, the exact window the HUD outlined.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub mode: Mode,
    pub window: Option<WindowInfo>,
}

/// Where a ring opened, so Pick window's Esc can bring it back there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// The display the ring is on, in top-left global points.
    pub bounds: Rect,
    pub display: u32,
    /// The ring's centre on that display, from its top-left.
    pub centre: (f32, f32),
}

/// The overlay's side in `Root`.
#[derive(Default)]
pub struct State {
    /// Made by the first ring, then shown and hidden.
    overlay: Option<OverlayHandle<Hud>>,
    /// The ring on screen.
    open: Option<Open>,
    /// A chosen mode, until its ring has left the screen and it has run.
    chosen: Option<Chosen>,
    requests: u64,
    /// The window outlined now: Window's target while the pointer is on it.
    outlined: Option<Rect>,
    /// The outline's AppKit window, made by the first outline and kept.
    outline: Option<outline::Outline>,
}

impl State {
    /// Outlines `window` (its bounds in global points), or nothing.
    fn set_outlined(&mut self, window: Option<Rect>) {
        self.outlined = window;
        let Some(window) = window else {
            if let Some(outline) = &mut self.outline {
                outline.hide();
            }
            return;
        };
        // Tests have no window server to draw on.
        if cfg!(test) {
            return;
        }
        if self.outline.is_none() {
            self.outline = objc2_foundation::MainThreadMarker::new().map(outline::Outline::new);
        }
        if let Some(outline) = &mut self.outline {
            outline.show(window);
        }
    }
}

struct Open {
    id: u64,
    place: Place,
    /// The HUD shortcut was let go since the ring opened. Until then a
    /// press is the same hold (or a key repeat), not a second press.
    released: bool,
    /// `ss preview hud`: closing it ends the preview and runs nothing.
    preview: bool,
}

struct Chosen {
    id: u64,
    choice: Choice,
    place: Place,
}

/// The HUD shortcut or the tray item: opens the ring at the pointer, or
/// closes it when the shortcut is pressed again after being let go. Over
/// Pick window it dismisses that instead. A chosen mode runs its action
/// (`actions::perform`, or `actions::capture_window` with the outlined
/// window) once the ring has left the screen.
pub fn toggle(root: &mut Root, tx: &mut Tx) {
    // The shortcut over Pick window leaves it, like Esc but without the ring.
    if crate::windows::pick::is_open(root) {
        return crate::windows::pick::dismiss(root, tx);
    }
    match &root.windows.hud.open {
        Some(open) if open.released => {
            let request = open.id;
            close(root, request, None);
        }
        Some(_) => {}
        None => {
            if let Err(error) = open_at_pointer(root) {
                tracing::error!(%error, "could not show the capture HUD");
            }
        }
    }
}

/// The HUD shortcut was let go: after a hold, the hovered mode runs; after a
/// tap nothing is hovered yet and the ring stays up.
pub fn shortcut_released(root: &mut Root, _: &mut Tx) {
    let state = &mut root.windows.hud;
    let Some(open) = state.open.as_mut().filter(|open| !open.released) else {
        return;
    };
    open.released = true;
    let request = open.id;
    if let Some(panel) = &state.overlay {
        panel.update(move |hud, _| hud.release(request));
    }
}

/// Opens the ring again where it was, after Pick window's Esc. `focused` is
/// the Window target from Pick window's own snapshot.
pub fn reopen(root: &mut Root, place: Place, focused: Option<WindowInfo>, _: &mut Tx) {
    open(
        root,
        Opening {
            place,
            target: Target::focused(focused),
            hovered: None,
            // The shortcut was let go long ago; a press now closes the ring.
            released: true,
            preview: false,
        },
    );
}

/// `ss preview hud`: the ring on fixture state in the middle of the display
/// under the pointer, without taking the keys. Dismissing it ends the
/// preview. Flags: `--hover <mode>`, `--no-window`.
pub fn preview(root: &mut Root, options: &Options) -> Result<Surface> {
    let hovered = options.hud_hover()?;
    let target = if options.no_window {
        Target::None
    } else {
        Target::Window(WindowInfo {
            id: 0,
            pid: 0,
            app_name: "Paper".into(),
            title: "Landing · v3".into(),
            bounds: Rect::new(0.0, 0.0, 900.0, 600.0),
        })
    };
    // A headless run has no display to open on: the ring is drawn in the
    // middle of whatever it is given.
    let (bounds, display) = match displays::under_cursor() {
        Ok(display) => (display.bounds, display.number),
        Err(_) => (
            Rect::new(
                0.0,
                0.0,
                f64::from(PREVIEW_DISPLAY.0),
                f64::from(PREVIEW_DISPLAY.1),
            ),
            0,
        ),
    };
    open(
        root,
        Opening {
            place: Place {
                bounds,
                display,
                centre: preview_centre((bounds.width as f32, bounds.height as f32)),
            },
            target,
            hovered,
            released: true,
            preview: true,
        },
    );
    Ok(Surface::Overlay {
        name: NAME,
        display: PREVIEW_DISPLAY,
    })
}

/// At most `max` characters, the last one an ellipsis when cut.
pub(super) fn elide(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let kept: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

struct Opening {
    place: Place,
    target: Target,
    hovered: Option<Mode>,
    /// The HUD shortcut is not held (see [`Open::released`]).
    released: bool,
    preview: bool,
}

fn open_at_pointer(root: &mut Root) -> Result<()> {
    let display = displays::under_cursor()?;
    let (x, y) = displays::cursor()?;
    let bounds = display.bounds;
    let (centre_x, centre_y) =
        ring::place((x - bounds.x, y - bounds.y), (bounds.width, bounds.height));
    let request = open(
        root,
        Opening {
            place: Place {
                bounds,
                display: display.number,
                centre: (centre_x as f32, centre_y as f32),
            },
            target: Target::Pending,
            hovered: None,
            released: false,
            preview: false,
        },
    );
    // One window list per HUD, read off the UI thread.
    root.spawn(
        "hud-windows",
        || window_list::snapshot().focused().cloned(),
        move |root, focused, _| set_target(root, request, Target::focused(focused)),
    );
    Ok(())
}

/// Puts a ring on screen as the open one and returns its request id.
fn open(root: &mut Root, opening: Opening) -> u64 {
    let Opening {
        place,
        target,
        hovered,
        released,
        preview,
    } = opening;
    let app = root.app.clone();
    let recording = actions::is_recording(root);
    let state = &mut root.windows.hud;
    state.requests += 1;
    let request = state.requests;
    state.open = Some(Open {
        id: request,
        place,
        released,
        preview,
    });
    // A mode chosen a moment ago would capture this ring: it never runs.
    state.chosen = None;
    state.set_outlined(None);
    let ring = Ring {
        request,
        centre: place.centre,
        preview,
        target,
        recording,
        hovered,
        pointer: Pointer::Unseen,
        // Nothing reveals the preview's: it is up from the start.
        growth: if preview {
            Growth::Up
        } else {
            Growth::Arriving
        },
        outlined: None,
    };
    let panel = state.overlay.get_or_insert_with(|| {
        let handle = app.clone();
        app.overlay(move || (spec(), Hud::new(handle)))
    });
    panel.set_display(DisplayTarget::Native(NativeDisplayId::MacOS(place.display)));
    panel.update(move |hud, _| hud.ring = Some(ring));
    panel.fade_in(FADE_IN);
    if !preview {
        panel.request_keys();
        // A show settles what is mounted; the ring grows from the frame
        // after it.
        panel.after_presented(move |hud, _, _| hud.reveal(request));
    }
    request
}

/// The window list arrived for ring `request`.
fn set_target(root: &mut Root, request: u64, target: Target) {
    let state = &root.windows.hud;
    if state.open.as_ref().is_none_or(|open| open.id != request) {
        return;
    }
    if let Some(panel) = &state.overlay {
        panel.update(move |hud, _| hud.set_target(request, target));
    }
}

/// Ring `request` outlines `window` (its bounds in global points), or
/// nothing. What [`Hud`] reports as the pointer comes and goes over Window;
/// a report from a ring that already ended is ignored.
fn outline(root: &mut Root, request: u64, window: Option<Rect>) {
    let state = &mut root.windows.hud;
    let Some(open) = state.open.as_ref().filter(|open| open.id == request) else {
        return;
    };
    // `ss preview hud` outlines nothing: its window is a fixture.
    let window = window.filter(|_| !open.preview);
    state.set_outlined(window);
}

/// Ends ring `request` with `choice` (`None`: dismissed): fades the panel out
/// and keeps the choice until the panel says it has left the screen
/// ([`hidden`]). What [`Hud`] reports; a report for a ring that already ended
/// is ignored.
fn close(root: &mut Root, request: u64, choice: Option<Choice>) {
    let state = &mut root.windows.hud;
    let Some(open) = state.open.take_if(|open| open.id == request) else {
        return;
    };
    state.set_outlined(None);
    if let Some(panel) = &state.overlay {
        panel.update(move |hud, _| hud.leave(request));
        // The fade stops the panel's input at once and hides it at its end.
        panel.fade_out(FADE_OUT);
        panel.after_hidden(move |hud, _| hud.hidden(request));
    }
    if open.preview {
        let job = root.job();
        return root.after("hud-preview", FADE_OUT, move |root, tx| {
            crate::app::quit(root, tx);
            drop(job);
        });
    }
    state.chosen = choice.map(|choice| Chosen {
        id: request,
        choice,
        place: open.place,
    });
}

/// Ring `request`'s panel has left the screen: its choice runs once the
/// window server has had [`AFTER_CLOSE`] to drop it. What [`Hud`] reports
/// from the panel's `after_hidden`.
fn hidden(root: &mut Root, request: u64) {
    let waiting = |root: &Root| {
        root.windows
            .hud
            .chosen
            .as_ref()
            .is_some_and(|chosen| chosen.id == request)
    };
    if !waiting(root) {
        return;
    }
    // Counted as work in flight, so tests can wait for the action.
    let job = root.job();
    root.after("hud-choice", AFTER_CLOSE, move |root, tx| {
        // A ring opened since then dropped the choice.
        if let Some(chosen) = root
            .windows
            .hud
            .chosen
            .take_if(|chosen| chosen.id == request)
        {
            run(root, chosen, tx);
        }
        drop(job);
    });
}

/// What a choice does. Nothing here captures by itself.
#[derive(Clone, Debug, PartialEq)]
enum Step {
    Perform(Action),
    CaptureWindow(WindowTarget),
    PickWindow,
}

fn step(choice: Choice) -> Step {
    match choice.mode {
        Mode::Area => Step::Perform(Action::CaptureArea),
        Mode::Screen => Step::Perform(Action::CaptureScreen),
        Mode::RecordArea => Step::Perform(Action::RecordArea),
        Mode::RecordScreen => Step::Perform(Action::RecordScreen),
        Mode::Window => Step::CaptureWindow(match choice.window {
            Some(window) => WindowTarget::Chosen(window),
            None => WindowTarget::Focused,
        }),
        Mode::PickWindow => Step::PickWindow,
    }
}

/// The existing action for a chosen mode.
fn run(root: &mut Root, chosen: Chosen, tx: &mut Tx) {
    let step = step(chosen.choice);
    // Tests capture nothing: they read what would have run.
    #[cfg(test)]
    root.test_notes.push(format!("{step:?}"));
    if cfg!(test) {
        return;
    }
    match step {
        Step::Perform(action) => actions::perform(action, root, tx),
        Step::CaptureWindow(target) => actions::capture_window(root, target, tx),
        Step::PickWindow => crate::windows::pick::open(root, chosen.place, tx),
    }
}

fn spec() -> OverlaySpec<Hud> {
    overlay::full_display(NAME, view).on_key(on_key)
}

/// The overlay's own state.
pub struct Hud {
    /// Where reports go.
    app: AppHandle<Root>,
    /// The ring on screen; `None` while hidden.
    ring: Option<Ring>,
}

/// One ring, in the overlay's points (the display's, from its top-left).
#[derive(Clone, Debug, PartialEq)]
struct Ring {
    request: u64,
    centre: (f32, f32),
    /// `ss preview hud`: drawn in the middle of whatever the panel covers.
    preview: bool,
    target: Target,
    recording: bool,
    /// Set by pointer moves only, so a tap never chooses whatever segment
    /// happens to be under a pointer at the display's edge.
    hovered: Option<Mode>,
    pointer: Pointer,
    growth: Growth,
    /// The window `Root` was last told to outline.
    outlined: Option<Rect>,
}

/// What a ring has heard of the pointer. Rune reports a pointer at rest once
/// after every show; that is where it is, not a move, and must not hover a
/// segment (see [`Ring::hovered`]).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Pointer {
    Unseen,
    /// Reported here and nowhere else so far.
    Resting((f32, f32)),
    Moved,
}

/// How far the ring has come: it grows in from [`START_SCALE`] and shrinks
/// by [`CLOSE_SHRINK`] on its way out. The panel does the fading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Growth {
    /// Shown, not yet presented.
    Arriving,
    Up,
    /// Closed: fading out, deaf to the pointer and the keys.
    Leaving,
}

impl Growth {
    fn scale(self) -> f32 {
        match self {
            Self::Arriving => START_SCALE,
            Self::Up => 1.0,
            Self::Leaving => 1.0 - CLOSE_SHRINK,
        }
    }

    /// The curve the ring takes into this state.
    fn motion(self) -> Anim {
        match self {
            Self::Arriving => Anim::INSTANT,
            Self::Up => tween(RISE_IN, ease_spring()).into(),
            Self::Leaving => tween(FADE_OUT, Easing::LINEAR).into(),
        }
    }
}

impl Ring {
    fn enabled(&self, mode: Mode) -> bool {
        match mode {
            Mode::Window => self.target != Target::None,
            _ => true,
        }
    }

    /// The ring's centre in a panel of `size`.
    fn centre(&self, size: (f32, f32)) -> (f32, f32) {
        if self.preview {
            preview_centre(size)
        } else {
            self.centre
        }
    }

    /// `at` as an offset from the ring's centre.
    fn offset(&self, at: (f32, f32), size: (f32, f32)) -> (f64, f64) {
        let centre = self.centre(size);
        (f64::from(at.0 - centre.0), f64::from(at.1 - centre.1))
    }

    /// The window to outline now: Window's target while the pointer is on it.
    fn outline(&self) -> Option<Rect> {
        let window = self.target.window()?;
        (self.hovered == Some(Mode::Window) && self.growth != Growth::Leaving)
            .then_some(window.bounds)
    }
}

/// Where `ss preview hud` draws the ring in a panel of `size`: the ring and
/// its legend, with [`PREVIEW_MARGIN`] around them, in the middle.
fn preview_centre(size: (f32, f32)) -> (f32, f32) {
    let top = (size.1 - PREVIEW_DISPLAY.1) / 2.0;
    (
        size.0 / 2.0,
        top + (ring::FRAME_RADIUS + PREVIEW_MARGIN) as f32,
    )
}

impl Hud {
    fn new(app: AppHandle<Root>) -> Self {
        Self { app, ring: None }
    }

    /// The ring taking input: the one on screen, unless it is leaving.
    fn live(&mut self) -> Option<&mut Ring> {
        self.ring
            .as_mut()
            .filter(|ring| ring.growth != Growth::Leaving)
    }

    /// Ring `request`, if it is still the one here.
    fn ring(&mut self, request: u64) -> Option<&mut Ring> {
        self.ring.as_mut().filter(|ring| ring.request == request)
    }

    /// The panel's first frame is on screen: the ring grows to full size.
    fn reveal(&mut self, request: u64) {
        if let Some(ring) = self.ring(request)
            && ring.growth == Growth::Arriving
        {
            ring.growth = Growth::Up;
        }
    }

    fn set_target(&mut self, request: u64, target: Target) {
        if let Some(ring) = self.ring(request) {
            ring.target = target;
            self.sync_outline();
        }
    }

    fn pointer_moved(&mut self, at: (f32, f32), size: (f32, f32)) {
        let Some(ring) = self.live() else {
            return;
        };
        match ring.pointer {
            Pointer::Unseen => {
                ring.pointer = Pointer::Resting(at);
                return;
            }
            Pointer::Resting(rest) if rest == at => return,
            Pointer::Resting(_) => ring.pointer = Pointer::Moved,
            Pointer::Moved => {}
        }
        let (dx, dy) = ring.offset(at, size);
        ring.hovered = ring::hover(dx, dy);
        self.sync_outline();
    }

    fn clicked(&mut self, at: (f32, f32), size: (f32, f32)) {
        let Some(ring) = self.live() else {
            return;
        };
        let (dx, dy) = ring.offset(at, size);
        match ring::hit(dx, dy) {
            Hit::Segment(mode) => self.choose(mode),
            Hit::Hub | Hit::Outside => self.close(None),
        }
    }

    /// The held shortcut was let go over ring `request`.
    fn release(&mut self, request: u64) {
        if let Some(mode) = self
            .live()
            .filter(|ring| ring.request == request)
            .and_then(|ring| ring.hovered)
        {
            self.choose(mode);
        }
    }

    fn choose(&mut self, mode: Mode) {
        let Some(ring) = self.live().filter(|ring| ring.enabled(mode)) else {
            return;
        };
        let window = match mode {
            Mode::Window => ring.target.window().cloned(),
            _ => None,
        };
        self.close(Some(Choice { mode, window }));
    }

    /// Starts the ring's way out and reports how it ended, once.
    fn close(&mut self, choice: Option<Choice>) {
        let Some(ring) = self.live() else {
            return;
        };
        ring.growth = Growth::Leaving;
        let request = ring.request;
        self.app.update(move |root, _| close(root, request, choice));
    }

    /// `Root` closed ring `request` (the shortcut again, or a choice this
    /// already knows of).
    fn leave(&mut self, request: u64) {
        if let Some(ring) = self.ring(request) {
            ring.growth = Growth::Leaving;
        }
    }

    /// The panel has left the screen with ring `request` on it: nothing is
    /// left to draw, and `Root` may run what was chosen.
    fn hidden(&mut self, request: u64) {
        self.ring.take_if(|ring| ring.request == request);
        self.app.update(move |root, _| hidden(root, request));
    }

    /// Tells `Root` which window to outline, when that changed.
    fn sync_outline(&mut self) {
        let Some(ring) = &mut self.ring else {
            return;
        };
        let window = ring.outline();
        if std::mem::replace(&mut ring.outlined, window) == window {
            return;
        }
        let request = ring.request;
        self.app
            .update(move |root, _| outline(root, request, window));
    }
}

/// Digits arrive as text. Neither they nor Esc reach the app in front.
fn on_key(hud: &mut Hud, event: &KeyEvent, _: &mut Tx) -> bool {
    if overlay::key(&hud.app, event) {
        return true;
    }
    let mods = event.mods;
    if mods.cmd || mods.ctrl || mods.alt {
        return false;
    }
    let name = match &event.key {
        Key::Escape => "escape",
        Key::Text(text) => text.as_str(),
        _ => return false,
    };
    match ring::key_command(name) {
        Some(KeyCommand::Choose(mode)) => hud.choose(mode),
        Some(KeyCommand::Close) => hud.close(None),
        None => return false,
    }
    true
}

/// A press chooses as it lands, before the button is let go.
fn on_drag(hud: &mut Hud, drag: &mut Drag, _: &mut Tx) {
    if drag.phase == Phase::Down {
        hud.clicked((drag.x, drag.y), (drag.w, drag.h));
    }
}

/// What the hub says.
fn hub_text(
    hovered: Option<Mode>,
    target: &Target,
    recording: bool,
) -> (&'static str, Option<String>) {
    let Some(mode) = hovered else {
        return ("Capture", None);
    };
    let detail = match mode {
        Mode::Window => match target {
            Target::Pending => "…".to_owned(),
            Target::Window(window) => elide(window_name(window), TARGET_CHARS),
            Target::None => "No window".to_owned(),
        },
        Mode::PickWindow => "Point and click".to_owned(),
        Mode::RecordArea | Mode::RecordScreen if recording => "Stops recording".to_owned(),
        Mode::Area | Mode::RecordArea => "Drag to select".to_owned(),
        Mode::Screen | Mode::RecordScreen => "Whole display".to_owned(),
    };
    (mode.label(), Some(detail))
}

/// A window's title, or its app's name when it has none.
fn window_name(window: &WindowInfo) -> &str {
    if window.title.trim().is_empty() {
        &window.app_name
    } else {
        &window.title
    }
}

fn view(hud: &Hud, cx: &mut Cx<Hud>) -> El {
    let Some(ring) = &hud.ring else {
        return el().key(NAME);
    };
    let centre = ring.centre(cx.window_size());
    el().key(NAME)
        .w_full()
        .h_full()
        .hit()
        // Like GPUI, nothing here moves by itself; the ring and the legend
        // ask to.
        .instant_changes()
        .on_pointer_move_local(|hud: &mut Hud, at, _| {
            hud.pointer_moved((at.x, at.y), (at.w, at.h));
        })
        .on_drag(on_drag)
        .child(disc(ring, centre))
        .child(legend(ring, centre))
}

/// The glass disc and everything on it, scaled about the ring's centre.
fn disc(ring: &Ring, centre: (f32, f32)) -> El {
    let radius = ring::DISC_RADIUS as f32;
    let hovered = ring.hovered.filter(|mode| ring.enabled(*mode));
    let whole = || el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
    let face = whole()
        .key("face")
        .instant_changes()
        .child(
            whole()
                .key("disc-edge")
                .radius(radius)
                .border(1.0, alpha(WHITE, 0.6)),
        )
        .child(
            whole()
                .key("lines")
                .shape_with(move |_, _| lines(hovered))
                .a11y_hidden(),
        )
        .child(hub(ring))
        .children(Mode::ALL.map(|mode| segment(ring, mode)));
    overlay::glass(
        el().key("ring")
            .absolute(centre.0 - radius, centre.1 - radius)
            .size(2.0 * radius, 2.0 * radius)
            .animated_changes()
            .scale(ring.growth.scale())
            .scale_motion(ring.growth.motion()),
        radius,
    )
    .child(face)
}

/// The dividers between segments and the hovered one's wedge, in the disc's
/// points.
fn lines(hovered: Option<Mode>) -> Shape {
    let radius = ring::DISC_RADIUS;
    let at = |(x, y): (f64, f64)| [(radius + x) as f32, (radius + y) as f32];
    let mut shape = Shape::new();
    if let Some(mode) = hovered {
        shape = shape.fill_svg(&wedge_path(mode), alpha(WHITE, GLASS_HOVER_ALPHA));
    }
    ring::dividers()
        .into_iter()
        .fold(shape, |shape, (inner, outer)| {
            shape.line(
                at(inner),
                at(outer),
                1.0,
                LineCap::Butt,
                alpha(INK, GLASS_DIVIDER_ALPHA),
            )
        })
}

/// A mode's wedge as SVG path data, in the disc's points.
fn wedge_path(mode: Mode) -> String {
    let radius = ring::DISC_RADIUS;
    let at = |(x, y): (f64, f64)| format!("{:.3} {:.3}", radius + x, radius + y);
    ring::wedge(mode)
        .into_iter()
        .map(|step| match step {
            PathStep::Move(to) => format!("M{}", at(to)),
            PathStep::Line(to) => format!("L{}", at(to)),
            PathStep::Arc {
                radius,
                to,
                clockwise,
            } => format!("A{radius} {radius} 0 0 {} {}", u8::from(clockwise), at(to)),
            PathStep::Corner { control, to } => format!("Q{} {}", at(control), at(to)),
            PathStep::Close => "Z".to_owned(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn hub(ring: &Ring) -> El {
    let (title, detail) = hub_text(ring.hovered, &ring.target, ring.recording);
    let (disc, radius) = (ring::DISC_RADIUS as f32, ring::HUB_RADIUS as f32);
    col()
        .key("hub")
        .absolute(disc - radius, disc - radius)
        .size(2.0 * radius, 2.0 * radius)
        .radius(RADIUS_FULL)
        .fill(alpha(WHITE, GLASS_HUB_ALPHA))
        .border(1.0, alpha(WHITE, 0.7))
        .center()
        .gap(4.0)
        .child(
            text(title)
                .key("hub-title")
                .font(TextStyle::new(TEXT_EMPHASIS, SEMIBOLD).lh(18.0))
                .color(rgb(INK)),
        )
        .children(detail.map(|detail| {
            text(detail)
                .key("hub-detail")
                .font(TextStyle::new(TEXT_XS, REGULAR).lh(14.0))
                .color(detail_color())
        }))
}

/// The hub's second line: ink at 60% in the GPUI source. In its transparent
/// window GPUI blended colour but added coverage (see `region::hint`), so on
/// the hub's white the line came out solid, whatever was behind the glass:
/// the colour ink at 60% has over the hub's white on black.
fn detail_color() -> Color {
    let hub = mix_color(rgb(0x000000), rgb(WHITE), GLASS_HUB_ALPHA);
    mix_color(hub, rgb(INK), 0.6)
}

/// A mode's icon, name and key, centred on its part of the disc.
fn segment(ring: &Ring, mode: Mode) -> El {
    const SIZE: (f32, f32) = (104.0, 72.0);
    let disc = ring::DISC_RADIUS as f32;
    let (dx, dy) = ring::polar(ring::LABEL_RADIUS, mode.angle());
    let enabled = ring.enabled(mode);
    let weight = if ring.hovered == Some(mode) && enabled {
        SEMIBOLD
    } else {
        MEDIUM
    };
    let segment = col()
        .key(format!("segment-{}", mode.key()))
        .role("button")
        .label(mode.label())
        .disabled(!enabled)
        .absolute(
            disc + dx as f32 - SIZE.0 / 2.0,
            disc + dy as f32 - SIZE.1 / 2.0,
        )
        .size(SIZE.0, SIZE.1)
        .center()
        .gap(5.0)
        .child(icon(mode))
        .child(
            text(mode.label())
                .font(TextStyle::new(TEXT_SM, weight).lh(16.0))
                .color(rgb(INK))
                .a11y_hidden(),
        )
        .child(key_caps(&[mode.key().to_owned()], KeyCapSize::Mini).a11y_hidden());
    if enabled {
        segment
    } else {
        // Each piece on its own, as GPUI's `opacity` dimmed them.
        segment.dim(DISABLED_ALPHA)
    }
}

/// The SF Symbol for a mode; `None` for the display, whose symbols all fill
/// the screen, so it is drawn like the design instead.
fn symbol(mode: Mode) -> Option<&'static str> {
    match mode {
        Mode::Area | Mode::RecordArea => Some("viewfinder"),
        Mode::Window => Some("macwindow"),
        Mode::PickWindow => Some("macwindow.and.cursorarrow"),
        Mode::Screen | Mode::RecordScreen => None,
    }
}

/// A mode's 22 pt icon, with the red dot of a record mode.
fn icon(mode: Mode) -> El {
    const SIZE: f32 = 22.0;
    let drawing = match symbol(mode) {
        Some(name) => Symbol::new(name)
            .size(SIZE)
            .rendering(SymbolRendering::Monochrome)
            .color(rgb(INK))
            .el(),
        None => display_icon(SIZE),
    };
    let dot = record_dot(mode).map(|((x, y), diameter)| {
        el().absolute(x - diameter / 2.0, y - diameter / 2.0)
            .size(diameter, diameter)
            .radius(RADIUS_FULL)
            .fill(rgb(RED_500))
    });
    // GPUI laid the symbol out from the box's top-left corner.
    row()
        .size(SIZE, SIZE)
        .items_start()
        .a11y_hidden()
        .child(drawing)
        .children(dot)
}

/// The design's outlined display (a 20-unit drawing) at `size` points.
fn display_icon(size: f32) -> El {
    let unit = size / 20.0;
    let stroke = 1.5 * unit;
    let part = |x: f32, y: f32, width: f32, height: f32| {
        el().absolute(x * unit, y * unit)
            .size(width * unit, height * unit)
    };
    el().size(size, size)
        // The screen: a 16 × 11 rounded rectangle at (2, 3), stroked 1.5.
        .child(
            part(1.25, 2.25, 17.5, 12.5)
                .radius(2.75 * unit)
                .border(stroke, rgb(INK)),
        )
        // The neck and the foot.
        .child(part(9.25, 14.0, 1.5, 3.5).fill(rgb(INK)))
        .child(part(6.25, 16.75, 7.5, 1.5).radius(stroke).fill(rgb(INK)))
}

/// The red recording dot on a record mode's icon: centre and diameter, in
/// points of a 22 pt icon (from the design).
fn record_dot(mode: Mode) -> Option<((f32, f32), f32)> {
    match mode {
        Mode::RecordArea => Some(((11.0, 11.0), 6.0)),
        Mode::RecordScreen => Some(((11.0, 9.35), 5.0)),
        _ => None,
    }
}

/// The legend's glass pill under the ring. It moves with the ring's scale
/// but keeps its size.
fn legend(ring: &Ring, centre: (f32, f32)) -> El {
    let (width, height) = (ring::LEGEND_WIDTH as f32, ring::LEGEND_HEIGHT as f32);
    let offset = ring::LEGEND_OFFSET as f32;
    overlay::glass(
        el().key("legend")
            .absolute(centre.0 - width / 2.0, centre.1 + offset)
            .size(width, height)
            .animated_changes()
            .offset(0.0, offset * (ring.growth.scale() - 1.0))
            .offset_motion(ring.growth.motion()),
        height / 2.0,
    )
    .child(
        row()
            .key("legend-keys")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .instant_changes()
            .center()
            .gap(16.0)
            .child(key_hint("1–6", "Choose"))
            .child(key_hint("Esc", "Exit")),
    )
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use rune::rune_json::Value;
    use rune::{Mods, Runtime, Shell};

    use super::*;
    use crate::app::test::{Fixture, settle};
    use crate::windows::overlay::test::{press, runtime};

    const CENTRE: (f32, f32) = (300.0, 260.0);
    const SIZE: (f32, f32) = (600.0, 560.0);
    const FRAME: f64 = 1.0 / 60.0;

    fn window() -> WindowInfo {
        WindowInfo {
            id: 42,
            pid: 7,
            app_name: "Paper".into(),
            title: "Landing · v3".into(),
            bounds: Rect::new(150.0, 84.0, 900.0, 600.0),
        }
    }

    fn place() -> Place {
        Place {
            bounds: Rect::new(-1920.0, -98.0, 1920.0, 1080.0),
            display: 2,
            centre: CENTRE,
        }
    }

    /// Opens a ring at [`place`], as the shortcut does once it knows where
    /// the pointer is. `released`: the shortcut is not held.
    fn request(app: &mut Runtime<Root>, target: Target, released: bool) -> u64 {
        let mut request = 0;
        app.update(|root, _| {
            request = open(
                root,
                Opening {
                    place: place(),
                    target,
                    hovered: None,
                    released,
                    preview: false,
                },
            );
        });
        request
    }

    /// The panel as `open` leaves it, on its own headless runtime: the open
    /// ring, not yet presented. Its reports reach `app` on `app`'s next frame.
    fn arriving(app: &Runtime<Root>, target: Target) -> Runtime<Hud> {
        let mut hud = Hud::new(app.state.app.clone());
        hud.ring = Some(Ring {
            request: app.state.windows.hud.open.as_ref().unwrap().id,
            centre: CENTRE,
            preview: false,
            target,
            recording: false,
            hovered: None,
            pointer: Pointer::Unseen,
            growth: Growth::Arriving,
            outlined: None,
        });
        runtime(hud, view, SIZE)
    }

    /// Where the pointer rests in [`shown`]: on a mode, as near a display's
    /// edge, where the ring could not be centred on it.
    fn rest() -> (f32, f32) {
        at(150.0, 90.0)
    }

    /// The same, grown to full size, with the pointer at [`rest`]: Rune
    /// reports where it is once after every show.
    fn shown(app: &Runtime<Root>, target: Target) -> Runtime<Hud> {
        let mut hud = arriving(app, target);
        let request = hud.state.ring.as_ref().unwrap().request;
        hud.update(move |hud, _| hud.reveal(request));
        for _ in 0..60 {
            hud.frame(FRAME);
        }
        let (x, y) = rest();
        hud.pointer_move(x, y);
        hud.frame(FRAME);
        hud
    }

    /// A ring on screen whose shortcut was let go.
    fn showing(target: Target) -> (Runtime<Root>, Runtime<Hud>) {
        let mut app = Fixture::new().runtime();
        request(&mut app, target.clone(), true);
        let hud = shown(&app, target);
        (app, hud)
    }

    /// A point `radius` from the ring's centre at `degrees`.
    fn at(radius: f64, degrees: f64) -> (f32, f32) {
        let (dx, dy) = ring::polar(radius, degrees);
        (CENTRE.0 + dx as f32, CENTRE.1 + dy as f32)
    }

    fn hover(hud: &mut Runtime<Hud>, at: (f32, f32)) {
        hud.pointer_move(at.0, at.1);
        hud.frame(FRAME);
    }

    fn click(hud: &mut Runtime<Hud>, at: (f32, f32)) {
        hud.pointer_move(at.0, at.1);
        hud.pointer_down(at.0, at.1);
        hud.frame(FRAME);
        hud.pointer_up(at.0, at.1);
        hud.frame(FRAME);
    }

    fn digit(hud: &mut Runtime<Hud>, key: &str) -> bool {
        press(hud, on_key, Key::Text(key.into()))
    }

    fn ring(hud: &Runtime<Hud>) -> &Ring {
        hud.state.ring.as_ref().unwrap()
    }

    /// The panel's `after_hidden`, which a fixture's handle never runs: the
    /// fade is over and the panel is off screen.
    fn fade_out(hud: &mut Runtime<Hud>) {
        let request = ring(hud).request;
        hud.update(move |hud, _| hud.hidden(request));
        hud.frame(FRAME);
    }

    /// Everything after a choice or a dismissal: `Root` hears of it, the
    /// panel fades out, and what was chosen runs. Returns what ran.
    fn finish(app: &mut Runtime<Root>, hud: &mut Runtime<Hud>) -> Vec<String> {
        app.frame(FRAME);
        if hud.state.ring.is_some() {
            fade_out(hud);
        }
        settle(app);
        app.state.test_notes.clone()
    }

    fn ran(step: Step) -> Vec<String> {
        vec![format!("{step:?}")]
    }

    fn is_open(app: &Runtime<Root>) -> bool {
        app.state.windows.hud.open.is_some()
    }

    #[test]
    fn lays_out_the_ring_around_its_centre() {
        let (_app, hud) = showing(Target::Window(window()));
        let close = |a: f32, b: f32| (a - b).abs() < 0.5;
        let frame = |key: &str| hud.presented(key).unwrap().0;
        let centre = |rect: [f32; 4]| (rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);

        let disc = frame("ring");
        assert!(close(centre(disc).0, CENTRE.0) && close(centre(disc).1, CENTRE.1));
        assert!(close(disc[2], 2.0 * ring::DISC_RADIUS as f32));
        assert!(close(disc[3], 2.0 * ring::DISC_RADIUS as f32));
        let hub = frame("hub");
        assert!(close(centre(hub).0, CENTRE.0) && close(centre(hub).1, CENTRE.1));
        assert!(close(hub[2], 2.0 * ring::HUB_RADIUS as f32));

        for mode in Mode::ALL {
            let segment = frame(&format!("segment-{}", mode.key()));
            let expected = at(ring::LABEL_RADIUS, mode.angle());
            assert!(
                close(centre(segment).0, expected.0) && close(centre(segment).1, expected.1),
                "{mode:?} at {:?}",
                centre(segment)
            );
            // Each label block stays on the disc.
            assert!(segment[1] > disc[1] && segment[1] + segment[3] < disc[1] + disc[3]);
            assert!(segment[0] > disc[0] && segment[0] + segment[2] < disc[0] + disc[2]);
        }
        // Area sits straight above the hub, Screen straight below.
        let (area, screen) = (frame("segment-1"), frame("segment-4"));
        assert!(area[1] + area[3] < hub[1] && screen[1] > hub[1] + hub[3]);

        let legend = frame("legend");
        assert!(close(centre(legend).0, CENTRE.0));
        assert!(
            legend[1] > disc[1] + disc[3],
            "the legend sits under the ring"
        );
        assert!(close(legend[1], CENTRE.1 + ring::LEGEND_OFFSET as f32));
        assert_eq!(
            (legend[2], legend[3]),
            (ring::LEGEND_WIDTH as f32, ring::LEGEND_HEIGHT as f32)
        );
    }

    #[test]
    fn the_glass_is_the_disc_and_the_legend_and_grows_with_the_ring() {
        let mut app = Fixture::new().runtime();
        let request = request(&mut app, Target::Pending, false);
        let mut hud = arriving(&app, Target::Pending);
        let glass = |hud: &Runtime<Hud>| -> Vec<([f32; 4], f32)> {
            hud.system_materials()
                .iter()
                .map(|draw| {
                    let (rect, radius) = draw.points(hud.window_scale());
                    (rect.map(|side| side as f32), radius as f32)
                })
                .collect()
        };
        // Offsets land on whole pixels: a quarter point at most, at 2x.
        let near = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.3);
        let (disc, legend) = (ring::DISC_RADIUS as f32, ring::LEGEND_OFFSET as f32);

        // Before the panel's first frame: 90% of full size about the centre,
        // the legend that much nearer it.
        let small = glass(&hud);
        assert_eq!(small.len(), 2, "the disc and the legend");
        let side = 2.0 * disc * START_SCALE;
        assert!(
            near(
                small[0].0,
                [CENTRE.0 - side / 2.0, CENTRE.1 - side / 2.0, side, side]
            ),
            "{small:?}"
        );
        assert!(
            near(
                small[1].0,
                [
                    CENTRE.0 - 90.0,
                    CENTRE.1 + legend * START_SCALE,
                    180.0,
                    36.0
                ]
            ),
            "{small:?}"
        );
        assert_eq!(small[1].1, 18.0);

        // Another ring's reveal is not this one's.
        hud.update(move |hud, _| hud.reveal(request + 1));
        hud.frame(FRAME);
        assert_eq!(ring(&hud).growth, Growth::Arriving);
        assert!(!hud.animating());

        hud.update(move |hud, _| hud.reveal(request));
        hud.frame(FRAME);
        assert!(hud.animating(), "the ring grows in");
        for _ in 0..60 {
            hud.frame(FRAME);
        }
        assert!(!hud.animating());
        let full = glass(&hud);
        assert!(
            near(
                full[0].0,
                [CENTRE.0 - disc, CENTRE.1 - disc, 2.0 * disc, 2.0 * disc]
            ),
            "{full:?}"
        );
        assert_eq!(full[0].1, disc);
        assert!(
            near(full[1].0, [CENTRE.0 - 90.0, CENTRE.1 + legend, 180.0, 36.0]),
            "{full:?}"
        );

        // On its way out it shrinks a little while the panel fades.
        assert!(press(&mut hud, on_key, Key::Escape));
        assert_eq!(ring(&hud).growth, Growth::Leaving);
        for _ in 0..30 {
            hud.frame(FRAME);
        }
        let side = 2.0 * disc * (1.0 - CLOSE_SHRINK);
        assert!(
            near(
                glass(&hud)[0].0,
                [CENTRE.0 - side / 2.0, CENTRE.1 - side / 2.0, side, side]
            ),
            "{:?}",
            glass(&hud)
        );
    }

    #[test]
    fn number_keys_choose() {
        let (mut app, mut hud) = showing(Target::Window(window()));
        assert!(digit(&mut hud, "2"));
        app.frame(FRAME);
        assert!(!is_open(&app));
        assert!(app.state.test_notes.is_empty(), "the ring fades out first");
        assert_eq!(
            finish(&mut app, &mut hud),
            ran(Step::CaptureWindow(WindowTarget::Chosen(window())))
        );
    }

    #[test]
    fn every_key_does_its_mode_and_no_other_key_is_the_huds() {
        let steps = [
            ("1", Step::Perform(Action::CaptureArea)),
            ("2", Step::CaptureWindow(WindowTarget::Focused)),
            ("3", Step::PickWindow),
            ("4", Step::Perform(Action::CaptureScreen)),
            ("5", Step::Perform(Action::RecordArea)),
            ("6", Step::Perform(Action::RecordScreen)),
        ];
        for (key, step) in steps {
            // The window list has not arrived: Window means the focused one.
            let (mut app, mut hud) = showing(Target::Pending);
            assert!(digit(&mut hud, key), "{key}");
            assert_eq!(finish(&mut app, &mut hud), ran(step), "{key}");
        }

        let (mut app, mut hud) = showing(Target::Pending);
        for key in ["0", "7", "a", " ", "!"] {
            assert!(!digit(&mut hud, key), "{key:?}");
        }
        for key in [Key::Enter, Key::Tab, Key::Backspace] {
            assert!(!press(&mut hud, on_key, key));
        }
        // A digit with a modifier is another app's shortcut.
        for mods in [
            Mods {
                cmd: true,
                ..Mods::default()
            },
            Mods {
                ctrl: true,
                ..Mods::default()
            },
            Mods {
                alt: true,
                ..Mods::default()
            },
        ] {
            let mut handled = true;
            hud.update(|hud, tx| {
                let event = KeyEvent {
                    key: Key::Text("1".into()),
                    mods,
                };
                handled = on_key(hud, &event, tx);
            });
            assert!(!handled, "{mods:?}");
        }
        hud.frame(FRAME);
        assert_eq!(ring(&hud).growth, Growth::Up);
        settle(&mut app);
        assert!(is_open(&app));
        assert!(app.state.test_notes.is_empty());
    }

    #[test]
    fn escape_closes() {
        let (mut app, mut hud) = showing(Target::Pending);
        assert!(press(&mut hud, on_key, Key::Escape));
        assert_eq!(ring(&hud).growth, Growth::Leaving);
        assert!(finish(&mut app, &mut hud).is_empty());
        assert!(!is_open(&app));
        assert_eq!(hud.state.ring, None, "nothing is left to draw");
        assert!(hud.find("ring").is_none());
        assert!(!app.state.is_shut_down());
    }

    #[test]
    fn cmd_q_quits_the_app() {
        let (mut app, mut hud) = showing(Target::Pending);
        assert!(press(&mut hud, on_key, Key::Command('q')));
        app.frame(FRAME);
        assert!(app.state.is_shut_down());
        assert_eq!(app.take_shell_request(), Some(Shell::Quit));
    }

    #[test]
    fn greyed_out_modes_cannot_be_chosen() {
        let (mut app, mut hud) = showing(Target::None);
        assert!(digit(&mut hud, "2"), "the key is still the HUD's");
        assert_eq!(ring(&hud).growth, Growth::Up);
        settle(&mut app);
        assert!(is_open(&app));

        hover(&mut hud, at(100.0, 60.0));
        assert_eq!(ring(&hud).hovered, Some(Mode::Window));
        assert_eq!(
            hub_text(ring(&hud).hovered, &ring(&hud).target, false),
            ("Window", Some("No window".to_owned()))
        );
        // Nothing to outline, and a click there does nothing either.
        app.frame(FRAME);
        assert_eq!(app.state.windows.hud.outlined, None);
        click(&mut hud, at(100.0, 60.0));
        assert_eq!(ring(&hud).growth, Growth::Up);
        // Nor does letting the shortcut go over it.
        let request = ring(&hud).request;
        hud.update(move |hud, _| hud.release(request));
        settle(&mut app);
        assert!(is_open(&app));
        assert!(app.state.test_notes.is_empty());

        // 5 is Record area, although it sits last on the ring.
        assert!(digit(&mut hud, "5"));
        assert_eq!(
            finish(&mut app, &mut hud),
            ran(Step::Perform(Action::RecordArea))
        );
    }

    /// Whether assistive technology is told `key` is disabled.
    fn disabled(hud: &Runtime<Hud>, key: &str) -> bool {
        fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
            if tree.get("key").and_then(Value::as_str) == Some(key) {
                return Some(tree);
            }
            tree.get("children")?
                .as_array()?
                .iter()
                .find_map(|child| node(child, key))
        }
        let tree = hud.accessibility_json();
        let node = node(&tree, key).unwrap_or_else(|| panic!("{key} is not in the tree"));
        assert_eq!(node.get("role").and_then(Value::as_str), Some("button"));
        node.get("states")
            .and_then(Value::as_array)
            .is_some_and(|states| {
                states
                    .iter()
                    .any(|state| state.as_str() == Some("disabled"))
            })
    }

    #[test]
    fn with_no_window_only_the_window_segment_is_disabled() {
        let (_app, mut hud) = showing(Target::None);
        for mode in Mode::ALL {
            let key = format!("segment-{}", mode.key());
            assert_eq!(disabled(&hud, &key), mode == Mode::Window, "{mode:?}");
            assert_eq!(ring(&hud).enabled(mode), mode != Mode::Window);
        }
        // The hub still says what the pointer is on, and why it is no use.
        assert!(
            hud.find("hub-detail").is_none(),
            "only the title until hover"
        );
        hover(&mut hud, at(100.0, 60.0));
        assert!(hud.find("hub-title").is_some() && hud.find("hub-detail").is_some());

        // With a window, or before the list arrives, every mode can be chosen.
        for target in [Target::Pending, Target::Window(window())] {
            let (_app, hud) = showing(target);
            for mode in Mode::ALL {
                assert!(!disabled(&hud, &format!("segment-{}", mode.key())));
            }
        }
    }

    #[test]
    fn pick_window_needs_no_focused_window() {
        let (mut app, mut hud) = showing(Target::None);
        assert!(digit(&mut hud, "3"));
        assert_eq!(finish(&mut app, &mut hud), ran(Step::PickWindow));
    }

    #[test]
    fn a_click_on_a_segment_chooses_it() {
        let (mut app, mut hud) = showing(Target::Window(window()));
        let (x, y) = at(120.0, 180.0);
        hud.pointer_move(x, y);
        hud.pointer_down(x, y);
        hud.frame(FRAME);
        assert_eq!(
            ring(&hud).growth,
            Growth::Leaving,
            "as the press lands, before the button is let go"
        );
        hud.pointer_up(x, y);
        hud.frame(FRAME);
        assert_eq!(
            finish(&mut app, &mut hud),
            ran(Step::Perform(Action::CaptureScreen))
        );
    }

    #[test]
    fn a_click_in_the_hub_closes() {
        let (mut app, mut hud) = showing(Target::Window(window()));
        click(&mut hud, at(20.0, 90.0));
        assert!(finish(&mut app, &mut hud).is_empty());
        assert!(!is_open(&app));
    }

    #[test]
    fn a_click_outside_the_ring_closes() {
        let (mut app, mut hud) = showing(Target::Window(window()));
        click(&mut hud, at(ring::DISC_RADIUS + 20.0, 90.0));
        assert!(finish(&mut app, &mut hud).is_empty());
        assert!(!is_open(&app));
    }

    #[test]
    fn releasing_the_shortcut_chooses_the_hovered_mode() {
        let mut app = Fixture::new().runtime();
        let request = request(&mut app, Target::Window(window()), false);
        let mut hud = shown(&app, Target::Window(window()));
        // Hold, flick past the disc toward Record screen, release.
        hover(&mut hud, at(ring::DISC_RADIUS + 60.0, 240.0));
        assert_eq!(ring(&hud).hovered, Some(Mode::RecordScreen));
        app.update(shortcut_released);
        assert!(app.state.windows.hud.open.as_ref().unwrap().released);
        // What `shortcut_released` sends the panel.
        hud.update(move |hud, _| hud.release(request));
        assert_eq!(
            finish(&mut app, &mut hud),
            ran(Step::Perform(Action::RecordScreen))
        );
    }

    #[test]
    fn a_tap_leaves_the_ring_up_and_the_next_press_closes_it() {
        let mut app = Fixture::new().runtime();
        let request = request(&mut app, Target::Window(window()), false);
        let mut hud = shown(&app, Target::Window(window()));

        // Still held: key repeats of the shortcut are the same press.
        app.update(toggle);
        assert!(is_open(&app));

        // Let go with nothing hovered: the pointer never moved, though it
        // rests on a mode and Rune may say where it is again.
        let (x, y) = rest();
        assert!(ring::hover(f64::from(x - CENTRE.0), f64::from(y - CENTRE.1)).is_some());
        hud.pointer_move(x, y);
        hud.frame(FRAME);
        assert_eq!(ring(&hud).hovered, None);
        app.update(shortcut_released);
        hud.update(move |hud, _| hud.release(request));
        hud.frame(FRAME);
        settle(&mut app);
        assert!(is_open(&app));
        assert_eq!(ring(&hud).growth, Growth::Up);
        assert!(app.state.test_notes.is_empty());

        // A second release (another key's, or late) chooses nothing, even
        // with the pointer on a mode by now.
        hover(&mut hud, at(100.0, 0.0));
        app.update(shortcut_released);
        settle(&mut app);
        assert!(is_open(&app));

        // The shortcut again closes it, and nothing runs.
        app.update(toggle);
        assert!(!is_open(&app));
        // What `close` sends the panel.
        hud.update(move |hud, _| hud.leave(request));
        hud.frame(FRAME);
        assert_eq!(ring(&hud).growth, Growth::Leaving);
        assert!(finish(&mut app, &mut hud).is_empty());
        assert_eq!(hud.state.ring, None);
    }

    #[test]
    fn hovering_follows_the_angle_and_only_the_pointer_sets_it() {
        let (mut app, mut hud) = showing(Target::Window(window()));
        assert_eq!(ring(&hud).hovered, None);
        assert!(hud.find("hub-detail").is_none());

        // Far outside the disc, the angle still counts.
        hover(&mut hud, at(ring::DISC_RADIUS + 100.0, 120.0));
        assert_eq!(ring(&hud).hovered, Some(Mode::PickWindow));
        assert!(hud.find("hub-detail").is_some());
        // Over the hub nothing is hovered.
        hover(&mut hud, at(10.0, 0.0));
        assert_eq!(ring(&hud).hovered, None);

        // Window's target is outlined while the pointer is on Window.
        hover(&mut hud, at(100.0, 60.0));
        assert_eq!(ring(&hud).outlined, Some(window().bounds));
        app.frame(FRAME);
        assert_eq!(app.state.windows.hud.outlined, Some(window().bounds));
        hover(&mut hud, at(100.0, 0.0));
        app.frame(FRAME);
        assert_eq!(app.state.windows.hud.outlined, None);

        // Choosing takes the outline away with the ring.
        hover(&mut hud, at(100.0, 60.0));
        app.frame(FRAME);
        assert_eq!(app.state.windows.hud.outlined, Some(window().bounds));
        assert!(digit(&mut hud, "2"));
        app.frame(FRAME);
        assert_eq!(app.state.windows.hud.outlined, None);
        // A ring on its way out is deaf to the pointer.
        hover(&mut hud, at(100.0, 180.0));
        assert_eq!(ring(&hud).hovered, Some(Mode::Window));
    }

    #[test]
    fn the_outline_follows_the_window_list_when_it_arrives() {
        let mut app = Fixture::new().runtime();
        let request = request(&mut app, Target::Pending, true);
        let mut hud = shown(&app, Target::Pending);
        hover(&mut hud, at(100.0, 60.0));
        app.frame(FRAME);
        assert_eq!(
            hub_text(ring(&hud).hovered, &ring(&hud).target, false).1,
            Some("…".to_owned())
        );
        assert_eq!(app.state.windows.hud.outlined, None);

        // What `set_target` sends the panel.
        hud.update(move |hud, _| hud.set_target(request, Target::Window(window())));
        hud.frame(FRAME);
        app.frame(FRAME);
        assert_eq!(app.state.windows.hud.outlined, Some(window().bounds));

        // Another ring's list is not this one's.
        hud.update(move |hud, _| hud.set_target(request + 1, Target::None));
        assert_eq!(ring(&hud).target, Target::Window(window()));
    }

    #[test]
    fn the_action_waits_for_the_fade_and_the_delay() {
        let (mut app, mut hud) = showing(Target::Window(window()));
        assert!(digit(&mut hud, "1"));
        // However long the fade takes, nothing runs while the panel is up.
        settle(&mut app);
        assert!(!is_open(&app));
        assert!(app.state.windows.hud.chosen.is_some());
        assert!(app.state.test_notes.is_empty());

        // The panel is off screen: the window server gets AFTER_CLOSE.
        let hidden = Instant::now();
        fade_out(&mut hud);
        app.frame(FRAME);
        assert!(app.state.test_notes.is_empty());
        assert_eq!(app.state.jobs(), 1);
        settle(&mut app);
        assert!(hidden.elapsed() >= AFTER_CLOSE);
        assert_eq!(
            app.state.test_notes,
            ran(Step::Perform(Action::CaptureArea))
        );
        assert!(app.state.windows.hud.chosen.is_none());

        // The panel says so once per hide; a repeat runs nothing more.
        hud.update(|hud, _| hud.hidden(1));
        settle(&mut app);
        assert_eq!(app.state.test_notes.len(), 1);
    }

    #[test]
    fn reports_from_a_ring_that_ended_are_ignored() {
        let (mut app, mut first) = showing(Target::Window(window()));
        let old = ring(&first).request;
        // A second panel on the same ring stands for reports queued twice.
        let mut twin = shown(&app, Target::Window(window()));
        assert!(digit(&mut first, "1"));
        app.frame(FRAME);
        // The ring is leaving: its own later input is dropped at the panel…
        assert!(digit(&mut first, "4"));
        click(&mut first, at(120.0, 180.0));
        // …and a report that was already queued is dropped by `Root`.
        assert!(digit(&mut twin, "6"));
        hover(&mut twin, at(100.0, 60.0));
        app.frame(FRAME);
        assert_eq!(app.state.windows.hud.outlined, None);
        assert_eq!(
            app.state.windows.hud.chosen.as_ref().unwrap().choice.mode,
            Mode::Area
        );

        // A new ring before the old one has run: the old choice is dropped,
        // or it would capture the new ring.
        let new = request(&mut app, Target::None, true);
        assert_ne!(new, old);
        let mut second = shown(&app, Target::None);
        fade_out(&mut first);
        settle(&mut app);
        assert!(app.state.test_notes.is_empty());
        assert!(is_open(&app));

        // The old panel state can no longer close or outline the new ring.
        app.update(move |root, _| close(root, old, None));
        app.update(move |root, _| outline(root, old, Some(window().bounds)));
        app.update(move |root, _| set_target(root, old, Target::Pending));
        assert!(is_open(&app));
        assert_eq!(app.state.windows.hud.outlined, None);

        assert!(digit(&mut second, "4"));
        assert_eq!(
            finish(&mut app, &mut second),
            ran(Step::Perform(Action::CaptureScreen))
        );
    }

    #[test]
    fn a_ring_opened_during_the_delay_drops_the_choice() {
        let (mut app, mut hud) = showing(Target::Pending);
        assert!(digit(&mut hud, "4"));
        app.frame(FRAME);
        fade_out(&mut hud);
        // The timer is running.
        app.frame(FRAME);
        assert_eq!(app.state.jobs(), 1);
        request(&mut app, Target::Pending, false);
        settle(&mut app);
        assert!(app.state.test_notes.is_empty());
        assert!(is_open(&app));
    }

    #[test]
    fn reopening_puts_the_ring_back_where_it_was() {
        let mut app = Fixture::new().runtime();
        app.update(|root, tx| reopen(root, place(), Some(window()), tx));
        let open = app.state.windows.hud.open.as_ref().unwrap();
        assert_eq!(open.place, place());
        assert!(open.released, "a press of the shortcut closes it");
        assert!(!open.preview);

        // Pick window found nothing focused.
        app.update(|root, tx| reopen(root, place(), None, tx));
        let mut hud = shown(&app, Target::focused(None));
        assert!(!ring(&hud).enabled(Mode::Window));
        // Pick window again hands the same place on.
        assert!(digit(&mut hud, "3"));
        app.frame(FRAME);
        assert_eq!(
            app.state.windows.hud.chosen.as_ref().unwrap().place,
            place()
        );
        assert_eq!(finish(&mut app, &mut hud), ran(Step::PickWindow));

        app.update(|root, tx| reopen(root, place(), None, tx));
        app.update(toggle);
        assert!(!is_open(&app));
    }

    #[test]
    fn the_preview_draws_the_ring_in_the_middle_and_ends_when_dismissed() {
        let mut app = Fixture::new().runtime();
        let mut options = Options::none();
        options.hover = Some("record-area".into());
        options.no_window = true;
        let surface = preview(&mut app.state, &options).unwrap();
        assert!(matches!(
            surface,
            Surface::Overlay {
                name: NAME,
                display: PREVIEW_DISPLAY
            }
        ));
        assert_eq!(PREVIEW_DISPLAY, (380.0, 444.0));
        let open = app.state.windows.hud.open.as_ref().unwrap();
        assert!(open.preview && open.released);
        let request = open.id;

        // What the preview's panel draws, on the headless display.
        let mut hud = Hud::new(app.state.app.clone());
        hud.ring = Some(Ring {
            request,
            // Wherever the pointer's display put it: the panel's own middle
            // is what counts.
            centre: (900.0, 700.0),
            preview: true,
            target: Target::None,
            recording: false,
            hovered: Some(Mode::RecordArea),
            pointer: Pointer::Unseen,
            growth: Growth::Up,
            outlined: None,
        });
        let mut hud = runtime(hud, view, PREVIEW_DISPLAY);
        let (disc, _) = hud.presented("ring").unwrap();
        assert_eq!(disc, [30.0, 30.0, 320.0, 320.0]);
        let (legend, _) = hud.presented("legend").unwrap();
        assert_eq!(legend, [100.0, 388.0, 180.0, 36.0]);
        // On a real display it stays in the middle.
        assert_eq!(preview_centre((1920.0, 1080.0)), (960.0, 508.0));

        // It outlines nothing and captures nothing: a choice ends the preview.
        hover(&mut hud, (190.0, 30.0));
        assert!(digit(&mut hud, "1"));
        app.frame(FRAME);
        assert!(app.state.windows.hud.chosen.is_none());
        settle(&mut app);
        assert!(app.state.is_shut_down());
        assert!(app.state.test_notes.is_empty());
    }

    #[test]
    fn the_hub_names_the_hovered_mode_and_its_target() {
        let target = Target::Window(window());
        assert_eq!(hub_text(None, &target, false), ("Capture", None));
        assert_eq!(
            hub_text(Some(Mode::Window), &target, false),
            ("Window", Some("Landing · v3".to_owned()))
        );
        assert_eq!(
            hub_text(Some(Mode::Window), &Target::None, false),
            ("Window", Some("No window".to_owned()))
        );
        assert_eq!(
            hub_text(Some(Mode::RecordArea), &target, true).1.as_deref(),
            Some("Stops recording")
        );
        let untitled = WindowInfo {
            title: " ".into(),
            ..window()
        };
        assert_eq!(window_name(&untitled), "Paper");
    }

    #[test]
    fn long_titles_are_elided() {
        assert_eq!(elide("Landing · v3", 18), "Landing · v3");
        assert_eq!(elide("A very long document title", 10), "A very lo…");
        assert_eq!(elide("Trailing space here", 9), "Trailing…");
        assert_eq!(elide("Trailing space here", 9).chars().count(), 9);
    }
}

//! The record-area overlay (port of `Region.tsx` and `selectRegion` in
//! `Windows.ts`): a dimmed panel over one whole display where a drag picks
//! the rectangle to record.
//!
//! It follows the overlay pattern in `windows::overlay`. [`Region`] is the panel's
//! own state: the selection on screen and its drag. [`State`], in `Root`,
//! holds what outlives it: the overlay's handle and the caller's `then`,
//! which is not `Send` and so never leaves `Root`. `Region` only reports
//! that a selection ended ([`close`]); `Root` hides the panel and, after
//! [`AFTER_CLOSE`], hands the result over.

use std::time::Duration;

use color_eyre::eyre::Result;
use rune::{
    Anim, AppHandle, Cursor, Cx, Drag, Effect, El, Family, FillRule, Key, KeyEvent, OverlayHandle,
    OverlaySpec, Path, Phase, Shadow, Shape, SpringPair, Transition, Tx, Vec2, col, el, row, text,
};

use crate::app::Root;
use crate::desktop_ui::{
    FADE_IN, INK, MONO_FONT, MUTED, RADIUS_FULL, RED_500, REGULAR, RISE_IN, SEMIBOLD, TEXT_BASE,
    TEXT_HINT, TEXT_XS, WHITE, alpha, drop_shadow, ease_out_soft, font, label, rgb, tween,
    with_shadows,
};
use crate::displays::{self, Display, Rect};
use crate::preview::{Options, Surface};
use crate::windows::overlay;

/// The overlay's name: `ss preview region -- --window region`.
pub const NAME: &str = "region";

const MIN_SIZE: f64 = 8.0;
/// Black over the display before a drag, and around a selection.
const DIM: f32 = 0.25;
const DIM_AROUND: f32 = 0.32;
/// Let the overlay disappear before anything is recorded.
const AFTER_CLOSE: Duration = Duration::from_millis(180);
/// The hint card's top edge, as a fraction of the display's height.
const HINT_TOP: f32 = 0.18;
/// The display a headless `ss preview region` draws on, in points: the
/// one the GPUI reference pictures were taken on.
const PREVIEW_DISPLAY: (f32, f32) = (1512.0, 982.0);

type Then = Box<dyn FnOnce(&mut Root, Option<Rect>, &mut Tx)>;

/// The overlay's side in `Root`.
#[derive(Default)]
pub struct State {
    /// Made by the first selection, then shown and hidden.
    overlay: Option<OverlayHandle<Region>>,
    /// The selection on screen.
    open: Option<Request>,
    /// Selections that ended, until [`AFTER_CLOSE`] has passed.
    closing: Vec<(Request, Option<Rect>)>,
    requests: u64,
}

struct Request {
    id: u64,
    then: Then,
}

/// Shows the overlay on the display under the pointer, then calls `then`
/// once with the chosen rectangle in global top-left points, or `None` if
/// cancelled. A new request cancels the previous one (its `then` gets
/// `None`).
pub fn select(
    root: &mut Root,
    tx: &mut Tx,
    then: impl FnOnce(&mut Root, Option<Rect>, &mut Tx) + 'static,
) {
    dismiss(root);
    match displays::under_cursor() {
        Ok(display) => {
            open(root, Session::new(display, true), Box::new(then));
            activate();
        }
        Err(error) => {
            tracing::error!(%error, "could not show the region overlay");
            then(root, None, tx);
        }
    }
}

#[cfg(test)]
pub fn is_open(root: &Root) -> bool {
    root.windows.region.open.is_some()
}

/// Cancels the selection on screen, if any: its `then` gets `None`.
pub fn dismiss(root: &mut Root) {
    if let Some(request) = root.windows.region.open.as_ref().map(|open| open.id) {
        close(root, request, None);
    }
}

/// `ss preview region`: the overlay on fixture state, without taking the
/// keys or bringing ss forward. Dismissing it ends the preview. Flag:
/// `--drag x,y,w,h`.
pub fn preview(root: &mut Root, options: &Options) -> Result<Surface> {
    let drag = options.drag_rect()?;
    // A headless run has no display to select on; the fixture's stands in.
    let bounds = Rect::new(
        0.0,
        0.0,
        f64::from(PREVIEW_DISPLAY.0),
        f64::from(PREVIEW_DISPLAY.1),
    );
    let display = displays::under_cursor().unwrap_or(Display {
        bounds,
        work_area: bounds,
        number: 0,
    });
    dismiss(root);
    open(
        root,
        Session::fixture(display, drag),
        Box::new(|root, _, tx| crate::app::quit(root, tx)),
    );
    Ok(Surface::Overlay {
        name: NAME,
        display: PREVIEW_DISPLAY,
    })
}

/// Puts `session` on screen as the open request.
fn open(root: &mut Root, mut session: Session, then: Then) {
    let app = root.app.clone();
    let state = &mut root.windows.region;
    state.requests += 1;
    let request = state.requests;
    session.request = request;
    state.open = Some(Request { id: request, then });
    let panel = state.overlay.get_or_insert_with(|| {
        let handle = app.clone();
        app.overlay(move || (spec(), Region::new(handle)))
    });
    panel.set_display(overlay::on_display(&session.display));
    panel.update(move |region, _| region.session = Some(session));
    panel.fade_in(FADE_IN);
    if session.interactive {
        panel.request_keys();
    }
    // Mounted a frame after the overlay, the hint card rises in.
    panel.after_presented(move |region, _, _| region.reveal(request));
}

/// Ends selection `request` with `rect`: hides the overlay now and calls the
/// request's `then` once the overlay has had time to leave the screen. What
/// [`Region`] reports; a report for a selection that already ended is
/// ignored.
fn close(root: &mut Root, request: u64, rect: Option<Rect>) {
    let state = &mut root.windows.region;
    let Some(open) = state.open.take_if(|open| open.id == request) else {
        return;
    };
    if let Some(panel) = &state.overlay {
        panel.hide();
    }
    state.closing.push((open, rect));
    // Counted as work in flight, so tests can wait for the result.
    let job = root.job();
    root.after("region-result", AFTER_CLOSE, move |root, tx| {
        let closing = &mut root.windows.region.closing;
        if let Some(index) = closing.iter().position(|(closed, _)| closed.id == request) {
            let (closed, rect) = closing.swap_remove(index);
            (closed.then)(root, rect, tx);
        }
        drop(job);
    });
}

/// Brings ss to the front, as the GPUI overlay did (`cx.activate(true)`):
/// macOS shows an app's cursor, here the crosshair, only while that app is
/// active. Only a real selection gets here.
fn activate() {
    use objc2_app_kit::NSApplication;
    use objc2_foundation::MainThreadMarker;

    if cfg!(test) {
        return;
    }
    if let Some(main) = MainThreadMarker::new() {
        // `activate()`, its replacement, only asks: macOS may leave the
        // frontmost app in front, and the crosshair would not show.
        #[allow(deprecated)]
        NSApplication::sharedApplication(main).activateIgnoringOtherApps(true);
    }
}

fn spec() -> OverlaySpec<Region> {
    overlay::full_display(NAME, view)
        .on_key(on_key)
        .on_focus(on_focus)
}

/// The overlay's own state.
pub struct Region {
    /// Where reports go.
    app: AppHandle<Root>,
    /// The selection on screen; `None` while hidden.
    session: Option<Session>,
}

/// One selection, in the overlay's points (the display's, from its top-left).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Session {
    request: u64,
    display: Display,
    /// A real selection takes the keys and is cancelled when it loses them.
    /// The preview's does neither.
    interactive: bool,
    start: Option<(f32, f32)>,
    end: Option<(f32, f32)>,
    /// The hint card is up.
    hint: bool,
}

impl Session {
    fn new(display: Display, interactive: bool) -> Self {
        Self {
            request: 0,
            display,
            interactive,
            start: None,
            end: None,
            hint: false,
        }
    }

    /// The preview's: the hint card up, or `drag` (in the overlay's points)
    /// under way.
    fn fixture(display: Display, drag: Option<Rect>) -> Self {
        let mut session = Self::new(display, false);
        session.hint = true;
        if let Some(rect) = drag {
            session.start = Some((rect.x as f32, rect.y as f32));
            session.end = Some(((rect.x + rect.width) as f32, (rect.y + rect.height) as f32));
        }
        session
    }

    fn rect(&self) -> Option<Rect> {
        Some(rect_between(self.start?, self.end?))
    }
}

impl Region {
    fn new(app: AppHandle<Root>) -> Self {
        Self { app, session: None }
    }

    fn reveal(&mut self, request: u64) {
        if let Some(session) = self.session.as_mut().filter(|s| s.request == request) {
            session.hint = true;
        }
    }

    fn press(&mut self, at: (f32, f32)) {
        if let Some(session) = &mut self.session {
            session.start = Some(at);
            session.end = Some(at);
        }
    }

    fn drag_to(&mut self, at: (f32, f32)) {
        if let Some(session) = self.session.as_mut().filter(|s| s.start.is_some()) {
            session.end = Some(at);
        }
    }

    /// A drag big enough to be one selects; anything smaller was a click.
    fn release(&mut self) {
        let Some(session) = &mut self.session else {
            return;
        };
        match session.rect() {
            Some(rect) if big_enough(rect) => {
                let display = session.display;
                self.end(Some(global_rect(display, Some(rect))));
            }
            _ => self.reset(),
        }
    }

    fn reset(&mut self) {
        if let Some(session) = &mut self.session {
            session.start = None;
            session.end = None;
        }
    }

    /// Return: the whole display.
    fn take_display(&mut self) {
        if let Some(session) = self.session {
            self.end(Some(global_rect(session.display, None)));
        }
    }

    fn cancel(&mut self) {
        self.end(None);
    }

    /// Reports the result, once: hiding the overlay blurs it, and that blur
    /// finds no selection left to cancel.
    fn end(&mut self, rect: Option<Rect>) {
        let Some(session) = self.session.take() else {
            return;
        };
        self.app
            .update(move |root, _| close(root, session.request, rect));
    }
}

fn on_key(region: &mut Region, event: &KeyEvent, _: &mut Tx) -> bool {
    if overlay::key(&region.app, event) {
        return true;
    }
    match event.key {
        Key::Escape => region.cancel(),
        Key::Enter => region.take_display(),
        _ => return false,
    }
    true
}

/// Losing the keys cancels, like the Electron overlay's `blur`.
fn on_focus(region: &mut Region, focused: bool, _: &mut Tx) {
    if !focused && region.session.is_some_and(|session| session.interactive) {
        region.cancel();
    }
}

fn on_drag(region: &mut Region, drag: &mut Drag, _: &mut Tx) {
    let at = (drag.x, drag.y);
    match drag.phase {
        Phase::Down => region.press(at),
        Phase::Move => region.drag_to(at),
        // Escape ends a drag before it reaches `on_key`.
        Phase::Up if drag.escaped() => region.cancel(),
        Phase::Up if drag.cancelled() => region.reset(),
        Phase::Up => region.release(),
    }
}

/// A local selection (or the whole display) in global top-left points.
fn global_rect(display: Display, local: Option<Rect>) -> Rect {
    match local {
        None => display.bounds,
        Some(local) => Rect::new(
            display.bounds.x + local.x,
            display.bounds.y + local.y,
            local.width,
            local.height,
        ),
    }
}

/// The rectangle between two corners, whichever way it was dragged.
fn rect_between(start: (f32, f32), end: (f32, f32)) -> Rect {
    Rect::new(
        f64::from(start.0.min(end.0)),
        f64::from(start.1.min(end.1)),
        f64::from((end.0 - start.0).abs()),
        f64::from((end.1 - start.1).abs()),
    )
}

fn big_enough(rect: Rect) -> bool {
    rect.width >= MIN_SIZE && rect.height >= MIN_SIZE
}

fn view(region: &Region, cx: &mut Cx<Region>) -> El {
    let Some(session) = region.session else {
        return el().key("region");
    };
    let selection = session.rect();
    let (_, height) = cx.window_size();
    let mut root = el()
        .key("region")
        .w_full()
        .h_full()
        .hit()
        .cursor(Cursor::Crosshair)
        // Like GPUI, nothing here moves by itself; the hint card asks to.
        .instant_changes()
        .shape_with(move |size, _| dim(size, selection))
        .on_drag(on_drag);
    if let Some(rect) = selection {
        root = root.child(outline(rect)).child(size_label(rect));
    }
    if session.hint && session.start.is_none() {
        root = root.child(hint(height * HINT_TOP));
    }
    root
}

/// [`DIM`] over the display, or [`DIM_AROUND`] the selection.
fn dim([width, height]: [f32; 2], selection: Option<Rect>) -> Shape {
    let screen = Path::new()
        .move_to([0.0, 0.0])
        .line_to([width, 0.0])
        .line_to([width, height])
        .line_to([0.0, height])
        .close();
    let Some(rect) = selection else {
        return Shape::new().fill_path(&screen, alpha(0x000000, DIM));
    };
    // A drag may leave the display; the hole stays inside it.
    let left = (rect.x as f32).clamp(0.0, width);
    let top = (rect.y as f32).clamp(0.0, height);
    let right = ((rect.x + rect.width) as f32).clamp(0.0, width);
    let bottom = ((rect.y + rect.height) as f32).clamp(0.0, height);
    let path = if right > left && bottom > top {
        screen
            .move_to([left, top])
            .line_to([right, top])
            .line_to([right, bottom])
            .line_to([left, bottom])
            .close()
    } else {
        screen
    };
    Shape::new().fill_path_with(&path, FillRule::EvenOdd, alpha(0x000000, DIM_AROUND))
}

fn outline(rect: Rect) -> El {
    el().key("selection")
        .absolute(rect.x as f32, rect.y as f32)
        .size(rect.width as f32, rect.height as f32)
        .radius(2.0)
        .border(1.0, alpha(WHITE, 0.9))
}

fn size_label(rect: Rect) -> El {
    let size = format!(
        "{} × {}",
        rect.width.round() as i64,
        rect.height.round() as i64
    );
    row()
        .key("size")
        .absolute(rect.x as f32, (rect.y + rect.height) as f32 + 8.0)
        .px(6.0)
        .py(2.0)
        .radius(6.0)
        // Black at 70% in the GPUI source; on the dim it was drawn solid
        // (see `hint`).
        .fill(rgb(0x000000))
        .child(
            text(size)
                .font(font(TEXT_XS, REGULAR).family(Family::Named(MONO_FONT)))
                .color(rgb(WHITE)),
        )
}

/// The hint card, centred `top` points down. Mounted, it fades in and rises
/// 8 pt; a press takes it away at once.
///
/// The colours are what GPUI put on screen, not the source's numbers. In its
/// transparent window GPUI blended colour but added coverage, so anything on
/// the dim came out more opaque than written: the card (white at 96%) and
/// the size label (black at 70%) solid, the card's shadow as deep as if the
/// dim were not under it.
fn hint(top: f32) -> El {
    let dot = with_shadows(
        el().size(8.0, 8.0).radius(RADIUS_FULL).fill(rgb(RED_500)),
        [Shadow {
            spread: 3.0,
            color: alpha(0xef4444, 0.2),
            ..Shadow::default()
        }],
    );
    let card = with_shadows(
        col()
            .key("hint-card")
            .radius(16.0)
            // White at 96% over black, solid. Electron's was white/90 with a
            // backdrop blur (plan §7.6).
            .fill(rgb(0xf5f5f5))
            .px(20.0)
            .py(12.0)
            .items_center(),
        [Shadow {
            spread: -5.0,
            ..drop_shadow(20.0, 25.0, 0.18 / (1.0 - DIM))
        }],
    )
    .child(row().items_center().gap(8.0).child(dot).child(label(
        "Drag to choose what to record",
        TEXT_BASE,
        SEMIBOLD,
        rgb(INK),
    )))
    .child(
        label(
            "↩ whole screen · Esc cancel · click the menu bar timer to stop",
            TEXT_HINT,
            REGULAR,
            rgb(MUTED),
        )
        .mt(4.0),
    );
    row()
        .key("hint")
        .pin(Some(0.0), Some(top), Some(0.0), None)
        .justify_center()
        .animated_changes()
        .transition(Transition {
            insertion: Effect {
                opacity: 0.0,
                offset: Vec2::new(0.0, 8.0),
                ..Effect::IDENTITY
            },
            removal: Effect::IDENTITY,
            pop_layout: true,
            springs: SpringPair::NONE,
        })
        .transition_motion(tween(RISE_IN, ease_out_soft()), Anim::INSTANT)
        .child(card)
}

#[cfg(test)]
mod tests {
    use rune::{Mods, Runtime, Shell};

    use super::*;
    use crate::app::test::{Fixture, settle};
    use crate::windows::overlay::test::{press, runtime};

    fn display() -> Display {
        Display {
            bounds: Rect::new(-1920.0, -98.0, 1920.0, 1080.0),
            work_area: Rect::new(-1920.0, -73.0, 1920.0, 1055.0),
            number: 2,
        }
    }

    /// Opens a selection on [`display`], as `select` does, noting its result.
    fn request(app: &mut Runtime<Root>, interactive: bool) {
        app.update(move |root, _| {
            open(
                root,
                Session::new(display(), interactive),
                Box::new(|root, rect, _| root.test_notes.push(format!("{rect:?}"))),
            );
        });
    }

    /// The overlay as the open request shows it, hint up, on its own
    /// headless runtime. Its reports reach `app` on `app`'s next frame.
    fn shown(app: &Runtime<Root>, interactive: bool) -> Runtime<Region> {
        let mut session = Session::new(display(), interactive);
        session.request = app.state.windows.region.open.as_ref().unwrap().id;
        session.hint = true;
        let mut region = Region::new(app.state.app.clone());
        region.session = Some(session);
        runtime(region, view, (1920.0, 1080.0))
    }

    fn selecting() -> (Runtime<Root>, Runtime<Region>) {
        let mut app = Fixture::new().runtime();
        request(&mut app, true);
        let region = shown(&app, true);
        (app, region)
    }

    fn drag(region: &mut Runtime<Region>, from: (f32, f32), to: (f32, f32)) {
        region.pointer_move(from.0, from.1);
        region.pointer_down(from.0, from.1);
        region.frame(1.0 / 60.0);
        region.pointer_move(to.0, to.1);
        region.frame(1.0 / 60.0);
    }

    fn release(region: &mut Runtime<Region>, at: (f32, f32)) {
        region.pointer_up(at.0, at.1);
        region.frame(1.0 / 60.0);
    }

    #[test]
    fn drags_normalise_in_any_direction() {
        let rect = rect_between((300.0, 200.0), (100.0, 250.0));
        assert_eq!(rect, Rect::new(100.0, 200.0, 200.0, 50.0));
    }

    #[test]
    fn tiny_drags_are_clicks() {
        assert!(!big_enough(Rect::new(0.0, 0.0, f64::from(7.9_f32), 40.0)));
        assert!(!big_enough(Rect::new(0.0, 0.0, 40.0, 7.0)));
        assert!(big_enough(Rect::new(0.0, 0.0, 8.0, 8.0)));
    }

    #[test]
    fn local_rects_become_global_points() {
        let local = Rect::new(10.0, 20.0, 300.0, 200.0);
        assert_eq!(
            global_rect(display(), Some(local)),
            Rect::new(-1910.0, -78.0, 300.0, 200.0)
        );
        // Enter records the whole display.
        assert_eq!(global_rect(display(), None), display().bounds);
    }

    #[test]
    fn a_drag_selects_the_area_in_global_points() {
        let (mut app, mut region) = selecting();
        assert!(is_open(&app.state));
        assert!(region.find("hint").is_some());
        assert!(region.find("selection").is_none());

        // Dragged up and to the left: the outline follows, the hint is gone.
        drag(&mut region, (400.0, 420.0), (100.0, 200.0));
        assert!(region.find("hint").is_none());
        let (frame, _) = region.presented("selection").unwrap();
        assert_eq!(frame, [100.0, 200.0, 300.0, 220.0]);
        let (label, _) = region.presented("size").unwrap();
        assert_eq!((label[0], label[1]), (100.0, 428.0));

        release(&mut region, (100.0, 200.0));
        assert_eq!(region.state.session, None);
        // Nothing is left to draw while `Root` hides the overlay.
        assert!(region.find("selection").is_none());

        // The result waits for the overlay to leave the screen.
        app.frame(1.0 / 60.0);
        assert!(!is_open(&app.state));
        assert!(app.state.test_notes.is_empty());
        settle(&mut app);
        assert_eq!(
            app.state.test_notes,
            [format!(
                "{:?}",
                Some(Rect::new(-1820.0, 102.0, 300.0, 220.0))
            )]
        );
    }

    #[test]
    fn a_click_keeps_the_overlay_up() {
        let (mut app, mut region) = selecting();
        // 7 pt wide: under MIN_SIZE.
        drag(&mut region, (300.0, 300.0), (307.0, 340.0));
        assert!(region.find("hint").is_none());
        release(&mut region, (307.0, 340.0));

        let session = region.state.session.unwrap();
        assert_eq!((session.start, session.end), (None, None));
        assert!(region.find("hint").is_some());
        assert!(region.find("selection").is_none());
        settle(&mut app);
        assert!(is_open(&app.state));
        assert!(app.state.test_notes.is_empty());
    }

    #[test]
    fn return_selects_the_whole_display() {
        let (mut app, mut region) = selecting();
        assert!(press(&mut region, on_key, Key::Enter));
        assert_eq!(region.state.session, None);
        settle(&mut app);
        assert_eq!(
            app.state.test_notes,
            [format!("{:?}", Some(display().bounds))]
        );
    }

    #[test]
    fn escape_cancels() {
        let (mut app, mut region) = selecting();
        assert!(press(&mut region, on_key, Key::Escape));
        settle(&mut app);
        assert_eq!(app.state.test_notes, ["None"]);
        assert!(!is_open(&app.state));

        // Other keys are not the overlay's.
        let (_app, mut region) = selecting();
        assert!(!press(&mut region, on_key, Key::Text("a".into())));
        assert!(region.state.session.is_some());
    }

    #[test]
    fn escape_during_a_drag_cancels() {
        let (mut app, mut region) = selecting();
        drag(&mut region, (100.0, 100.0), (400.0, 400.0));
        // The runtime ends the drag itself; the key never reaches `on_key`.
        region.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        region.frame(1.0 / 60.0);
        assert_eq!(region.state.session, None);
        settle(&mut app);
        assert_eq!(app.state.test_notes, ["None"]);
    }

    #[test]
    fn losing_the_keys_cancels_a_selection_but_not_the_preview() {
        let (mut app, mut region) = selecting();
        region.update(|region, tx| on_focus(region, true, tx));
        assert!(region.state.session.is_some());
        region.update(|region, tx| on_focus(region, false, tx));
        settle(&mut app);
        assert_eq!(app.state.test_notes, ["None"]);
        // Hiding the overlay blurs it again: one result all the same.
        region.update(|region, tx| on_focus(region, false, tx));
        settle(&mut app);
        assert_eq!(app.state.test_notes, ["None"]);

        let mut app = Fixture::new().runtime();
        request(&mut app, false);
        let mut region = shown(&app, false);
        region.update(|region, tx| on_focus(region, false, tx));
        settle(&mut app);
        assert!(is_open(&app.state));
        assert!(app.state.test_notes.is_empty());
    }

    #[test]
    fn a_new_request_cancels_the_one_on_screen() {
        let (mut app, mut first) = selecting();
        app.update(|root, _| dismiss(root));
        request(&mut app, true);
        let mut second = shown(&app, true);
        settle(&mut app);
        assert_eq!(app.state.test_notes, ["None"]);
        assert!(is_open(&app.state));

        // The first overlay's late report changes nothing.
        assert!(press(&mut first, on_key, Key::Enter));
        settle(&mut app);
        assert_eq!(app.state.test_notes, ["None"]);
        assert!(is_open(&app.state));

        assert!(press(&mut second, on_key, Key::Enter));
        settle(&mut app);
        assert_eq!(app.state.test_notes.len(), 2);
        assert!(!is_open(&app.state));
    }

    #[test]
    fn the_hint_card_arrives_after_the_overlay_and_sits_18_percent_down() {
        let mut app = Fixture::new().runtime();
        request(&mut app, true);
        let mut session = Session::new(display(), true);
        session.request = app.state.windows.region.open.as_ref().unwrap().id;
        let mut region = Region::new(app.state.app.clone());
        region.session = Some(session);
        let mut region = runtime(region, view, (1920.0, 1080.0));
        assert!(region.find("hint").is_none());

        // Another selection's reveal is not this one's.
        region.update(move |region, _| region.reveal(session.request + 1));
        region.frame(1.0 / 60.0);
        assert!(region.find("hint").is_none());

        region.update(move |region, _| region.reveal(session.request));
        region.frame(1.0 / 60.0);
        assert!(region.animating(), "the card rises in");
        for _ in 0..60 {
            region.frame(1.0 / 60.0);
        }
        assert!(!region.animating());
        let (card, _) = region.presented("hint-card").unwrap();
        assert!((card[1] - 1080.0 * HINT_TOP).abs() < 0.01, "{card:?}");
        let centre = card[0] + card[2] / 2.0;
        assert!((centre - 960.0).abs() < 0.5, "{card:?}");
    }

    #[test]
    fn cmd_q_quits_the_app() {
        let (mut app, mut region) = selecting();
        assert!(press(&mut region, on_key, Key::Command('q')));
        app.frame(1.0 / 60.0);
        assert!(app.state.is_shut_down());
        assert_eq!(app.take_shell_request(), Some(Shell::Quit));
    }

    #[test]
    fn the_preview_shows_a_drag_under_way_and_ends_when_dismissed() {
        let fixture = Session::fixture(display(), Some(Rect::new(400.0, 300.0, 480.0, 320.0)));
        assert!(fixture.hint && !fixture.interactive);
        assert_eq!(fixture.rect(), Some(Rect::new(400.0, 300.0, 480.0, 320.0)));
        assert_eq!(Session::fixture(display(), None).rect(), None);

        let mut app = Fixture::new().runtime();
        let mut options = Options::none();
        options.drag = Some("400,300,480,320".into());
        let surface = preview(&mut app.state, &options).unwrap();
        assert!(matches!(
            surface,
            Surface::Overlay {
                name: NAME,
                display: PREVIEW_DISPLAY
            }
        ));
        assert!(is_open(&app.state));

        app.update(|root, _| dismiss(root));
        settle(&mut app);
        assert!(app.state.is_shut_down());
    }
}

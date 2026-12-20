//! The floating capture preview (port of `Preview.tsx` and the preview half
//! of `Windows.ts`): a card in the bottom-right corner of the display under
//! the pointer that slides in, hides itself after 6 s unless the pointer is
//! on it, and lets the capture be edited, copied as text, revealed or dragged
//! out as a file.
//!
//! It follows the overlay pattern in `windows::overlay`, with three
//! differences from Region and the HUD. The panel is the card plus an 18 pt
//! gutter, placed by [`window_frame`], not a whole display. It floats at
//! `NSFloatingWindowLevel` and never takes the keys. And only the card takes
//! the pointer (`OverlayInput::Regions` with `El::hit`): the gutter is
//! click-through, and Rune then watches the pointer everywhere, which is
//! what tells the card the pointer left it while another app is in front.
//!
//! [`Card`] is the panel's state: what is drawn, the hover and the drag.
//! [`State`], in `Root`, holds the handle and the card's side of things that
//! are not the panel's: which capture it is, the auto-hide timer and the way
//! out. The card only reports what happened ([`Event`]); `Root` does it.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use color_eyre::eyre::Result;
use rune::{
    Anim, AppHandle, Cx, DisplayTarget, DragImage, DragItem, Effect, El, KeyPolicy, OverlayHandle,
    OverlayInput, OverlayOptions, OverlayPlacement, OverlaySpec, Pixels, Shadow, SpringPair,
    SurfaceFit, Transition, Tx, Vec2, el,
};

use crate::actions;
use crate::app::Root;
use crate::capture_store::CaptureKind;
use crate::desktop_ui::{
    PLAY_BADGE, RADIUS_PREVIEW, SLIDE_IN, SLIDE_OUT, WHITE, alpha, drop_shadow, ease_out_soft,
    ease_spring, image_button, image_button_row, image_chip, image_round_button, play_badge, rgb,
    ring, tween, with_shadows,
};
use crate::displays::{self, Rect};
use crate::preview::{Options, Surface};
use crate::thumbnail::Thumbnail;

/// The overlay's name: `ss preview preview -- --window preview`.
pub const KEY: &str = "preview";

pub const CARD_WIDTH: f64 = 248.0;
/// Transparent gutter for the drop shadow and the slide animation.
const MARGIN: f64 = 18.0;
const SCREEN_INSET: f64 = 6.0;
const VISIBLE_FOR: Duration = Duration::from_millis(6000);
const DRAG_THRESHOLD: f32 = 3.0;
/// The action bar's entrance under the pointer, and the close button's.
const HOVER_TRANSITION: Duration = Duration::from_millis(300);
const CLOSE_FADE: Duration = Duration::from_millis(200);
/// `NSFloatingWindowLevel`: Electron's `alwaysOnTop: "floating"`.
const FLOATING: isize = 3;

const COPIED: &str = "Copied";
const RECORDING_COPIED: &str = "Recording copied";
const TEXT_COPIED: &str = "Text copied";
const NO_TEXT: &str = "No text found";

/// What the card shows.
#[derive(Clone)]
pub struct PreviewPayload {
    pub id: String,
    pub kind: CaptureKind,
    pub path: PathBuf,
    /// Size of the capture: pixels for images, points for recordings.
    pub width: u32,
    pub height: u32,
    pub thumbnail: Thumbnail,
}

/// `round(clamp(248 · h / w, 120, 220))`.
pub fn thumbnail_height(width: u32, height: u32) -> f64 {
    let aspect = f64::from(height) / f64::from(width.max(1));
    (CARD_WIDTH * aspect).clamp(120.0, 220.0).round()
}

/// The panel: the card plus its gutter, 6 pt from the bottom-right corner
/// of the work area. Top-left global points.
pub fn window_frame(work_area: Rect, width: u32, height: u32) -> Rect {
    let window_width = CARD_WIDTH + MARGIN * 2.0;
    let window_height = thumbnail_height(width, height) + MARGIN * 2.0;
    Rect::new(
        work_area.x + work_area.width - window_width - SCREEN_INSET,
        work_area.y + work_area.height - window_height - SCREEN_INSET,
        window_width,
        window_height,
    )
}

/// The overlay's side in `Root`.
#[derive(Default)]
pub struct State {
    /// Made by the first capture, then shown and hidden.
    overlay: Option<OverlayHandle<Card>>,
    /// The card on screen, sliding out included.
    open: Option<Open>,
    requests: u64,
}

struct Open {
    id: u64,
    capture: String,
    kind: CaptureKind,
    path: PathBuf,
    /// What the chip says.
    note: String,
    /// How long the card stays without the pointer; `None` for the
    /// preview's, which stays.
    visible_for: Option<Duration>,
    hovered: bool,
    dragging: bool,
    /// The auto-hide timer that counts: one armed earlier finds another
    /// number here and does nothing.
    timer: u64,
    /// Sliding out: nothing it reports counts any more.
    leaving: bool,
    /// `ss preview`'s card: dismissing it ends the preview.
    preview: bool,
}

/// How a card is put on screen.
enum Life {
    /// A capture's: it slides in and hides itself after this long.
    Timed(Duration),
    /// `ss preview`'s: up at once, as told, until dismissed.
    Fixture { hovered: bool, note: Option<String> },
}

/// What the card tells `Root`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    /// The pointer came onto the card, or left it.
    Hover(bool),
    /// The file is being dragged out, or the drag ended.
    Drag(bool),
    /// A click on the thumbnail, or Edit.
    Open,
    CopyText,
    /// Show in Finder.
    Reveal,
    Close,
}

/// Slides the card in for a new capture on the display under the pointer,
/// replacing the one showing, without taking focus.
pub fn show(root: &mut Root, payload: PreviewPayload, _tx: &mut Tx) {
    match displays::under_cursor() {
        Ok(display) => {
            let frame = window_frame(display.work_area, payload.width, payload.height);
            present(root, payload, frame, Life::Timed(VISIBLE_FOR));
        }
        Err(error) => tracing::error!(%error, "could not show the capture preview"),
    }
}

/// Takes the card away at once (a new capture starts, or the editor opens).
pub fn hide(root: &mut Root, _tx: &mut Tx) {
    let state = &mut root.windows.preview;
    let Some(open) = state.open.take() else {
        return;
    };
    if let Some(panel) = &state.overlay {
        panel.update(move |card, tx| card.clear(open.id, tx));
        panel.hide();
    }
}

/// `ss preview preview`: the card on fixture state where a capture's would
/// be, staying until it is dismissed, which ends the preview. Flags:
/// `--video`, `--hover`, `--chip <text>`.
pub fn preview(root: &mut Root, options: &Options) -> Result<Surface> {
    let payload = crate::preview::card_payload(options)?;
    let size = window_frame(Rect::new(0.0, 0.0, 0.0, 0.0), payload.width, payload.height);
    // A headless run has no display to sit on: the panel is all it draws.
    let frame = match displays::under_cursor() {
        Ok(display) => window_frame(display.work_area, payload.width, payload.height),
        Err(_) => Rect::new(0.0, 0.0, size.width, size.height),
    };
    present(
        root,
        payload,
        frame,
        Life::Fixture {
            hovered: options.hover.is_some(),
            note: options.chip.clone(),
        },
    );
    Ok(Surface::Overlay {
        name: KEY,
        display: (size.width as f32, size.height as f32),
    })
}

/// Puts `payload`'s card on screen at `frame` as the open request. The card
/// of an earlier request is gone at once, sliding out or not.
fn present(root: &mut Root, payload: PreviewPayload, frame: Rect, life: Life) {
    let app = root.app.clone();
    let state = &mut root.windows.preview;
    state.requests += 1;
    let request = state.requests;
    let mut shown = Shown::new(request, &payload);
    let mut open = Open {
        id: request,
        capture: payload.id,
        kind: payload.kind,
        path: payload.path,
        note: shown.note.clone(),
        visible_for: None,
        hovered: false,
        dragging: false,
        timer: 0,
        leaving: false,
        preview: false,
    };
    match life {
        Life::Timed(visible_for) => open.visible_for = Some(visible_for),
        Life::Fixture { hovered, note } => {
            open.preview = true;
            open.hovered = hovered;
            shown.hovered = hovered;
            shown.stage = Stage::Up;
            if let Some(note) = note {
                open.note.clone_from(&note);
                shown.note = note;
            }
        }
    }
    let staged = shown.stage == Stage::Waiting;
    state.open = Some(open);
    let panel = state.overlay.get_or_insert_with(|| {
        let handle = app.clone();
        app.overlay(move || (spec(frame), Card::new(handle)))
    });
    panel.update(move |card, tx| card.show(shown, tx));
    panel.set_placement(Some(placement(frame)));
    panel.show();
    if staged {
        // A show settles what is mounted, so the card mounts, and slides
        // in, a frame after the panel is up.
        panel.after_presented(move |card, _, tx| card.reveal(request, tx));
    }
    arm(root);
}

/// Starts the open card's auto-hide over from its full time, or stops it:
/// it does not run under the pointer, during a drag, on the way out or for
/// the preview's card. Not counted as work in flight: nothing waits for it.
fn arm(root: &mut Root) {
    let Some(open) = &mut root.windows.preview.open else {
        return;
    };
    open.timer += 1;
    let Some(visible_for) = open.visible_for else {
        return;
    };
    if open.hovered || open.dragging || open.leaving {
        return;
    }
    let (request, timer) = (open.id, open.timer);
    root.after("preview-auto-hide", visible_for, move |root, _| {
        let due = root
            .windows
            .preview
            .open
            .as_ref()
            .is_some_and(|open| open.id == request && open.timer == timer);
        if due {
            dismiss(root, request);
        }
    });
}

/// What card `request` reported. A card that was replaced, hidden or is
/// sliding out reports to nobody.
fn report(root: &mut Root, request: u64, event: Event, tx: &mut Tx) {
    let Some(open) = root
        .windows
        .preview
        .open
        .as_mut()
        .filter(|open| open.id == request && !open.leaving)
    else {
        return;
    };
    match event {
        Event::Hover(over) => {
            open.hovered = over;
            arm(root);
        }
        Event::Drag(dragging) => {
            open.dragging = dragging;
            arm(root);
        }
        Event::Open => {
            match open.kind {
                CaptureKind::Image => {
                    let capture = open.capture.clone();
                    // Hides the card at once when the editor opens.
                    actions::open_editor(root, &capture, tx);
                }
                CaptureKind::Video => {
                    let path = open.path.clone();
                    root.shell.reveal(&path);
                }
            }
            dismiss(root, request);
        }
        Event::Reveal => {
            let path = open.path.clone();
            root.shell.reveal(&path);
            dismiss(root, request);
        }
        Event::CopyText => {
            let capture = open.capture.clone();
            actions::copy_text(root, &capture, tx, move |root, result, _| {
                copied(root, request, result);
            });
        }
        Event::Close => dismiss(root, request),
    }
}

/// Copy text finished for card `request`: the chip says how it went. The
/// card stays; a failure is only logged, as Electron's was.
fn copied(root: &mut Root, request: u64, result: Result<usize, String>) {
    let state = &mut root.windows.preview;
    let Some(open) = state.open.as_mut().filter(|open| open.id == request) else {
        return;
    };
    match result {
        Ok(lines) => {
            let note = if lines > 0 { TEXT_COPIED } else { NO_TEXT };
            open.note = note.into();
            if let Some(panel) = &state.overlay {
                panel.update(move |card, _| card.say(request, note));
            }
        }
        Err(error) => tracing::error!(%error, "could not copy the capture's text"),
    }
}

/// Slides card `request` out and hides the panel [`SLIDE_OUT`] later, unless
/// another capture's card took its place by then.
fn dismiss(root: &mut Root, request: u64) {
    let state = &mut root.windows.preview;
    let Some(open) = state
        .open
        .as_mut()
        .filter(|open| open.id == request && !open.leaving)
    else {
        return;
    };
    open.leaving = true;
    open.timer += 1;
    if let Some(panel) = &state.overlay {
        panel.update(move |card, tx| card.leave(request, tx));
    }
    // Counted as work in flight, so tests can wait for the card to go.
    let job = root.job();
    root.after("preview-slide-out", SLIDE_OUT, move |root, tx| {
        gone(root, request, tx);
        drop(job);
    });
}

/// Card `request` has slid out.
fn gone(root: &mut Root, request: u64, tx: &mut Tx) {
    let state = &mut root.windows.preview;
    let Some(open) = state.open.take_if(|open| open.id == request) else {
        return;
    };
    if let Some(panel) = &state.overlay {
        panel.update(move |card, tx| card.clear(request, tx));
        panel.hide();
    }
    if open.preview {
        crate::app::quit(root, tx);
    }
}

/// The panel, first at `frame`; every card after that places it again.
fn spec(frame: Rect) -> OverlaySpec<Card> {
    let size = (frame.width as f32, frame.height as f32);
    OverlaySpec::new(KEY, size, view)
        .options(OverlayOptions {
            placement: Some(placement(frame)),
            display: DisplayTarget::Primary,
            keys: KeyPolicy::None,
            input: OverlayInput::Regions,
            ..OverlayOptions::default()
        })
        .macos_level(FLOATING)
}

/// `frame`, in `displays`' global points, for the panel: on the primary
/// display's point space a rect is global, whichever display it lands on,
/// and the panel draws at that display's scale. The rect is its size too.
fn placement(frame: Rect) -> OverlayPlacement {
    OverlayPlacement::Rect {
        x: frame.x as f32,
        y: frame.y as f32,
        width: frame.width as f32,
        height: frame.height as f32,
    }
}

/// The panel's own state.
pub struct Card {
    /// Where reports go.
    app: AppHandle<Root>,
    /// The card on screen; `None` while hidden.
    shown: Option<Shown>,
}

/// Where a card is between a capture and the panel hiding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// The panel is going up; the card mounts once it is.
    Waiting,
    Up,
    /// Unmounted: what Rune still draws is its slide out.
    Leaving,
}

/// One capture's card.
struct Shown {
    request: u64,
    kind: CaptureKind,
    path: PathBuf,
    /// The card's height: the thumbnail's.
    height: f32,
    thumbnail: Pixels,
    drag_png: Arc<Vec<u8>>,
    /// The drag image in points: its pixel size, like Electron's `startDrag`
    /// icon.
    drag_size: Option<(f32, f32)>,
    note: String,
    stage: Stage,
    hovered: bool,
    /// The file is being dragged out: the pointer has left for the drag, and
    /// the controls stay as they were.
    dragging: bool,
}

impl Shown {
    fn new(request: u64, payload: &PreviewPayload) -> Self {
        let image = &payload.thumbnail.image;
        let note = match payload.kind {
            CaptureKind::Image => COPIED,
            CaptureKind::Video => RECORDING_COPIED,
        };
        Self {
            request,
            kind: payload.kind,
            path: payload.path.clone(),
            height: thumbnail_height(payload.width, payload.height) as f32,
            thumbnail: Pixels::from_shared(image.width, image.height, image.pixels.clone()),
            drag_png: payload.thumbnail.drag_png.clone(),
            drag_size: crate::capture_store::png_size(&payload.thumbnail.drag_png)
                .map(|(width, height)| (width as f32, height as f32)),
            note: note.into(),
            stage: Stage::Waiting,
            hovered: false,
            dragging: false,
        }
    }

    /// The buttons show under the pointer, and stay while its drag is out.
    fn controls(&self) -> bool {
        self.hovered || self.dragging
    }
}

impl Card {
    fn new(app: AppHandle<Root>) -> Self {
        Self { app, shown: None }
    }

    /// A new capture's card takes the panel; the one before is gone at
    /// once, with no slide out.
    fn show(&mut self, shown: Shown, tx: &mut Tx) {
        tx.settle();
        self.shown = Some(shown);
    }

    /// The panel is up: card `request` mounts and slides in.
    fn reveal(&mut self, request: u64, tx: &mut Tx) {
        if let Some(shown) = self.card(request).filter(|s| s.stage == Stage::Waiting) {
            shown.stage = Stage::Up;
            tx.animated();
        }
    }

    /// `Root` dismissed card `request`: it unmounts and slides out.
    fn leave(&mut self, request: u64, tx: &mut Tx) {
        if let Some(shown) = self.card(request).filter(|s| s.stage == Stage::Up) {
            shown.stage = Stage::Leaving;
            tx.animated();
        }
    }

    /// Card `request` is off screen, or must be now.
    fn clear(&mut self, request: u64, tx: &mut Tx) {
        if self.shown.take_if(|s| s.request == request).is_some() {
            tx.settle();
        }
    }

    fn say(&mut self, request: u64, note: &str) {
        if let Some(shown) = self.card(request) {
            shown.note = note.into();
        }
    }

    fn card(&mut self, request: u64) -> Option<&mut Shown> {
        self.shown.as_mut().filter(|s| s.request == request)
    }

    /// The card while it takes the pointer.
    fn live(&mut self) -> Option<&mut Shown> {
        self.shown.as_mut().filter(|s| s.stage == Stage::Up)
    }

    fn send(&mut self, event: Event) {
        let Some(request) = self.live().map(|shown| shown.request) else {
            return;
        };
        self.app
            .update(move |root, tx| report(root, request, event, tx));
    }

    fn hover(&mut self, over: bool, tx: &mut Tx) {
        let Some(shown) = self.live().filter(|s| s.hovered != over) else {
            return;
        };
        shown.hovered = over;
        // The controls come in on their own curves and go at once.
        tx.animated();
        self.send(Event::Hover(over));
    }

    fn drag(&mut self, dragging: bool) {
        let Some(shown) = self.live().filter(|s| s.dragging != dragging) else {
            return;
        };
        shown.dragging = dragging;
        self.send(Event::Drag(dragging));
    }

    /// What a drag past [`DRAG_THRESHOLD`] carries: the capture's file, under
    /// its small picture.
    fn drag_item(&self) -> Option<DragItem> {
        let shown = self.shown.as_ref().filter(|s| s.stage == Stage::Up)?;
        let mut image = DragImage::png(shown.drag_png.as_slice());
        if let Some((width, height)) = shown.drag_size {
            image = image.size(width, height);
        }
        Some(DragItem::new().file(&shown.path).image(image))
    }
}

fn view(card: &Card, _: &mut Cx<Card>) -> El {
    // Like GPUI, nothing here moves by itself; the card and its controls
    // ask to.
    let root = el()
        .key(KEY)
        .w_full()
        .h_full()
        .padding(MARGIN as f32)
        .instant_changes();
    match &card.shown {
        Some(shown) if shown.stage == Stage::Up => root.child(face(shown)),
        _ => root,
    }
}

/// The card. Mounted, it slides in from 110% of its width to the right on
/// the spring, fading in on the same curve (`slide-in`); unmounted, it
/// slides 60% of its width out while fading (`slide-out`). The spring's
/// overshoot, 12 pt to the left, stays inside the gutter.
fn face(shown: &Shown) -> El {
    let width = CARD_WIDTH as f32;
    let slid = |by: f32| Effect {
        opacity: 0.0,
        offset: Vec2::new(width * by, 0.0),
        ..Effect::IDENTITY
    };
    let (slide_in, slide_out) = (
        tween(SLIDE_IN, ease_spring()),
        tween(SLIDE_OUT, ease_out_soft()),
    );
    let mut content = el()
        .key("content")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        // GPUI clipped the card's content to its bounds; the controls'
        // shadows stop at its edge.
        .clip_rounded(RADIUS_PREVIEW)
        .instant_changes()
        .child(thumbnail(shown, width))
        // The chip fades in with the card. GPUI gave it 260 ms of its own
        // on top; Rune folds a fade inside an entering element into that
        // element's.
        .child(
            image_chip(shown.note.clone())
                .key("chip")
                .absolute(8.0, 8.0),
        );
    if shown.kind == CaptureKind::Video {
        content = content.child(play_badge().key("play").absolute(
            (width - PLAY_BADGE) / 2.0,
            (shown.height - PLAY_BADGE) / 2.0,
        ));
    }
    if shown.controls() {
        content = content
            .child(close_button(width))
            .child(action_bar(shown.kind));
    }
    with_shadows(
        el().key(format!("card-{}", shown.request))
            .size(width, shown.height)
            .radius(RADIUS_PREVIEW)
            .fill(rgb(WHITE)),
        [
            // Black at 14% in the GPUI source. GPUI added it to the shadows
            // under it where Rune lays it over them (see `region::hint`).
            ring(0.17),
            Shadow {
                y: 10.0,
                blur: 60.0,
                spread: -6.0,
                color: alpha(0x14_1428, f32::from(0x59_u8) / 255.0),
                ..Shadow::default()
            },
            drop_shadow(2.0, 6.0, 0.08),
        ],
    )
    // The card is what takes the pointer; the gutter lets it through.
    .hit()
    .on_hover_change(Card::hover)
    .animated_changes()
    .transition(Transition {
        insertion: slid(1.1),
        removal: slid(0.6),
        pop_layout: true,
        springs: SpringPair::NONE,
    })
    .transition_motion(slide_in, slide_out)
    .transition_opacity_motion(slide_in, slide_out)
    .child(content)
}

/// The capture, covering the card: a click opens it, a drag takes its file
/// out. Electron's hover zoom is left out, as it was on GPUI.
fn thumbnail(shown: &Shown, width: f32) -> El {
    let title = match shown.kind {
        CaptureKind::Image => "Edit capture",
        CaptureKind::Video => "Show recording in Finder",
    };
    el().key("thumbnail")
        .role("button")
        .label(title)
        .absolute(0.0, 0.0)
        .size(width, shown.height)
        .radius(RADIUS_PREVIEW)
        .on_press(|card: &mut Card, _: &mut Tx| card.send(Event::Open))
        .drag_out(Card::drag_item)
        .drag_threshold(DRAG_THRESHOLD)
        .on_drag_start(|card: &mut Card, _| card.drag(true))
        .on_drag_end(|card: &mut Card, _, _| card.drag(false))
        .pixels_fit(&shown.thumbnail, SurfaceFit::Fill)
}

/// The close button, in the card's top-right corner: it fades in.
fn close_button(width: f32) -> El {
    image_round_button("dismiss", "Close", "xmark", |card: &mut Card, _| {
        card.send(Event::Close);
    })
    .absolute(width - 8.0 - crate::desktop_ui::IMAGE_ROUND_BUTTON, 8.0)
    .animated_changes()
    .transition(Transition {
        insertion: Effect {
            opacity: 0.0,
            ..Effect::IDENTITY
        },
        removal: Effect::IDENTITY,
        pop_layout: true,
        springs: SpringPair::NONE,
    })
    .transition_opacity_motion(tween(CLOSE_FADE, rune::Easing::Linear), Anim::INSTANT)
}

/// The buttons along the card's bottom edge: they fade in and rise 8 pt.
fn action_bar(kind: CaptureKind) -> El {
    let buttons = match kind {
        CaptureKind::Image => vec![
            image_button("edit", "Edit", |card: &mut Card, _| {
                card.send(Event::Open);
            }),
            image_button("copy-text", "Copy text", |card: &mut Card, _| {
                card.send(Event::CopyText);
            }),
        ],
        CaptureKind::Video => vec![image_button(
            "show-in-finder",
            "Show in Finder",
            |card: &mut Card, _| card.send(Event::Reveal),
        )],
    };
    let curve = tween(HOVER_TRANSITION, ease_out_soft());
    image_button_row(buttons)
        .key("actions")
        .pin(Some(8.0), None, Some(8.0), Some(8.0))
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
        .transition_motion(curve, Anim::INSTANT)
        .transition_opacity_motion(curve, Anim::INSTANT)
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;
    use std::time::Instant;

    use rune::Runtime;

    use super::*;
    use crate::app::test::{Fixture, settle};
    use crate::capture_store::Capture;
    use crate::ocr::{TextLayout, TextLine};
    use crate::shell::{FakeShell, ShellCall};
    use crate::windows::editor;
    use crate::windows::overlay::test::runtime;

    /// Where the fixture's cards go: the corner of a laptop's work area.
    fn frame() -> Rect {
        window_frame(Rect::new(0.0, 33.0, 1512.0, 856.0), 1601, 948)
    }

    /// The panel of [`frame`], and points in it: clear thumbnail, and the
    /// middles of the chip, the close button and the two buttons.
    const PANEL: (f32, f32) = (284.0, 183.0);
    const THUMBNAIL: (f32, f32) = (142.0, 100.0);
    const CHIP: (f32, f32) = (50.0, 36.0);
    const CLOSE: (f32, f32) = (246.0, 38.0);
    const LEFT_BUTTON: (f32, f32) = (82.0, 143.0);
    const RIGHT_BUTTON: (f32, f32) = (201.0, 143.0);
    const GUTTER: (f32, f32) = (6.0, 6.0);

    /// A 1601 × 948 capture in the fixture's history, its file on disk.
    fn capture(app: &mut Runtime<Root>, kind: CaptureKind) -> PreviewPayload {
        let name = match kind {
            CaptureKind::Image => "capture.png",
            CaptureKind::Video => "recording.mov",
        };
        let path = app.state.paths.captures.join(name);
        let image = image::RgbaImage::from_pixel(496, 294, image::Rgba([20, 120, 220, 255]));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        image
            .save_with_format(&path, image::ImageFormat::Png)
            .unwrap();
        let capture = Capture {
            id: "capture".into(),
            kind,
            path: path.clone(),
        };
        app.update(move |root, _| actions::register(root, capture));
        PreviewPayload {
            id: "capture".into(),
            kind,
            path,
            width: 1601,
            height: 948,
            thumbnail: crate::thumbnail::for_preview(&image).unwrap(),
        }
    }

    /// Shows `payload` as a capture does, staying `visible_for`.
    fn request(app: &mut Runtime<Root>, payload: &PreviewPayload, visible_for: Duration) -> u64 {
        let payload = payload.clone();
        app.update(move |root, _| present(root, payload, frame(), Life::Timed(visible_for)));
        open(app).id
    }

    /// The open request's card on its own headless runtime, slid in: what
    /// the panel shows once its `after_presented` has run. Its reports reach
    /// `app` on `app`'s next frame.
    fn shown(app: &Runtime<Root>, payload: &PreviewPayload) -> Runtime<Card> {
        let request = open(app).id;
        let mut card = Card::new(app.state.app.clone());
        card.shown = Some(Shown::new(request, payload));
        let mut card = runtime(card, view, PANEL);
        card.update(move |card, tx| card.reveal(request, tx));
        finish(&mut card);
        card
    }

    /// A capture's card, up for a minute.
    fn up(kind: CaptureKind) -> (Runtime<Root>, Rc<FakeShell>, Runtime<Card>) {
        let fixture = Fixture::new();
        let shell = fixture.shell.clone();
        let mut app = fixture.runtime();
        let payload = capture(&mut app, kind);
        request(&mut app, &payload, Duration::from_secs(60));
        let card = shown(&app, &payload);
        (app, shell, card)
    }

    fn open(app: &Runtime<Root>) -> &Open {
        app.state
            .windows
            .preview
            .open
            .as_ref()
            .expect("a card is up")
    }

    fn is_open(app: &Runtime<Root>) -> bool {
        app.state.windows.preview.open.is_some()
    }

    /// The card element of request `request`, in the panel's points.
    fn card_frame(card: &Runtime<Card>, request: u64) -> Option<([f32; 4], f32)> {
        card.presented(&format!("card-{request}"))
    }

    /// Lets every entrance and exit under way finish.
    fn finish(card: &mut Runtime<Card>) {
        for _ in 0..60 {
            card.frame(1.0 / 60.0);
        }
        assert!(!card.animating());
    }

    fn point(card: &mut Runtime<Card>, at: (f32, f32)) {
        card.pointer_move(at.0, at.1);
        card.frame(1.0 / 60.0);
    }

    /// A click as the pointer makes it, so what is under it decides.
    fn click(card: &mut Runtime<Card>, at: (f32, f32)) {
        point(card, at);
        card.pointer_down(at.0, at.1);
        card.frame(1.0 / 60.0);
        card.pointer_up(at.0, at.1);
        card.frame(1.0 / 60.0);
    }

    /// Frames `app` until `done`, for at most five seconds.
    fn wait(app: &mut Runtime<Root>, done: impl Fn(&Runtime<Root>) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            app.frame(1.0 / 60.0);
            if done(app) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        false
    }

    fn run_for(app: &mut Runtime<Root>, time: Duration) {
        let until = Instant::now() + time;
        while Instant::now() < until {
            app.frame(1.0 / 60.0);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn editors(app: &Runtime<Root>) -> usize {
        let windows = &app.state.windows;
        windows
            .open
            .keys()
            .filter(|key| key.starts_with(editor::KEY_PREFIX))
            .count()
    }

    fn text(lines: usize) -> Arc<TextLayout> {
        let lines = (0..lines)
            .map(|line| TextLine {
                text: format!("line {line}"),
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
                words: Vec::new(),
            })
            .collect();
        Arc::new(TextLayout {
            width: 1601.0,
            height: 948.0,
            lines,
        })
    }

    /// What the panel's chip says.
    fn chip(card: &Runtime<Card>) -> String {
        card.state.shown.as_ref().unwrap().note.clone()
    }

    #[test]
    fn thumbnail_height_is_clamped_like_electron() {
        assert_eq!(thumbnail_height(1601, 948), 147.0);
        assert_eq!(thumbnail_height(1000, 100), 120.0);
        assert_eq!(thumbnail_height(500, 1000), 220.0);
        assert_eq!(thumbnail_height(0, 0), 120.0);
        // Rounded to whole points.
        assert_eq!(thumbnail_height(1000, 500), 124.0);
        assert_eq!(thumbnail_height(1000, 600), 149.0);
    }

    #[test]
    fn window_sits_in_the_bottom_right_of_the_work_area() {
        // A laptop display with the menu bar and no Dock.
        assert_eq!(
            frame(),
            Rect::new(
                1512.0 - 284.0 - 6.0,
                33.0 + 856.0 - 183.0 - 6.0,
                284.0,
                183.0
            )
        );
        // An external display left of and above the primary one.
        let work_area = Rect::new(-2560.0, -1415.0, 2560.0, 1415.0);
        assert_eq!(
            window_frame(work_area, 400, 800),
            Rect::new(-290.0, -1415.0 + 1415.0 - 256.0 - 6.0, 284.0, 256.0)
        );
    }

    #[test]
    fn the_card_fills_the_panel_less_its_gutter_and_only_it_takes_the_pointer() {
        let (app, _, mut card) = up(CaptureKind::Image);
        let request = open(&app).id;
        assert_eq!(
            card_frame(&card, request),
            Some(([18.0, 18.0, 248.0, 147.0], 1.0))
        );
        assert_eq!(
            card.presented("thumbnail"),
            Some(([18.0, 18.0, 248.0, 147.0], 1.0))
        );
        let (note, _) = card.presented("chip").unwrap();
        assert_eq!((note[0], note[1]), (26.0, 26.0));
        assert_eq!(chip(&card), "Copied");
        assert!(card.find("play").is_none());
        // The gutter lets clicks through to what is under the panel.
        assert_eq!(card.hit_regions(), [[18.0, 18.0, 266.0, 165.0]]);
        // No controls until the pointer is on the card.
        assert!(card.find("dismiss").is_none() && card.find("actions").is_none());
        point(&mut card, GUTTER);
        assert!(card.find("dismiss").is_none());
    }

    #[test]
    fn it_slides_in_from_the_right_on_the_spring_and_out_to_the_right() {
        let fixture = Fixture::new();
        let mut app = fixture.runtime();
        let payload = capture(&mut app, CaptureKind::Image);
        let request = request(&mut app, &payload, Duration::from_secs(60));
        let mut card = Card::new(app.state.app.clone());
        card.shown = Some(Shown::new(request, &payload));
        let mut card = runtime(card, view, PANEL);
        // Nothing is drawn until the panel is up.
        assert_eq!(card_frame(&card, request), None);
        assert!(card.hit_regions().is_empty());

        // Another capture's reveal is not this one's.
        card.update(move |card, tx| card.reveal(request + 1, tx));
        card.frame(1.0 / 60.0);
        assert_eq!(card_frame(&card, request), None);

        card.update(move |card, tx| card.reveal(request, tx));
        card.frame(1.0 / 60.0);
        let (first, opacity) = card_frame(&card, request).unwrap();
        // 110% of the card's width to the right, nearly clear.
        assert!(first[0] > 18.0 + 248.0 * 0.9 && first[0] < 18.0 + 248.0 * 1.1);
        assert!(opacity < 0.2, "{opacity}");
        // Everything on the card fades with it.
        assert_eq!(card.presented("chip").unwrap().1, opacity);
        let mut furthest = first[0];
        let mut frames = 1;
        while card.animating() {
            card.frame(1.0 / 60.0);
            frames += 1;
            furthest = furthest.min(card_frame(&card, request).unwrap().0[0]);
            assert!(frames < 60, "the slide never ends");
        }
        // 520 ms, past its place by the spring's overshoot and back.
        assert!((31..=33).contains(&frames), "{frames}");
        assert!(furthest < 18.0 - 10.0 && furthest > 0.0, "{furthest}");
        assert_eq!(
            card_frame(&card, request),
            Some(([18.0, 18.0, 248.0, 147.0], 1.0))
        );

        // Out: 60% of its width in 260 ms, fading, then nothing.
        card.update(move |card, tx| card.leave(request, tx));
        card.frame(1.0 / 60.0);
        assert!(card.animating());
        let mut last = card_frame(&card, request).unwrap();
        let mut frames = 1;
        while card.animating() {
            card.frame(1.0 / 60.0);
            frames += 1;
            if let Some(now) = card_frame(&card, request) {
                assert!(now.0[0] >= last.0[0] && now.1 <= last.1);
                last = now;
            }
            assert!(frames < 60, "the slide never ends");
        }
        // Rune drops the card once it has all but faded, a few frames short
        // of the 260 ms `Root` waits before hiding the panel.
        assert!((11..=17).contains(&frames), "{frames}");
        assert!(last.1 < 0.02, "{last:?}");
        assert!(last.0[0] > 18.0 + 248.0 * 0.55 && last.0[0] <= 18.0 + 248.0 * 0.6);
        assert_eq!(card_frame(&card, request), None);
        assert!(card.hit_regions().is_empty());
    }

    #[test]
    fn hides_itself_after_its_time() {
        let fixture = Fixture::new();
        let mut app = fixture.runtime();
        let payload = capture(&mut app, CaptureKind::Image);
        let started = Instant::now();
        let request = request(&mut app, &payload, Duration::from_millis(200));
        assert!(!open(&app).leaving);

        assert!(wait(&mut app, |app| open(app).leaving));
        assert!(started.elapsed() >= Duration::from_millis(200));
        // The panel hides once the card has slid out.
        assert_eq!(open(&app).id, request);
        let leaving = Instant::now();
        settle(&mut app);
        assert!(!is_open(&app));
        assert!(leaving.elapsed() >= SLIDE_OUT.mul_f32(0.9));
    }

    #[test]
    fn the_pointer_on_the_card_pauses_auto_hide() {
        let fixture = Fixture::new();
        let mut app = fixture.runtime();
        let payload = capture(&mut app, CaptureKind::Image);
        let visible_for = Duration::from_millis(250);
        request(&mut app, &payload, visible_for);
        let mut card = shown(&app, &payload);

        point(&mut card, THUMBNAIL);
        app.frame(1.0 / 60.0);
        assert!(open(&app).hovered);
        run_for(&mut app, visible_for * 2);
        assert!(!open(&app).leaving, "it stays under the pointer");

        // Leaving starts the full time over.
        point(&mut card, GUTTER);
        let left = Instant::now();
        app.frame(1.0 / 60.0);
        assert!(!open(&app).hovered);
        assert!(wait(&mut app, |app| open(app).leaving));
        assert!(left.elapsed() >= visible_for);
    }

    #[test]
    fn a_new_capture_restarts_the_cycle() {
        let fixture = Fixture::new();
        let mut app = fixture.runtime();
        let payload = capture(&mut app, CaptureKind::Image);
        let first = request(&mut app, &payload, Duration::from_millis(200));
        run_for(&mut app, Duration::from_millis(120));
        let second_at = Instant::now();
        let second = request(&mut app, &payload, Duration::from_millis(400));
        assert_ne!(first, second);

        // The first card's timer must not hide the second.
        run_for(&mut app, Duration::from_millis(200));
        assert_eq!(open(&app).id, second);
        assert!(!open(&app).leaving);
        assert!(wait(&mut app, |app| open(app).leaving));
        assert!(second_at.elapsed() >= Duration::from_millis(400));
        settle(&mut app);
        assert!(!is_open(&app));

        // A slide out overtaken by a new capture must not hide it either.
        let third = request(&mut app, &payload, Duration::from_secs(60));
        app.update(move |root, _| dismiss(root, third));
        assert!(open(&app).leaving);
        let fourth = request(&mut app, &payload, Duration::from_secs(60));
        settle(&mut app);
        assert_eq!(open(&app).id, fourth);
        assert!(!open(&app).leaving);
    }

    #[test]
    fn a_new_card_takes_the_panel_from_one_sliding_out() {
        let (app, _, mut card) = up(CaptureKind::Image);
        let first = open(&app).id;
        card.update(move |card, tx| card.leave(first, tx));
        card.frame(1.0 / 60.0);
        card.frame(1.0 / 60.0);
        assert!(card_frame(&card, first).is_some(), "it is sliding out");

        let payload = PreviewPayload {
            kind: CaptureKind::Video,
            ..capture_payload()
        };
        let second = first + 1;
        card.update(move |card, tx| card.show(Shown::new(second, &payload), tx));
        card.frame(1.0 / 60.0);
        // No slide out for the old card, and the new one waits for the panel.
        assert_eq!(card_frame(&card, first), None);
        assert_eq!(card_frame(&card, second), None);
        assert!(!card.animating());

        // What `Root` still sends for the old card finds another.
        card.update(move |card, tx| {
            card.reveal(first, tx);
            card.say(first, TEXT_COPIED);
            card.clear(first, tx);
        });
        card.frame(1.0 / 60.0);
        assert_eq!(card_frame(&card, second), None);
        card.update(move |card, tx| card.reveal(second, tx));
        finish(&mut card);
        assert_eq!(
            card_frame(&card, second),
            Some(([18.0, 18.0, 248.0, 147.0], 1.0))
        );
        assert_eq!(chip(&card), "Recording copied");
    }

    /// A payload that is in no history.
    fn capture_payload() -> PreviewPayload {
        let image = image::RgbaImage::from_pixel(496, 294, image::Rgba([20, 120, 220, 255]));
        PreviewPayload {
            id: "elsewhere".into(),
            kind: CaptureKind::Image,
            path: PathBuf::from("/tmp/ss-test/elsewhere.png"),
            width: 1601,
            height: 948,
            thumbnail: crate::thumbnail::for_preview(&image).unwrap(),
        }
    }

    #[test]
    fn the_controls_come_in_under_the_pointer_and_go_at_once() {
        let (_app, _, mut card) = up(CaptureKind::Image);
        point(&mut card, THUMBNAIL);
        // The close button fades in; the bar fades in and rises 8 pt.
        let (close, fade) = card.presented("dismiss").unwrap();
        assert_eq!(close, [234.0, 26.0, 24.0, 24.0]);
        assert!(fade < 0.2, "{fade}");
        let (bar, fade) = card.presented("actions").unwrap();
        assert!(bar[1] > 129.0 + 6.0 && bar[1] <= 129.0 + 8.0, "{bar:?}");
        assert!(fade < 0.3, "{fade}");
        for _ in 0..11 {
            card.frame(1.0 / 60.0);
        }
        assert!(card.animating(), "the bar takes 300 ms");
        assert!(card.presented("dismiss").unwrap().1 > 0.99, "200 ms");
        finish(&mut card);
        assert_eq!(
            card.presented("actions"),
            Some(([26.0, 129.0, 232.0, 28.0], 1.0))
        );
        assert_eq!(
            card.presented("edit"),
            Some(([26.0, 129.0, 113.0, 28.0], 1.0))
        );
        assert_eq!(
            card.presented("copy-text"),
            Some(([145.0, 129.0, 113.0, 28.0], 1.0))
        );
        assert!(card.find("show-in-finder").is_none());

        // Onto a button is not off the card.
        point(&mut card, LEFT_BUTTON);
        assert!(card.find("actions").is_some());
        point(&mut card, GUTTER);
        assert!(card.find("dismiss").is_none() && card.find("actions").is_none());
        assert!(!card.animating());
    }

    #[test]
    fn a_click_on_the_thumbnail_or_edit_opens_the_editor_and_hides_the_card() {
        for at in [THUMBNAIL, CHIP, LEFT_BUTTON] {
            let (mut app, shell, mut card) = up(CaptureKind::Image);
            // The editor asks for the capture's text: known, so no Vision.
            app.update(|root, _| actions::remember_text(root, "capture", text(3)));
            click(&mut card, at);
            app.frame(1.0 / 60.0);
            assert_eq!(editors(&app), 1, "a click at {at:?}");
            // `actions::open_editor` takes the card away at once.
            assert!(!is_open(&app));
            assert_eq!(shell.calls(), []);
            settle(&mut app);
        }
    }

    #[test]
    fn a_capture_that_is_gone_only_dismisses_the_card() {
        let fixture = Fixture::new();
        let shell = fixture.shell.clone();
        let mut app = fixture.runtime();
        let payload = capture_payload();
        request(&mut app, &payload, Duration::from_secs(60));
        let mut card = shown(&app, &payload);
        click(&mut card, THUMBNAIL);
        app.frame(1.0 / 60.0);
        assert_eq!(editors(&app), 0);
        assert!(open(&app).leaving);
        assert!(
            matches!(&shell.calls()[..], [ShellCall::Notify(..)]),
            "{:?}",
            shell.calls()
        );
        settle(&mut app);
        assert!(!is_open(&app));
    }

    #[test]
    fn controls_do_not_click_through_to_the_thumbnail() {
        let (mut app, _, mut card) = up(CaptureKind::Image);
        app.update(|root, _| actions::remember_text(root, "capture", text(3)));
        click(&mut card, RIGHT_BUTTON);
        app.frame(1.0 / 60.0);
        assert_eq!(editors(&app), 0, "Copy text must not open the editor");
        assert!(!open(&app).leaving, "Copy text leaves the card up");

        click(&mut card, CLOSE);
        app.frame(1.0 / 60.0);
        assert_eq!(
            editors(&app),
            0,
            "the close button must not open the editor"
        );
        assert!(open(&app).leaving);
        settle(&mut app);
        assert!(!is_open(&app));
    }

    #[test]
    fn copy_text_updates_the_chip() {
        let (mut app, shell, mut card) = up(CaptureKind::Image);
        let request = open(&app).id;
        assert_eq!(
            (open(&app).note.as_str(), chip(&card).as_str()),
            ("Copied", "Copied")
        );

        app.update(|root, _| actions::remember_text(root, "capture", text(3)));
        click(&mut card, RIGHT_BUTTON);
        settle(&mut app);
        assert_eq!(open(&app).note, "Text copied");
        assert_eq!(
            shell.calls(),
            [ShellCall::CopyText("line 0\nline 1\nline 2".into())]
        );
        // What `Root` sends the panel.
        card.update(move |card, _| card.say(request, TEXT_COPIED));
        card.frame(1.0 / 60.0);
        assert_eq!(chip(&card), "Text copied");
        let wide = card.presented("chip").unwrap().0[2];

        app.update(|root, _| actions::remember_text(root, "capture", text(0)));
        click(&mut card, RIGHT_BUTTON);
        settle(&mut app);
        assert_eq!(open(&app).note, "No text found");
        assert_eq!(shell.calls().len(), 1, "nothing to copy");
        card.update(move |card, _| card.say(request, NO_TEXT));
        card.frame(1.0 / 60.0);
        assert_eq!(chip(&card), "No text found");
        // The chip hugs what it says, from the same corner.
        let (note, _) = card.presented("chip").unwrap();
        assert_eq!((note[0], note[1]), (26.0, 26.0));
        assert!(note[2] > wide);
        assert!(!open(&app).leaving);
    }

    #[test]
    fn a_drag_takes_the_file_out_and_does_not_open_the_editor() {
        let (mut app, _, mut card) = up(CaptureKind::Image);
        let path = open(&app).path.clone();
        point(&mut card, THUMBNAIL);
        card.pointer_down(THUMBNAIL.0, THUMBNAIL.1);
        card.frame(1.0 / 60.0);
        // Under 3 pt it is still a click.
        card.pointer_move(THUMBNAIL.0 + 2.0, THUMBNAIL.1);
        assert!(card.take_drag_out().is_none());
        card.pointer_move(THUMBNAIL.0 + 4.0, THUMBNAIL.1);
        let drag = card.take_drag_out().expect("a drag past 3 pt goes out");
        assert_eq!(drag.item.paths(), [path]);
        assert!(!drag.item.allows_move(), "the capture stays where it is");
        // The small picture at its pixel size in points, under the pointer.
        let image = drag.item.drag_image().unwrap();
        assert_eq!(image.points(), Some((160.0, 95.0)));
        assert_eq!(
            crate::capture_store::png_size(image.png_data()),
            Some((160, 95))
        );
        assert_eq!(drag.press, THUMBNAIL);

        card.frame(1.0 / 60.0);
        card.pointer_up(THUMBNAIL.0 + 40.0, THUMBNAIL.1);
        card.frame(1.0 / 60.0);
        app.frame(1.0 / 60.0);
        assert_eq!(editors(&app), 0, "a drag is not a click");
        assert!(is_open(&app) && !open(&app).leaving);
    }

    #[test]
    fn auto_hide_waits_for_a_drag_and_starts_over_after_it() {
        let fixture = Fixture::new();
        let mut app = fixture.runtime();
        let payload = capture(&mut app, CaptureKind::Image);
        let visible_for = Duration::from_millis(250);
        request(&mut app, &payload, visible_for);
        let mut card = shown(&app, &payload);

        point(&mut card, THUMBNAIL);
        card.pointer_down(THUMBNAIL.0, THUMBNAIL.1);
        card.frame(1.0 / 60.0);
        card.pointer_move(THUMBNAIL.0 + 10.0, THUMBNAIL.1);
        // AppKit has the pointer now.
        let drag = card.take_drag_out().expect("the drag goes out");
        card.frame(1.0 / 60.0);
        let dragged = card.state.shown.as_ref().unwrap();
        assert!(dragged.dragging && !dragged.hovered);
        // The controls stay through the drag, as they were.
        assert!(card.find("actions").is_some());
        app.frame(1.0 / 60.0);
        assert!(open(&app).dragging && !open(&app).hovered);
        run_for(&mut app, visible_for * 2);
        assert!(!open(&app).leaving, "it stays while its file is dragged");

        // The drop, somewhere else.
        card.drag_end_sink()
            .borrow_mut()
            .push((drag.path, rune::DragOutcome::Copied));
        // The element's `on_drag_end` hears of it in the next frame.
        card.frame(1.0 / 60.0);
        assert!(!card.state.shown.as_ref().unwrap().dragging);
        card.frame(1.0 / 60.0);
        assert!(card.find("actions").is_none());
        let dropped = Instant::now();
        app.frame(1.0 / 60.0);
        assert!(!open(&app).dragging);
        assert!(wait(&mut app, |app| open(app).leaving));
        assert!(dropped.elapsed() >= visible_for);
    }

    #[test]
    fn a_recording_shows_its_poster_and_is_revealed_in_finder() {
        for at in [THUMBNAIL, (142.0, 91.0), LEFT_BUTTON] {
            let (mut app, shell, mut card) = up(CaptureKind::Video);
            let path = open(&app).path.clone();
            assert_eq!(chip(&card), "Recording copied");
            assert_eq!(open(&app).note, "Recording copied");
            // The play mark, in the middle of the poster.
            assert_eq!(
                card.presented("play"),
                Some(([122.0, 71.5, 40.0, 40.0], 1.0))
            );
            point(&mut card, THUMBNAIL);
            finish(&mut card);
            assert_eq!(
                card.presented("show-in-finder"),
                Some(([26.0, 129.0, 232.0, 28.0], 1.0))
            );
            assert!(card.find("edit").is_none() && card.find("copy-text").is_none());

            click(&mut card, at);
            app.frame(1.0 / 60.0);
            assert_eq!(
                shell.calls(),
                [ShellCall::Reveal(path)],
                "a click at {at:?}"
            );
            assert_eq!(editors(&app), 0);
            // Finder comes forward; the card slides out.
            assert!(open(&app).leaving);
            settle(&mut app);
            assert!(!is_open(&app));
        }
    }

    #[test]
    fn hiding_takes_the_card_away_at_once_and_its_late_reports_do_nothing() {
        let (mut app, shell, mut card) = up(CaptureKind::Image);
        let request = open(&app).id;
        point(&mut card, THUMBNAIL);
        app.frame(1.0 / 60.0);
        app.update(hide);
        assert!(!is_open(&app));
        assert_eq!(app.state.jobs(), 0, "no slide out to wait for");

        // The panel has not heard yet: its card still takes clicks.
        click(&mut card, LEFT_BUTTON);
        click(&mut card, RIGHT_BUTTON);
        click(&mut card, CLOSE);
        point(&mut card, GUTTER);
        settle(&mut app);
        assert_eq!(editors(&app), 0);
        assert_eq!(shell.calls(), []);
        assert!(!is_open(&app));

        // What `hide` sends the panel: nothing left to draw, with no slide.
        card.update(move |card, tx| card.clear(request, tx));
        card.frame(1.0 / 60.0);
        assert_eq!(card_frame(&card, request), None);
        assert!(!card.animating());
        // Hiding again, with nothing up, is nothing.
        app.update(hide);
    }

    #[test]
    fn reports_from_a_replaced_or_leaving_card_do_nothing() {
        let (mut app, shell, mut old) = up(CaptureKind::Image);
        let payload = capture_payload();
        let second = request(&mut app, &payload, Duration::from_secs(60));
        click(&mut old, CLOSE);
        click(&mut old, THUMBNAIL);
        settle(&mut app);
        assert_eq!(open(&app).id, second);
        assert!(!open(&app).leaving && !open(&app).hovered);
        assert_eq!(editors(&app), 0);

        // Once it slides out, the card is deaf: a second click on the close
        // button, or text that comes back late, changes nothing.
        let mut card = shown(&app, &payload);
        click(&mut card, CLOSE);
        app.frame(1.0 / 60.0);
        assert!(open(&app).leaving);
        assert!(open(&app).hovered);
        app.update(move |root, tx| {
            report(root, second, Event::Open, tx);
            report(root, second, Event::Hover(false), tx);
            report(root, second, Event::Close, tx);
        });
        assert!(open(&app).hovered);
        assert_eq!(app.state.jobs(), 1, "one slide out");
        // The panel's card takes no input on its way out.
        card.update(move |card, tx| card.leave(second, tx));
        card.frame(1.0 / 60.0);
        card.update(|card, tx| card.hover(true, tx));
        card.update(|card, _| card.send(Event::Open));
        settle(&mut app);
        assert!(!is_open(&app));
        assert_eq!(editors(&app), 0);
        assert!(matches!(&shell.calls()[..], []), "{:?}", shell.calls());
        // Text that comes back for a card that is gone is dropped.
        app.update(move |root, _| copied(root, second, Ok(3)));
        assert!(!is_open(&app));
    }

    #[test]
    fn the_preview_shows_the_fixture_and_ends_when_dismissed() {
        let mut app = Fixture::new().runtime();
        let mut options = Options::none();
        options.hover = Some(String::new());
        options.chip = Some("Text copied".into());
        let surface = preview(&mut app.state, &options).unwrap();
        assert!(matches!(
            surface,
            Surface::Overlay {
                name: KEY,
                display: (284.0, 219.0)
            }
        ));
        let fixture = open(&app);
        assert!(fixture.preview && fixture.hovered);
        assert_eq!(fixture.note, "Text copied");
        // It stays until dismissed.
        assert_eq!(fixture.visible_for, None);
        let request = fixture.id;
        app.update(move |root, tx| report(root, request, Event::Hover(false), tx));
        assert_eq!(app.state.jobs(), 0);

        app.update(move |root, tx| report(root, request, Event::Close, tx));
        settle(&mut app);
        assert!(app.state.is_shut_down());
    }

    #[test]
    fn the_preview_s_card_is_up_at_once_as_told() {
        let mut options = Options::none();
        options.video = true;
        let payload = crate::preview::card_payload(&options).unwrap();
        let mut fixture = Shown::new(1, &payload);
        fixture.stage = Stage::Up;
        fixture.hovered = true;
        fixture.note = "No text found".into();
        let app = Fixture::new().runtime();
        let mut card = Card::new(app.state.app.clone());
        card.shown = Some(fixture);
        // Mounted with the panel, nothing slides or fades. The fixture is
        // squarer than a display: its card is 183 pt high.
        let card = runtime(card, view, (284.0, 219.0));
        assert!(!card.animating());
        assert_eq!(
            card_frame(&card, 1),
            Some(([18.0, 18.0, 248.0, 183.0], 1.0))
        );
        assert_eq!(chip(&card), "No text found");
        assert!(card.find("play").is_some());
        assert_eq!(
            card.presented("show-in-finder"),
            Some(([26.0, 165.0, 232.0, 28.0], 1.0))
        );
        assert_eq!(
            card.presented("dismiss"),
            Some(([234.0, 26.0, 24.0, 24.0], 1.0))
        );
    }
}

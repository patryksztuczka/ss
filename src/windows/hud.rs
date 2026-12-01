//! The capture HUD (#10): a glass ring at the pointer with every capture
//! mode. It covers the display under the pointer like the record-area
//! overlay (borderless, screen-saver level, all Spaces) but is a
//! non-activating panel, so the app the person was using stays frontmost
//! and its window stays the one "Window" captures.
//!
//! Choosing fades the ring out, closes it and only then runs the existing
//! action, so the HUD never appears in a capture. Pick window opens its own
//! overlay ([`crate::windows::pick`]), whose Esc brings the ring back here.

pub(super) mod glass;
mod outline;
pub mod ring;

use std::time::{Duration, Instant};

use gpui::{
    App, AppContext, AsyncApp, Bounds, Context, EventEmitter, FocusHandle, Focusable, FontWeight,
    Global, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, PathBuilder,
    Pixels, Point, Render, SharedString, Subscription, Window, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowKind, WindowOptions, canvas, div, point, prelude::*, px, rgb,
    size,
};
use objc2::MainThreadOnly;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSScreenSaverWindowLevel, NSView, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};

use crate::actions::{self, Action, WindowTarget};
use crate::desktop_ui::{
    DISABLED_ALPHA, FADE_IN, FADE_OUT, GLASS_DIVIDER_ALPHA, GLASS_HOVER_ALPHA, GLASS_HUB_ALPHA,
    INK, KeyCapSize, RED_500, RISE_IN, TEXT_EMPHASIS, TEXT_SM, TEXT_XS, WHITE, alpha,
    ease_out_soft, ease_spring, key_caps_scaled, key_hint,
};
use crate::displays::{self, Rect};
use crate::window_list::{self, WindowInfo};
use ring::{Hit, KeyCommand, Mode, PathStep};

/// Let the window server drop the HUD before a capture starts.
const AFTER_CLOSE: Duration = Duration::from_millis(120);
/// The ring grows from this to full size as it opens.
const START_SCALE: f32 = 0.9;
/// …and shrinks this much as it fades out.
const CLOSE_SHRINK: f32 = 0.04;
/// Longest window title the hub shows before eliding it.
const TARGET_CHARS: usize = 18;
/// Glass views: the disc and the legend.
const GLASS_DISC: usize = 0;
const GLASS_LEGEND: usize = 1;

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
}

/// A chosen mode and, for Window, the exact window the HUD outlined.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub mode: Mode,
    pub window: Option<WindowInfo>,
}

/// The ring has faded out; `None` when it was dismissed.
#[derive(Clone, Debug, PartialEq)]
pub struct Done(pub Option<Choice>);

/// Where a ring opened, so Pick window's Esc can bring it back there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// The HUD window, in top-left global points.
    bounds: Rect,
    display: u32,
    /// The ring's centre in the window.
    centre: Point<Pixels>,
}

struct Active {
    handle: WindowHandle<HudView>,
    place: Place,
    /// The HUD shortcut was let go since the ring opened. Until then a
    /// press is the same hold (or a key repeat), not a second press.
    released: bool,
    _done: Subscription,
}

#[derive(Default)]
struct Hud(Option<Active>);

impl Global for Hud {}

/// The HUD shortcut or the tray item: opens the ring, or closes it when
/// the shortcut is pressed again after being let go.
pub fn toggle(cx: &mut App) {
    // The shortcut over Pick window leaves it, like Esc but without the ring.
    if crate::windows::pick::is_open(cx) {
        return crate::windows::pick::dismiss(cx);
    }
    let open = cx.try_global::<Hud>().and_then(|hud| hud.0.as_ref());
    match open {
        Some(active) if active.released => {
            let handle = active.handle;
            let _ = handle.update(cx, |view, _, cx| view.close(None, cx));
        }
        Some(_) => {}
        None => {
            if let Err(error) = open_at_pointer(cx) {
                tracing::error!(%error, "could not show the capture HUD");
            }
        }
    }
}

/// The HUD shortcut was let go: after a hold, the hovered mode runs; after
/// a tap nothing is hovered yet and the ring stays up.
pub fn shortcut_released(cx: &mut App) {
    if !cx.has_global::<Hud>() {
        return;
    }
    let Some(active) = cx
        .global_mut::<Hud>()
        .0
        .as_mut()
        .filter(|active| !active.released)
    else {
        return;
    };
    active.released = true;
    let handle = active.handle;
    let _ = handle.update(cx, |view, _, cx| view.release(cx));
}

fn open_at_pointer(cx: &mut App) -> color_eyre::Result<()> {
    let display = displays::under_cursor()?;
    let (x, y) = displays::cursor()?;
    let bounds = display.bounds;
    let (centre_x, centre_y) =
        ring::place((x - bounds.x, y - bounds.y), (bounds.width, bounds.height));
    let handle = open(
        Opening {
            place: Place {
                bounds,
                display: display.number,
                centre: point(px(centre_x as f32), px(centre_y as f32)),
            },
            target: Target::Pending,
            hovered: None,
            interactive: true,
            released: false,
        },
        cx,
    )?;
    // One snapshot per HUD, off the main thread.
    let snapshot = cx.background_spawn(async { window_list::snapshot() });
    cx.spawn(async move |cx: &mut AsyncApp| {
        let snapshot = snapshot.await;
        let target = match snapshot.focused() {
            Some(window) => Target::Window(window.clone()),
            None => Target::None,
        };
        let _ = handle.update(cx, |view, _, cx| view.set_target(target, cx));
    })
    .detach();
    Ok(())
}

/// Opens the ring again where it was, after Pick window's Esc. `focused`
/// is the Window target from Pick window's own snapshot.
pub fn reopen(place: Place, focused: Option<WindowInfo>, cx: &mut App) {
    let target = match focused {
        Some(window) => Target::Window(window),
        None => Target::None,
    };
    let opening = Opening {
        place,
        target,
        hovered: None,
        interactive: true,
        // The shortcut was let go long ago; a press now closes the ring.
        released: true,
    };
    if let Err(error) = open(opening, cx) {
        tracing::error!(%error, "could not show the capture HUD again");
    }
}

/// `ss preview hud`: the ring in a small window in the middle of the display
/// under the pointer, with a fixture target. It never takes focus.
pub fn preview(hovered: Option<Mode>, no_window: bool, cx: &mut App) -> color_eyre::Result<()> {
    let display = displays::under_cursor()?;
    let (width, height) = (
        2.0 * (ring::FRAME_RADIUS + 20.0),
        ring::FRAME_RADIUS + ring::LEGEND_OFFSET + ring::LEGEND_HEIGHT + 40.0,
    );
    let bounds = Rect::new(
        display.bounds.x + (display.bounds.width - width) / 2.0,
        display.bounds.y + (display.bounds.height - height) / 2.0,
        width,
        height,
    );
    let target = if no_window {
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
    open(
        Opening {
            place: Place {
                bounds,
                display: display.number,
                centre: point(
                    px((width / 2.0) as f32),
                    px((ring::FRAME_RADIUS + 20.0) as f32),
                ),
            },
            target,
            hovered,
            interactive: false,
            released: true,
        },
        cx,
    )?;
    Ok(())
}

struct Opening {
    place: Place,
    target: Target,
    hovered: Option<Mode>,
    /// Make it the key window (without activating ss) for 1–6 and Esc.
    interactive: bool,
    /// The HUD shortcut is not held (see [`Active::released`]).
    released: bool,
}

/// GPUI options for an overlay panel of `size` points on display `display`;
/// [`make_panel`] then turns it into one.
pub(super) fn panel_options(size_points: (f64, f64), display: u32, cx: &App) -> WindowOptions {
    let gpui_display = cx
        .displays()
        .into_iter()
        .find(|candidate| u32::from(candidate.id()) == display);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.0), px(0.0)),
            size(px(size_points.0 as f32), px(size_points.1 as f32)),
        ))),
        display_id: gpui_display.map(|display| display.id()),
        titlebar: None,
        focus: false,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    }
}

/// Makes a GPUI window an overlay panel at `bounds` (top-left global
/// points): borderless so it may cover the menu bar, above everything, on
/// every Space and over fullscreen apps, and still a non-activating panel,
/// so ss never becomes the active app. `key` makes it the key window for
/// the keyboard; otherwise it is only ordered front. Returns GPUI's content
/// view and the window.
pub(super) fn make_panel(
    window: &Window,
    bounds: Rect,
    key: bool,
) -> Option<(Retained<NSView>, Retained<NSWindow>)> {
    let primary_height = displays::primary_height().ok()?;
    let content = ns_view(window)?;
    let native = content.window()?;
    native.setStyleMask(NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel);
    native.setLevel(NSScreenSaverWindowLevel);
    native.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
    native.setHidesOnDeactivate(false);
    native.setHasShadow(false);
    let frame = displays::flip(bounds, primary_height);
    native.setFrame_display(
        NSRect::new(
            NSPoint::new(frame.x, frame.y),
            NSSize::new(frame.width, frame.height),
        ),
        true,
    );
    if key {
        native.makeKeyAndOrderFront(None);
    } else {
        native.orderFrontRegardless();
    }
    Some((content, native))
}

fn open(opening: Opening, cx: &mut App) -> color_eyre::Result<WindowHandle<HudView>> {
    let Opening {
        place,
        target,
        hovered,
        interactive,
        released,
    } = opening;
    let Place {
        bounds,
        display,
        centre,
    } = place;
    let options = panel_options((bounds.width, bounds.height), display, cx);
    let recording = actions::is_recording(cx);
    let handle = cx
        .open_window(options, |window, cx| {
            cx.new(|cx| {
                let mut view = HudView::new(centre, target, recording, true, window, cx);
                view.hovered = hovered;
                view
            })
        })
        .map_err(|error| color_eyre::eyre::eyre!("{error}"))?;
    let view = handle
        .update(cx, |view, window, cx| {
            if let Some((content, native)) = make_panel(window, bounds, interactive) {
                if interactive {
                    view.outline = Some(outline::Outline::new(native.mtm()));
                }
                view.window_number = native.windowNumber();
                view.glass = glass::Glass::install(&content, 2);
            }
            cx.entity()
        })
        .map_err(|error| color_eyre::eyre::eyre!("{error}"))?;
    let done = cx.subscribe(&view, |_, Done(choice), cx| {
        let choice = choice.clone();
        cx.defer(move |cx| finish(choice, cx));
    });
    cx.set_global(Hud(Some(Active {
        handle,
        place,
        released,
        _done: done,
    })));
    Ok(handle)
}

/// Closes the faded-out ring, then runs the choice once it is off screen.
fn finish(choice: Option<Choice>, cx: &mut App) {
    if !cx.has_global::<Hud>() {
        return;
    }
    let Some(active) = cx.global_mut::<Hud>().0.take() else {
        return;
    };
    let _ = active
        .handle
        .update(cx, |_, window, _| window.remove_window());
    let Some(choice) = choice else {
        return;
    };
    let place = active.place;
    cx.spawn(async move |cx: &mut AsyncApp| {
        cx.background_executor().timer(AFTER_CLOSE).await;
        let _ = cx.update(|cx| run(choice, place, cx));
    })
    .detach();
}

/// The existing action for a mode; nothing here captures by itself.
fn run(choice: Choice, place: Place, cx: &mut App) {
    let action = match choice.mode {
        Mode::Area => Action::CaptureArea,
        Mode::Screen => Action::CaptureScreen,
        Mode::RecordArea => Action::RecordArea,
        Mode::RecordScreen => Action::RecordScreen,
        Mode::Window => {
            let target = match choice.window {
                Some(window) => WindowTarget::Chosen(window),
                None => WindowTarget::Focused,
            };
            return actions::capture_window(target, cx);
        }
        Mode::PickWindow => return crate::windows::pick::open(place, cx),
    };
    actions::perform(action, cx);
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

/// At most `max` characters, the last one an ellipsis when cut.
pub(super) fn elide(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let kept: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

/// The SF Symbol for a mode; `None` for the display, whose symbols all
/// fill the screen, so it is drawn like the design instead.
fn symbol(mode: Mode) -> Option<&'static str> {
    match mode {
        Mode::Area | Mode::RecordArea => Some("viewfinder"),
        Mode::Window => Some("macwindow"),
        Mode::PickWindow => Some("macwindow.and.cursorarrow"),
        Mode::Screen | Mode::RecordScreen => None,
    }
}

/// The design's outlined display (a 20-unit drawing) at `size` points.
fn display_icon(size: f32) -> gpui::Div {
    let unit = size / 20.0;
    let stroke = 1.5 * unit;
    let part = |x: f32, y: f32, width: f32, height: f32| {
        div()
            .absolute()
            .left(px(x * unit))
            .top(px(y * unit))
            .w(px(width * unit))
            .h(px(height * unit))
    };
    div()
        .relative()
        .size(px(size))
        // The screen: a 16 × 11 rounded rectangle at (2, 3), stroked 1.5.
        .child(
            part(1.25, 2.25, 17.5, 12.5)
                .rounded(px(2.75 * unit))
                .border(px(stroke))
                .border_color(rgb(INK)),
        )
        // The neck and the foot.
        .child(part(9.25, 14.0, 1.5, 3.5).bg(rgb(INK)))
        .child(part(6.25, 16.75, 7.5, 1.5).rounded(px(stroke)).bg(rgb(INK)))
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

pub struct HudView {
    focus: FocusHandle,
    centre: Point<Pixels>,
    target: Target,
    recording: bool,
    /// Set by pointer moves only, so a tap never chooses whatever segment
    /// happens to be under a pointer at the display's edge.
    hovered: Option<Mode>,
    /// When the ring started opening; `None` draws it settled (tests).
    opened: Option<Instant>,
    closing: Option<Instant>,
    glass: Option<glass::Glass>,
    outline: Option<outline::Outline>,
    window_number: isize,
}

impl EventEmitter<Done> for HudView {}

impl HudView {
    fn new(
        centre: Point<Pixels>,
        target: Target,
        recording: bool,
        motion: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        Self {
            focus,
            centre,
            target,
            recording,
            hovered: None,
            opened: motion.then(Instant::now),
            closing: None,
            glass: None,
            outline: None,
            window_number: 0,
        }
    }

    fn set_target(&mut self, target: Target, cx: &mut Context<Self>) {
        self.target = target;
        cx.notify();
    }

    fn enabled(&self, mode: Mode) -> bool {
        match mode {
            Mode::Window => self.target != Target::None,
            _ => true,
        }
    }

    fn offset(&self, position: Point<Pixels>) -> (f64, f64) {
        (
            f64::from(f32::from(position.x - self.centre.x)),
            f64::from(f32::from(position.y - self.centre.y)),
        )
    }

    fn pointer_moved(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let (dx, dy) = self.offset(position);
        let hovered = ring::hover(dx, dy);
        if hovered != self.hovered {
            self.hovered = hovered;
            cx.notify();
        }
    }

    fn clicked(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let (dx, dy) = self.offset(position);
        match ring::hit(dx, dy) {
            Hit::Segment(mode) => self.choose(mode, cx),
            Hit::Hub | Hit::Outside => self.close(None, cx),
        }
    }

    fn key(&mut self, key: &str, cx: &mut Context<Self>) {
        match ring::key_command(key) {
            Some(KeyCommand::Choose(mode)) => self.choose(mode, cx),
            Some(KeyCommand::Close) => self.close(None, cx),
            None => {}
        }
    }

    /// The held shortcut was let go over the ring.
    fn release(&mut self, cx: &mut Context<Self>) {
        if let Some(mode) = self.hovered {
            self.choose(mode, cx);
        }
    }

    fn choose(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if !self.enabled(mode) {
            return;
        }
        let window = match mode {
            Mode::Window => self.target.window().cloned(),
            _ => None,
        };
        self.close(Some(Choice { mode, window }), cx);
    }

    /// Fades out, then reports [`Done`].
    fn close(&mut self, choice: Option<Choice>, cx: &mut Context<Self>) {
        if self.closing.is_some() {
            return;
        }
        self.closing = Some(Instant::now());
        if let Some(outline) = &mut self.outline {
            outline.hide();
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FADE_OUT).await;
            let _ = this.update(cx, |_, cx| cx.emit(Done(choice)));
        })
        .detach();
    }

    /// The ring's scale and opacity now, and whether they are still moving.
    fn motion(&self) -> (f32, f32, bool) {
        let progress = |since: Instant, duration: Duration| {
            (since.elapsed().as_secs_f32() / duration.as_secs_f32()).min(1.0)
        };
        let (mut scale, mut opacity, mut moving) = (1.0, 1.0, false);
        if let Some(opened) = self.opened {
            let grow = progress(opened, RISE_IN);
            let fade = progress(opened, FADE_IN);
            // `ease_spring` overshoots, so it is applied here rather than
            // through GPUI's easing (AGENTS.md).
            scale = START_SCALE + (1.0 - START_SCALE) * ease_spring()(grow);
            opacity = ease_out_soft()(fade);
            moving = grow < 1.0 || fade < 1.0;
        }
        if let Some(closing) = self.closing {
            let fade = progress(closing, FADE_OUT);
            scale *= 1.0 - CLOSE_SHRINK * fade;
            opacity *= 1.0 - ease_out_soft()(fade);
            moving = fade < 1.0;
        }
        (scale, opacity, moving)
    }

    fn sync_native(&mut self, scale: f32, opacity: f32) {
        let centre = (
            f64::from(f32::from(self.centre.x)),
            f64::from(f32::from(self.centre.y)),
        );
        let scale = f64::from(scale);
        if let Some(glass) = &mut self.glass {
            let radius = ring::DISC_RADIUS * scale;
            glass.set(
                GLASS_DISC,
                Some(glass::Shape {
                    rect: Rect::new(
                        centre.0 - radius,
                        centre.1 - radius,
                        2.0 * radius,
                        2.0 * radius,
                    ),
                    radius,
                }),
            );
            glass.set(
                GLASS_LEGEND,
                Some(glass::Shape {
                    rect: legend_rect(centre, scale),
                    radius: ring::LEGEND_HEIGHT / 2.0,
                }),
            );
            glass.set_opacity(f64::from(opacity));
        }
        if let Some(outline) = &mut self.outline {
            match self.target.window() {
                Some(window) if self.hovered == Some(Mode::Window) && self.closing.is_none() => {
                    outline.show(window.bounds, self.window_number)
                }
                _ => outline.hide(),
            }
        }
    }

    fn segment(&self, mode: Mode, scale: f32) -> impl IntoElement {
        let (dx, dy) = ring::polar(ring::LABEL_RADIUS, mode.angle());
        let (width, height) = (104.0, 72.0);
        let at = |offset: f64, half: f32| px(offset as f32 * scale - half * scale);
        let icon_size = 22.0 * scale;
        // Symbols are rendered and cached per size: keep the animated sizes
        // to a handful of half points.
        let symbol_size = (icon_size * 2.0).round() / 2.0;
        let hovered = self.hovered == Some(mode) && self.enabled(mode);
        let dot = record_dot(mode).map(|((x, y), diameter)| {
            div()
                .absolute()
                .left(px((x - diameter / 2.0) * scale))
                .top(px((y - diameter / 2.0) * scale))
                .size(px(diameter * scale))
                .rounded_full()
                .bg(rgb(RED_500))
        });
        div()
            .debug_selector(move || format!("hud-segment-{}", mode.key()))
            .absolute()
            .left(self.centre.x + at(dx, width / 2.0))
            .top(self.centre.y + at(dy, height / 2.0))
            .w(px(width * scale))
            .h(px(height * scale))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(5.0 * scale))
            .when(!self.enabled(mode), |segment| {
                segment.opacity(DISABLED_ALPHA)
            })
            .child(
                div()
                    .relative()
                    .size(px(icon_size))
                    .child(match symbol(mode) {
                        Some(name) => gpui_symbols::Icon::new(name)
                            .size(px(symbol_size))
                            .rendering_mode(gpui_symbols::RenderingMode::Monochrome)
                            .color(rgb(INK))
                            .into_any_element(),
                        None => display_icon(icon_size).into_any_element(),
                    })
                    .children(dot),
            )
            .child(
                div()
                    .text_size(px(TEXT_SM * scale))
                    .line_height(px(16.0 * scale))
                    .font_weight(if hovered {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(rgb(INK))
                    .child(mode.label()),
            )
            .child(key_caps_scaled(
                &[mode.key().to_owned()],
                KeyCapSize::Mini,
                scale,
            ))
    }
}

/// The legend's glass pill under the ring (window points). It moves with
/// the ring's scale but keeps its size.
fn legend_rect(centre: (f64, f64), scale: f64) -> Rect {
    Rect::new(
        centre.0 - ring::LEGEND_WIDTH / 2.0,
        centre.1 + ring::LEGEND_OFFSET * scale,
        ring::LEGEND_WIDTH,
        ring::LEGEND_HEIGHT,
    )
}

impl Focusable for HudView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for HudView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (scale, opacity, moving) = self.motion();
        if moving {
            window.request_animation_frame();
        }
        self.sync_native(scale, opacity);
        let centre = self.centre;
        let hovered = self.hovered.filter(|mode| self.enabled(*mode));
        let (title, detail) = hub_text(self.hovered, &self.target, self.recording);
        let scaled = |value: f64| px(value as f32 * scale);
        let disc = scaled(ring::DISC_RADIUS);
        let hub = scaled(ring::HUB_RADIUS);
        let legend = legend_rect(
            (
                f64::from(f32::from(centre.x)),
                f64::from(f32::from(centre.y)),
            ),
            f64::from(scale),
        );

        let lines = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let origin = bounds.origin + centre;
                let at = |(x, y): (f64, f64)| point(px(x as f32), px(y as f32));
                let mut dividers = PathBuilder::stroke(px(1.0));
                for (inner, outer) in ring::dividers() {
                    dividers.move_to(at(inner));
                    dividers.line_to(at(outer));
                }
                dividers.scale(scale);
                dividers.translate(origin);
                if let Ok(path) = dividers.build() {
                    window.paint_path(path, alpha(INK, GLASS_DIVIDER_ALPHA));
                }
                let Some(mode) = hovered else {
                    return;
                };
                let mut wedge = PathBuilder::fill();
                for step in ring::wedge(mode) {
                    match step {
                        PathStep::Move(to) => wedge.move_to(at(to)),
                        PathStep::Line(to) => wedge.line_to(at(to)),
                        PathStep::Arc {
                            radius,
                            to,
                            clockwise,
                        } => wedge.arc_to(
                            point(px(radius as f32), px(radius as f32)),
                            px(0.0),
                            false,
                            clockwise,
                            at(to),
                        ),
                        PathStep::Corner { control, to } => wedge.curve_to(at(to), at(control)),
                        PathStep::Close => wedge.close(),
                    }
                }
                wedge.scale(scale);
                wedge.translate(origin);
                if let Ok(path) = wedge.build() {
                    window.paint_path(path, alpha(WHITE, GLASS_HOVER_ALPHA));
                }
            },
        )
        .absolute()
        .size_full();

        div()
            .id("hud")
            .size_full()
            .relative()
            .opacity(opacity)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.key(event.keystroke.key.as_str(), cx);
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.pointer_moved(event.position, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.clicked(event.position, cx);
                }),
            )
            .child(
                div()
                    .debug_selector(|| "hud-disc".into())
                    .absolute()
                    .left(centre.x - disc)
                    .top(centre.y - disc)
                    .size(disc * 2.0)
                    .rounded_full()
                    .border_1()
                    .border_color(alpha(WHITE, 0.6)),
            )
            .child(lines)
            .child(
                div()
                    .debug_selector(|| "hud-hub".into())
                    .absolute()
                    .left(centre.x - hub)
                    .top(centre.y - hub)
                    .size(hub * 2.0)
                    .rounded_full()
                    .bg(alpha(WHITE, GLASS_HUB_ALPHA))
                    .border_1()
                    .border_color(alpha(WHITE, 0.7))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(scaled(4.0))
                    .child(
                        div()
                            .text_size(px(TEXT_EMPHASIS * scale))
                            .line_height(scaled(18.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(INK))
                            .child(SharedString::from(title)),
                    )
                    .children(detail.map(|detail| {
                        div()
                            .text_size(px(TEXT_XS * scale))
                            .line_height(scaled(14.0))
                            .text_color(alpha(INK, 0.6))
                            .child(detail)
                    })),
            )
            .children(Mode::ALL.map(|mode| self.segment(mode, scale)))
            .child(
                div()
                    .debug_selector(|| "hud-legend".into())
                    .absolute()
                    .left(px(legend.x as f32))
                    .top(px(legend.y as f32))
                    .w(px(legend.width as f32))
                    .h(px(legend.height as f32))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(16.0))
                    .child(key_hint("1–6", "Choose"))
                    .child(key_hint("Esc", "Exit")),
            )
    }
}

pub(super) fn ns_view(window: &Window) -> Option<Retained<NSView>> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return None;
    };
    // SAFETY: AppKit window handles carry the window's content NSView.
    unsafe { Retained::retain(appkit.ns_view.as_ptr().cast()) }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    use super::*;

    fn window() -> WindowInfo {
        WindowInfo {
            id: 42,
            pid: 7,
            app_name: "Paper".into(),
            title: "Landing · v3".into(),
            bounds: Rect::new(150.0, 84.0, 900.0, 600.0),
        }
    }

    const CENTRE: (f32, f32) = (300.0, 260.0);

    fn open(
        cx: &mut TestAppContext,
        target: Target,
    ) -> (
        gpui::Entity<HudView>,
        &mut VisualTestContext,
        Rc<RefCell<Vec<Done>>>,
    ) {
        let (view, cx) = cx.add_window_view(|window, cx| {
            HudView::new(
                point(px(CENTRE.0), px(CENTRE.1)),
                target,
                false,
                false,
                window,
                cx,
            )
        });
        cx.simulate_resize(size(px(600.0), px(560.0)));
        let done = Rc::new(RefCell::new(Vec::new()));
        let events = done.clone();
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &Done, _| {
                events.borrow_mut().push(event.clone())
            })
            .detach();
        });
        cx.run_until_parked();
        (view, cx, done)
    }

    fn settle(cx: &mut VisualTestContext) {
        cx.executor().advance_clock(FADE_OUT);
        cx.run_until_parked();
    }

    fn at(radius: f64, degrees: f64) -> Point<Pixels> {
        let (dx, dy) = ring::polar(radius, degrees);
        point(px(CENTRE.0 + dx as f32), px(CENTRE.1 + dy as f32))
    }

    #[gpui::test]
    fn lays_out_the_ring_around_its_centre(cx: &mut TestAppContext) {
        let (_, cx, _) = open(cx, Target::Window(window()));
        let close = |a: Pixels, b: f32| (f32::from(a) - b).abs() < 0.5;

        let disc = cx.debug_bounds("hud-disc").unwrap();
        assert!(close(disc.center().x, CENTRE.0) && close(disc.center().y, CENTRE.1));
        assert!(close(disc.size.width, 2.0 * ring::DISC_RADIUS as f32));
        let hub = cx.debug_bounds("hud-hub").unwrap();
        assert!(close(hub.center().x, CENTRE.0) && close(hub.center().y, CENTRE.1));
        assert!(close(hub.size.width, 2.0 * ring::HUB_RADIUS as f32));

        for mode in Mode::ALL {
            let segment = cx
                .debug_bounds(Box::leak(
                    format!("hud-segment-{}", mode.key()).into_boxed_str(),
                ))
                .unwrap();
            let expected = at(ring::LABEL_RADIUS, mode.angle());
            assert!(
                close(segment.center().x, f32::from(expected.x))
                    && close(segment.center().y, f32::from(expected.y)),
                "{mode:?} at {:?}",
                segment.center()
            );
            // Each label block stays on the disc.
            assert!(segment.top() > disc.top() && segment.bottom() < disc.bottom());
            assert!(segment.left() > disc.left() && segment.right() < disc.right());
        }
        // Area sits straight above the hub, Screen straight below.
        let area = cx.debug_bounds("hud-segment-1").unwrap();
        let screen = cx.debug_bounds("hud-segment-4").unwrap();
        assert!(area.bottom() < hub.top() && screen.top() > hub.bottom());

        let legend = cx.debug_bounds("hud-legend").unwrap();
        assert!(close(legend.center().x, CENTRE.0));
        assert!(
            legend.top() > disc.bottom(),
            "the legend sits under the ring"
        );
        assert!(close(legend.top(), CENTRE.1 + ring::LEGEND_OFFSET as f32));
    }

    #[gpui::test]
    fn number_keys_choose(cx: &mut TestAppContext) {
        let (_, cx, done) = open(cx, Target::Window(window()));
        cx.simulate_keystrokes("2");
        assert!(done.borrow().is_empty(), "the ring fades out first");
        settle(cx);
        assert_eq!(
            *done.borrow(),
            [Done(Some(Choice {
                mode: Mode::Window,
                window: Some(window()),
            }))]
        );
    }

    #[gpui::test]
    fn escape_closes(cx: &mut TestAppContext) {
        let (_, cx, done) = open(cx, Target::Pending);
        cx.simulate_keystrokes("escape");
        settle(cx);
        assert_eq!(*done.borrow(), [Done(None)]);
    }

    #[gpui::test]
    fn greyed_out_modes_cannot_be_chosen(cx: &mut TestAppContext) {
        let (view, cx, done) = open(cx, Target::None);
        cx.simulate_keystrokes("2");
        settle(cx);
        assert!(done.borrow().is_empty());
        cx.simulate_mouse_move(at(100.0, 60.0), None, Modifiers::none());
        assert_eq!(
            view.read_with(cx, |view, _| hub_text(view.hovered, &view.target, false)),
            ("Window", Some("No window".to_owned()))
        );
        // 5 is Record area, although it sits last on the ring.
        cx.simulate_keystrokes("5");
        settle(cx);
        assert_eq!(
            *done.borrow(),
            [Done(Some(Choice {
                mode: Mode::RecordArea,
                window: None,
            }))]
        );
    }

    #[gpui::test]
    fn pick_window_needs_no_focused_window(cx: &mut TestAppContext) {
        let (_, cx, done) = open(cx, Target::None);
        cx.simulate_keystrokes("3");
        settle(cx);
        assert_eq!(
            *done.borrow(),
            [Done(Some(Choice {
                mode: Mode::PickWindow,
                window: None,
            }))]
        );
    }

    #[gpui::test]
    fn a_click_on_a_segment_chooses_it(cx: &mut TestAppContext) {
        let (_, cx, done) = open(cx, Target::Window(window()));
        cx.simulate_click(at(120.0, 180.0), Modifiers::none());
        settle(cx);
        assert_eq!(
            *done.borrow(),
            [Done(Some(Choice {
                mode: Mode::Screen,
                window: None,
            }))]
        );
    }

    #[gpui::test]
    fn a_click_in_the_hub_closes(cx: &mut TestAppContext) {
        let (_, cx, done) = open(cx, Target::Window(window()));
        cx.simulate_click(at(20.0, 90.0), Modifiers::none());
        settle(cx);
        assert_eq!(*done.borrow(), [Done(None)]);
    }

    #[gpui::test]
    fn a_click_outside_the_ring_closes(cx: &mut TestAppContext) {
        let (_, cx, done) = open(cx, Target::Window(window()));
        cx.simulate_click(at(ring::DISC_RADIUS + 20.0, 90.0), Modifiers::none());
        settle(cx);
        assert_eq!(*done.borrow(), [Done(None)]);
    }

    #[gpui::test]
    fn releasing_the_shortcut_chooses_the_hovered_mode(cx: &mut TestAppContext) {
        let (view, cx, done) = open(cx, Target::Window(window()));
        // A tap: nothing hovered yet, the ring stays.
        view.update(cx, |view, cx| view.release(cx));
        settle(cx);
        assert!(done.borrow().is_empty());

        // Hold, flick past the disc toward Record screen, release.
        cx.simulate_mouse_move(at(ring::DISC_RADIUS + 60.0, 240.0), None, Modifiers::none());
        view.update(cx, |view, cx| view.release(cx));
        settle(cx);
        assert_eq!(
            *done.borrow(),
            [Done(Some(Choice {
                mode: Mode::RecordScreen,
                window: None,
            }))]
        );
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

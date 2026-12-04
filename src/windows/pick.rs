//! Pick window (#11): the HUD's third mode. An overlay on every display dims
//! the screen; the window under the pointer is cut out of the dim, outlined
//! in the accent and named by a glass label (app icon, app name, "title ·
//! W × H"). Click captures it through [`actions::capture_window`], ⇥ walks
//! the windows front to back, Esc goes back to the HUD.
//!
//! The overlays are the HUD's kind of panel ([`hud::make_panel`]: borderless,
//! non-activating, screen-saver level, all Spaces) with its glass
//! ([`hud::glass`]). One window list is taken off the main thread when Pick
//! window opens and hit-tested in Rust ([`picker`]); CoreGraphics is never
//! asked per mouse move. All overlays share one [`PickState`], so a window
//! spanning displays is cut out and outlined on each of them.

mod picker;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, AppContext, AsyncApp, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, Global, Image, ImageFormat, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, PathBuilder, Pixels, Point, Render, Subscription, Window, WindowHandle, canvas,
    div, img, point, prelude::*, px, rgb,
};

use crate::actions::{self, WindowTarget};
use crate::desktop_ui::{
    ACCENT, ACCENT_GLOW_ALPHA, FADE_IN, FADE_OUT, INK, RADIUS_LG, SCRIM, SCRIM_ALPHA, TEXT_BASE,
    TEXT_XS, WHITE, alpha, ease_out_soft, key_hint,
};
use crate::displays::{self, Rect};
use crate::window_list::{self, Snapshot, WindowInfo};
use crate::windows::hud::{self, Place, glass};
use picker::{KeyCommand, Picker};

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
/// Glass views: the label and the legend.
const GLASS_LABEL: usize = 0;
const GLASS_LEGEND: usize = 1;

/// How Pick window ended, once its overlays have faded out.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Capture(WindowInfo),
    /// Esc: back to the HUD.
    Back,
    /// The HUD shortcut: nothing.
    Dismiss,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Done(pub Outcome);

/// App icons by pid, for the process's lifetime. A pid is present once its
/// icon was asked for; `None` if it has none.
#[derive(Default)]
struct AppIcons(HashMap<i32, Option<Arc<Image>>>);

impl Global for AppIcons {}

struct Active {
    state: Entity<PickState>,
    overlays: Vec<WindowHandle<PickView>>,
    place: Place,
    _done: Subscription,
}

#[derive(Default)]
struct Pick(Option<Active>);

impl Global for Pick {}

pub fn is_open(cx: &App) -> bool {
    cx.try_global::<Pick>().is_some_and(|pick| pick.0.is_some())
}

/// Leaves Pick window without going back to the HUD.
pub fn dismiss(cx: &mut App) {
    if let Some(state) = cx
        .try_global::<Pick>()
        .and_then(|pick| pick.0.as_ref())
        .map(|active| active.state.clone())
    {
        state.update(cx, |state, cx| state.finish(Outcome::Dismiss, cx));
    }
}

/// Opens an overlay on every display. `place` is where the HUD was, for Esc.
pub fn open(place: Place, cx: &mut App) {
    if is_open(cx) {
        return;
    }
    if let Err(error) = try_open(place, cx) {
        tracing::error!(%error, "could not show Pick window");
    }
}

fn try_open(place: Place, cx: &mut App) -> color_eyre::Result<()> {
    let displays = displays::all()?;
    let pointer = displays::cursor().ok();
    let key = pointer
        .and_then(|(x, y)| displays::nearest(&displays, x, y))
        .map(|display| display.number);
    let bounds: Vec<Rect> = displays.iter().map(|display| display.bounds).collect();
    let state = cx.new(|_| PickState::new(bounds, pointer, true));
    let overlays = open_overlays(&state, &displays, key, false, cx)?;
    let done = cx.subscribe(&state, |_, Done(outcome), cx| {
        let outcome = outcome.clone();
        cx.defer(move |cx| finish(outcome, cx));
    });
    cx.set_global(Pick(Some(Active {
        state: state.clone(),
        overlays,
        place,
        _done: done,
    })));
    // One window list per Pick window, off the main thread.
    let snapshot = cx.background_spawn(async { window_list::snapshot() });
    cx.spawn(async move |cx: &mut AsyncApp| {
        let snapshot = snapshot.await;
        let _ = state.update(cx, |state, cx| state.set_snapshot(snapshot, cx));
        let _ = cx.update(|cx| load_icons(&state, cx));
    })
    .detach();
    Ok(())
}

fn open_overlays(
    state: &Entity<PickState>,
    displays: &[displays::Display],
    key: Option<u32>,
    backdrop: bool,
    cx: &mut App,
) -> color_eyre::Result<Vec<WindowHandle<PickView>>> {
    let mut overlays = Vec::new();
    for (index, display) in displays.iter().enumerate() {
        let options = hud::panel_options(
            (display.bounds.width, display.bounds.height),
            display.number,
            cx,
        );
        let state = state.clone();
        let handle = cx
            .open_window(options, |window, cx| {
                cx.new(|cx| PickView::new(state, display.bounds, index, backdrop, window, cx))
            })
            .map_err(|error| color_eyre::eyre::eyre!("{error}"))?;
        let is_key = key == Some(display.number);
        handle
            .update(cx, |view, window, _| {
                if let Some((content, _)) = hud::make_panel(window, display.bounds, is_key)
                    && !backdrop
                {
                    view.glass = glass::Glass::install(&content, 2)
                        .map(|glass| Rc::new(RefCell::new(glass)));
                }
            })
            .map_err(|error| color_eyre::eyre::eyre!("{error}"))?;
        overlays.push(handle);
    }
    Ok(overlays)
}

/// Closes the faded-out overlays, then does what Pick window ended with.
fn finish(outcome: Outcome, cx: &mut App) {
    if !cx.has_global::<Pick>() {
        return;
    }
    let Some(active) = cx.global_mut::<Pick>().0.take() else {
        return;
    };
    for overlay in &active.overlays {
        let _ = overlay.update(cx, |_, window, _| window.remove_window());
    }
    match outcome {
        Outcome::Capture(window) => {
            cx.spawn(async move |cx: &mut AsyncApp| {
                cx.background_executor().timer(AFTER_CLOSE).await;
                let _ = cx.update(|cx| actions::capture_window(WindowTarget::Chosen(window), cx));
            })
            .detach();
        }
        Outcome::Back => {
            let focused = active.state.read(cx).focused.clone();
            hud::reopen(active.place, focused, cx);
        }
        Outcome::Dismiss => {}
    }
}

/// Fetches the icon of every app in the window list not asked for yet,
/// the highlighted window's first, off the main thread.
fn load_icons(state: &Entity<PickState>, cx: &mut App) {
    let picker = &state.read(cx).picker;
    let mut pids: Vec<i32> = picker
        .highlighted()
        .map(|window| window.pid)
        .into_iter()
        .collect();
    for window in picker.windows() {
        if !pids.contains(&window.pid) {
            pids.push(window.pid);
        }
    }
    let icons = cx.default_global::<AppIcons>();
    pids.retain(|pid| !icons.0.contains_key(pid));
    for pid in &pids {
        icons.0.insert(*pid, None);
    }
    for pid in pids {
        let state = state.downgrade();
        let png = cx.background_spawn(async move { crate::app_icon::for_pid(pid, ICON_PIXELS) });
        cx.spawn(async move |cx: &mut AsyncApp| {
            let Some(png) = png.await else {
                return;
            };
            let _ = cx.update(|cx| {
                let image = Arc::new(Image::from_bytes(ImageFormat::Png, png));
                cx.default_global::<AppIcons>().0.insert(pid, Some(image));
                let _ = state.update(cx, |_, cx| cx.notify());
            });
        })
        .detach();
    }
}

/// `ss preview pick-window`: one overlay in a window mid-display over
/// fixture windows, the `highlight`th (1 = front) outlined. It never takes
/// focus.
pub fn preview(highlight: Option<usize>, cx: &mut App) -> color_eyre::Result<()> {
    let display = displays::under_cursor()?;
    let (width, height) = (1280.0, 800.0);
    let bounds = Rect::new(
        (display.bounds.x + (display.bounds.width - width) / 2.0).round(),
        (display.bounds.y + (display.bounds.height - height) / 2.0).round(),
        width,
        height,
    );
    let at = |x: f64, y: f64, w: f64, h: f64| Rect::new(bounds.x + x, bounds.y + y, w, h);
    // Front to back. Notes and Safari reach past the preview's edges, as a
    // window partly off screen does.
    let fixtures = [
        (
            -1,
            "Notes",
            "Release checklist",
            at(840.0, 110.0, 420.0, 520.0),
            "Notes",
        ),
        (
            -2,
            "Preview",
            "Landing · v3.png",
            at(150.0, 84.0, 900.0, 600.0),
            "Preview",
        ),
        (
            -3,
            "Safari",
            "ss — GitHub",
            at(-120.0, 360.0, 640.0, 520.0),
            "Safari",
        ),
    ];
    let windows: Vec<WindowInfo> = fixtures
        .iter()
        .enumerate()
        .map(|(index, (pid, app, title, rect, _))| WindowInfo {
            id: index as u32 + 1,
            pid: *pid,
            app_name: (*app).into(),
            title: (*title).into(),
            bounds: *rect,
        })
        .collect();
    let icons = cx.default_global::<AppIcons>();
    for (pid, _, _, _, bundle) in fixtures {
        let path = std::path::PathBuf::from(format!("/System/Applications/{bundle}.app"));
        let path = if path.exists() {
            path
        } else {
            std::path::PathBuf::from(format!("/Applications/{bundle}.app"))
        };
        let icon = crate::app_icon::for_path(&path, ICON_PIXELS)
            .map(|png| Arc::new(Image::from_bytes(ImageFormat::Png, png)));
        icons.0.insert(pid, icon);
    }
    let state = cx.new(|_| PickState::new(vec![bounds], None, false));
    state.update(cx, |state, cx| {
        state.set_snapshot(
            Snapshot {
                windows,
                focused_id: None,
            },
            cx,
        );
        for _ in 0..highlight.unwrap_or(0) {
            state.picker.next();
        }
    });
    let display = displays::Display {
        bounds,
        work_area: bounds,
        number: display.number,
    };
    open_overlays(&state, &[display], None, true, cx)?;
    Ok(())
}

/// What every overlay shows, shared by all of them.
pub struct PickState {
    picker: Picker,
    /// The focused window of the snapshot, for the HUD Esc goes back to.
    focused: Option<WindowInfo>,
    /// Every overlay's display, in top-left global points.
    displays: Vec<Rect>,
    /// The pointer in top-left global points, once known.
    pointer: Option<(f64, f64)>,
    /// When the overlays started fading in; `None` shows them settled.
    opened: Option<Instant>,
    closing: Option<Instant>,
}

impl EventEmitter<Done> for PickState {}

impl PickState {
    fn new(displays: Vec<Rect>, pointer: Option<(f64, f64)>, motion: bool) -> Self {
        Self {
            picker: Picker::default(),
            focused: None,
            displays,
            pointer,
            opened: motion.then(Instant::now),
            closing: None,
        }
    }

    fn set_snapshot(&mut self, snapshot: Snapshot, cx: &mut Context<Self>) {
        self.focused = snapshot.focused().cloned();
        self.picker = Picker::new(snapshot.windows);
        if let Some((x, y)) = self.pointer {
            self.picker.pointer_at(x, y);
        }
        cx.notify();
    }

    fn pointer_at(&mut self, x: f64, y: f64, cx: &mut Context<Self>) {
        if self.closing.is_some() {
            return;
        }
        let moved_display = self.display_at(self.pointer) != self.display_at(Some((x, y)));
        self.pointer = Some((x, y));
        if self.picker.pointer_at(x, y) || moved_display {
            cx.notify();
        }
    }

    fn clicked(&mut self, x: f64, y: f64, cx: &mut Context<Self>) {
        if self.picker.highlighted().is_none() {
            self.pointer_at(x, y, cx);
        }
        self.capture(cx);
    }

    fn capture(&mut self, cx: &mut Context<Self>) {
        if let Some(window) = self.picker.highlighted().cloned() {
            self.finish(Outcome::Capture(window), cx);
        }
    }

    fn key(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) {
        if self.closing.is_some() {
            return;
        }
        match picker::key_command(key, shift) {
            Some(KeyCommand::Next) => self.picker.next(),
            Some(KeyCommand::Previous) => self.picker.previous(),
            Some(KeyCommand::Capture) => return self.capture(cx),
            Some(KeyCommand::Back) => return self.finish(Outcome::Back, cx),
            None => return,
        }
        cx.notify();
    }

    /// Fades out, then reports [`Done`].
    fn finish(&mut self, outcome: Outcome, cx: &mut Context<Self>) {
        if self.closing.is_some() {
            return;
        }
        self.closing = Some(Instant::now());
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FADE_OUT).await;
            let _ = this.update(cx, |_, cx| cx.emit(Done(outcome)));
        })
        .detach();
    }

    fn display_at(&self, pointer: Option<(f64, f64)>) -> Option<usize> {
        let (x, y) = pointer?;
        self.displays
            .iter()
            .position(|display| display.contains(x, y))
    }

    /// The display showing the legend: the pointer's, else the first.
    fn legend_display(&self) -> usize {
        self.display_at(self.pointer).unwrap_or(0)
    }

    /// The overlays' opacity now, and whether it is still changing.
    fn opacity(&self) -> (f32, bool) {
        let progress = |since: Instant, duration: Duration| {
            (since.elapsed().as_secs_f32() / duration.as_secs_f32()).min(1.0)
        };
        let (mut opacity, mut moving) = (1.0, false);
        if let Some(opened) = self.opened {
            let fade = progress(opened, FADE_IN);
            opacity = ease_out_soft()(fade);
            moving = fade < 1.0;
        }
        if let Some(closing) = self.closing {
            let fade = progress(closing, FADE_OUT);
            opacity *= 1.0 - ease_out_soft()(fade);
            moving = fade < 1.0;
        }
        (opacity, moving)
    }
}

/// The overlay on one display.
pub struct PickView {
    state: Entity<PickState>,
    /// This overlay's display in top-left global points.
    display: Rect,
    /// Its index in [`PickState::displays`].
    index: usize,
    focus: FocusHandle,
    glass: Option<Rc<RefCell<glass::Glass>>>,
    /// `ss preview`: draw the window list as fixture windows under the dim,
    /// and the glass shapes in GPUI (the native glass would sit under them).
    backdrop: bool,
    _state: Subscription,
}

impl PickView {
    fn new(
        state: Entity<PickState>,
        display: Rect,
        index: usize,
        backdrop: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        let observe = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            state,
            display,
            index,
            focus,
            glass: None,
            backdrop,
            _state: observe,
        }
    }

    fn global(&self, position: Point<Pixels>) -> (f64, f64) {
        (
            self.display.x + f64::from(f32::from(position.x)),
            self.display.y + f64::from(f32::from(position.y)),
        )
    }

    /// A rectangle in global points as this overlay's local bounds.
    fn local(&self, rect: Rect) -> Bounds<Pixels> {
        let rect = picker::local(rect, self.display);
        Bounds::new(
            point(px(rect.x as f32), px(rect.y as f32)),
            gpui::size(px(rect.width as f32), px(rect.height as f32)),
        )
    }

    /// Places glass view `index` under the element this is a child of, at
    /// prepaint. [`Render`] hides the views it does not show.
    fn glass_on(&self, index: usize, radius: f64) -> Option<impl IntoElement> {
        let glass = self.glass.clone()?;
        Some(
            canvas(
                move |bounds, _, _| {
                    glass.borrow_mut().set(
                        index,
                        Some(glass::Shape {
                            rect: Rect::new(
                                f64::from(f32::from(bounds.origin.x)),
                                f64::from(f32::from(bounds.origin.y)),
                                f64::from(f32::from(bounds.size.width)),
                                f64::from(f32::from(bounds.size.height)),
                            ),
                            radius,
                        }),
                    );
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        )
    }

    fn label(&self, target: &WindowInfo, scale: f64, cx: &App) -> impl IntoElement {
        let icon = cx
            .try_global::<AppIcons>()
            .and_then(|icons| icons.0.get(&target.pid).cloned().flatten());
        let icon = match icon {
            Some(image) => img(image).size(px(ICON_SIZE)).into_any_element(),
            None => div()
                .size(px(ICON_SIZE))
                .rounded(px(RADIUS_LG))
                .bg(rgb(WHITE))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    gpui_symbols::Icon::new("macwindow")
                        .size(px(16.0))
                        .rendering_mode(gpui_symbols::RenderingMode::Monochrome)
                        .color(alpha(INK, 0.6)),
                )
                .into_any_element(),
        };
        div()
            .debug_selector(|| "pick-label".into())
            .relative()
            .flex_none()
            .h(px(LABEL_HEIGHT))
            .pl(px(8.0))
            .pr(px(16.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .rounded(px(LABEL_HEIGHT / 2.0))
            .when(self.backdrop, stand_in_glass)
            .children(self.glass_on(GLASS_LABEL, f64::from(LABEL_HEIGHT / 2.0)))
            .child(icon)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .whitespace_nowrap()
                    .child(
                        div()
                            .text_size(px(TEXT_BASE))
                            .line_height(px(17.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(INK))
                            .child(target.app_name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_XS))
                            .line_height(px(15.0))
                            .text_color(alpha(INK, 0.6))
                            .child(picker::detail(target, scale)),
                    ),
            )
    }

    fn legend(&self) -> impl IntoElement {
        div()
            .debug_selector(|| "pick-legend".into())
            .relative()
            .flex_none()
            .h(px(LEGEND_HEIGHT))
            .px(px(14.0))
            .flex()
            .items_center()
            .gap(px(16.0))
            .rounded(px(LEGEND_HEIGHT / 2.0))
            .when(self.backdrop, stand_in_glass)
            .children(self.glass_on(GLASS_LEGEND, f64::from(LEGEND_HEIGHT / 2.0)))
            .child(key_hint("Click", "Capture"))
            .child(key_hint("⇥", "Next window"))
            .child(key_hint("Esc", "Back"))
    }
}

/// `ss preview`'s stand-in for the native glass, which the fixture windows
/// would cover.
fn stand_in_glass(element: gpui::Div) -> gpui::Div {
    element
        .bg(alpha(WHITE, 0.72))
        .border_1()
        .border_color(alpha(WHITE, 0.8))
}

/// A fixture window for `ss preview`: a white card with a titlebar.
fn fixture_window(window: &WindowInfo, bounds: Bounds<Pixels>) -> impl IntoElement {
    div()
        .absolute()
        .left(bounds.origin.x)
        .top(bounds.origin.y)
        .w(bounds.size.width)
        .h(bounds.size.height)
        .rounded(px(WINDOW_RADIUS))
        .bg(rgb(crate::desktop_ui::PANEL))
        .border_1()
        .border_color(crate::desktop_ui::line())
        .overflow_hidden()
        .child(
            div()
                .h(px(44.0))
                .px(px(16.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .border_b_1()
                .border_color(crate::desktop_ui::line())
                .children(
                    [0xff5f57, 0xfebc2e, 0x28c840]
                        .map(|color| div().size(px(12.0)).rounded_full().bg(rgb(color))),
                )
                .child(
                    div()
                        .pl(px(12.0))
                        .text_size(px(TEXT_BASE))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(INK))
                        .child(window.title.clone()),
                ),
        )
}

/// The display's dim with a rounded hole where the highlighted window is.
fn dim(hole: Option<Bounds<Pixels>>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let mut path = PathBuilder::fill();
            let (left, top) = (bounds.origin.x, bounds.origin.y);
            let (right, bottom) = (left + bounds.size.width, top + bounds.size.height);
            path.add_polygon(
                &[
                    point(left, top),
                    point(right, top),
                    point(right, bottom),
                    point(left, bottom),
                ],
                true,
            );
            // Even-odd filling leaves the hole undimmed.
            if let Some(hole) = hole {
                rounded_rect(
                    &mut path,
                    Bounds::new(hole.origin + bounds.origin, hole.size),
                    px(WINDOW_RADIUS),
                );
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, alpha(SCRIM, SCRIM_ALPHA));
            }
        },
    )
    .absolute()
    .size_full()
}

fn rounded_rect(path: &mut PathBuilder, rect: Bounds<Pixels>, radius: Pixels) {
    let radius = radius
        .min(rect.size.width / 2.0)
        .min(rect.size.height / 2.0);
    let (left, top) = (rect.origin.x, rect.origin.y);
    let (right, bottom) = (left + rect.size.width, top + rect.size.height);
    let radii = point(radius, radius);
    let corner = |path: &mut PathBuilder, to: Point<Pixels>| {
        path.arc_to(radii, px(0.0), false, true, to);
    };
    path.move_to(point(left + radius, top));
    path.line_to(point(right - radius, top));
    corner(path, point(right, top + radius));
    path.line_to(point(right, bottom - radius));
    corner(path, point(right - radius, bottom));
    path.line_to(point(left + radius, bottom));
    corner(path, point(left, bottom - radius));
    path.line_to(point(left, top + radius));
    corner(path, point(left + radius, top));
    path.close();
}

/// A `width` ring whose outer edge is `outset` outside `rect`, following
/// its rounded corners.
fn ring(rect: Bounds<Pixels>, outset: f32, width: f32, color: gpui::Rgba) -> gpui::Div {
    div()
        .absolute()
        .left(rect.origin.x - px(outset))
        .top(rect.origin.y - px(outset))
        .w(rect.size.width + px(2.0 * outset))
        .h(rect.size.height + px(2.0 * outset))
        .rounded(px(WINDOW_RADIUS + outset))
        .border(px(width))
        .border_color(color)
}

impl Focusable for PickView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for PickView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let (opacity, moving) = state.opacity();
        if moving {
            window.request_animation_frame();
        }
        if let Some(glass) = &self.glass {
            glass.borrow().set_opacity(f64::from(opacity));
        }
        let target = state.picker.highlighted().cloned();
        let hole = target.as_ref().map(|target| self.local(target.bounds));
        let label = target.as_ref().and_then(|target| {
            let shown = picker::label_display(target.bounds, &state.displays) == Some(self.index);
            let visible = picker::intersection(target.bounds, self.display)?;
            shown.then(|| (target.clone(), self.local(visible)))
        });
        let legend = state.legend_display() == self.index;
        let backdrop: Vec<_> = if self.backdrop {
            state
                .picker
                .windows()
                .iter()
                .rev()
                .map(|window| fixture_window(window, self.local(window.bounds)))
                .collect()
        } else {
            Vec::new()
        };
        if label.is_none()
            && let Some(glass) = &self.glass
        {
            glass.borrow_mut().set(GLASS_LABEL, None);
        }
        if !legend && let Some(glass) = &self.glass {
            glass.borrow_mut().set(GLASS_LEGEND, None);
        }
        let scale = f64::from(window.scale_factor());
        let label = label.map(|(target, visible)| {
            div()
                .absolute()
                .left(visible.origin.x)
                .top(visible.origin.y)
                .w(visible.size.width)
                .h(visible.size.height)
                .flex()
                .items_center()
                .justify_center()
                .child(self.label(&target, scale, cx))
        });
        let legend = legend.then(|| {
            div()
                .absolute()
                .left_0()
                .bottom(px(LEGEND_BOTTOM))
                .w_full()
                .flex()
                .justify_center()
                .child(self.legend())
        });

        div()
            .id("pick-window")
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let key = event.keystroke.key.clone();
                let shift = event.keystroke.modifiers.shift;
                this.state
                    .update(cx, |state, cx| state.key(key.as_str(), shift, cx));
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let (x, y) = this.global(event.position);
                this.state
                    .update(cx, |state, cx| state.pointer_at(x, y, cx));
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    let (x, y) = this.global(event.position);
                    this.state.update(cx, |state, cx| state.clicked(x, y, cx));
                }),
            )
            .children(backdrop)
            .child(
                div()
                    .absolute()
                    .size_full()
                    .opacity(opacity)
                    .child(dim(hole))
                    .children(hole.map(|hole| {
                        div()
                            .debug_selector(|| "pick-outline".into())
                            .absolute()
                            .size_full()
                            .child(ring(
                                hole,
                                GLOW_WIDTH,
                                GLOW_WIDTH - LINE_WIDTH,
                                alpha(ACCENT, ACCENT_GLOW_ALPHA),
                            ))
                            .child(
                                ring(hole, LINE_WIDTH, LINE_WIDTH, rgb(ACCENT))
                                    .debug_selector(|| "pick-outline-line".into()),
                            )
                    }))
                    .children(label)
                    .children(legend),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    use super::*;

    const DISPLAY: Rect = Rect {
        x: 0.0,
        y: 0.0,
        width: 1200.0,
        height: 800.0,
    };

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

    fn open(
        cx: &mut TestAppContext,
        pointer: Option<(f64, f64)>,
    ) -> (
        Entity<PickState>,
        &mut VisualTestContext,
        Rc<RefCell<Vec<Done>>>,
    ) {
        let state = cx.new(|_| PickState::new(vec![DISPLAY], pointer, false));
        state.update(cx, |state, cx| {
            state.set_snapshot(
                Snapshot {
                    windows: windows(),
                    focused_id: Some(2),
                },
                cx,
            )
        });
        let view_state = state.clone();
        let (_, cx) = cx
            .add_window_view(|window, cx| PickView::new(view_state, DISPLAY, 0, false, window, cx));
        cx.simulate_resize(gpui::size(px(1200.0), px(800.0)));
        let done = Rc::new(RefCell::new(Vec::new()));
        let events = done.clone();
        cx.update(|_, cx| {
            cx.subscribe(&state, move |_, event: &Done, _| {
                events.borrow_mut().push(event.clone())
            })
            .detach();
        });
        cx.run_until_parked();
        (state, cx, done)
    }

    fn settle(cx: &mut VisualTestContext) {
        cx.executor().advance_clock(FADE_OUT);
        cx.run_until_parked();
    }

    fn highlighted(state: &Entity<PickState>, cx: &mut VisualTestContext) -> Option<u32> {
        state.read_with(cx, |state, _| {
            state.picker.highlighted().map(|window| window.id)
        })
    }

    fn close(a: Pixels, b: f32) -> bool {
        (f32::from(a) - b).abs() < 0.5
    }

    #[gpui::test]
    fn outlines_and_labels_the_window_under_the_pointer(cx: &mut TestAppContext) {
        let (state, cx, _) = open(cx, Some((900.0, 300.0)));
        assert_eq!(highlighted(&state, cx), Some(1));

        let line = cx.debug_bounds("pick-outline-line").unwrap();
        assert!(close(line.left(), 698.0) && close(line.top(), 98.0));
        assert!(close(line.size.width, 424.0) && close(line.size.height, 524.0));

        let label = cx.debug_bounds("pick-label").unwrap();
        assert!(close(label.size.height, LABEL_HEIGHT));
        assert!(close(label.center().x, 910.0) && close(label.center().y, 360.0));

        let legend = cx.debug_bounds("pick-legend").unwrap();
        assert!(close(legend.center().x, 600.0));
        assert!(close(legend.bottom(), 800.0 - LEGEND_BOTTOM));
    }

    #[gpui::test]
    fn the_label_centres_on_the_visible_part_of_the_window(cx: &mut TestAppContext) {
        let (state, cx, _) = open(cx, Some((100.0, 300.0)));
        assert_eq!(highlighted(&state, cx), Some(2));
        let label = cx.debug_bounds("pick-label").unwrap();
        // 700 pt of the window are on screen, from x 0.
        assert!(close(label.center().x, 350.0) && close(label.center().y, 384.0));
    }

    #[gpui::test]
    fn nothing_is_outlined_over_the_desktop(cx: &mut TestAppContext) {
        let (state, cx, done) = open(cx, Some((1150.0, 750.0)));
        assert_eq!(highlighted(&state, cx), None);
        assert!(cx.debug_bounds("pick-outline-line").is_none());
        assert!(cx.debug_bounds("pick-label").is_none());
        assert!(cx.debug_bounds("pick-legend").is_some());
        cx.simulate_click(point(px(1150.0), px(750.0)), Modifiers::none());
        settle(cx);
        assert!(
            done.borrow().is_empty(),
            "a click on the desktop does nothing"
        );
    }

    #[gpui::test]
    fn moving_the_pointer_and_tab_change_the_highlight(cx: &mut TestAppContext) {
        let (state, cx, _) = open(cx, None);
        assert_eq!(highlighted(&state, cx), None);
        cx.simulate_mouse_move(point(px(100.0), px(300.0)), None, Modifiers::none());
        assert_eq!(highlighted(&state, cx), Some(2));
        cx.simulate_keystrokes("tab");
        assert_eq!(highlighted(&state, cx), Some(1), "wraps to the front");
        assert!(cx.debug_bounds("pick-label").is_some());
    }

    #[gpui::test]
    fn a_click_captures_the_highlighted_window(cx: &mut TestAppContext) {
        let (_, cx, done) = open(cx, None);
        cx.simulate_mouse_move(point(px(900.0), px(300.0)), None, Modifiers::none());
        cx.simulate_click(point(px(900.0), px(300.0)), Modifiers::none());
        assert!(done.borrow().is_empty(), "the overlays fade out first");
        settle(cx);
        assert_eq!(
            *done.borrow(),
            [Done(Outcome::Capture(windows()[0].clone()))]
        );
    }

    #[gpui::test]
    fn escape_goes_back(cx: &mut TestAppContext) {
        let (state, cx, done) = open(cx, Some((900.0, 300.0)));
        cx.simulate_keystrokes("escape");
        settle(cx);
        assert_eq!(*done.borrow(), [Done(Outcome::Back)]);
        assert_eq!(
            state.read_with(cx, |state, _| state
                .focused
                .as_ref()
                .map(|window| window.id)),
            Some(2),
            "the HUD comes back aiming at the focused window"
        );
    }
}

//! Shared visual tokens and controls. Values come from the Electron app's
//! `renderer/src/index.css` theme and `components/ui.tsx`. Every window builds
//! from these; windows must not introduce their own headers, rows or widths.
//!
//! Rune port of the GPUI kit. What differs from GPUI, for everything built on
//! this module:
//!
//! - Text styles do not inherit. Every text element names its size, weight
//!   and colour: use [`label`] / [`font`], never a bare `text(..)`.
//! - Text is one line until `.wrap()`; nothing shrinks until `.shrink()`,
//!   `.grow(..)` or `.truncate()`.
//! - Rune animates colour, layout and presence changes by default; GPUI
//!   animated nothing. [`window_frame`] turns that off for its subtree, and
//!   the controls that move ([`switch_toggle`], [`toast`]) turn it back on
//!   for themselves with `.animated_changes()`.
//! - Controls take their handlers and are generic over the window's state.
//! - `opacity` fades an element's own paint, not its children's, and a
//!   shadow is not drawn under its element. Where GPUI's look depended on
//!   either (a disabled switch, a translucent hover fill), the colours are
//!   worked out here.
//! - [`Color`] holds linear light. Name colours with [`rgb`] / [`alpha`] and
//!   blend them with [`mix_color`], never by arithmetic on the fields.
//! - Numbers are the GPUI kit's. Where GPUI drew something other than its
//!   number said ([`MEDIUM`], [`drop_shadow`]'s blur, a symbol's colour), the
//!   helper reproduces what was drawn and says so.

// The paths are spelled out so the module also loads through a `#[path]`
// include (the gallery example), where `mod x;` would look beside the includer.
#[path = "desktop_ui/over_image.rs"]
mod over_image;
#[path = "desktop_ui/symbols.rs"]
mod symbols;

use std::rc::Rc;
use std::time::Duration;

use rune::{
    Align, Anim, Color, Curve, Drag, Easing, Effect, El, Family, Shadow, SharedWindowSpec, Span,
    Spring, SpringPair, TextCase, TextDecoration, TextStyle, Titlebar, Transition, Tx, Vec2,
    WindowOptions, col, el, row, text,
};

pub(crate) use over_image::{
    IMAGE_ROUND_BUTTON, PLAY_BADGE, image_button, image_button_row, image_chip, image_round_button,
    play_badge,
};
#[allow(unused_imports)]
pub(crate) use symbols::{Symbol, SymbolRendering, SymbolWeight};

// Palette (`@theme` in index.css).
pub(crate) const CANVAS: u32 = 0xf7f5f2;
pub(crate) const STAGE: u32 = 0xefece8;
pub(crate) const PANEL: u32 = 0xfbfaf8;
pub(crate) const INK: u32 = 0x1c1b1a;
pub(crate) const INK_SOFT: u32 = 0x57534e;
pub(crate) const MUTED: u32 = 0x9a948d;
pub(crate) const ACCENT: u32 = 0x7c5cff;
pub(crate) const WHITE: u32 = 0xffffff;
/// `--color-line` is stone-900 at 7%.
const LINE_RGB: u32 = 0x1c1917;
const LINE_ALPHA: f32 = 0.07;
const ACCENT_SOFT_ALPHA: f32 = 0.12;
/// Accent over recognised text on a capture (the editor): every word while
/// the text is highlighted, and the selected ones.
pub(crate) const TEXT_HIGHLIGHT_ALPHA: f32 = 0.13;
pub(crate) const TEXT_SELECTION_ALPHA: f32 = 0.32;

// Tailwind 4 status colours used by ui.tsx and Settings.tsx (sRGB of the oklch values).
pub(crate) const EMERALD_500: u32 = 0x00bc7d;
pub(crate) const EMERALD_600: u32 = 0x009966;
pub(crate) const EMERALD_700: u32 = 0x007a55;
pub(crate) const AMBER_500: u32 = 0xfe9a00;
pub(crate) const AMBER_700: u32 = 0xbb4d00;
pub(crate) const RED_500: u32 = 0xfb2c36;

/// The `(sans, mono)` families for `AppSpec::families`: the system font, as
/// GPUI's `.SystemUIFont` was, in place of Rune's bundled Inter. `SF Mono` is
/// not a public font family; Menlo is next in the CSS stack. An app has one
/// set for all its windows: `app::build` names these.
pub(crate) const FONT_FAMILIES: (&str, &str) = ("system-ui", MONO_FONT);
pub(crate) const MONO_FONT: &str = "Menlo";

// Radii.
pub(crate) const RADIUS_MD: f32 = 6.0;
pub(crate) const RADIUS_LG: f32 = 8.0;
pub(crate) const RADIUS_XL: f32 = 12.0;
pub(crate) const RADIUS_SWATCH: f32 = 10.0;
pub(crate) const RADIUS_PREVIEW: f32 = 14.0;
/// `rounded-full`: Rune clamps a radius to half the shorter side.
pub(crate) const RADIUS_FULL: f32 = 9999.0;

// Type scale.
pub(crate) const TEXT_2XS: f32 = 10.5;
pub(crate) const TEXT_XS: f32 = 11.0;
pub(crate) const TEXT_HINT: f32 = 11.5;
pub(crate) const TEXT_SM: f32 = 12.0;
pub(crate) const TEXT_CONTROL: f32 = 12.5;
pub(crate) const TEXT_BASE: f32 = 13.0;
pub(crate) const TEXT_BODY: f32 = 13.5;
pub(crate) const TEXT_EMPHASIS: f32 = 14.0;
pub(crate) const TEXT_LG: f32 = 16.0;
pub(crate) const TEXT_TITLE: f32 = 22.0;

// Font weights, as the system font's `wght` axis, set to what GPUI drew for
// each `FontWeight` rather than to its number.
pub(crate) const REGULAR: f32 = 400.0;
/// `FontWeight::MEDIUM`, which GPUI drew as Regular: font-kit reports SF
/// Medium as heavier than 500, so matching 500 fell back to 400. Measured on
/// the GPUI renders (a medium label is exactly as wide as a regular one).
/// SF Medium itself is 510.
pub(crate) const MEDIUM: f32 = 400.0;
/// SF Semibold sits at 590 on the axis, not 600.
pub(crate) const SEMIBOLD: f32 = 590.0;
pub(crate) const BOLD: f32 = 700.0;

// Spacing (GPUI's rem scale at 16 pt: `gap_2`, `px_3`, `px_4`).
pub(crate) const SPACE_2: f32 = 8.0;
pub(crate) const SPACE_3: f32 = 12.0;
pub(crate) const SPACE_4: f32 = 16.0;

// Control and layout sizes.
pub(crate) const BUTTON_HEIGHT: f32 = 32.0;
pub(crate) const SEGMENT_HEIGHT: f32 = 28.0;
pub(crate) const COMPACT_ROW_HEIGHT: f32 = 44.0;
pub(crate) const STATUS_PILL_HEIGHT: f32 = 28.0;
pub(crate) const SWITCH_WIDTH: f32 = 38.0;
pub(crate) const SWITCH_HEIGHT: f32 = 22.0;
const SWITCH_KNOB: f32 = 18.0;
/// How far a disabled control is dimmed.
const DISABLED_OPACITY: f32 = 0.4;
pub(crate) const TITLEBAR_HEIGHT: f32 = 48.0;
pub(crate) const TOOLBAR_TOGGLE_HEIGHT: f32 = 28.0;
pub(crate) const CONTENT_PADDING: f32 = 28.0;
pub(crate) const SECTION_GAP: f32 = 28.0;
const SECTION_INNER_GAP: f32 = 10.0;
pub(crate) const TRAFFIC_LIGHT_INSET: f32 = 18.0;

// Motion. Pair a duration with an easing through [`tween`].
pub(crate) const SWITCH_TRANSITION: Duration = Duration::from_millis(300);
pub(crate) const FADE_IN: Duration = Duration::from_millis(260);
pub(crate) const RISE_IN: Duration = Duration::from_millis(420);
/// [`pop_in`]: the setup guide's check mark.
pub(crate) const POP_IN: Duration = Duration::from_millis(600);
pub(crate) const SLIDE_IN: Duration = Duration::from_millis(520);
pub(crate) const SLIDE_OUT: Duration = Duration::from_millis(260);
/// A chosen overlay (the capture HUD) getting out of the way.
pub(crate) const FADE_OUT: Duration = Duration::from_millis(140);
// The `toast` keyframes over its 2200 ms: in over the first 12%, out over
// the last 20%.
const TOAST_IN: Duration = Duration::from_millis(264);
const TOAST_OUT: Duration = Duration::from_millis(440);
/// How long a toast stays mounted: remove it this long after showing it and
/// its exit plays out the rest.
pub(crate) const TOAST_VISIBLE: Duration = Duration::from_millis(1760);

// Glass (the capture HUD). The material itself is native (`NSGlassEffectView`);
// these are what Rune draws on it.
/// White over the material, so it reads as the design's frosted light glass
/// rather than clear glass (`windows::overlay::glass`).
pub(crate) const GLASS_TINT_ALPHA: f32 = 0.28;
/// The hub: a denser layer of frosted white over the disc.
pub(crate) const GLASS_HUB_ALPHA: f32 = 0.62;
/// The hovered segment: uniformly lighter, no border, no accent.
pub(crate) const GLASS_HOVER_ALPHA: f32 = 0.5;
/// The hairlines between segments (ink).
pub(crate) const GLASS_DIVIDER_ALPHA: f32 = 0.1;
/// Text and icons of a mode that cannot run.
pub(crate) const DISABLED_ALPHA: f32 = 0.35;
/// The soft halo around an accent outline.
pub(crate) const ACCENT_GLOW_ALPHA: f32 = 0.22;
/// Pick window's dim over everything but the highlighted window.
pub(crate) const SCRIM: u32 = 0x0a0a1e;
pub(crate) const SCRIM_ALPHA: f32 = 0.28;

/// The keyboard focus ring: 2 pt of accent, 2 pt off the control.
const FOCUS_RING_WIDTH: f32 = 2.0;
const FOCUS_RING_OFFSET: f32 = 2.0;

/// `0xRRGGBB` as an opaque colour (GPUI's `rgb`).
pub(crate) fn rgb(hex: u32) -> Color {
    Color::srgb(hex)
}

pub(crate) fn alpha(hex: u32, alpha: f32) -> Color {
    Color::srgb(hex).alpha(alpha)
}

pub(crate) fn line() -> Color {
    alpha(LINE_RGB, LINE_ALPHA)
}

pub(crate) fn accent_soft() -> Color {
    alpha(ACCENT, ACCENT_SOFT_ALPHA)
}

fn black(opacity: f32) -> Color {
    alpha(0x000000, opacity)
}

/// `0 0 0 0.5px rgb(0 0 0 / a)`: the hairline ring ui.tsx uses instead of borders.
pub(crate) fn ring(opacity: f32) -> Shadow {
    Shadow {
        spread: 0.5,
        color: black(opacity),
        ..Shadow::default()
    }
}

/// A black shadow `offset_y` below, with the GPUI kit's numbers. GPUI took
/// `blur` as the Gaussian's sigma; Rune's blur is CSS's, twice sigma, so it
/// is doubled here to draw the same falloff.
pub(crate) fn drop_shadow(offset_y: f32, blur: f32, opacity: f32) -> Shadow {
    Shadow {
        y: offset_y,
        blur: blur * 2.0,
        color: black(opacity),
        ..Shadow::default()
    }
}

/// A solid ring `width` points wide around an element.
fn solid_ring(width: f32, color: Color) -> Shadow {
    Shadow {
        spread: width,
        color,
        ..Shadow::default()
    }
}

/// `element` with `shadows`, later ones painted over earlier ones.
pub(crate) fn with_shadows(element: El, shadows: impl IntoIterator<Item = Shadow>) -> El {
    shadows.into_iter().fold(element, El::box_shadow)
}

/// A translucent `fill` as GPUI drew it over an element's own shadow. GPUI
/// painted shadows under the whole element, so they showed through such a
/// fill; Rune, like CSS, keeps them outside. `shadow` is the opacity of black
/// the shadows put behind the fill.
fn over_shadow(fill: Color, shadow: f32) -> Color {
    let coverage = fill.a + (1.0 - fill.a) * shadow;
    if coverage <= 0.0 {
        return fill;
    }
    let scale = fill.a / coverage;
    let [r, g, b] = encoded(fill);
    decoded([r * scale, g * scale, b * scale], coverage)
}

/// `color`'s channels as the sRGB values a hex names. Rune's [`Color`] holds
/// linear light, but it blends as GPUI and CSS do, on the encoded values, so
/// colour arithmetic that stands in for a blend happens there too.
fn encoded(color: Color) -> [f32; 3] {
    [color.r, color.g, color.b].map(|channel| {
        if channel <= 0.003_130_8 {
            channel * 12.92
        } else {
            1.055 * channel.powf(1.0 / 2.4) - 0.055
        }
    })
}

/// The inverse of [`encoded`], with straight `alpha`.
fn decoded(channels: [f32; 3], alpha: f32) -> Color {
    let [r, g, b] = channels.map(|channel| {
        if channel <= 0.040_45 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    });
    Color { r, g, b, a: alpha }
}

/// `cubic-bezier(x1, y1, x2, y2)`, solved as browsers solve it.
pub(crate) const fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32) -> Easing {
    Easing::cubic(x1, y1, x2, y2)
}

/// `--ease-out-soft`.
pub(crate) const fn ease_out_soft() -> Easing {
    cubic_bezier(0.22, 1.0, 0.36, 1.0)
}

/// `--ease-spring`; overshoots past 1 before settling. Rune tweens take an
/// overshooting easing as it is.
pub(crate) const fn ease_spring() -> Easing {
    cubic_bezier(0.34, 1.36, 0.64, 1.0)
}

/// A timed curve: `tween(SWITCH_TRANSITION, ease_spring())` is the CSS
/// `transition: 300ms var(--ease-spring)`. Pass it wherever Rune takes an
/// `Anim` (`frame_motion`, `opacity_motion`, `offset_motion`,
/// `transition_motion`, `hover_motion`).
pub(crate) fn tween(duration: Duration, easing: Easing) -> Curve {
    Curve::tween(duration.as_secs_f32(), easing)
}

pub(crate) fn mix_color(from: Color, to: Color, position: f32) -> Color {
    let position = position.clamp(0.0, 1.0);
    let (from_rgb, to_rgb) = (encoded(from), encoded(to));
    let mix = |from: f32, to: f32| from + (to - from) * position;
    decoded(
        [0, 1, 2].map(|channel| mix(from_rgb[channel], to_rgb[channel])),
        mix(from.a, to.a),
    )
}

/// GPUI's default line height, which the GPUI kit never overrode: the font
/// size times phi. GPUI's text element lays lines out at exactly that, not
/// rounded (only `TextStyle::line_height_in_pixels`, which it does not use,
/// rounds), so neither is this.
pub(crate) fn line_height(size: f32) -> f32 {
    size * std::f32::consts::GOLDEN_RATIO
}

/// A text style at `size` and `weight` with GPUI's line height.
pub(crate) fn font(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight).lh(line_height(size))
}

/// One line of text. Rune text does not inherit a size or colour from its
/// parent, so everything a window shows goes through this (or [`font`]).
/// Chain `.wrap()` or `.truncate()` for copy that can outgrow its place.
pub(crate) fn label(content: impl Into<String>, size: f32, weight: f32, color: Color) -> El {
    text(content.into()).font(font(size, weight)).color(color)
}

/// The standard titlebar: [`TITLEBAR_HEIGHT`] of the view under a transparent
/// native one, the traffic lights inset like Electron's `hiddenInset`. The
/// window's title is not drawn; [`titlebar`] draws one.
pub(crate) fn window_titlebar() -> Titlebar {
    Titlebar::new(TITLEBAR_HEIGHT).traffic_lights(TRAFFIC_LIGHT_INSET, TRAFFIC_LIGHT_INSET)
}

/// Options for a standard ss window: fixed size. Rune centres a new window.
pub(crate) fn window_options() -> WindowOptions {
    WindowOptions::default().resizable(false)
}

/// `spec` as a standard ss window: [`window_options`] and
/// [`window_titlebar`] around a view rooted in [`window_frame`], whose first
/// child is [`titlebar`]. `windows::standard` is how windows get here. A
/// window that differs (the editor resizes) sets its own `.options(..)` on
/// the result.
pub(crate) fn standard_window<S: 'static>(spec: SharedWindowSpec<S>) -> SharedWindowSpec<S> {
    spec.options(window_options()).titlebar(window_titlebar())
}

/// The root of every window. Like GPUI, nothing under it animates unless it
/// asks to: colours and layout land at once and elements mount and unmount
/// whole. A subtree that should move sets `.animated_changes()` and its
/// own curves.
pub(crate) fn window_frame() -> El {
    col()
        .key("window")
        .w_full()
        .h_full()
        .clip_soft(0.0)
        .fill(rgb(CANVAS))
        .motion(Spring::NONE)
        .instant_changes()
}

/// The draggable header strip (`.drag` in Electron). Double-click zooms or
/// minimizes per the system preference.
pub(crate) fn titlebar(title: Option<&'static str>) -> El {
    let bar = row()
        .key("titlebar")
        .h(TITLEBAR_HEIGHT)
        .w_full()
        .center()
        .window_drag();
    match title {
        Some(title) => bar.child(label(title, TEXT_BASE, SEMIBOLD, rgb(INK)).key("title")),
        None => bar,
    }
}

/// `animate-rise-in`: `element` mounts faded and 8 pt low and lands over
/// [`RISE_IN`] on [`ease_out_soft`]; removed, it is gone at once. Give the
/// element a `key`. A commit no input in the window caused (a background
/// job's result, a timer) mounts at once unless its handler calls
/// `tx.animated()`.
pub(crate) fn rise_in(element: El) -> El {
    rise_in_by(element, 8.0)
}

/// [`rise_in`] from `distance` points low. GPUI rose by a shrinking top
/// margin, so what sat centred under it travelled half the 8 pt.
pub(crate) fn rise_in_by(element: El, distance: f32) -> El {
    entrance(element, 0.0, distance)
        .transition_motion(tween(RISE_IN, ease_out_soft()), Anim::INSTANT)
}

/// `element` mounts `distance` points low and lands over [`POP_IN`] on
/// [`ease_spring`], past its place and back; with `fade` it also fades in on
/// that curve, whatever it is mounted in is doing. Removed, it is gone at
/// once. Give the element a `key`; [`rise_in`]'s rule for commits applies.
pub(crate) fn pop_in(element: El, distance: f32, fade: bool) -> El {
    let curve = tween(POP_IN, ease_spring());
    entrance(element, if fade { 0.0 } else { 1.0 }, distance)
        .transition_motion(curve, Anim::INSTANT)
        .transition_opacity_motion(curve, Anim::INSTANT)
}

/// An element that mounts at `opacity`, `distance` points low, and unmounts
/// whole.
fn entrance(element: El, opacity: f32, distance: f32) -> El {
    element.animated_changes().transition(Transition {
        insertion: Effect {
            opacity,
            offset: Vec2::new(0.0, distance),
            ..Effect::IDENTITY
        },
        removal: Effect::IDENTITY,
        pop_layout: true,
        springs: SpringPair::NONE,
    })
}

/// A control's response to the pointer and keyboard: hover lands at once, as
/// in GPUI, and Tab shows the accent ring.
fn interactive(control: El) -> El {
    control
        .focusable(true)
        .hover_motion(Anim::INSTANT, Anim::INSTANT)
        .focus_ring(FOCUS_RING_WIDTH, FOCUS_RING_OFFSET, rgb(ACCENT))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ButtonVariant {
    Ghost,
    Primary,
}

/// `<Button>`: a 32 pt chip, white with a hairline ring, or solid ink when
/// primary. `shortcut` adds a trailing [`kbd`] hint.
pub(crate) fn button<S: 'static>(
    key: impl Into<String>,
    title: impl Into<String>,
    variant: ButtonVariant,
    shortcut: Option<&str>,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    button_with(
        key,
        title,
        variant,
        shortcut,
        ButtonLook::default(),
        on_press,
    )
}

/// How a [`button`] differs from a plain one ([`button_with`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ButtonLook {
    /// A ghost button that turns something on and off, and whether it is on:
    /// accent on accent-soft while it is.
    pub(crate) on: Option<bool>,
    /// Dimmed to 40%; nothing presses or focuses it.
    pub(crate) disabled: bool,
    /// Takes the room its row has left, with its title centred.
    pub(crate) fill: bool,
}

/// A [`button`] that toggles, is disabled or fills its row: see
/// [`ButtonLook`].
pub(crate) fn button_with<S: 'static>(
    key: impl Into<String>,
    title: impl Into<String>,
    variant: ButtonVariant,
    shortcut: Option<&str>,
    look: ButtonLook,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let primary = variant == ButtonVariant::Primary;
    let on = !primary && look.on == Some(true);
    // GPUI faded a disabled button's fill, shadows and text each to 40%.
    let dim = if look.disabled { DISABLED_OPACITY } else { 1.0 };
    let title = title.into();
    let face = row()
        .key(key.into())
        .role("button")
        .label(title.clone())
        .h(BUTTON_HEIGHT)
        .px(SPACE_3)
        .items_center()
        .gap(SPACE_2)
        .radius(RADIUS_LG);
    let face = match look.on {
        Some(on) => face.checked(on),
        None => face,
    };
    let face = if look.fill {
        face.grow(1.0).min_w(0.0).justify_center()
    } else {
        face
    };
    // The shadows, and the black they put behind a translucent fill.
    let (shadows, under) = if primary {
        (vec![drop_shadow(1.0, 2.0, 0.05 * dim)], 0.05 * dim)
    } else {
        (
            vec![ring(0.1 * dim), drop_shadow(1.0, 2.0, 0.05 * dim)],
            1.0 - (1.0 - 0.1 * dim) * (1.0 - 0.05 * dim),
        )
    };
    let (fill, hover, foreground) = if primary {
        (rgb(INK), alpha(INK, 0.9), WHITE)
    } else if on {
        (accent_soft(), alpha(WHITE, 0.7), ACCENT)
    } else {
        (rgb(WHITE), alpha(WHITE, 0.7), INK)
    };
    let fill = fill.alpha(fill.a * dim);
    let fill = if fill.a < 1.0 {
        over_shadow(fill, under)
    } else {
        fill
    };
    let face = with_shadows(face, shadows).fill(fill);
    let face = if look.disabled {
        face.disabled(true)
    } else {
        interactive(face.hover_fill(over_shadow(hover, under))).on_press(on_press)
    };
    let face = face.child(label(title, TEXT_BASE, MEDIUM, alpha(foreground, dim)).a11y_hidden());
    match shortcut {
        Some(shortcut) if primary => face.child(kbd(shortcut).color(alpha(WHITE, 0.6 * dim))),
        Some(shortcut) => face.child(kbd(shortcut).color(alpha(MUTED, dim))),
        None => face,
    }
}

/// The Return key's hint at the end of a primary button, at `opacity`. The
/// system font has no "↩": Core Text, and so GPUI, drew Lucida Grande's.
fn return_hint(opacity: f32) -> El {
    let style = font(TEXT_XS, REGULAR).family(Family::intern("Lucida Grande"));
    text("↩")
        .font(style)
        .color(alpha(WHITE, 0.6 * opacity))
        .a11y_hidden()
}

/// The button that moves a guide on: a primary [`button`], 36 pt high, with
/// the Return hint. While `busy` (its action is running) it is dimmed to 40%
/// and nothing presses it.
pub(crate) fn step_button<S: 'static>(
    key: impl Into<String>,
    title: impl Into<String>,
    busy: bool,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    const HEIGHT: f32 = 36.0;
    if !busy {
        return button(key, title, ButtonVariant::Primary, None, on_press)
            .h(HEIGHT)
            .px(SPACE_4)
            .child(return_hint(1.0));
    }
    // GPUI faded the button's fill, shadow and text each to 40%.
    let dim = DISABLED_OPACITY;
    let title = title.into();
    let shadow = 0.05 * dim;
    let face = row()
        .key(key.into())
        .role("button")
        .label(title.clone())
        .disabled(true)
        .h(HEIGHT)
        .px(SPACE_4)
        .items_center()
        .gap(SPACE_2)
        .radius(RADIUS_LG)
        .fill(over_shadow(alpha(INK, dim), shadow));
    with_shadows(face, [drop_shadow(1.0, 2.0, shadow)])
        .child(label(title, TEXT_BASE, MEDIUM, alpha(WHITE, dim)).a11y_hidden())
        .child(return_hint(dim))
}

/// A button that is only its title, for the quiet way out of a step (Back):
/// ink-soft, ink under the pointer.
pub(crate) fn quiet_button<S: 'static>(
    key: impl Into<String>,
    title: impl Into<String>,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let title = title.into();
    interactive(
        el().key(key.into())
            .role("button")
            .label(title.clone())
            .hover_group()
            .radius(2.0),
    )
    .on_press(on_press)
    .child(
        label(title, TEXT_BASE, MEDIUM, rgb(INK_SOFT))
            .group_color(rgb(INK))
            .group_motion(Anim::INSTANT, Anim::INSTANT)
            .a11y_hidden(),
    )
}

/// `<Kbd>`: an inline shortcut hint.
pub(crate) fn kbd(shortcut: impl Into<String>) -> El {
    label(shortcut, TEXT_XS, REGULAR, rgb(MUTED)).a11y_hidden()
}

/// What a [`shortcut_field`] holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShortcutState {
    Set,
    Unset,
    /// Set, but macOS would not register it.
    Failed,
    /// Waiting for the user to press the new shortcut.
    Recording,
}

/// The Settings shortcut recorder's field: `value` on a recessed 28 pt chip
/// at least 92 pt wide, accent while recording. `title` names the shortcut
/// for assistive technology.
pub(crate) fn shortcut_field<S: 'static>(
    key: impl Into<String>,
    title: impl Into<String>,
    value: impl Into<String>,
    state: ShortcutState,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let value = value.into();
    let face = el()
        .key(key.into())
        .role("button")
        .label(format!("{}, {value}", title.into()))
        .h(28.0)
        .min_w(92.0)
        .px(10.0)
        .center()
        .radius(RADIUS_LG);
    let (face, foreground) = match state {
        ShortcutState::Recording => (
            // GPUI laid the 1 pt border out inside the padding; a Rune border
            // takes no room, so the padding makes up for it.
            face.px(11.0)
                .fill(accent_soft())
                .border(1.0, alpha(ACCENT, 0.4)),
            ACCENT,
        ),
        ShortcutState::Set => (recessed(face), INK),
        ShortcutState::Unset => (recessed(face), MUTED),
        ShortcutState::Failed => (recessed(face), RED_500),
    };
    interactive(face)
        .on_press(on_press)
        .child(label(value, TEXT_CONTROL, MEDIUM, rgb(foreground)).a11y_hidden())
}

/// The fill of a control set into its row, darker under the pointer.
fn recessed(control: El) -> El {
    control.fill(black(0.045)).hover_fill(black(0.07))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyCapSize {
    /// The number under a HUD segment.
    Mini,
    /// The HUD legend.
    Small,
    Medium,
    Large,
}

/// `<KeyCaps>`: one white cap per key, e.g. [⇧][⌘][4].
pub(crate) fn key_caps(keys: &[String], cap_size: KeyCapSize) -> El {
    key_caps_scaled(keys, cap_size, 1.0)
}

/// [`key_caps`] drawn at `scale`, for content that scales in (the capture HUD).
pub(crate) fn key_caps_scaled(keys: &[String], cap_size: KeyCapSize, scale: f32) -> El {
    let (height, padding, size, radius) = match cap_size {
        KeyCapSize::Mini => (16.0, 4.0, TEXT_2XS, 4.0),
        KeyCapSize::Small => (20.0, 5.0, TEXT_XS, RADIUS_MD),
        KeyCapSize::Medium => (24.0, 6.0, TEXT_SM, RADIUS_MD),
        KeyCapSize::Large => (36.0, 8.0, TEXT_LG, RADIUS_MD),
    };
    let caps = keys.iter().enumerate().map(|(index, key)| {
        let cap = el()
            .key(format!("cap-{index}"))
            .h(height * scale)
            .min_w(height * scale)
            .px(padding * scale)
            .center()
            .radius(radius * scale)
            .fill(rgb(WHITE));
        with_shadows(cap, [ring(0.14), drop_shadow(1.5 * scale, 0.0, 0.08)]).child(label(
            key.clone(),
            size * scale,
            MEDIUM,
            rgb(INK),
        ))
    });
    row()
        .role("group")
        .label(keys.join(" "))
        .items_center()
        .gap(4.0 * scale)
        .children(caps.map(El::a11y_hidden))
}

/// A key cap and what it does, e.g. [Esc] Exit.
pub(crate) fn key_hint(key: impl Into<String>, action: impl Into<String>) -> El {
    row()
        .items_center()
        .gap(6.0)
        .child(key_caps(&[key.into()], KeyCapSize::Small))
        .child(label(action, TEXT_HINT, REGULAR, rgb(INK)))
}

/// `<Section>`: an uppercase label with an optional trailing aside; append
/// the section's content as children.
pub(crate) fn section(title: &'static str, aside: Option<El>) -> El {
    let header = row()
        .key("header")
        .items_center()
        .justify_between()
        .child(label(title, TEXT_XS, SEMIBOLD, rgb(MUTED)).text_case(TextCase::Uppercase));
    col().w_full().gap(SECTION_INNER_GAP).child(match aside {
        Some(aside) => header.child(aside),
        None => header,
    })
}

/// The [`card`] shadow, or the 2 pt accent ring of a selected option.
pub(crate) fn card_shadows(selected: bool) -> Vec<Shadow> {
    if selected {
        vec![solid_ring(2.0, rgb(ACCENT))]
    } else {
        vec![ring(0.08), drop_shadow(1.0, 2.0, 0.03)]
    }
}

/// A thumbnail's outline: a hairline, or when `selected` the 2 pt accent
/// ring with a 2 pt gap of `gap` colour, like the selected background swatch.
/// Rune, like GPUI, paints later shadows over earlier ones (CSS does the
/// reverse), so the gap comes after the ring.
pub(crate) fn thumbnail_ring(selected: bool, gap: u32) -> Vec<Shadow> {
    if selected {
        vec![solid_ring(4.0, rgb(ACCENT)), solid_ring(2.0, rgb(gap))]
    } else {
        vec![ring(0.14)]
    }
}

/// The blocks of an unselected layout tile.
const TILE_BLOCK: u32 = 0xd9d5d0;

/// A layout picker option: a 44 pt white tile drawing `cells` (fractions of
/// the tile, x, y, width, height) as blocks 3 pt apart, over its label.
/// Selected, the blocks turn accent and the tile gets the swatch ring.
pub(crate) fn layout_tile<S: 'static>(
    key: impl Into<String>,
    cells: &[[f64; 4]],
    title: &'static str,
    selected: bool,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    const EPSILON: f64 = 1e-6;
    let half_gap = 1.5;
    let block = if selected {
        alpha(ACCENT, 0.45)
    } else {
        rgb(TILE_BLOCK)
    };
    let blocks = cells
        .iter()
        .enumerate()
        .map(|(index, &[x, y, width, height])| {
            let pad = |inner: bool| if inner { half_gap } else { 0.0 };
            el().key(format!("cell-{index}"))
                .absolute_frac(x as f32, y as f32)
                .w_frac(width as f32)
                .h_frac(height as f32)
                .pl(pad(x > EPSILON))
                .pr(pad(x + width < 1.0 - EPSILON))
                .pt(pad(y > EPSILON))
                .pb(pad(y + height < 1.0 - EPSILON))
                .child(el().w_full().h_full().radius(2.0).fill(block))
        });
    let tile = el()
        .key("tile")
        .w_full()
        .h(44.0)
        .padding(8.0)
        .radius(RADIUS_SWATCH)
        .fill(rgb(WHITE));
    let tile = if selected {
        with_shadows(tile, thumbnail_ring(true, PANEL))
    } else {
        with_shadows(tile, [ring(0.12), drop_shadow(1.0, 2.0, 0.04)])
    };
    let caption = TextStyle::new(TEXT_2XS, if selected { MEDIUM } else { REGULAR }).lh(14.0);
    interactive(
        col()
            .key(key.into())
            .role("radio")
            .label(title)
            .checked(selected)
            .grow(1.0)
            .min_w(0.0)
            .items_center()
            .gap(6.0),
    )
    .focus_ring_radius(RADIUS_SWATCH)
    .on_press(on_press)
    .child(tile.child(el().w_full().h_full().children(blocks)))
    .child(
        text(title)
            .font(caption)
            .color(rgb(if selected { INK } else { MUTED }))
            .a11y_hidden(),
    )
}

/// A picked capture's number: white on an accent disc, ringed in `gap`.
pub(crate) fn count_badge(number: usize, gap: u32) -> El {
    el().size(18.0, 18.0)
        .center()
        .radius(RADIUS_FULL)
        .fill(rgb(ACCENT))
        .box_shadow(solid_ring(2.0, rgb(gap)))
        .child(
            text(number.to_string())
                .font(TextStyle::new(TEXT_2XS, BOLD).lh(12.0))
                .color(rgb(WHITE)),
        )
}

/// Where what is being dragged would land: laid over its parent, a 12%
/// accent wash inside the selection ring. GPUI painted the ring's two
/// shadows under the whole element, so the wash lay on their white and hid
/// what was beneath; this draws that.
pub(crate) fn drop_target(radius: f32) -> El {
    with_shadows(
        el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .radius(radius)
            .fill(mix_color(rgb(WHITE), rgb(ACCENT), 0.12)),
        thumbnail_ring(true, WHITE),
    )
}

/// What is being dragged elsewhere, left in its place: laid over its parent,
/// a 35% white veil.
pub(crate) fn carried_veil(radius: f32) -> El {
    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .radius(radius)
        .fill(alpha(WHITE, 0.35))
}

/// A titlebar toggle: an SF Symbol and its shortcut on a faint chip while on.
/// `title` is what assistive technology reads, as the chip shows no words.
pub(crate) fn titlebar_toggle<S: 'static>(
    key: impl Into<String>,
    symbol: &'static str,
    shortcut: &'static str,
    title: impl Into<String>,
    on: bool,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    interactive(
        row()
            .key(key.into())
            .role("button")
            .label(title)
            .checked(on)
            .h(TOOLBAR_TOGGLE_HEIGHT)
            .px(SPACE_2)
            .items_center()
            .gap(6.0)
            .radius(7.0)
            .fill(if on { black(0.043) } else { Color::TRANSPARENT })
            .hover_fill(black(0.07)),
    )
    .on_press(on_press)
    .child(Symbol::new(symbol).size(14.0).color(rgb(INK_SOFT)).el())
    .child(label(shortcut, TEXT_XS, MEDIUM, rgb(MUTED)).a11y_hidden())
}

/// The white rounded card behind grouped rows.
pub(crate) fn card() -> El {
    with_shadows(
        col().w_full().radius(RADIUS_XL).fill(rgb(WHITE)),
        card_shadows(false),
    )
}

/// A [`card`] whose rows are separated by hairlines (`divide-y divide-line`).
pub(crate) fn divided_card(rows: impl IntoIterator<Item = El>) -> El {
    rows.into_iter()
        .enumerate()
        .fold(card(), |card, (index, row)| {
            if index == 0 {
                return card.child(row);
            }
            // A 1 pt line in the flow, as GPUI's top border took 1 pt of layout.
            card.child(
                el().key(format!("divider-{index}"))
                    .w_full()
                    .h(1.0)
                    .fill(line())
                    .a11y_hidden(),
            )
            .child(row)
        })
}

/// A [`card`] that is one of a set of choices: pressing it chooses it, and the
/// chosen one wears the 2 pt accent ring. Append what it shows as children.
pub(crate) fn option_card<S: 'static>(
    key: impl Into<String>,
    title: impl Into<String>,
    selected: bool,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let face = col()
        .key(key.into())
        .role("radio")
        .label(title)
        .checked(selected)
        .w_full()
        .radius(RADIUS_XL)
        .fill(rgb(WHITE));
    interactive(with_shadows(face, card_shadows(selected)))
        .focus_ring_radius(RADIUS_XL)
        .on_press(on_press)
}

/// A small accent pill beside a title ("Recommended").
pub(crate) fn badge(title: impl Into<String>) -> El {
    row()
        .px(SPACE_2)
        .py(2.0)
        .radius(RADIUS_FULL)
        .fill(accent_soft())
        .child(label(title, TEXT_2XS, SEMIBOLD, rgb(ACCENT)))
}

/// The app icon's gradient, top left to bottom right.
const TILE_GRADIENT: (u32, u32) = (0x8fe6f8, 0x9a7cf2);

/// A 44 pt tile in the app icon's gradient with a white SF Symbol on it.
pub(crate) fn symbol_tile(symbol: &'static str) -> El {
    // GPUI ran a slanted gradient over the box's side, not its diagonal, so
    // on a square it is done 1/√2 of the way from the middle to a corner.
    // And it blended the two colours as sRGB values where Rune blends in
    // Oklab, which agree over a short enough run: so the stops are laid here.
    const RUNS: usize = 8;
    let reach = std::f32::consts::FRAC_1_SQRT_2 / 2.0;
    let (from, to) = (rgb(TILE_GRADIENT.0), rgb(TILE_GRADIENT.1));
    let stops: Vec<(f32, Color)> = (0..=RUNS)
        .map(|stop| {
            let position = stop as f32 / RUNS as f32;
            (
                0.5 + (position * 2.0 - 1.0) * reach,
                mix_color(from, to, position),
            )
        })
        .collect();
    el().size(44.0, 44.0)
        .center()
        .radius(11.0)
        .linear_gradient(std::f32::consts::FRAC_PI_4 * 3.0, stops)
        .child(
            Symbol::new(symbol)
                .size(22.0)
                .color(rgb(WHITE))
                .weight(SymbolWeight::Medium)
                .el(),
        )
}

/// A 36 pt row of a shortcut list: what the shortcut does and its key caps.
/// `problem` is why it cannot be used, and turns the title red.
pub(crate) fn shortcut_row(title: &str, problem: Option<&str>, keys: &[String]) -> El {
    let (title, color) = match problem {
        Some(problem) => (format!("{title} — {problem}"), RED_500),
        None => (title.to_owned(), INK),
    };
    row()
        .w_full()
        .h(36.0)
        .px(SPACE_4)
        .items_center()
        .justify_between()
        .child(label(title, TEXT_CONTROL, REGULAR, rgb(color)).key("shortcut-label"))
        .child(key_caps(keys, KeyCapSize::Medium))
}

/// A card row: title and optional description on the left, a fixed control
/// on the right. The copy column shrinks and wraps; the control never moves.
pub(crate) fn settings_row(title: impl Into<String>, description: Option<El>, control: El) -> El {
    row()
        .w_full()
        .px(SPACE_4)
        .py(10.0)
        .items_center()
        .justify_between()
        .gap(SPACE_4)
        .child(
            col()
                .key("settings-copy")
                .grow(1.0)
                .min_w(0.0)
                .child(label(title, TEXT_BASE, REGULAR, rgb(INK)).wrap())
                .children(description),
        )
        .child(control)
}

/// The muted second line of a [`settings_row`]. It wraps; chain `.truncate()`
/// for one line cut with "…".
pub(crate) fn row_description(copy: impl Into<String>) -> El {
    label(copy, TEXT_HINT, REGULAR, rgb(MUTED)).wrap()
}

/// A file path as the second line of a [`settings_row`]: monospaced, one
/// line, cut with "…".
pub(crate) fn row_path(path: impl Into<String>) -> El {
    text(path.into())
        .font(font(TEXT_XS, REGULAR).mono())
        .color(rgb(MUTED))
        .truncate()
}

/// A single-line 44 pt row: label left, control right.
pub(crate) fn compact_row(title: impl Into<String>, control: El) -> El {
    row()
        .w_full()
        .h(COMPACT_ROW_HEIGHT)
        .px(SPACE_4)
        .items_center()
        .justify_between()
        .gap(SPACE_4)
        .child(
            label(title, TEXT_BASE, REGULAR, rgb(INK))
                .key("compact-label")
                .grow(1.0)
                .truncate(),
        )
        .child(control)
}

/// Supporting copy inside a [`card`]: 12 pt ink-soft on a 19.5 pt line,
/// wrapping.
pub(crate) fn card_copy(copy: impl Into<String>) -> El {
    text(copy.into())
        .font(TextStyle::new(TEXT_SM, REGULAR).lh(19.5))
        .color(rgb(INK_SOFT))
        .wrap()
}

/// The lighter grey [`pulsing_copy`] pulses to.
const PULSE_HIGH: u32 = 0xd6d2cd;

/// [`card_copy`] for work in progress ("Recognizing text…"): one line, muted,
/// pulsing to a lighter grey and back over [`SHIMMER`]. Rune eases the pulse
/// in and out; GPUI's was linear.
pub(crate) fn pulsing_copy(copy: impl Into<String>) -> El {
    let copy = copy.into();
    let line = |color: u32| {
        text(copy.clone())
            .font(TextStyle::new(TEXT_SM, REGULAR).lh(19.5))
            .color(rgb(color))
    };
    // Rune loops no colour: the lighter copy fades in and out over the other.
    el().child(line(MUTED)).child(
        line(PULSE_HIGH)
            .key("pulse")
            .absolute(0.0, 0.0)
            .a11y_hidden()
            .looping(rune::LoopSpec::opacity(
                SHIMMER.as_secs_f64(),
                0.0,
                0.0,
                1.0,
            )),
    )
}

/// Muted helper copy under a section's content.
pub(crate) fn hint(copy: impl Into<String>) -> El {
    text(copy.into())
        .font(TextStyle::new(TEXT_HINT, REGULAR).lh(18.0))
        .color(rgb(MUTED))
        .wrap()
}

/// The accent text button used for section asides ("Open Setup Guide").
pub(crate) fn link_button<S: 'static>(
    key: impl Into<String>,
    title: impl Into<String>,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let title = title.into();
    // Rune has no hover text decoration, so the underline is a second copy
    // of the label that draws nothing else and shows while hovered.
    let underline = label(title.clone(), TEXT_HINT, MEDIUM, Color::TRANSPARENT)
        .key("underline")
        .text_decoration(TextDecoration::underline(0..title.len()).color(rgb(ACCENT)))
        .absolute(0.0, 0.0)
        .group_opacity(0.0, 1.0)
        .group_motion(Anim::INSTANT, Anim::INSTANT)
        .a11y_hidden();
    interactive(
        el().key(key.into())
            .role("button")
            .label(title.clone())
            .hover_group()
            .radius(2.0),
    )
    .on_press(on_press)
    .child(label(title, TEXT_HINT, MEDIUM, rgb(ACCENT)).a11y_hidden())
    .child(underline)
}

/// `<Segmented>`: equal-width options on a recessed track. Clicking a
/// different option calls `on_change`.
pub(crate) fn segmented<S: 'static, T: Copy + PartialEq + 'static>(
    key: impl Into<String>,
    options: &[(T, &'static str)],
    selected: T,
    on_change: impl Fn(&mut S, T, &mut Tx) + 'static,
) -> El {
    let on_change = Rc::new(on_change);
    let items = options.iter().enumerate().map(|(index, &(value, title))| {
        let active = value == selected;
        let on_change = on_change.clone();
        let item = interactive(
            el().key(format!("segment-{index}"))
                .role("segment")
                .label(title)
                .checked(active)
                .h(SEGMENT_HEIGHT)
                .grow(1.0)
                .center()
                .radius(7.0),
        )
        .focus_ring(FOCUS_RING_WIDTH, 0.0, rgb(ACCENT))
        .on_press(move |state: &mut S, tx: &mut Tx| {
            if !active {
                on_change(state, value, tx);
            }
        });
        if active {
            with_shadows(item, [ring(0.08), drop_shadow(1.0, 2.0, 0.08)])
                .fill(rgb(WHITE))
                .child(label(title, TEXT_SM, MEDIUM, rgb(INK)).a11y_hidden())
        } else {
            item.hover_group().child(
                label(title, TEXT_SM, MEDIUM, rgb(INK_SOFT))
                    .group_color(rgb(INK))
                    .group_motion(Anim::INSTANT, Anim::INSTANT)
                    .a11y_hidden(),
            )
        }
    });
    row()
        .key(key.into())
        .role("segmented")
        .w_full()
        .padding(2.0)
        .radius(RADIUS_LG)
        .fill(black(0.045))
        .children(items)
}

/// `<Switch>`: the knob crosses on [`ease_spring`] over [`SWITCH_TRANSITION`]
/// while the track changes colour. `title` is what assistive technology
/// reads. A disabled switch is dimmed and ignores presses.
pub(crate) fn switch_toggle<S: 'static>(
    key: impl Into<String>,
    title: impl Into<String>,
    on: bool,
    disabled: bool,
    on_toggle: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let inset = 2.0;
    let travel = SWITCH_WIDTH - SWITCH_KNOB - inset * 2.0;
    // Rune's `opacity` fades an element's own paint, not its children's, so a
    // disabled switch spells its 40% out per colour. GPUI also drew the
    // knob's shadow under the knob, where a faded knob showed it.
    let dim = if disabled { DISABLED_OPACITY } else { 1.0 };
    let knob_shadow = 0.25 * dim;
    let knob_fill = if disabled {
        over_shadow(alpha(WHITE, dim), knob_shadow)
    } else {
        rgb(WHITE)
    };
    let track_fill = if on {
        alpha(ACCENT, dim)
    } else {
        black(0.12 * dim)
    };
    let knob = el()
        .key("knob")
        .size(SWITCH_KNOB, SWITCH_KNOB)
        .absolute(if on { inset + travel } else { inset }, inset)
        .radius(RADIUS_FULL)
        .fill(knob_fill)
        .box_shadow(drop_shadow(1.0, 3.0, knob_shadow))
        .frame_motion(tween(SWITCH_TRANSITION, ease_spring()));
    let track = el()
        .key(key.into())
        .role("switch")
        .label(title)
        .checked(on)
        .disabled(disabled)
        .size(SWITCH_WIDTH, SWITCH_HEIGHT)
        .radius(RADIUS_FULL)
        .fill(track_fill)
        .animated_changes()
        .motion(Spring::new(SWITCH_TRANSITION.as_secs_f32(), 0.0))
        .child(knob);
    if disabled {
        track
    } else {
        track
            .focusable(true)
            .focus_ring(FOCUS_RING_WIDTH, FOCUS_RING_OFFSET, rgb(ACCENT))
            .on_press(on_toggle)
    }
}

/// `<StatusPill>`: green with a check when `ok`, amber with a dot otherwise.
pub(crate) fn status_pill(ok: bool, title: impl Into<String>) -> El {
    let (background, foreground) = if ok {
        (alpha(EMERALD_500, 0.10), rgb(EMERALD_700))
    } else {
        (alpha(AMBER_500, 0.12), rgb(AMBER_700))
    };
    let mark = if ok {
        Symbol::new("checkmark")
            .size(11.0)
            .color(foreground)
            .weight(SymbolWeight::Semibold)
            .el()
    } else {
        el().size(6.0, 6.0)
            .radius(RADIUS_FULL)
            .fill(foreground)
            .a11y_hidden()
    };
    row()
        .h(STATUS_PILL_HEIGHT)
        .px(10.0)
        .items_center()
        .gap(6.0)
        .radius(RADIUS_FULL)
        .fill(background)
        .child(mark)
        .child(label(title, TEXT_SM, MEDIUM, foreground))
}

const SLIDER_HEIGHT: f32 = 18.0;
const SLIDER_KNOB: f32 = 18.0;

/// A range input's value under `x` on a track `width` wide: 0–100 in steps
/// of 1, with the knob's centre travelling between half a knob from either end.
pub(crate) fn slider_value(width: f32, x: f32) -> f64 {
    let travel = (width - SLIDER_KNOB).max(1.0);
    let offset = x - SLIDER_KNOB / 2.0;
    (f64::from(offset / travel).clamp(0.0, 1.0) * 100.0).round()
}

/// `<Slider>`: a label row (value or `aside` on the right) over a 4 pt track
/// filled with the accent up to `value`, and an 18 pt knob that grows while
/// held. `on_change` gets the value under the pointer for a press and for
/// every move of the drag that follows, wherever the pointer goes, and the
/// stepped value for the arrow keys.
pub(crate) fn slider<S: 'static>(
    key: impl Into<String>,
    title: &'static str,
    value: f64,
    aside: Option<El>,
    on_change: impl Fn(&mut S, f64, &mut Tx) + 'static,
) -> El {
    let fraction = (value / 100.0).clamp(0.0, 1.0) as f32;
    let on_change = Rc::new(on_change);
    let on_drag = on_change.clone();
    let bar = el()
        .key("bar")
        .absolute(0.0, (SLIDER_HEIGHT - 4.0) / 2.0)
        .w_full()
        .h(4.0)
        .radius(RADIUS_FULL)
        .fill(alpha(LINE_RGB, 0.09))
        .child(
            el().key("fill")
                .h_full()
                .w_frac(fraction)
                .radius(RADIUS_FULL)
                .fill(rgb(ACCENT)),
        );
    let knob = with_shadows(
        el().key("knob")
            .absolute_frac(fraction, 0.0)
            .size(SLIDER_KNOB, SLIDER_KNOB)
            .radius(RADIUS_FULL)
            .fill(rgb(WHITE)),
        [ring(0.12), drop_shadow(1.0, 3.0, 0.18)],
    )
    .group_press_scale(1.12)
    // As in GPUI, the knob is its held size at once.
    .press_motion(Anim::INSTANT, Anim::INSTANT);
    let track = el()
        .key(key.into())
        .role("slider")
        .label(title)
        .range_value(value, 0.0, 100.0)
        .range_step(1.0)
        .focusable(true)
        .focus_ring(FOCUS_RING_WIDTH, FOCUS_RING_OFFSET, rgb(ACCENT))
        .focus_ring_radius(RADIUS_FULL)
        .w_full()
        .h(SLIDER_HEIGHT)
        .press_group()
        .on_drag(move |state: &mut S, drag: &mut Drag, tx: &mut Tx| {
            on_drag(state, slider_value(drag.w, drag.x), tx);
        })
        .on_step(move |state: &mut S, steps: i32, tx: &mut Tx| {
            on_change(state, (value + f64::from(steps)).clamp(0.0, 100.0), tx);
        })
        .child(bar)
        // The knob travels over the track minus its own width.
        .child(
            el().key("travel")
                .pin(Some(0.0), Some(0.0), Some(SLIDER_KNOB), Some(0.0))
                .child(knob),
        );
    col()
        .w_full()
        .child(
            row()
                .key("header")
                .mb(6.0)
                .items_baseline()
                .justify_between()
                .child(label(title, TEXT_BASE, MEDIUM, rgb(INK)).a11y_hidden())
                .child(aside.unwrap_or_else(|| {
                    label(
                        format!("{}", value.round() as i64),
                        TEXT_XS,
                        REGULAR,
                        rgb(MUTED),
                    )
                    .a11y_hidden()
                })),
        )
        .child(track)
}

/// `useToast`'s pill. Mounted, it fades and rises in from 6 pt below; removed,
/// it fades out 4 pt upward, each on `ease_out_soft`. Keep it in the view for
/// [`TOAST_VISIBLE`]. `generation` restarts it for a new message.
///
/// A commit no input caused mounts and unmounts at once in Rune, so the
/// handlers that show and clear a toast call `tx.animated()`.
pub(crate) fn toast(generation: usize, message: impl Into<String>) -> El {
    let message = message.into();
    let moved = |y: f32| Effect {
        opacity: 0.0,
        offset: Vec2::new(0.0, y),
        ..Effect::IDENTITY
    };
    let pill = with_shadows(
        row()
            .radius(RADIUS_FULL)
            .fill(alpha(INK, 0.9))
            .px(SPACE_4)
            .py(SPACE_2),
        [drop_shadow(4.0, 6.0, 0.1), drop_shadow(10.0, 15.0, 0.1)],
    )
    .child(label(message.clone(), TEXT_SM, MEDIUM, rgb(WHITE)).a11y_hidden());
    row()
        .key(format!("toast-{generation}"))
        .role("status")
        .label(message)
        .pin(Some(0.0), None, Some(0.0), Some(80.0))
        .justify_center()
        .animated_changes()
        .transition(Transition {
            insertion: moved(6.0),
            removal: moved(-4.0),
            pop_layout: true,
            springs: SpringPair::NONE,
        })
        .transition_motion(
            tween(TOAST_IN, ease_out_soft()),
            tween(TOAST_OUT, ease_out_soft()),
        )
        .child(pill)
}

/// Which side of a [`side_pane`] meets the canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PaneEdge {
    Left,
    Right,
}

/// A full-height panel beside the canvas (the editor's rail and its style
/// panel): a column `width` points wide, the hairline on `edge` included, as
/// GPUI's border took its point of the width.
pub(crate) fn side_pane(width: f32, edge: PaneEdge) -> El {
    let sides = match edge {
        PaneEdge::Left => [0.0, 0.0, 0.0, 1.0],
        PaneEdge::Right => [0.0, 1.0, 0.0, 0.0],
    };
    col()
        .w(width)
        .h_full()
        .border_sides(sides, line())
        .border_layout()
        .fill(rgb(PANEL))
}

/// The two greys a [`shimmer`] pulses between.
const SHIMMER_LOW: u32 = 0xece9e5;
const SHIMMER_HIGH: u32 = 0xf4f2ef;
/// One pulse of a [`shimmer`], there and back.
pub(crate) const SHIMMER: Duration = Duration::from_millis(1600);

/// A loading placeholder: a block of `radius` pulsing between two greys over
/// [`SHIMMER`], standing in for Electron's moving gradient. Size it where it
/// is used. Rune eases the pulse in and out; GPUI's was linear.
pub(crate) fn shimmer(radius: f32) -> El {
    el().radius(radius).fill(rgb(SHIMMER_LOW)).child(
        el().key("pulse")
            .w_full()
            .h_full()
            .radius(radius)
            .fill(rgb(SHIMMER_HIGH))
            .looping(rune::LoopSpec::opacity(
                SHIMMER.as_secs_f64(),
                0.0,
                0.0,
                1.0,
            )),
    )
}

/// A 12 pt disc of an sRGB colour in a faint ring: the edge colour beside
/// the editor's Inset.
pub(crate) fn color_dot([red, green, blue]: [u8; 3]) -> El {
    let hex = u32::from(red) << 16 | u32::from(green) << 8 | u32::from(blue);
    el().size(12.0, 12.0)
        .radius(RADIUS_FULL)
        .fill(rgb(hex))
        .border(1.0, black(0.2))
}

const SWATCH_HEIGHT: f32 = 44.0;

/// A background swatch: a square `image` on a 44 pt tile, inside the tile's
/// hairline, above `title`. Selected, the
/// tile gets the [`thumbnail_ring`] and the title turns ink. `mark` is the
/// colour of a "+" over the image (the Custom swatch). Swatches share their
/// row equally.
pub(crate) fn swatch<S: 'static>(
    key: impl Into<String>,
    title: &'static str,
    image: &rune::Pixels,
    selected: bool,
    mark: Option<Color>,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let tile = el()
        .key("tile")
        .w_full()
        .h(SWATCH_HEIGHT)
        .radius(RADIUS_SWATCH);
    let tile = if selected {
        with_shadows(tile, thumbnail_ring(true, PANEL))
    } else {
        tile
    }
    // As GPUI's `img` laid it out: as wide as the tile inside its hairline
    // and, keeping the image's aspect, as tall as that, so it runs under the
    // bottom hairline, which GPUI painted over it.
    .child(
        el().key("image")
            .pin(Some(1.0), Some(1.0), Some(1.0), None)
            .aspect_ratio(1.0)
            .radius(RADIUS_SWATCH)
            .pixels(image),
    )
    .child(
        el().key("hairline")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .radius(RADIUS_SWATCH)
            .border(1.0, black(0.08)),
    );
    let tile = match mark {
        Some(color) => tile.child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .center()
                .child(label("+", 15.0, REGULAR, color).a11y_hidden()),
        ),
        None => tile,
    };
    interactive(
        col()
            .key(key.into())
            .role("radio")
            .label(title)
            .checked(selected)
            .grow(1.0)
            .min_w(0.0)
            .items_center()
            .gap(6.0),
    )
    .focus_ring_radius(RADIUS_SWATCH)
    .on_press(on_press)
    .child(tile)
    .child(
        label(
            title,
            TEXT_2XS,
            MEDIUM,
            rgb(if selected { INK } else { MUTED }),
        )
        .a11y_hidden(),
    )
}

pub(crate) fn settings_window_size() -> (f32, f32) {
    (560.0, 760.0)
}

/// 600 tall so the shortcuts step fits six 36 px rows above the footer.
pub(crate) fn onboarding_window_size() -> (f32, f32) {
    (760.0, 600.0)
}

/// `markup` without its `**` marks, and the byte ranges that were between them.
fn parse_bold(markup: &str) -> (String, Vec<std::ops::Range<usize>>) {
    let mut plain = String::new();
    let mut bold = Vec::new();
    for (index, part) in markup.split("**").enumerate() {
        let start = plain.len();
        plain.push_str(part);
        if index % 2 == 1 {
            bold.push(start..plain.len());
        }
    }
    (plain, bold)
}

/// Wrapping copy in `style` and `color` where `**`-delimited spans are bold
/// ink, as in `<b className="…">`.
pub(crate) fn rich_text(markup: &str, style: TextStyle, color: Color) -> El {
    let (plain, bold) = parse_bold(markup);
    let spans: Vec<Span> = bold
        .into_iter()
        .map(|range| {
            Span::new(range.start, range.end)
                .weight(SEMIBOLD)
                .color(rgb(INK))
        })
        .collect();
    text(plain).font(style).color(color).spans(spans).wrap()
}

/// [`rich_text`] with its lines centred as GPUI centred them: a line that
/// wraps keeps the space it broke at, and so sits half a space to the left.
/// Each space is a no-break space with a place to break after it, which is
/// a space Rune measures at a line's end. Assistive technology reads the copy
/// as written.
pub(crate) fn centered_copy(markup: &str, style: TextStyle, color: Color) -> El {
    let (plain, _) = parse_bold(markup);
    rich_text(&markup.replace(' ', "\u{a0}\u{200b}"), style, color)
        .label(plain)
        .align(Align::Center)
}

/// The onboarding heading: a 22 pt title over centred supporting copy.
pub(crate) fn step_title(title: &'static str, body: &'static str) -> El {
    col()
        .mb(28.0)
        .items_center()
        .child(label(title, TEXT_TITLE, SEMIBOLD, rgb(INK)))
        .child(
            centered_copy(
                body,
                TextStyle::new(TEXT_BODY, REGULAR).lh(22.0),
                rgb(INK_SOFT),
            )
            .mt(6.0)
            .max_w(440.0),
        )
}

#[cfg(test)]
#[path = "desktop_ui/tests.rs"]
mod tests;

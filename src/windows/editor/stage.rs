//! The editor's stage: what a window shows ([`Content`], [`Subject`]), where
//! the composition sits ([`Placement`]) and its raster, composited off the UI
//! thread one render at a time ([`refresh`]).
//!
//! The view never waits for a render: it draws the last raster stretched into
//! the composition's current rect, and [`refresh`] renders again whenever
//! what the stage wants ([`RasterKey`]) is no longer what it asked for last.

use std::sync::Arc;

use image::RgbaImage;
use rune::{El, Pixels, Tx, el, row};

use super::{Editor, collage_mode, text};
use crate::app::Root;
use crate::compose::{self, Source};
use crate::desktop_ui::{INK_SOFT, REGULAR, TEXT_BASE, label, rgb, rise_in, shimmer};
use crate::settings::{BackgroundId, EditorStyle};

/// The room the stage keeps clear around the composition.
pub(super) const GUTTER: f32 = 56.0;
/// The stage's own key, and the composition's on it.
pub(super) const STAGE: &str = "stage";
pub(super) const COMPOSITION: &str = "composition";
/// The checkerboard behind a transparent background, in 8 pt squares.
const CHECKER_POINTS: f32 = 8.0;
const CHECKER: (u32, u32) = (0xe9e6e2, 0xf4f2ef);

/// The capture a window shows, as far as it has been read.
pub(super) enum Content {
    Loading,
    /// The file is gone or is not an image.
    Failed,
    Ready {
        source: Arc<Source>,
        /// The capture's edge colour, which Inset frames it in.
        inset: [u8; 3],
    },
}

/// A capture decoded off the UI thread. `None` is a failed load.
pub(super) type Loaded = Option<(Arc<Source>, [u8; 3])>;

/// Reads and decodes a capture. Blocking.
pub(super) fn load(path: &std::path::Path) -> Loaded {
    let source = std::fs::read(path)
        .map_err(color_eyre::Report::from)
        .and_then(|png| Source::from_png(&png))
        .inspect_err(
            |error| tracing::error!(%error, path = %path.display(), "could not open the capture"),
        )
        .ok()?;
    let inset = compose::detect_edge_color(&source);
    Some((Arc::new(source), inset))
}

impl From<Loaded> for Content {
    fn from(loaded: Loaded) -> Self {
        match loaded {
            Some((source, inset)) => Self::Ready { source, inset },
            None => Self::Failed,
        }
    }
}

/// What the stage composes: one capture, or a collage of several. Cheap to
/// clone, so a render or an export can take it off the UI thread.
#[derive(Clone)]
pub(super) enum Subject {
    Single { source: Arc<Source>, inset: [u8; 3] },
    Collage(collage_mode::Parts),
}

impl Subject {
    /// The composition's size in pixels under `style`.
    pub(super) fn size(&self, style: &EditorStyle) -> (i64, i64) {
        match self {
            Self::Single { source, .. } => {
                let layout = compose::compute_layout(style, source.width(), source.height());
                (layout.width, layout.height)
            }
            Self::Collage(parts) => parts.size(style),
        }
    }

    /// The header's title.
    pub(super) fn title(&self) -> String {
        match self {
            Self::Single { source, .. } => format!("{} × {}", source.width(), source.height()),
            Self::Collage(parts) => parts.title(),
        }
    }

    /// The on-screen raster at `scale`. Blocking.
    fn render(&self, style: &EditorStyle, scale: f64) -> Option<RgbaImage> {
        match self {
            Self::Single { source, inset } => {
                Some(compose::render_preview(source, style, *inset, scale))
            }
            Self::Collage(parts) => parts.render(style, scale),
        }
    }

    /// The full-size PNG that Copy and Save write. Blocking.
    pub(super) fn export_png(&self, style: &EditorStyle) -> color_eyre::Result<Vec<u8>> {
        match self {
            Self::Single { source, inset } => compose::export_png(source, style, *inset),
            Self::Collage(parts) => parts.export_png(style),
        }
    }
}

/// What a window's stage shows now.
pub(super) enum Showing {
    Loading,
    Failed,
    Subject(Subject),
}

impl Editor {
    pub(super) fn showing(&self) -> Showing {
        if self.picks.is_collage() {
            // Until every member has loaded a collage shows the shimmer.
            return match collage_mode::parts(self) {
                Some(parts) => Showing::Subject(Subject::Collage(parts)),
                None => Showing::Loading,
            };
        }
        match &self.content {
            Content::Loading => Showing::Loading,
            Content::Failed => Showing::Failed,
            Content::Ready { source, inset } => Showing::Subject(Subject::Single {
                source: source.clone(),
                inset: *inset,
            }),
        }
    }

    pub(super) fn subject(&self) -> Option<Subject> {
        match self.showing() {
            Showing::Subject(subject) => Some(subject),
            Showing::Loading | Showing::Failed => None,
        }
    }
}

/// `displayScale = max(0.01, min((sw − 112)/lw, (sh − 112)/lh, 1))` for a
/// composition `width` × `height` pixels on a `stage` of points.
pub(super) fn display_scale(stage: (f32, f32), width: i64, height: i64) -> f32 {
    let width = (stage.0 - GUTTER * 2.0) / width.max(1) as f32;
    let height = (stage.1 - GUTTER * 2.0) / height.max(1) as f32;
    width.min(height).clamp(0.01, 1.0)
}

/// Where a composition is drawn on the stage, in points: its picture's
/// rect, on whole device pixels ([`place`]). The rect is within a device
/// pixel of the composition's size times `scale`; what lies over it (the
/// text layer, a collage's drags) maps composition pixels with `scale`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Placement {
    /// Its top-left corner from the stage's.
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) width: f32,
    pub(super) height: f32,
    /// Points per composition pixel.
    pub(super) scale: f32,
    /// The composition's own corner from the stage's, before its picture was
    /// put on device pixels: where GPUI laid out and hit-tested what lies
    /// over it from.
    pub(super) origin: (f32, f32),
    /// Device pixels per point.
    pub(super) device: f32,
}

/// Raster pixels per composition pixel for a composition shown at
/// `display_scale` on a display of `scale_factor` pixels per point: one
/// texel per device pixel, and never more pixels than the composition has.
fn raster_scale(display_scale: f32, scale_factor: f32) -> f32 {
    (display_scale * scale_factor).min(1.0)
}

/// The raster's size for a `width` × `height` pixel composition, as
/// `compose::render` rounds it. A raster is rendered at its scale in
/// thousandths ([`RasterKey::scale`]), which can leave it a pixel short of
/// the composition on screen.
fn raster_size((width, height): (i64, i64), raster_scale: f32) -> (f64, f64) {
    let scale = f64::from((raster_scale * 1000.0).round()) / 1000.0;
    let side = |pixels: i64| (pixels as f64 * scale).round().max(1.0);
    (side(width), side(height))
}

/// Centres a `width` × `height` pixel composition on a `stage` of points and
/// puts its picture on whole device pixels, as GPUI drew it: the raster has
/// one texel per device pixel and would blur anywhere else. GPUI's rule,
/// measured on its renders: the composition's edges round to device pixels,
/// the raster is fitted inside that box keeping its own aspect (which
/// rounding makes differ a little from the composition's) and centred, and
/// its origin then rounds down and its size up.
pub(super) fn place(stage: (f32, f32), size: (i64, i64), scale_factor: f32) -> Placement {
    /// What float noise may put a whole pixel off by.
    const NOISE: f64 = 1e-3;
    let (width, height) = size;
    let scale = display_scale(stage, width, height);
    let (raster_width, raster_height) = raster_size(size, raster_scale(scale, scale_factor));
    let device = f64::from(scale_factor);
    let edges = |stage: f32, pixels: i64| {
        let length = pixels as f64 * f64::from(scale);
        let start = (f64::from(stage) - length) / 2.0;
        (
            (start * device).round(),
            ((start + length) * device).round(),
        )
    };
    let (left, right) = edges(stage.0, width);
    let (top, bottom) = edges(stage.1, height);
    let fit = ((right - left) / raster_width).min((bottom - top) / raster_height);
    let (fitted_width, fitted_height) = (raster_width * fit, raster_height * fit);
    let x = (left + (right - left - fitted_width) / 2.0 + NOISE).floor();
    let y = (top + (bottom - top - fitted_height) / 2.0 + NOISE).floor();
    Placement {
        x: (x / device) as f32,
        y: (y / device) as f32,
        width: ((fitted_width - NOISE).ceil() / device) as f32,
        height: ((fitted_height - NOISE).ceil() / device) as f32,
        scale,
        origin: (
            (stage.0 - width as f32 * scale) / 2.0,
            (stage.1 - height as f32 * scale) / 2.0,
        ),
        device: scale_factor,
    }
}

/// What a raster was rendered from. Two equal keys draw the same pixels.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct RasterKey {
    style: EditorStyle,
    /// Raster pixels per composition pixel, in thousandths.
    scale: u32,
    /// The checkerboard's square in raster pixels.
    checker: u32,
    /// A collage's captures in cell order and its arrangement.
    collage: Option<collage_mode::Arrangement>,
}

/// The stage's raster and the render in flight.
pub(super) struct Raster {
    /// What the view draws: empty until the first render lands.
    pub(super) pixels: Pixels,
    pub(super) drawn: bool,
    /// The key rendered last, or being rendered now.
    requested: Option<RasterKey>,
    rendering: bool,
    /// Which capture these renders are of: a render that lands after the
    /// window moved on to another one (or closed and reopened) is dropped.
    generation: u64,
    /// Renders started, for tests.
    #[cfg(test)]
    pub(super) renders: usize,
}

impl Raster {
    pub(super) fn new(generation: u64) -> Self {
        Self {
            pixels: Pixels::new(),
            drawn: false,
            requested: None,
            rendering: false,
            generation,
            #[cfg(test)]
            renders: 0,
        }
    }
}

/// The raster this window's stage wants now: `None` until there is something
/// to compose and the window has been laid out.
fn wanted(editor: &Editor, rail: bool) -> Option<(Subject, RasterKey)> {
    let subject = editor.subject()?;
    let stage = super::stage_size(editor.viewport?, rail);
    let (width, height) = subject.size(&editor.style);
    let display_scale = display_scale(stage, width, height);
    let raster_scale = raster_scale(display_scale, editor.scale_factor);
    let checker = (CHECKER_POINTS * raster_scale / display_scale)
        .round()
        .max(1.0) as u32;
    let key = RasterKey {
        style: editor.style.clone(),
        scale: (raster_scale * 1000.0).round() as u32,
        checker,
        collage: match &subject {
            Subject::Single { .. } => None,
            Subject::Collage(parts) => Some(parts.arrangement()),
        },
    };
    Some((subject, key))
}

fn render(subject: &Subject, key: &RasterKey) -> Option<RgbaImage> {
    let image = subject.render(&key.style, f64::from(key.scale) / 1000.0)?;
    Some(if key.style.background == BackgroundId::None {
        over_checkerboard(&image, key.checker, CHECKER)
    } else {
        image
    })
}

/// Renders the stage's raster if what it shows is out of date. One render
/// runs at a time: the last raster stays on screen meanwhile, and whatever
/// changed during a render (a slider's drag, a resize) is rendered next, so
/// a drag costs as many renders as fit in it, not one per move.
///
/// Call it after anything a raster depends on changed: the style, the
/// content, the window's size or scale, the rail.
pub(super) fn refresh(root: &mut Root, window: &str) {
    let rail = root.settings().editor_rail;
    let Some(editor) = root.windows.editor.editors.get_mut(window) else {
        return;
    };
    let Some((subject, key)) = wanted(editor, rail) else {
        return;
    };
    let raster = &mut editor.raster;
    if raster.rendering || raster.requested.as_ref() == Some(&key) {
        return;
    }
    raster.requested = Some(key.clone());
    raster.rendering = true;
    #[cfg(test)]
    {
        raster.renders += 1;
    }
    let generation = raster.generation;
    if editor.blocking {
        let image = render(&subject, &key);
        return landed(root, window, generation, image);
    }
    let window = window.to_owned();
    root.spawn(
        "editor-raster",
        move || render(&subject, &key),
        move |root, image, _| landed(root, &window, generation, image),
    );
}

fn landed(root: &mut Root, window: &str, generation: u64, image: Option<RgbaImage>) {
    let Some(editor) = root.windows.editor.editors.get_mut(window) else {
        // Closed meanwhile.
        return;
    };
    let raster = &mut editor.raster;
    if raster.generation != generation {
        return;
    }
    raster.rendering = false;
    if let Some(image) = image {
        let (width, height) = image.dimensions();
        raster.pixels.set(width, height, image.into_raw());
        raster.drawn = true;
    }
    // Whatever changed while this one rendered.
    refresh(root, window);
}

/// The stage of `editor`'s window around `subject`'s composition, which
/// sits at `placement`.
pub(super) fn view(editor: &Editor, subject: &Subject, placement: Placement) -> El {
    let composition = el()
        .key(COMPOSITION)
        .absolute(placement.x, placement.y)
        .size(placement.width, placement.height)
        // Presses on the image are not the backdrop's.
        .on_background_press(|_: &mut Root, _: &mut Tx| {});
    let composition = if editor.raster.drawn {
        composition.pixels(&editor.raster.pixels)
    } else {
        composition
    };
    // The text layer and the collage's drag layer lie over the raster.
    let composition = text::layer(editor, subject, placement)
        .into_iter()
        .chain(collage_mode::layer(editor, subject, placement))
        .fold(composition, El::child);
    el().key(STAGE)
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        // Double-clicking the backdrop (not the image) copies and closes.
        .on_double_press(super::export::copy_and_close)
        .on_background_press(text::backdrop_pressed)
        .child(rise_in(composition))
}

/// The stage while the capture loads: it has the body's whole height.
pub(super) fn loading() -> El {
    row()
        .key(STAGE)
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .padding(GUTTER)
        .child(shimmer(16.0).key("stage-loading").grow(1.0).h_full())
}

/// The stage of a capture that is gone.
pub(super) fn failed() -> El {
    row()
        .key(STAGE)
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .center()
        .child(
            label(
                "This capture is no longer available.",
                TEXT_BASE,
                REGULAR,
                rgb(INK_SOFT),
            )
            .key("stage-failed"),
        )
}

/// Composites `image` over a two-colour checkerboard of `square` pixels.
pub(super) fn over_checkerboard(
    image: &RgbaImage,
    square: u32,
    (light, dark): (u32, u32),
) -> RgbaImage {
    let channel = |hex: u32, shift: u32| ((hex >> shift) & 255) as f32;
    RgbaImage::from_fn(image.width(), image.height(), |x, y| {
        let tile = if ((x / square) + (y / square)).is_multiple_of(2) {
            light
        } else {
            dark
        };
        let [r, g, b, a] = image.get_pixel(x, y).0;
        let alpha = f32::from(a) / 255.0;
        let mix = |top: u8, shift: u32| {
            (f32::from(top) * alpha + channel(tile, shift) * (1.0 - alpha)).round() as u8
        };
        image::Rgba([mix(r, 16), mix(g, 8), mix(b, 0), 255])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_scale_fits_the_stage_with_a_gutter() {
        // 1000 × 500 on a 612 × 612 stage: (612 − 112) / 1000.
        assert_eq!(display_scale((612.0, 612.0), 1000, 500), 0.5);
        // Never above 1:1.
        assert_eq!(display_scale((2000.0, 2000.0), 100, 100), 1.0);
        // Never below 1%.
        assert_eq!(display_scale((100.0, 100.0), 100_000, 100), 0.01);
    }

    #[test]
    fn a_composition_is_centred_on_whole_device_pixels() {
        let placement = place((612.0, 712.0), (1000, 500), 2.0);
        assert_eq!(placement.scale, 0.5);
        assert_eq!((placement.width, placement.height), (500.0, 250.0));
        assert_eq!((placement.x, placement.y), (56.0, 231.0));

        // The welcome screenshot at 4:3 in a 1240 × 768 window, as GPUI drew
        // it: 1452 × 1088 px from (214, 112) on the stage.
        let placement = place((940.0, 656.0), (1347, 1010), 2.0);
        assert_eq!((placement.x, placement.y), (107.0, 56.0));
        assert_eq!((placement.width, placement.height), (726.0, 544.0));
        // And at 16:9: 1656 × 931 px, the raster's own height.
        let placement = place((940.0, 656.0), (1796, 1010), 2.0);
        assert_eq!((placement.x, placement.y), (56.0, 95.0));
        assert_eq!((placement.width, placement.height), (828.0, 465.5));
        // A tall window capture: its 839 × 1088 px raster fits an 838 px
        // wide box, so it is drawn 838 × 1087 px.
        let placement = place((940.0, 656.0), (1346, 1746), 2.0);
        assert_eq!((placement.x, placement.y), (260.5, 56.0));
        assert_eq!((placement.width, placement.height), (419.0, 543.5));
        // A three-capture collage beside the rail: rendered at 0.868 its
        // raster is 1463 × 823 px, fitted to the 1464 px the stage gives it.
        let placement = place((844.0, 656.0), (1686, 948), 2.0);
        assert_eq!((placement.x, placement.y), (56.0, 122.0));
        assert_eq!((placement.width, placement.height), (732.0, 412.0));
    }

    #[test]
    fn a_checkerboard_shows_through_transparency_only() {
        let mut image = RgbaImage::new(4, 2);
        image.put_pixel(0, 0, image::Rgba([10, 20, 30, 255]));
        let over = over_checkerboard(&image, 2, (0xffffff, 0x000000));
        assert_eq!(over.get_pixel(0, 0).0, [10, 20, 30, 255]);
        assert_eq!(over.get_pixel(1, 0).0, [255, 255, 255, 255]);
        assert_eq!(over.get_pixel(2, 0).0, [0, 0, 0, 255]);
    }
}

//! The editor's style panel: Spacing, Card, Background and Size, each a
//! change to the window's `EditorStyle` (`super::update_style`). Collage mode
//! adds its Layout section first and the text layer its Text section last.

use std::cell::RefCell;
use std::collections::HashMap;

use image::RgbaImage;
use rune::{El, Pixels, ScrollSpec, Tx, col, el, row};

use super::stage::{Subject, over_checkerboard};
use super::{Editor, collage_mode, text, update_style};
use crate::app::Root;
use crate::backgrounds::{self, BACKGROUNDS};
use crate::desktop_ui::{
    INK, MUTED, PaneEdge, REGULAR, SECTION_GAP, SPACE_4, TEXT_XS, TITLEBAR_HEIGHT, WHITE,
    color_dot, kbd, label, rgb, section, segmented, side_pane, slider, swatch,
};
use crate::settings::{AspectRatio, BackgroundId, EditorStyle};

pub(super) const WIDTH: f32 = 300.0;
/// The scrolling body.
pub(super) const BODY: &str = "panel-body";
/// Swatches are painted at 2× for Retina.
const SWATCH_PIXELS: u32 = 96;
/// The None swatch's checkerboard: 12 px squares.
const SWATCH_CHECKER: (u32, u32) = (0xe7e4e0, 0xfbfaf8);
/// `[` and `]` move the padding by this much.
const PADDING_STEP: f64 = 4.0;

pub(super) const RATIOS: [(AspectRatio, &str); 5] = [
    (AspectRatio::Auto, "Auto"),
    (AspectRatio::R16x9, "16:9"),
    (AspectRatio::R4x3, "4:3"),
    (AspectRatio::R3x2, "3:2"),
    (AspectRatio::R1x1, "1:1"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slider {
    Padding,
    Inset,
    Radius,
    Shadow,
}

impl Slider {
    fn key(self) -> &'static str {
        match self {
            Self::Padding => "padding",
            Self::Inset => "inset",
            Self::Radius => "radius",
            Self::Shadow => "shadow",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Padding => "Padding",
            Self::Inset => "Inset",
            Self::Radius => "Radius",
            Self::Shadow => "Shadow",
        }
    }

    fn value(self, style: &EditorStyle) -> f64 {
        match self {
            Self::Padding => style.padding,
            Self::Inset => style.inset,
            Self::Radius => style.radius,
            Self::Shadow => style.shadow,
        }
    }

    fn set(self, style: &mut EditorStyle, value: f64) {
        match self {
            Self::Padding => style.padding = value,
            Self::Inset => style.inset = value,
            Self::Radius => style.radius = value,
            Self::Shadow => style.shadow = value,
        }
    }
}

/// The panel while a capture loads: its place, empty.
pub(super) fn empty() -> El {
    side_pane(WIDTH, PaneEdge::Left).key("panel")
}

/// The panel for `subject`, the single capture or the collage `editor`
/// shows.
pub(super) fn view(editor: &Editor, subject: &Subject) -> El {
    let style = &editor.style;
    let collage = collage_mode::is_active(editor);
    let slider_row = |kind: Slider, aside: Option<El>| {
        slider(
            kind.key(),
            kind.title(),
            kind.value(style),
            aside,
            move |root: &mut Root, value: f64, tx: &mut Tx| {
                update_style(root, tx, |style| kind.set(style, value));
            },
        )
    };
    let edge_hint = row()
        .items_center()
        .gap(6.0)
        .child(label("edge color", TEXT_XS, REGULAR, rgb(MUTED)).a11y_hidden());
    // Each collage card has its own edge colour.
    let edge_hint = match subject {
        Subject::Single { inset, .. } => edge_hint.child(color_dot(*inset).key("edge-color")),
        Subject::Collage(_) => edge_hint,
    };
    let spacing = section("Spacing", None)
        .key("panel-spacing")
        .gap(14.0)
        .child(slider_row(Slider::Padding, None))
        .child(slider_row(Slider::Inset, Some(edge_hint)));
    let half = |kind: Slider| col().grow(1.0).min_w(0.0).child(slider_row(kind, None));
    let card = section("Card", None).key("panel-card").child(
        row()
            .gap(SPACE_4)
            .child(half(Slider::Radius))
            .child(half(Slider::Shadow)),
    );

    let custom = backgrounds::parse_color(&style.custom_color);
    // A "+" that shows on the colour behind it.
    let mark = if custom
        .iter()
        .map(|&channel| u32::from(channel))
        .sum::<u32>()
        > 382
    {
        rgb(INK)
    } else {
        rgb(WHITE)
    };
    let swatches = BACKGROUNDS.iter().enumerate().map(|(index, background)| {
        let id = background.id;
        swatch(
            format!("swatch-{index}"),
            background.label,
            &swatch_pixels(id, &style.custom_color),
            style.background == id,
            (id == BackgroundId::Custom).then_some(mark),
            move |root: &mut Root, tx: &mut Tx| pick_background(root, id, tx),
        )
    });
    let swatches: Vec<El> = swatches.collect();
    let mut rows = Vec::new();
    let mut swatches = swatches.into_iter().peekable();
    while swatches.peek().is_some() {
        rows.push(
            row()
                .key(format!("swatches-{}", rows.len()))
                .gap(8.0)
                .children(swatches.by_ref().take(5)),
        );
    }
    let background = section("Background", Some(kbd("1 – 0")))
        .key("panel-background")
        .child(col().gap(12.0).children(rows));

    // R cycles the collage's layouts instead.
    let size = section("Size", (!collage).then(|| kbd("R")))
        .key("panel-size")
        .child(segmented(
            "ratio",
            &RATIOS,
            style.ratio,
            |root: &mut Root, ratio, tx: &mut Tx| {
                update_style(root, tx, |style| style.ratio = ratio);
            },
        ));

    let sections = collage_mode::panel_sections(editor)
        .into_iter()
        .chain([spacing, card, background, size])
        // Only a single capture has text.
        .chain((!collage).then(|| text::panel_section(editor)).flatten());
    side_pane(WIDTH, PaneEdge::Left)
        .key("panel")
        .child(
            el().key("panel-header")
                .h(TITLEBAR_HEIGHT)
                .w_full()
                .window_drag(),
        )
        .child(
            col()
                .key(BODY)
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .px(20.0)
                .pb(24.0)
                .gap(SECTION_GAP)
                .children(sections),
        )
}

thread_local! {
    /// The swatch images, painted once each: the presets, and the custom
    /// colour shown last.
    static SWATCHES: RefCell<HashMap<BackgroundId, (String, Pixels)>> =
        RefCell::new(HashMap::new());
}

/// The 96 px image of a background, as its swatch shows it.
fn swatch_pixels(id: BackgroundId, custom_color: &str) -> Pixels {
    // Only the Custom swatch depends on the custom colour.
    let color = if id == BackgroundId::Custom {
        custom_color
    } else {
        ""
    };
    SWATCHES.with_borrow_mut(|swatches| {
        if let Some((painted, pixels)) = swatches.get(&id)
            && painted == color
        {
            return pixels.clone();
        }
        let image = paint_swatch(id, custom_color);
        let pixels = Pixels::from_rgba(SWATCH_PIXELS, SWATCH_PIXELS, image.into_raw());
        swatches.insert(id, (color.to_owned(), pixels.clone()));
        pixels
    })
}

fn paint_swatch(id: BackgroundId, custom_color: &str) -> RgbaImage {
    if id == BackgroundId::None {
        let clear = RgbaImage::new(SWATCH_PIXELS, SWATCH_PIXELS);
        return over_checkerboard(&clear, 12, SWATCH_CHECKER);
    }
    let mut pixmap = tiny_skia::Pixmap::new(SWATCH_PIXELS, SWATCH_PIXELS).expect("a 96 px pixmap");
    backgrounds::paint(&mut pixmap, backgrounds::by_id(id), custom_color);
    // Backgrounds are opaque, so premultiplied is straight.
    RgbaImage::from_raw(SWATCH_PIXELS, SWATCH_PIXELS, pixmap.take()).expect("a sized buffer")
}

/// A click on a swatch. Clicking Custom while it is chosen opens the colour
/// panel.
fn pick_background(root: &mut Root, id: BackgroundId, tx: &mut Tx) {
    let Some(window) = tx.window_key().map(str::to_owned) else {
        return;
    };
    let chosen = root
        .windows
        .editor
        .editors
        .get(&window)
        .map(|editor| (editor.style.background, editor.style.custom_color.clone()));
    if let Some((BackgroundId::Custom, custom_color)) = chosen
        && id == BackgroundId::Custom
    {
        open_color_panel(root, window, &custom_color);
    }
    update_style(root, tx, |style| style.background = id);
}

/// Shows the system colour panel; each colour it reports becomes the
/// window's custom background.
fn open_color_panel(root: &mut Root, window: String, custom_color: &str) {
    let app = root.app.clone();
    root.windows.editor.color_panel = Some(window.clone());
    let opened = crate::color_panel::open(backgrounds::parse_color(custom_color), move |hex| {
        let window = window.clone();
        app.update(move |root, _| color_picked(root, &window, hex));
    });
    if !opened {
        tracing::debug!("the colour panel needs the main thread");
    }
}

/// The colour panel opened for `window` reports a colour: it counts while
/// that window is the one the panel answers to.
pub(super) fn color_picked(root: &mut Root, window: &str, hex: String) {
    if root.windows.editor.color_panel.as_deref() == Some(window) {
        set_custom_color(root, window, hex);
    }
}

/// Makes `hex` the custom background of the editor in `window`, if it is
/// open.
fn set_custom_color(root: &mut Root, window: &str, hex: String) {
    super::update_style_of(root, window, |style| {
        style.background = BackgroundId::Custom;
        style.custom_color = hex;
    });
}

/// R: the next aspect ratio, wrapping around.
pub(super) fn next_ratio(ratio: AspectRatio) -> AspectRatio {
    let index = RATIOS
        .iter()
        .position(|(candidate, _)| *candidate == ratio)
        .unwrap_or(0);
    RATIOS[(index + 1) % RATIOS.len()].0
}

/// `[` and `]`: the padding a step down or up.
pub(super) fn stepped_padding(padding: f64, up: bool) -> f64 {
    let step = if up { PADDING_STEP } else { -PADDING_STEP };
    (padding + step).clamp(0.0, 100.0)
}

/// The digits 1–9 and 0 choose the backgrounds in order.
pub(super) fn background_for_digit(key: &str) -> Option<BackgroundId> {
    let index = "1234567890".find(key).filter(|_| key.len() == 1)?;
    BACKGROUNDS.get(index).map(|background| background.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_choose_the_backgrounds_in_order() {
        assert_eq!(background_for_digit("1"), Some(BackgroundId::Desktop));
        assert_eq!(background_for_digit("8"), Some(BackgroundId::Sky));
        assert_eq!(background_for_digit("9"), Some(BackgroundId::None));
        assert_eq!(background_for_digit("0"), Some(BackgroundId::Custom));
        assert_eq!(background_for_digit("12"), None);
        assert_eq!(background_for_digit("a"), None);
    }

    #[test]
    fn r_wraps_around_the_ratios() {
        assert_eq!(next_ratio(AspectRatio::Auto), AspectRatio::R16x9);
        assert_eq!(next_ratio(AspectRatio::R1x1), AspectRatio::Auto);
    }

    #[test]
    fn brackets_keep_the_padding_in_range() {
        assert_eq!(stepped_padding(36.0, true), 40.0);
        assert_eq!(stepped_padding(2.0, false), 0.0);
        assert_eq!(stepped_padding(98.0, true), 100.0);
    }

    #[test]
    fn the_none_swatch_is_a_checkerboard_and_the_custom_one_its_colour() {
        let none = paint_swatch(BackgroundId::None, "#000000");
        assert_eq!(none.get_pixel(0, 0).0, [0xe7, 0xe4, 0xe0, 255]);
        assert_eq!(none.get_pixel(12, 0).0, [0xfb, 0xfa, 0xf8, 255]);
        let custom = paint_swatch(BackgroundId::Custom, "#336699");
        assert_eq!(custom.get_pixel(48, 48).0, [0x33, 0x66, 0x99, 255]);
    }
}

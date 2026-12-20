//! SF Symbols as Rune elements. AppKit draws the symbol into a bitmap once
//! per (name, size, weight, rendering, colour), which Rune shows as an image.
//!
//! Sizes follow `gpui-symbols`, which the GPUI windows used: the symbol is
//! configured at `size` points and its image, which is rarely square, is
//! fitted so the longer side is `size`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ptr::NonNull;

use objc2::AnyThread;
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::{
    NSBitmapImageRep, NSColor, NSColorSpace, NSCompositingOperation, NSDeviceRGBColorSpace,
    NSGraphicsContext, NSImage, NSImageSymbolConfiguration, NSImageSymbolScale,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use rune::{Color, El, Pixels, el};

/// Pixels per point of the symbol's own size, as `gpui-symbols` drew it.
/// The bitmap is then scaled to the fitted size, not redrawn at it: AppKit
/// lays a symbol out again for the rectangle it is drawn into (its padding
/// does not scale with it), so drawing at the fitted size gives a smaller
/// glyph than the GPUI windows showed.
const BITMAP_SCALE: f64 = 2.0;

/// `NSFont.Weight`, as far as ss uses it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum SymbolWeight {
    #[default]
    Regular,
    Medium,
    Semibold,
    Bold,
}

impl SymbolWeight {
    fn ns_weight(self) -> f64 {
        match self {
            Self::Regular => 0.0,
            Self::Medium => 0.23,
            Self::Semibold => 0.3,
            Self::Bold => 0.4,
        }
    }
}

/// How a symbol with several layers is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum SymbolRendering {
    /// Secondary layers at reduced opacity (`gpui-symbols`' default).
    #[default]
    Hierarchical,
    /// Every layer at full opacity.
    Monochrome,
}

/// An SF Symbol: `Symbol::new("checkmark").size(11.0).color(c).el()`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Symbol {
    name: &'static str,
    size: f32,
    color: Color,
    weight: SymbolWeight,
    rendering: SymbolRendering,
}

impl Symbol {
    /// 16 pt, black, regular weight, hierarchical.
    pub(crate) fn new(name: &'static str) -> Self {
        Self {
            name,
            size: 16.0,
            color: Color::BLACK,
            weight: SymbolWeight::default(),
            rendering: SymbolRendering::default(),
        }
    }

    pub(crate) fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    pub(crate) fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    pub(crate) fn weight(mut self, weight: SymbolWeight) -> Self {
        self.weight = weight;
        self
    }

    pub(crate) fn rendering(mut self, rendering: SymbolRendering) -> Self {
        self.rendering = rendering;
        self
    }

    /// The element, sized like `gpui-symbols`' `Icon`. Decorative: it is left
    /// out of the accessibility tree, so the control around it carries the
    /// label. An unknown symbol name gives an empty `size` square.
    pub(crate) fn el(self) -> El {
        let ink = drawn_color(self.color);
        let key = (
            self.name,
            self.size.to_bits(),
            self.weight,
            self.rendering,
            ink,
        );
        let image = CACHE.with(|cache| {
            cache
                .borrow_mut()
                .entry(key)
                .or_insert_with(|| draw(self.name, self.size, self.weight, self.rendering, ink))
                .clone()
        });
        match image {
            Some(image) => el()
                .size(image.width, image.height)
                .pixels(&image.pixels)
                .a11y_hidden(),
            None => el().size(self.size, self.size).a11y_hidden(),
        }
    }
}

/// A drawn symbol and the points it is shown at.
#[derive(Clone)]
struct Image {
    pixels: Pixels,
    width: f32,
    height: f32,
}

/// Straight 8-bit sRGB and alpha.
type Ink = [u8; 4];
type CacheKey = (&'static str, u32, SymbolWeight, SymbolRendering, Ink);

thread_local! {
    static CACHE: RefCell<HashMap<CacheKey, Option<Image>>> = RefCell::new(HashMap::new());
}

/// The colour the GPUI windows showed for a symbol asked for in `color`.
/// `gpui-symbols` drew into a bitmap in the calibrated ("Generic RGB",
/// gamma 1.8) colour space and GPUI read the bytes as sRGB, so every symbol
/// came out darker than its colour: emerald-700 `#047857` as `#006545`.
/// Return `color`'s own bytes here to draw symbols in the colour asked for.
fn drawn_color(color: Color) -> Ink {
    let [red, green, blue] = super::encoded(color).map(f64::from);
    let byte = |channel: f64| (channel.clamp(0.0, 1.0) * 255.0).round() as u8;
    let alpha = byte(f64::from(color.a));
    let calibrated = NSColor::colorWithSRGBRed_green_blue_alpha(red, green, blue, 1.0)
        .colorUsingColorSpace(&NSColorSpace::genericRGBColorSpace());
    match calibrated {
        Some(calibrated) => [
            byte(calibrated.redComponent()),
            byte(calibrated.greenComponent()),
            byte(calibrated.blueComponent()),
            alpha,
        ],
        None => [byte(red), byte(green), byte(blue), alpha],
    }
}

/// The points `gpui-symbols` showed a `natural` symbol image at for `size`.
fn display_size(natural: (f64, f64), size: f32) -> (f32, f32) {
    let aspect = (natural.0 / natural.1) as f32;
    if aspect >= 1.0 {
        (size, size / aspect)
    } else {
        (size * aspect, size)
    }
}

fn draw(
    name: &str,
    size: f32,
    weight: SymbolWeight,
    rendering: SymbolRendering,
    ink: Ink,
) -> Option<Image> {
    autoreleasepool(|_| {
        let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(name),
            None,
        )?;
        let sized = NSImageSymbolConfiguration::configurationWithPointSize_weight_scale(
            f64::from(size),
            weight.ns_weight(),
            NSImageSymbolScale::Medium,
        );
        let black =
            NSImageSymbolConfiguration::configurationWithHierarchicalColor(&NSColor::blackColor());
        let colored = match rendering {
            SymbolRendering::Hierarchical => black,
            SymbolRendering::Monochrome => {
                NSImageSymbolConfiguration::configurationPreferringMonochrome()
                    .configurationByApplyingConfiguration(&black)
            }
        };
        let configuration = sized.configurationByApplyingConfiguration(&colored);
        let image = image
            .imageWithSymbolConfiguration(&configuration)
            .unwrap_or(image);

        let natural = image.size();
        let pixels_wide = (natural.width * BITMAP_SCALE).ceil();
        let pixels_high = (natural.height * BITMAP_SCALE).ceil();
        if pixels_wide < 1.0 || pixels_high < 1.0 {
            return None;
        }
        let (width, height) = display_size((pixels_wide, pixels_high), size);
        let rgba = rasterize(
            &image,
            natural,
            pixels_wide as isize,
            pixels_high as isize,
            ink,
        )?;
        Some(Image {
            pixels: Pixels::from_rgba(pixels_wide as u32, pixels_high as u32, rgba),
            width,
            height,
        })
    })
}

/// `image` drawn into `wide` x `high` pixels in `ink`, as straight-alpha RGBA
/// (which is what `Pixels` takes).
fn rasterize(
    image: &NSImage,
    natural: NSSize,
    wide: isize,
    high: isize,
    ink: Ink,
) -> Option<Vec<u8>> {
    // SAFETY: null planes make AppKit allocate and own the buffer; the
    // format (8-bit RGBA, meshed, premultiplied) matches the other arguments.
    let bitmap: Retained<NSBitmapImageRep> = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            wide,
            high,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            wide * 4,
            32,
        )
    }?;
    let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&bitmap)?;
    let previous = NSGraphicsContext::currentContext();
    NSGraphicsContext::setCurrentContext(Some(&context));
    image.drawInRect_fromRect_operation_fraction(
        NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(wide as f64, high as f64),
        ),
        NSRect::new(NSPoint::new(0.0, 0.0), natural),
        NSCompositingOperation::SourceOver,
        1.0,
    );
    context.flushGraphics();
    NSGraphicsContext::setCurrentContext(previous.as_deref());

    let data = NonNull::new(bitmap.bitmapData())?;
    let length = (wide * high * 4) as usize;
    // SAFETY: the rep owns `high` rows of `wide * 4` bytes, as created above,
    // and outlives this borrow.
    let drawn = unsafe { std::slice::from_raw_parts(data.as_ptr(), length) };
    // `gpui-symbols` handed GPUI the bitmap's premultiplied bytes and GPUI
    // blended them as straight alpha, so a pixel's colour is scaled by its
    // coverage twice. Edges and a hierarchical symbol's fainter layers were
    // darker for it, which is the weight the GPUI windows' symbols had.
    let scaled = |channel: u8, by: u8| (u16::from(channel) * u16::from(by) / 255) as u8;
    let mut rgba = vec![0_u8; length];
    let (pixels, sources) = (rgba.as_chunks_mut::<4>().0, drawn.as_chunks::<4>().0);
    for (pixel, source) in pixels.iter_mut().zip(sources) {
        let coverage = source[3];
        *pixel = [
            scaled(ink[0], coverage),
            scaled(ink[1], coverage),
            scaled(ink[2], coverage),
            scaled(coverage, ink[3]),
        ];
    }
    Some(rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_longer_side_takes_the_size() {
        assert_eq!(display_size((20.0, 10.0), 14.0), (14.0, 7.0));
        assert_eq!(display_size((10.0, 20.0), 14.0), (7.0, 14.0));
        assert_eq!(display_size((12.0, 12.0), 11.0), (11.0, 11.0));
    }

    #[test]
    fn a_known_symbol_draws_ink_and_an_unknown_one_draws_nothing() {
        let ink = [4, 120, 87, 255];
        let mask = draw(
            "checkmark",
            11.0,
            SymbolWeight::Semibold,
            SymbolRendering::Hierarchical,
            ink,
        )
        .expect("checkmark is a system symbol");
        assert!(mask.width <= 11.0 && mask.height <= 11.0);
        assert!(mask.width == 11.0 || mask.height == 11.0);
        let (wide, high, rgba) = mask.pixels.to_rgba().expect("the mask has pixels");
        assert_eq!(rgba.len(), (wide * high * 4) as usize);
        assert!(rgba.as_chunks::<4>().0.iter().any(|pixel| pixel[3] == 255));
        assert!(rgba.as_chunks::<4>().0.iter().any(|pixel| pixel[3] == 0));
        assert!(
            draw(
                "no.such.symbol",
                11.0,
                SymbolWeight::Regular,
                SymbolRendering::Monochrome,
                ink
            )
            .is_none()
        );
    }
}

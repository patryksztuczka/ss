//! Preview thumbnails. Blocking; run off the UI thread.

use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

use color_eyre::eyre::{Result, eyre};
use image::imageops::FilterType;
use image::{ImageFormat, RgbaImage};

/// The preview card is 248 pt wide; thumbnails are 2× for Retina.
pub const PREVIEW_THUMBNAIL_WIDTH: u32 = 496;
/// Electron's drag icon width.
pub const DRAG_ICON_WIDTH: u32 = 160;

/// Decoded pixels a window can draw without copying: straight-alpha sRGB
/// RGBA8, rows top first, as `rune::Pixels::from_shared` takes them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Arc<[u8]>,
}

impl From<RgbaImage> for Rgba {
    fn from(image: RgbaImage) -> Self {
        Self {
            width: image.width(),
            height: image.height(),
            pixels: image.into_raw().into(),
        }
    }
}

/// A decoded thumbnail, plus a small PNG for the drag image.
#[derive(Clone)]
pub struct Thumbnail {
    pub image: Rgba,
    pub drag_png: Arc<Vec<u8>>,
}

/// Aspect-correct resize of a PNG, `width` px wide (Electron's `thumbnail`).
pub fn from_png(png: &[u8], width: u32) -> Result<RgbaImage> {
    let image = image::load_from_memory_with_format(png, ImageFormat::Png)?.into_rgba8();
    Ok(resize(&image, width))
}

fn resize(image: &RgbaImage, width: u32) -> RgbaImage {
    let height = scaled_height(image.width(), image.height(), width);
    image::imageops::resize(image, width, height, FilterType::CatmullRom)
}

/// `max(1, round(width · h / w))`.
pub fn scaled_height(source_width: u32, source_height: u32, width: u32) -> u32 {
    let height = (f64::from(width) * f64::from(source_height) / f64::from(source_width.max(1))
        + 0.5)
        .floor();
    (height as u32).max(1)
}

/// A poster frame for a recording via QuickLook (`QLThumbnailGenerator`),
/// `width` px wide. Blocking; run off the UI thread.
pub fn video_poster(path: &Path, width: u32) -> Result<RgbaImage> {
    use std::sync::mpsc;
    use std::time::Duration;

    use block2::RcBlock;
    use objc2::AllocAnyThread;
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
    use objc2_core_foundation::CGSize;
    use objc2_foundation::{NSDictionary, NSError, NSString, NSURL};
    use objc2_quick_look_thumbnailing::{
        QLThumbnailGenerationRequest, QLThumbnailGenerationRequestRepresentationTypes,
        QLThumbnailGenerator, QLThumbnailRepresentation,
    };

    let png = objc2::rc::autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        // The longest side fits the box, so leave room for portrait movies.
        let size = CGSize::new(f64::from(width), f64::from(width) * 2.0);
        // SAFETY: a file URL, a positive size and a valid type mask.
        let request = unsafe {
            QLThumbnailGenerationRequest::initWithFileAtURL_size_scale_representationTypes(
                QLThumbnailGenerationRequest::alloc(),
                &url,
                size,
                1.0,
                QLThumbnailGenerationRequestRepresentationTypes::Thumbnail,
            )
        };
        let (sender, receiver) = mpsc::channel::<std::result::Result<Vec<u8>, String>>();
        let done = RcBlock::new(
            move |representation: *mut QLThumbnailRepresentation, error: *mut NSError| {
                // SAFETY: QuickLook passes valid (possibly null) objects.
                let result = match unsafe { representation.as_ref() } {
                    Some(representation) => {
                        let image = unsafe { representation.CGImage() };
                        let bitmap =
                            NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &image);
                        // SAFETY: an empty property dictionary is valid.
                        unsafe {
                            bitmap.representationUsingType_properties(
                                NSBitmapImageFileType::PNG,
                                &NSDictionary::new(),
                            )
                        }
                        .map(|data| data.to_vec())
                        .ok_or_else(|| "cannot encode the poster".to_string())
                    }
                    None => Err(unsafe { error.as_ref() }.map_or_else(
                        || "no thumbnail".into(),
                        |error| error.localizedDescription().to_string(),
                    )),
                };
                let _ = sender.send(result);
            },
        );
        // SAFETY: the request and handler outlive the call; the handler may run on any queue.
        unsafe {
            QLThumbnailGenerator::sharedGenerator()
                .generateBestRepresentationForRequest_completionHandler(&request, &done);
        }
        receiver
            .recv_timeout(Duration::from_secs(10))
            .map_err(|_| eyre!("QuickLook did not answer"))?
            .map_err(|error| eyre!("QuickLook: {error}"))
    })?;
    from_png(&png, width)
}

/// A movie's length from its `moov/mvhd` header, without decoding it.
/// Blocking; run off the UI thread.
pub fn movie_duration(path: &Path) -> Result<std::time::Duration> {
    use std::io::{Read, Seek, SeekFrom};

    let mut file = std::fs::File::open(path)?;
    let length = file.metadata()?.len();
    let mut offset = 0;
    while offset + 8 <= length {
        file.seek(SeekFrom::Start(offset))?;
        let mut header = [0u8; 16];
        file.read_exact(&mut header[..8])?;
        let (size, header_length) = match u32::from_be_bytes(header[..4].try_into()?) {
            0 => (length - offset, 8),
            1 => {
                file.read_exact(&mut header[8..])?;
                (u64::from_be_bytes(header[8..].try_into()?), 16)
            }
            size => (u64::from(size), 8),
        };
        if size < header_length {
            break;
        }
        if &header[4..8] == b"moov" {
            // Screen recordings keep moov small; refuse anything absurd.
            let body = size - header_length;
            if body > 64 << 20 {
                return Err(eyre!("moov atom is {body} bytes"));
            }
            let mut moov = vec![0; body as usize];
            file.read_exact(&mut moov)?;
            return mvhd_duration(&moov).ok_or_else(|| eyre!("no usable mvhd atom"));
        }
        offset += size;
    }
    Err(eyre!("no moov atom"))
}

/// The duration in a `moov` body's `mvhd` child (version 0 or 1).
fn mvhd_duration(moov: &[u8]) -> Option<std::time::Duration> {
    let mut rest = moov;
    while rest.len() >= 8 {
        let size = u32::from_be_bytes(rest[..4].try_into().ok()?) as usize;
        if size < 8 || size > rest.len() {
            return None;
        }
        if &rest[4..8] == b"mvhd" {
            let body = &rest[8..size];
            let read = |at: usize, width: usize| -> Option<u64> {
                let bytes = body.get(at..at + width)?;
                Some(
                    bytes
                        .iter()
                        .fold(0, |value, byte| value << 8 | u64::from(*byte)),
                )
            };
            let (timescale, duration) = match body.first()? {
                0 => (read(12, 4)?, read(16, 4)?),
                1 => (read(20, 4)?, read(24, 8)?),
                _ => return None,
            };
            if timescale == 0 {
                return None;
            }
            return Some(std::time::Duration::from_secs_f64(
                duration as f64 / timescale as f64,
            ));
        }
        rest = &rest[size..];
    }
    None
}

/// Centre-crops `image` to `width : height`, for a thumbnail drawn in a box
/// of that aspect.
pub fn crop_to_aspect(image: &RgbaImage, width: f32, height: f32) -> RgbaImage {
    let (source_width, source_height) = (image.width(), image.height());
    let aspect = f64::from(width) / f64::from(height);
    let (crop_width, crop_height) =
        if f64::from(source_width) / f64::from(source_height.max(1)) > aspect {
            let crop = (f64::from(source_height) * aspect).round() as u32;
            (crop.clamp(1, source_width), source_height)
        } else {
            let crop = (f64::from(source_width) / aspect).round() as u32;
            (source_width, crop.clamp(1, source_height))
        };
    image::imageops::crop_imm(
        image,
        (source_width - crop_width) / 2,
        (source_height - crop_height) / 2,
        crop_width,
        crop_height,
    )
    .to_image()
}

/// The preview thumbnail when there is no poster: a neutral card.
pub fn empty() -> RgbaImage {
    RgbaImage::from_pixel(2, 2, image::Rgba([0xef, 0xec, 0xe8, 255]))
}

/// The preview thumbnail and the 160 px drag image for a capture.
pub fn for_preview(source: &RgbaImage) -> Result<Thumbnail> {
    let drag = resize(source, DRAG_ICON_WIDTH);
    let mut drag_png = Vec::new();
    drag.write_to(&mut Cursor::new(&mut drag_png), ImageFormat::Png)?;
    Ok(Thumbnail {
        image: source.clone().into(),
        drag_png: Arc::new(drag_png),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_aspect_ratio() {
        assert_eq!(scaled_height(1601, 948, 496), 294);
        assert_eq!(scaled_height(823, 621, 496), 374);
        assert_eq!(scaled_height(4000, 10, 160), 1);
        assert_eq!(scaled_height(0, 100, 160), 16000);
    }

    #[test]
    fn crops_the_centre_to_the_aspect() {
        let mut image = RgbaImage::new(144, 10);
        image.put_pixel(72, 5, image::Rgba([255, 0, 0, 255]));
        let wide = crop_to_aspect(&image, 72.0, 24.0);
        assert_eq!(wide.dimensions(), (30, 10));
        assert_eq!(wide.get_pixel(15, 5).0, [255, 0, 0, 255]);

        let tall = crop_to_aspect(&RgbaImage::new(144, 600), 72.0, 128.0);
        assert_eq!(tall.dimensions(), (144, 256));

        let fits = crop_to_aspect(&RgbaImage::new(144, 90), 72.0, 45.0);
        assert_eq!(fits.dimensions(), (144, 90));
    }

    fn atom(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut atom = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        atom.extend_from_slice(kind);
        atom.extend_from_slice(body);
        atom
    }

    #[test]
    fn reads_the_movie_duration_from_mvhd() {
        // Version 0: flags, creation, modification, timescale 600, duration 25 200.
        let mut mvhd = vec![0u8; 12];
        mvhd.extend_from_slice(&600u32.to_be_bytes());
        mvhd.extend_from_slice(&25_200u32.to_be_bytes());
        mvhd.extend_from_slice(&[0; 80]);
        let moov = [atom(b"udta", &[1, 2, 3]), atom(b"mvhd", &mvhd)].concat();
        let file = [
            atom(b"ftyp", b"qt  "),
            atom(b"mdat", &[0; 300]),
            atom(b"moov", &moov),
        ]
        .concat();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("clip.mov");
        std::fs::write(&path, file).unwrap();
        assert_eq!(movie_duration(&path).unwrap().as_secs(), 42);

        // Version 1 has 64-bit times.
        let mut mvhd = vec![1u8, 0, 0, 0];
        mvhd.extend_from_slice(&[0; 16]);
        mvhd.extend_from_slice(&1000u32.to_be_bytes());
        mvhd.extend_from_slice(&90_500u64.to_be_bytes());
        assert_eq!(
            mvhd_duration(&atom(b"mvhd", &mvhd)),
            Some(std::time::Duration::from_millis(90_500))
        );

        std::fs::write(&path, atom(b"mdat", &[0; 10])).unwrap();
        assert!(movie_duration(&path).is_err());
    }

    #[test]
    fn reads_the_fixture_recording() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/recording.mov");
        assert_eq!(movie_duration(&path).unwrap().as_secs(), 42);
    }

    #[test]
    fn resizes_png_bytes() {
        let source = RgbaImage::from_pixel(1000, 500, image::Rgba([255, 0, 0, 255]));
        let mut png = Vec::new();
        source
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        let thumbnail = from_png(&png, PREVIEW_THUMBNAIL_WIDTH).unwrap();
        assert_eq!(thumbnail.dimensions(), (496, 248));
        let preview = for_preview(&thumbnail).unwrap();
        assert_eq!((preview.image.width, preview.image.height), (496, 248));
        assert_eq!(preview.image.pixels.len(), 496 * 248 * 4);
        assert_eq!(preview.image.pixels[..4], [255, 0, 0, 255]);
        assert_eq!(
            crate::capture_store::png_size(&preview.drag_png),
            Some((160, 80))
        );
    }
}

//! App icons as PNG bytes: a running app's (`NSRunningApplication.icon`) for
//! Pick window's label, or an app bundle's for fixtures. Blocking; run on
//! the background executor.

use std::path::Path;

use objc2::AllocAnyThread;
use objc2::rc::Retained;
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};

/// The icon of the running app with this pid, about `pixels` square.
/// `None` if no such app is running or it has no icon.
pub fn for_pid(pid: i32, pixels: u32) -> Option<Vec<u8>> {
    use objc2_app_kit::NSRunningApplication;
    objc2::rc::autoreleasepool(|_| {
        let app = NSRunningApplication::runningApplicationWithProcessIdentifier(pid)?;
        let icon = app.icon()?;
        png(&icon, pixels)
    })
}

/// The Finder icon of a file or app bundle, about `pixels` square.
pub fn for_path(path: &Path, pixels: u32) -> Option<Vec<u8>> {
    use objc2_app_kit::NSWorkspace;
    objc2::rc::autoreleasepool(|_| {
        let path = NSString::from_str(&path.to_string_lossy());
        png(&NSWorkspace::sharedWorkspace().iconForFile(&path), pixels)
    })
}

fn png(image: &NSImage, pixels: u32) -> Option<Vec<u8>> {
    let side = f64::from(pixels);
    let mut rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(side, side));
    // SAFETY: a valid rect pointer; no context or hints.
    let cg_image = unsafe { image.CGImageForProposedRect_context_hints(&mut rect, None, None) }?;
    let bitmap: Retained<NSBitmapImageRep> =
        NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &cg_image);
    // SAFETY: an empty property dictionary is valid.
    unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }
    .map(|data| data.to_vec())
}

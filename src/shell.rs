//! What ss does outside itself: the clipboard, Finder, links and
//! notifications. `Root` holds one [`Shell`]; tests and `ss preview` use
//! [`FakeShell`], which only records, so they never touch the user's
//! clipboard or open anything. Call it on the UI thread.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSArray, NSString, NSURL};

pub trait Shell {
    /// Exact PNG bytes, as `public.png`.
    fn copy_png(&self, png: &[u8]) -> Result<(), String>;
    fn copy_text(&self, text: &str) -> Result<(), String>;
    /// A file reference, as recordings are copied.
    fn copy_file(&self, path: &Path) -> Result<(), String>;
    /// Selects the file in Finder.
    fn reveal(&self, path: &Path);
    /// Opens a folder in Finder; `false` when macOS refuses.
    fn open_folder(&self, path: &Path) -> bool;
    fn open_url(&self, url: &str);
    fn notify(&self, title: &str, body: &str);
}

/// The real one.
pub struct SystemShell;

impl Shell for SystemShell {
    fn copy_png(&self, png: &[u8]) -> Result<(), String> {
        crate::clipboard::write_png(png).map_err(|error| error.to_string())
    }

    fn copy_text(&self, text: &str) -> Result<(), String> {
        crate::clipboard::write_text(text).map_err(|error| error.to_string())
    }

    fn copy_file(&self, path: &Path) -> Result<(), String> {
        crate::clipboard::write_file_url(path).map_err(|error| error.to_string())
    }

    fn reveal(&self, path: &Path) {
        let urls = NSArray::from_retained_slice(&[file_url(path)]);
        NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&urls);
    }

    fn open_folder(&self, path: &Path) -> bool {
        NSWorkspace::sharedWorkspace().openURL(&file_url(path))
    }

    fn open_url(&self, url: &str) {
        match NSURL::URLWithString(&NSString::from_str(url)) {
            Some(url) if NSWorkspace::sharedWorkspace().openURL(&url) => {}
            _ => tracing::error!(%url, "could not open the link"),
        }
    }

    fn notify(&self, title: &str, body: &str) {
        crate::notify::notify(title, body);
    }
}

fn file_url(path: &Path) -> objc2::rc::Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

/// One thing a [`FakeShell`] was asked to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellCall {
    /// The PNG's length in bytes.
    CopyPng(usize),
    CopyText(String),
    CopyFile(PathBuf),
    Reveal(PathBuf),
    OpenFolder(PathBuf),
    OpenUrl(String),
    Notify(String, String),
}

/// Logs and records instead of acting.
#[derive(Default)]
pub struct FakeShell {
    calls: RefCell<Vec<ShellCall>>,
}

impl FakeShell {
    /// Everything asked so far, oldest first.
    #[cfg(test)]
    pub fn calls(&self) -> Vec<ShellCall> {
        self.calls.borrow().clone()
    }

    fn record(&self, call: ShellCall) {
        tracing::info!(?call, "fake shell");
        self.calls.borrow_mut().push(call);
    }
}

impl Shell for FakeShell {
    fn copy_png(&self, png: &[u8]) -> Result<(), String> {
        self.record(ShellCall::CopyPng(png.len()));
        Ok(())
    }

    fn copy_text(&self, text: &str) -> Result<(), String> {
        self.record(ShellCall::CopyText(text.to_owned()));
        Ok(())
    }

    fn copy_file(&self, path: &Path) -> Result<(), String> {
        self.record(ShellCall::CopyFile(path.to_owned()));
        Ok(())
    }

    fn reveal(&self, path: &Path) {
        self.record(ShellCall::Reveal(path.to_owned()));
    }

    fn open_folder(&self, path: &Path) -> bool {
        self.record(ShellCall::OpenFolder(path.to_owned()));
        true
    }

    fn open_url(&self, url: &str) {
        self.record(ShellCall::OpenUrl(url.to_owned()));
    }

    fn notify(&self, title: &str, body: &str) {
        self.record(ShellCall::Notify(title.to_owned(), body.to_owned()));
    }
}

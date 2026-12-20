//! Everything a shortcut, the tray menu or a window can trigger (port of
//! `Actions.ts`). Native callbacks only send an [`Action`]; [`perform`] runs
//! it on the UI thread. Captures run off it, one at a time.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use rune::{AppHandle, Tx};

use crate::app::Root;
use crate::capture_store::{Capture, CaptureKind, CaptureStore};
use crate::displays::{self, Rect};
use crate::ocr::TextLayout;
use crate::recorder::{Finished, Recorder, RecorderState};
use crate::screencapture::{self, CaptureError};
use crate::settings::{AfterCapture, ShortcutAction};
use crate::system::{self, ScreenAccess};
use crate::window_list::WindowInfo;
use crate::windows::preview::PreviewPayload;
use crate::windows::{editor, hud, onboarding, preview, region, settings};

/// A capture's recognised text, or why there is none.
pub type OcrResult = Result<Arc<TextLayout>, String>;
type OcrCallback = Box<dyn FnOnce(&mut Root, OcrResult, &mut Tx)>;
/// Successful recognitions kept in memory (Electron's cache capacity).
const OCR_CAPACITY: usize = 32;
const UNAVAILABLE: &str = "This capture is no longer available.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    CaptureArea,
    CaptureScreen,
    RecordArea,
    RecordScreen,
    StopRecording,
    OpenLast,
    /// The capture HUD (#10): opens it, or closes it when the shortcut is
    /// pressed again.
    OpenHud,
    /// The HUD shortcut was let go: hold, aim and release chooses.
    HudShortcutReleased,
    /// Captures the focused window (#9).
    CaptureWindow,
    OpenFolder(Folder),
    OpenOnboarding,
    OpenSettings,
    /// Opens Settings, where the result shows, and checks now.
    CheckForUpdates,
    /// Swaps in the waiting update and relaunches.
    RestartToUpdate,
    /// Opens the DMG of an update this install cannot apply itself.
    DownloadUpdate,
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Folder {
    Images,
    Recordings,
}

impl From<ShortcutAction> for Action {
    fn from(action: ShortcutAction) -> Self {
        match action {
            ShortcutAction::CaptureArea => Self::CaptureArea,
            ShortcutAction::CaptureScreen => Self::CaptureScreen,
            ShortcutAction::RecordArea => Self::RecordArea,
            ShortcutAction::RecordScreen => Self::RecordScreen,
            ShortcutAction::OpenLast => Self::OpenLast,
            ShortcutAction::CaptureHud => Self::OpenHud,
            ShortcutAction::CaptureWindow => Self::CaptureWindow,
        }
    }
}

impl Action {
    /// What a global shortcut does when it goes down or up. Only the HUD
    /// shortcut has a release.
    pub fn for_shortcut(action: ShortcutAction, edge: crate::hotkeys::Edge) -> Option<Self> {
        use crate::hotkeys::Edge;
        match (action, edge) {
            (_, Edge::Pressed) => Some(Self::from(action)),
            (ShortcutAction::CaptureHud, Edge::Released) => Some(Self::HudShortcutReleased),
            (_, Edge::Released) => None,
        }
    }
}

/// Hands actions to the UI thread from anywhere: the tray's menu target and
/// the Carbon hotkey handler hold one.
#[derive(Clone)]
pub struct ActionSender(Arc<dyn Fn(Action) + Send + Sync>);

impl ActionSender {
    /// Sends into `app`: each action is performed in an `AppHandle::update`.
    pub fn new(app: AppHandle<Root>) -> Self {
        Self(Arc::new(move |action| {
            app.update(move |root, tx| perform(action, root, tx));
        }))
    }

    /// Drops every action (the tray preview).
    pub fn ignoring() -> Self {
        Self(Arc::new(|action| tracing::info!(?action, "ignored")))
    }

    pub fn send(&self, action: Action) {
        (self.0)(action);
    }
}

impl fmt::Debug for ActionSender {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ActionSender")
    }
}

/// The capture history, the one-at-a-time guard, recognised text and the
/// recorder: what the actions work on, in `Root`.
pub struct Captures {
    store: Arc<CaptureStore>,
    busy: Arc<AtomicBool>,
    ocr: HashMap<String, Arc<TextLayout>>,
    ocr_order: VecDeque<String>,
    /// Who waits for a recognition in flight, by capture id.
    ocr_waiting: HashMap<String, Vec<OcrCallback>>,
    recorder: Arc<Recorder>,
    recording: Option<Recording>,
    recordings: u64,
}

#[derive(Clone, Copy)]
struct Recording {
    started_at: SystemTime,
    /// Tells this recording's menu bar timer from an earlier one's.
    number: u64,
}

impl Captures {
    pub fn new(store: CaptureStore) -> Self {
        Self {
            store: Arc::new(store),
            busy: Arc::new(AtomicBool::new(false)),
            ocr: HashMap::new(),
            ocr_order: VecDeque::new(),
            ocr_waiting: HashMap::new(),
            recorder: Arc::new(Recorder::new(Default::default())),
            recording: None,
            recordings: 0,
        }
    }

    /// Stops a recording synchronously (≤ 5 s + 2 s), for the quit path.
    pub fn stop_recording_blocking(&self) {
        self.recorder.stop();
    }
}

pub fn perform(action: Action, root: &mut Root, tx: &mut Tx) {
    if action == Action::HudShortcutReleased {
        tracing::debug!(?action, "action");
    } else {
        tracing::info!(?action, "action");
    }
    match action {
        Action::CaptureArea => capture(root, None, tx),
        Action::CaptureScreen => match displays::under_cursor() {
            Ok(display) => capture(root, Some(display.bounds), tx),
            Err(error) => report_failure(root, &error.to_string()),
        },
        Action::RecordArea => toggle_recording(root, true, tx),
        Action::RecordScreen => toggle_recording(root, false, tx),
        Action::StopRecording => stop_recording(root),
        Action::OpenLast => open_last(root, tx),
        Action::OpenHud => hud::toggle(root, tx),
        Action::HudShortcutReleased => hud::shortcut_released(root, tx),
        Action::CaptureWindow => capture_window(root, WindowTarget::Focused, tx),
        Action::OpenFolder(folder) => open_folder(root, folder),
        Action::OpenOnboarding => onboarding::open_or_focus(root, tx),
        Action::OpenSettings => settings::open_or_focus(root, tx),
        Action::CheckForUpdates => {
            settings::open_or_focus(root, tx);
            crate::updater::model::check_now(root);
        }
        Action::RestartToUpdate => crate::updater::model::restart_to_update(root, tx),
        Action::DownloadUpdate => {
            if let Some(url) = root.updater.download_url() {
                root.shell.open_url(&url);
            }
        }
        Action::Quit => crate::app::quit(root, tx),
    }
}

/// Released when the capture pipeline finishes, however it ends.
struct BusyGuard(Arc<AtomicBool>);

impl BusyGuard {
    fn acquire(busy: &Arc<AtomicBool>) -> Option<Self> {
        busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self(busy.clone()))
    }
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Captures `area`, or lets the user pick one when `None`.
fn capture(root: &mut Root, area: Option<Rect>, tx: &mut Tx) {
    // Repeated presses while the crosshair is up are ignored.
    let Some(busy) = BusyGuard::acquire(&root.captures.busy) else {
        tracing::debug!("a capture is already running");
        return;
    };
    let capture = root.captures.store.new_image();
    preview::hide(root, tx);
    let path = capture.path.clone();
    root.spawn(
        "capture",
        move || confirm_permission(take_screenshot(&path, area), system::screen_access),
        move |root, result, tx| {
            match result {
                Ok(Some(png)) => after_image(root, capture, &png, tx),
                Ok(None) => tracing::debug!("capture cancelled"),
                Err(error) => capture_failed(root, error, tx),
            }
            drop(busy);
        },
    );
}

fn capture_failed(root: &mut Root, error: CaptureError, tx: &mut Tx) {
    match error {
        CaptureError::Permission(detail) => {
            tracing::warn!(%detail, "Screen Recording permission is missing");
            onboarding::open_or_focus(root, tx);
        }
        error => report_failure(root, &error.to_string()),
    }
}

/// Runs screencapture and reads the PNG back. Blocking.
fn take_screenshot(path: &Path, area: Option<Rect>) -> Result<Option<Vec<u8>>, CaptureError> {
    let saved = match area {
        Some(area) => Some(screencapture::rect(path, area)?),
        None => screencapture::interactive(path)?,
    };
    saved
        .map(|path| {
            fs::read(&path)
                .map_err(|error| CaptureError::Failed(format!("Cannot read capture: {error}")))
        })
        .transpose()
}

/// A permission-looking failure counts only when a fresh probe agrees.
/// Interactive screencapture also prints "could not create image from rect"
/// when a selection yields no image; with access granted that is a cancel.
/// `screen_access` blocks (it spawns a child), so this runs in the background.
fn confirm_permission<T>(
    result: Result<Option<T>, CaptureError>,
    screen_access: impl FnOnce() -> ScreenAccess,
) -> Result<Option<T>, CaptureError> {
    match result {
        Err(CaptureError::Permission(detail)) if screen_access() == ScreenAccess::Granted => {
            tracing::debug!(%detail, "no image although Screen Recording is granted");
            Ok(None)
        }
        other => other,
    }
}

/// Which window [`capture_window`] captures.
#[derive(Clone, Debug, PartialEq)]
pub enum WindowTarget {
    /// The focused window when the capture starts (the shortcut and the tray).
    Focused,
    /// A window someone already pointed at: the HUD's outlined window, or
    /// the one Pick window (#11) chooses.
    Chosen(WindowInfo),
}

/// Captures a window, unframed, into the history, and puts it on the
/// clipboard framed with the editor style. No focused window: logged.
pub fn capture_window(root: &mut Root, target: WindowTarget, tx: &mut Tx) {
    let Some(busy) = BusyGuard::acquire(&root.captures.busy) else {
        tracing::debug!("a capture is already running");
        return;
    };
    let capture = root.captures.store.new_image();
    let style = root.settings().editor.clone();
    preview::hide(root, tx);
    let path = capture.path.clone();
    root.spawn(
        "capture-window",
        move || {
            let window = match target {
                WindowTarget::Focused => crate::window_list::focused_window(),
                WindowTarget::Chosen(window) => Some(window),
            };
            let Some(window) = window else {
                tracing::info!("no focused window to capture");
                return Ok(None);
            };
            tracing::info!(id = window.id, app = %window.app_name, "capturing window");
            let shot = take_window_screenshot(&path, window.id);
            let Some(png) = confirm_permission(shot, system::screen_access)? else {
                return Ok(None);
            };
            crate::compose::frame_png(&png, &style)
                .map(Some)
                .map_err(|error| CaptureError::Failed(format!("Cannot frame the window: {error}")))
        },
        move |root, result, tx| {
            match result {
                Ok(Some(framed)) => after_image(root, capture, &framed, tx),
                Ok(None) => tracing::debug!("window capture cancelled"),
                Err(error) => capture_failed(root, error, tx),
            }
            drop(busy);
        },
    );
}

/// Runs `screencapture -l` and reads the PNG back. Blocking.
fn take_window_screenshot(path: &Path, window_id: u32) -> Result<Option<Vec<u8>>, CaptureError> {
    let path = screencapture::window(path, window_id)?;
    fs::read(path)
        .map(Some)
        .map_err(|error| CaptureError::Failed(format!("Cannot read capture: {error}")))
}

/// Adds a screenshot already in `captures/` to the history, refreshes the
/// editors' rails and prunes off the UI thread.
fn keep_image(root: &mut Root, capture: &Capture, tx: &mut Tx) {
    let store = root.captures.store.clone();
    store.register(capture.clone());
    editor::history_changed(root, tx);
    root.spawn(
        "prune-captures",
        move || store.prune(),
        |root, pruned, tx| match pruned {
            Ok(0) => {}
            Ok(_) => editor::history_changed(root, tx),
            Err(error) => tracing::warn!(%error, "could not prune capture history"),
        },
    );
}

/// An image the editor made (a copied or saved collage) becomes a capture
/// like a screenshot: written to `captures/`, then kept.
pub fn add_image(root: &mut Root, png: Vec<u8>) {
    let capture = root.captures.store.new_image();
    let path = capture.path.clone();
    root.spawn(
        "add-image",
        move || fs::write(path, png),
        move |root, written, tx| match written {
            Ok(()) => {
                tracing::info!(id = %capture.id, "added an editor image to the history");
                keep_image(root, &capture, tx);
            }
            Err(error) => tracing::error!(%error, "could not add the image to the history"),
        },
    );
}

/// `png` is what the clipboard and the preview get: the capture itself, or
/// for a window capture its framed export. The editor opens the file.
fn after_image(root: &mut Root, capture: Capture, png: &[u8], tx: &mut Tx) {
    keep_image(root, &capture, tx);
    if let Err(error) = root.shell.copy_png(png) {
        return report_failure(root, &format!("Cannot copy image to clipboard: {error}"));
    }
    tracing::info!(id = %capture.id, bytes = png.len(), "copied capture to the clipboard");
    // Warm up OCR so text is selectable by the time the editor opens.
    recognize(root, &capture.id, tx, |_, _, _| {});
    match root.settings().after_capture {
        AfterCapture::Nothing => {}
        AfterCapture::Preview => show_preview(root, capture, png.to_vec()),
        AfterCapture::Editor => open_editor(root, &capture.id, tx),
    }
}

/// Builds the thumbnail off the UI thread, then slides the preview in.
fn show_preview(root: &mut Root, capture: Capture, png: Vec<u8>) {
    root.spawn(
        "preview-thumbnail",
        move || {
            let size = crate::capture_store::png_size(&png).unwrap_or((1, 1));
            let image =
                crate::thumbnail::from_png(&png, crate::thumbnail::PREVIEW_THUMBNAIL_WIDTH)?;
            Ok::<_, color_eyre::Report>((size, crate::thumbnail::for_preview(&image)?))
        },
        move |root, result, tx| match result {
            Ok(((width, height), thumbnail)) => {
                let payload = PreviewPayload {
                    id: capture.id,
                    kind: capture.kind,
                    path: capture.path,
                    width,
                    height,
                    thumbnail,
                };
                preview::show(root, payload, tx);
            }
            Err(error) => tracing::error!(%error, "could not show the preview"),
        },
    );
}

/// The editor for an image; recordings are revealed in Finder instead.
pub fn open_editor(root: &mut Root, id: &str, tx: &mut Tx) {
    let Some(capture) = root.captures.store.get(id) else {
        return report_failure(root, UNAVAILABLE);
    };
    preview::hide(root, tx);
    match capture.kind {
        CaptureKind::Image => editor::open(root, id, tx),
        CaptureKind::Video => root.shell.reveal(&capture.path),
    }
}

/// A capture in the history.
pub fn find(root: &Root, id: &str) -> Option<Capture> {
    root.captures.store.get(id)
}

/// Recent captures, newest first, for the editor's rail.
pub fn history(root: &Root) -> Vec<Capture> {
    root.captures.store.history()
}

/// Puts a capture in the history without capturing: fixtures for tests and
/// `ss preview`.
pub fn register(root: &mut Root, capture: Capture) {
    root.captures.store.register(capture);
}

/// Recognises a capture's text once and hands it to `then` on the UI thread:
/// at once when it is known, otherwise when the recognition (shared by
/// everyone asking meanwhile) finishes. Failures are not remembered.
pub fn recognize(
    root: &mut Root,
    id: &str,
    tx: &mut Tx,
    then: impl FnOnce(&mut Root, OcrResult, &mut Tx) + 'static,
) {
    if let Some(layout) = root.captures.ocr.get(id).cloned() {
        return then(root, Ok(layout), tx);
    }
    if let Some(waiting) = root.captures.ocr_waiting.get_mut(id) {
        return waiting.push(Box::new(then));
    }
    let Some(capture) = root.captures.store.get(id) else {
        return then(root, Err(UNAVAILABLE.into()), tx);
    };
    let cache = root
        .captures
        .store
        .directory()
        .join(format!("{id}.ocr.json"));
    root.captures
        .ocr_waiting
        .insert(id.to_owned(), vec![Box::new(then)]);
    let id = id.to_owned();
    root.spawn(
        "ocr",
        move || {
            crate::ocr::load_or_recognize(&capture.path, &cache)
                .map(Arc::new)
                .map_err(|error| error.to_string())
        },
        move |root, result, tx| {
            if let Ok(layout) = &result {
                remember_text(root, &id, layout.clone());
            }
            for then in root.captures.ocr_waiting.remove(&id).unwrap_or_default() {
                then(root, result.clone(), tx);
            }
        },
    );
}

/// Keeps a capture's recognised text; fixtures use it instead of Vision.
pub fn remember_text(root: &mut Root, id: &str, layout: Arc<TextLayout>) {
    let captures = &mut root.captures;
    if captures.ocr.insert(id.to_owned(), layout).is_none() {
        captures.ocr_order.push_back(id.to_owned());
    }
    while captures.ocr_order.len() > OCR_CAPACITY {
        if let Some(oldest) = captures.ocr_order.pop_front() {
            captures.ocr.remove(&oldest);
        }
    }
}

/// A capture's text, when it has been recognised already.
pub fn recognized(root: &Root, id: &str) -> Option<Arc<TextLayout>> {
    root.captures.ocr.get(id).cloned()
}

/// Copies a capture's text (lines joined with `\n`) when there is any, and
/// hands `then` the number of lines.
pub fn copy_text(
    root: &mut Root,
    id: &str,
    tx: &mut Tx,
    then: impl FnOnce(&mut Root, Result<usize, String>, &mut Tx) + 'static,
) {
    recognize(root, id, tx, move |root, result, tx| {
        let copied = result.and_then(|layout| {
            let text = layout.text();
            if !text.is_empty() {
                root.shell.copy_text(&text)?;
            }
            Ok(layout.lines.len())
        });
        then(root, copied, tx);
    });
}

/// Whether a recording runs, so the HUD can say its record modes stop it.
pub fn is_recording(root: &Root) -> bool {
    matches!(
        root.captures.recorder.state(),
        RecorderState::Recording { .. }
    )
}

/// Stops off the UI thread; the finaliser does the rest.
fn stop_recording(root: &Root) {
    let recorder = root.captures.recorder.clone();
    root.background("stop-recording", move || recorder.stop());
}

/// `toggleRecording`: stops a running recording, otherwise picks an area
/// (or the display under the pointer) and starts one.
fn toggle_recording(root: &mut Root, pick_area: bool, tx: &mut Tx) {
    if is_recording(root) {
        return stop_recording(root);
    }
    let Some(busy) = BusyGuard::acquire(&root.captures.busy) else {
        tracing::debug!("a capture is already running");
        return;
    };
    preview::hide(root, tx);
    if pick_area {
        region::select(root, tx, move |root, rect, _| {
            if let Some(rect) = rect {
                start_recording(root, rect);
            }
            drop(busy);
        });
    } else {
        match displays::under_cursor() {
            Ok(display) => start_recording(root, display.bounds),
            Err(error) => report_failure(root, &error.to_string()),
        }
        drop(busy);
    }
}

fn start_recording(root: &mut Root, rect: Rect) {
    let directory = folder(root, Folder::Recordings);
    let capture = match root.captures.store.new_recording(&directory) {
        Ok(capture) => capture,
        Err(error) => {
            return report_failure(
                root,
                &format!("Cannot create {}: {error}", directory.display()),
            );
        }
    };
    // The single place a recording is finalised, however it ended.
    let app = root.app.clone();
    let job = root.job();
    let on_finished = move |finished: Finished| {
        app.update(move |root, tx| {
            recording_finished(root, finished, rect, tx);
            drop(job);
        });
    };
    let recorder = root.captures.recorder.clone();
    if let Err(error) = recorder.start(
        capture,
        |path| screencapture::record(path, rect),
        on_finished,
    ) {
        return report_failure(root, &error.to_string());
    }
    root.captures.recordings += 1;
    let number = root.captures.recordings;
    root.captures.recording = Some(Recording {
        started_at: SystemTime::now(),
        number,
    });
    crate::tray::set_recording(true);
    tick_recording(root, number);
}

/// "● m:ss" in the menu bar, every second while this recording runs.
fn tick_recording(root: &Root, number: u64) {
    let Some(recording) = root.captures.recording.filter(|now| now.number == number) else {
        return;
    };
    let elapsed = recording.started_at.elapsed().unwrap_or_default();
    crate::tray::set_title(&format!("● {}", crate::tray::format_elapsed(elapsed)));
    let app = root.app.clone();
    let scheduled = rune::task::spawn_after("recording-timer", Duration::from_secs(1), move || {
        // The title is AppKit's; no window needs a redraw for it.
        app.update_if(move |root, _| {
            tick_recording(root, number);
            false
        });
    });
    if let Err(error) = scheduled {
        tracing::warn!(%error, "the recording timer stopped");
    }
}

fn recording_finished(root: &mut Root, finished: Finished, rect: Rect, tx: &mut Tx) {
    root.captures.recording = None;
    crate::tray::set_recording(false);
    tracing::info!(exit_code = finished.exit_code, "recording finished");
    if finished.produced_file {
        root.captures.store.register(finished.capture.clone());
        editor::history_changed(root, tx);
        after_recording(root, finished.capture, rect);
    }
}

/// `afterRecording`: the file goes on the clipboard, then the preview.
fn after_recording(root: &mut Root, capture: Capture, rect: Rect) {
    if let Err(error) = root.shell.copy_file(&capture.path) {
        return report_failure(root, &format!("Cannot copy the recording: {error}"));
    }
    let path = capture.path.clone();
    root.spawn(
        "recording-poster",
        move || {
            let poster =
                crate::thumbnail::video_poster(&path, crate::thumbnail::PREVIEW_THUMBNAIL_WIDTH)
                    .unwrap_or_else(|error| {
                        tracing::warn!(%error, "no poster frame");
                        crate::thumbnail::empty()
                    });
            crate::thumbnail::for_preview(&poster)
        },
        move |root, thumbnail, tx| match thumbnail {
            Ok(thumbnail) => {
                let payload = PreviewPayload {
                    id: capture.id,
                    kind: CaptureKind::Video,
                    path: capture.path,
                    width: rect.width.round() as u32,
                    height: rect.height.round() as u32,
                    thumbnail,
                };
                preview::show(root, payload, tx);
            }
            Err(error) => tracing::error!(%error, "could not show the recording preview"),
        },
    );
}

fn open_last(root: &mut Root, tx: &mut Tx) {
    let Some(latest) = root.captures.store.latest() else {
        return root.shell.notify("ss", "Nothing captured yet");
    };
    open_editor(root, &latest.id, tx);
}

/// Where images or recordings are saved: the user's folder, or the default.
pub fn folder(root: &Root, folder: Folder) -> PathBuf {
    let settings = root.settings();
    let (chosen, default) = match folder {
        Folder::Images => (&settings.images_directory, &root.paths.default_images),
        Folder::Recordings => (
            &settings.recordings_directory,
            &root.paths.default_recordings,
        ),
    };
    chosen
        .as_ref()
        .map_or_else(|| default.clone(), PathBuf::from)
}

fn open_folder(root: &mut Root, which: Folder) {
    let directory = folder(root, which);
    if let Err(error) = fs::create_dir_all(&directory) {
        return report_failure(
            root,
            &format!("Cannot create {}: {error}", directory.display()),
        );
    }
    if !root.shell.open_folder(&directory) {
        report_failure(root, &format!("Cannot open {}", directory.display()));
    }
}

fn report_failure(root: &Root, message: &str) {
    tracing::error!(%message, "action failed");
    root.shell.notify("ss", message);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busy_guard_admits_one_capture_at_a_time() {
        let busy = Arc::new(AtomicBool::new(false));
        let first = BusyGuard::acquire(&busy);
        assert!(first.is_some());
        assert!(BusyGuard::acquire(&busy).is_none());
        drop(first);
        assert!(BusyGuard::acquire(&busy).is_some());
    }

    const NO_IMAGE: &str = "could not create image from rect";

    fn permission_error() -> Result<Option<Vec<u8>>, CaptureError> {
        Err(CaptureError::Permission(NO_IMAGE.into()))
    }

    #[test]
    fn no_image_with_access_granted_is_a_cancelled_capture() {
        let result = confirm_permission(permission_error(), || ScreenAccess::Granted);
        assert!(matches!(result, Ok(None)));
    }

    #[test]
    fn no_image_with_access_denied_asks_for_permission() {
        let result = confirm_permission(permission_error(), || ScreenAccess::Denied);
        assert!(matches!(result, Err(CaptureError::Permission(detail)) if detail == NO_IMAGE));
    }

    #[test]
    fn other_outcomes_skip_the_probe() {
        let unprobed = || -> ScreenAccess { panic!("the probe must not run") };
        assert!(matches!(
            confirm_permission(Ok(Some(vec![1])), unprobed),
            Ok(Some(png)) if png == [1]
        ));
        assert!(matches!(
            confirm_permission(Ok(None::<Vec<u8>>), unprobed),
            Ok(None)
        ));
        assert!(matches!(
            confirm_permission::<Vec<u8>>(
                Err(CaptureError::Failed("invalid rect".into())),
                unprobed
            ),
            Err(CaptureError::Failed(_))
        ));
    }

    #[test]
    fn shortcuts_map_to_their_actions() {
        assert_eq!(
            Action::from(ShortcutAction::CaptureArea),
            Action::CaptureArea
        );
        assert_eq!(Action::from(ShortcutAction::OpenLast), Action::OpenLast);
        assert_eq!(Action::from(ShortcutAction::CaptureHud), Action::OpenHud);
        assert_eq!(
            Action::from(ShortcutAction::CaptureWindow),
            Action::CaptureWindow
        );
    }

    #[test]
    fn only_the_hud_shortcut_reports_its_release() {
        use crate::hotkeys::Edge;
        for action in ShortcutAction::ALL {
            assert_eq!(
                Action::for_shortcut(action, Edge::Pressed),
                Some(Action::from(action))
            );
        }
        assert_eq!(
            Action::for_shortcut(ShortcutAction::CaptureHud, Edge::Released),
            Some(Action::HudShortcutReleased)
        );
        assert_eq!(
            Action::for_shortcut(ShortcutAction::CaptureArea, Edge::Released),
            None
        );
    }

    mod on_root {
        //! Actions against a headless app: a temp data folder and a shell
        //! that only records.

        use std::io::Cursor;
        use std::rc::Rc;

        use rune::Runtime;

        use super::*;
        use crate::app::test::{Fixture, settle};
        use crate::settings::SettingsPatch;
        use crate::shell::{FakeShell, ShellCall};

        const WELCOME_OCR: &str = include_str!("../tests/fixtures/ocr-welcome.ocr.json");

        fn app() -> (Runtime<Root>, Rc<FakeShell>) {
            let fixture = Fixture::new();
            let shell = fixture.shell.clone();
            (fixture.runtime(), shell)
        }

        fn png() -> Vec<u8> {
            let image = image::RgbaImage::from_pixel(64, 32, image::Rgba([20, 120, 220, 255]));
            let mut png = Vec::new();
            image
                .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
                .unwrap();
            png
        }

        /// A screenshot as `capture` leaves it: the PNG in `captures/`, here
        /// with its text already cached so Vision does not run.
        fn screenshot(root: &Root) -> (Capture, Vec<u8>) {
            let capture = root.captures.store.new_image();
            let png = png();
            fs::write(&capture.path, &png).unwrap();
            fs::write(capture.path.with_extension("ocr.json"), WELCOME_OCR).unwrap();
            (capture, png)
        }

        fn after(runtime: &mut Runtime<Root>, after_capture: AfterCapture) -> (Capture, Vec<u8>) {
            let (capture, png) = screenshot(&runtime.state);
            let (kept, copied) = (capture.clone(), png.clone());
            runtime.update(move |root, tx| {
                root.update_settings(SettingsPatch {
                    after_capture: Some(after_capture),
                    ..SettingsPatch::default()
                })
                .unwrap();
                after_image(root, kept, &copied, tx);
            });
            settle(runtime);
            (capture, png)
        }

        #[test]
        fn a_capture_joins_the_history_and_the_clipboard() {
            let (mut runtime, shell) = app();
            let (capture, png) = after(&mut runtime, AfterCapture::Nothing);

            assert_eq!(shell.calls(), [ShellCall::CopyPng(png.len())]);
            assert_eq!(history(&runtime.state), vec![capture.clone()]);
            assert_eq!(find(&runtime.state, &capture.id), Some(capture.clone()));
            // The text was recognised in the background, ready for the editor.
            assert!(runtime.state.captures.ocr.contains_key(&capture.id));
            assert!(runtime.state.captures.ocr_waiting.is_empty());
        }

        #[test]
        fn text_is_recognised_once_for_everyone_asking() {
            let (mut runtime, shell) = app();
            let (capture, _) = screenshot(&runtime.state);
            let id = capture.id.clone();
            runtime.update(move |root, tx| {
                register(root, capture);
                for asker in ["first", "second"] {
                    recognize(root, &id, tx, move |root, text, _| {
                        root.test_notes
                            .push(format!("{asker} {}", text.unwrap().lines.len()));
                    });
                }
                assert_eq!(root.jobs(), 1, "one recognition for both");
                copy_text(root, &id, tx, |root, copied, _| {
                    root.test_notes.push(format!("copied {}", copied.unwrap()));
                });
                assert_eq!(root.jobs(), 1);
                recognize(root, "gone", tx, |root, text, _| {
                    root.test_notes.push(text.unwrap_err());
                });
            });
            assert_eq!(runtime.state.test_notes, [UNAVAILABLE]);
            settle(&mut runtime);

            assert_eq!(
                runtime.state.test_notes,
                [UNAVAILABLE, "first 16", "second 16", "copied 16"]
            );
            let calls = shell.calls();
            assert!(
                matches!(&calls[..], [ShellCall::CopyText(text)] if text.lines().count() == 16),
                "{calls:?}"
            );
        }

        #[test]
        fn opening_the_last_capture_needs_one() {
            let (mut runtime, shell) = app();
            runtime.update(|root, tx| perform(Action::OpenLast, root, tx));
            assert_eq!(
                shell.calls(),
                [ShellCall::Notify(
                    "ss".into(),
                    "Nothing captured yet".into()
                )]
            );
        }

        #[test]
        fn recordings_open_in_finder_instead_of_the_editor() {
            let (mut runtime, shell) = app();
            let movie = Capture {
                id: "movie".into(),
                kind: CaptureKind::Video,
                path: "/tmp/Recording.mov".into(),
            };
            let path = movie.path.clone();
            runtime.update(move |root, tx| {
                register(root, movie);
                perform(Action::OpenLast, root, tx);
            });
            assert_eq!(shell.calls(), [ShellCall::Reveal(path)]);
        }

        #[test]
        fn folders_default_to_the_ss_folders_and_follow_settings() {
            let (mut runtime, shell) = app();
            let images = runtime.state.paths.default_images.clone();
            let movies = runtime.state.paths.data.join("Elsewhere");
            let chosen = movies.to_string_lossy().into_owned();
            runtime.update(move |root, tx| {
                root.update_settings(SettingsPatch {
                    recordings_directory: Some(Some(chosen)),
                    ..SettingsPatch::default()
                })
                .unwrap();
                perform(Action::OpenFolder(Folder::Images), root, tx);
                perform(Action::OpenFolder(Folder::Recordings), root, tx);
            });
            assert_eq!(
                shell.calls(),
                [
                    ShellCall::OpenFolder(images.clone()),
                    ShellCall::OpenFolder(movies.clone())
                ]
            );
            assert!(images.is_dir() && movies.is_dir());
        }

        #[test]
        fn a_download_offer_opens_its_link() {
            use crate::updater::model::{Status, Updater};
            let mut fixture = Fixture::new();
            fixture.updater = Updater::fixed(Status::Download {
                version: "9.9.9".into(),
                url: "https://example.com/ss.dmg".into(),
            });
            let shell = fixture.shell.clone();
            let mut runtime = fixture.runtime();
            runtime.update(|root, tx| perform(Action::DownloadUpdate, root, tx));
            assert_eq!(
                shell.calls(),
                [ShellCall::OpenUrl("https://example.com/ss.dmg".into())]
            );
        }
    }
}

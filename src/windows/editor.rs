//! The editor (port of `renderer/src/windows/Editor.tsx`): one window per
//! capture, framing it on a background and copying or saving the result.
//!
//! Every editor is a `SharedWindowSpec<Root>` over the one [`State`]: a
//! window's [`Editor`] is found by its window key (`cx.window_key()` in the
//! view, `tx.window_key()` in handlers and hooks). The window is built from
//! its parts:
//!
//! - [`stage`]: what the window shows and its raster, composited off the UI
//!   thread one render at a time.
//! - [`panel`]: the style controls.
//! - [`export`]: Copy, Save, Save As… and the footer.
//! - [`rail`]: the recent captures.
//! - [`collage`]: collage mode's pure rules, and [`collage_mode`]: its
//!   window side (the members' images, the arrangement, the stage's drags).
//! - [`text`]: the text layer of a single capture (its recognised text,
//!   highlighted and selected on the image, and the panel's Text section).
//!
//! What a background job or a timer changes reaches a window through its
//! [`poll`], which runs on the window's own clock and can ask for motion: a
//! loaded capture ([`Editor::arrived`]), a toast ([`notify`]) and the style's
//! debounced save all land there.

use std::collections::HashMap;
use std::time::Duration;

use rune::{Cx, El, Key, KeyEvent, SharedWindowSpec, Tx, WindowOptions, col, el, row};

use crate::actions;
use crate::app::Root;
use crate::capture_store::{Capture, CaptureKind};
use crate::desktop_ui::{
    MEDIUM, MUTED, TEXT_SM, TITLEBAR_HEIGHT, TOAST_VISIBLE, TOOLBAR_TOGGLE_HEIGHT,
    TRAFFIC_LIGHT_INSET, label, rgb, titlebar_toggle, toast, window_frame,
};
use crate::preview::Options;
use crate::settings::{EditorStyle, SettingsPatch};
use crate::windows;

pub mod collage;
mod collage_mode;
mod export;
mod panel;
mod rail;
mod stage;
mod text;

use stage::{Content, Raster, Showing};

/// An editor's window key: this, then the capture it opened on.
pub const KEY_PREFIX: &str = "editor:";
const TITLE: &str = "ss";
const DEFAULT_SIZE: (f32, f32) = (1240.0, 800.0);
const MIN_SIZE: (f32, f32) = (880.0, 560.0);
const FOOTER_HEIGHT: f32 = 64.0;
/// A style change is saved this long after the last one.
const PERSIST_DELAY: Duration = Duration::from_millis(400);
/// The rail toggle sits this far from the rail, or from the traffic lights.
const TOGGLE_GAP: f32 = 12.0;
const TRAFFIC_LIGHTS_WIDTH: f32 = 60.0;

/// Every open editor, and what they share.
#[derive(Default)]
pub struct State {
    /// The open editors by window key.
    editors: HashMap<String, Editor>,
    /// The rail's captures, newest first, while an editor is open.
    history: Vec<Capture>,
    /// The rail's thumbnails by capture id.
    thumbs: HashMap<String, rail::Thumb>,
    /// The thumbnails being decoded and waiting to be.
    decoding: rail::Decoding,
    /// The window the colour panel answers to. The panel outlives it, and
    /// its key can open again, so a closed window gives the panel up.
    color_panel: Option<String>,
    /// Numbers the captures shown, so what a job brings back for an earlier
    /// one is told apart.
    shown: u64,
}

/// One editor window.
struct Editor {
    /// The capture the window shows and answers for: opening it again
    /// focuses this window.
    id: String,
    /// The captures on the stage: `id` alone, or a collage's.
    picks: collage::Picks,
    content: Content,
    /// The loaded capture, until [`poll`] shows it.
    arrived: Option<Content>,
    /// Which showing `arrived` and the raster belong to ([`State::shown`]).
    showing: u64,
    /// The window's style: the saved one when it opened, then its own.
    style: EditorStyle,
    unsaved: Unsaved,
    /// The window's size in points, once laid out.
    viewport: Option<(f32, f32)>,
    /// Device pixels per point.
    scale_factor: f32,
    raster: Raster,
    toast: Option<Toast>,
    /// A message for [`poll`] to show.
    notice: Option<String>,
    toasts: usize,
    /// The collage that has joined the history (`export::keep`).
    kept: Option<export::Kept>,
    /// `ss preview`: loads and renders on the UI thread, so a headless
    /// picture never races a job.
    blocking: bool,
    collage: collage_mode::State,
    text: text::State,
}

/// Whether the window's style differs from `settings.json`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Unsaved {
    No,
    /// Changed since [`poll`] last ran.
    Changed,
    /// To be saved once the window's clock reaches this.
    At(f64),
}

struct Toast {
    generation: usize,
    message: String,
    /// When it leaves, on the window's clock.
    until: f64,
}

impl Editor {
    fn new(id: &str, style: EditorStyle, showing: u64) -> Self {
        Self {
            id: id.to_owned(),
            picks: collage::Picks::single(id),
            content: Content::Loading,
            arrived: None,
            showing,
            style,
            unsaved: Unsaved::No,
            viewport: None,
            scale_factor: 2.0,
            raster: Raster::new(showing),
            toast: None,
            notice: None,
            toasts: 0,
            kept: None,
            blocking: false,
            collage: collage_mode::State::default(),
            text: text::State::default(),
        }
    }
}

/// Opens the editor for a capture, or brings forward the one showing it.
pub fn open(root: &mut Root, id: &str, tx: &mut Tx) {
    if let Some(window) = window_showing(root, id) {
        if let Some(handle) = windows::handle(root, &window) {
            handle.open();
        }
        return;
    }
    let key = new_key(root, id);
    let style = root.settings().editor.clone();
    root.windows
        .editor
        .editors
        .insert(key.clone(), Editor::new(id, style, 0));
    refresh_history(root);
    let (size, position) = frame();
    let spec_key = key.clone();
    windows::open_or_focus(root, tx, &key, move || spec(spec_key, size, position));
    show_capture(root, &key, id, tx);
    if root.settings().editor_rail {
        rail::request_thumbnails(root, false);
    }
}

/// A capture was taken, added or pruned: every open rail follows.
pub fn history_changed(root: &mut Root, _tx: &mut Tx) {
    if root.windows.editor.editors.is_empty() {
        return;
    }
    refresh_history(root);
    if root.settings().editor_rail {
        rail::request_thumbnails(root, false);
    }
}

/// `ss preview editor`: the fixture captures in `root` and the window on the
/// first. Flags: `--background`, `--ratio`, `--image`, `--rail`,
/// `--loading`, `--failed-load`; `--collage`, `--highlight` and `--select`
/// are collage mode's and the text layer's.
pub fn preview(root: &mut Root, options: &Options) -> color_eyre::Result<SharedWindowSpec<Root>> {
    let fixture = crate::preview::editor_fixture(root, options)?;
    // The fixture folder's own settings: the rail shows only when asked for.
    root.update_settings(SettingsPatch {
        editor_rail: Some(fixture.rail),
        ..SettingsPatch::default()
    })?;
    let key = new_key(root, &fixture.id);
    let (size, position) = frame();
    let mut editor = Editor::new(&fixture.id, fixture.style, 0);
    editor.blocking = true;
    // The size it opens at, so its raster is there before the first frame.
    editor.viewport = Some(size);
    root.windows.editor.editors.insert(key.clone(), editor);
    refresh_history(root);
    if options.load_failed {
        set_content(root, &key, Content::Failed);
    } else if !options.loading {
        point_at(root, &key, &fixture.id);
    }
    if fixture.rail {
        rail::request_thumbnails(root, true);
    }
    collage_mode::preview(root, &key, &fixture.collage);
    text::preview(root, &key, options);
    Ok(spec(key, size, position))
}

fn spec(key: String, size: (f32, f32), position: Option<(f64, f64)>) -> SharedWindowSpec<Root> {
    // Unlike the other standard windows, the editor resizes.
    let spec = windows::standard(key, TITLE, size, view)
        .options(WindowOptions::default())
        .min_size(MIN_SIZE)
        .poll(poll)
        .on_key(on_key)
        .on_close(closed);
    match position {
        Some(position) => spec.logical_position(position),
        // Rune centres it.
        None => spec,
    }
}

/// The new window's size and where its top-left corner goes: centred on the
/// work area of the display under the pointer.
fn frame() -> ((f32, f32), Option<(f64, f64)>) {
    match crate::displays::under_cursor() {
        Ok(display) => {
            let frame = editor_frame(display.work_area);
            (
                (frame.width as f32, frame.height as f32),
                Some((frame.x, frame.y)),
            )
        }
        // Off the main thread (tests): the default size.
        Err(_) => (DEFAULT_SIZE, None),
    }
}

/// `min(1240, wa.w − 80) × min(800, wa.h − 80)`, centred on the work area.
fn editor_frame(work_area: crate::displays::Rect) -> crate::displays::Rect {
    let width = f64::from(DEFAULT_SIZE.0).min(work_area.width - 80.0);
    let height = f64::from(DEFAULT_SIZE.1).min(work_area.height - 80.0);
    crate::displays::Rect::new(
        (work_area.x + (work_area.width - width) / 2.0).round(),
        (work_area.y + (work_area.height - height) / 2.0).round(),
        width,
        height,
    )
}

/// A key no open editor holds: [`KEY_PREFIX`] and the capture, numbered when
/// the window that opened on it has since moved to another capture.
fn new_key(root: &Root, id: &str) -> String {
    let editors = &root.windows.editor.editors;
    let base = format!("{KEY_PREFIX}{id}");
    if !editors.contains_key(&base) {
        return base;
    }
    (2..)
        .map(|number| format!("{base}#{number}"))
        .find(|key| !editors.contains_key(key))
        .expect("an unused key")
}

/// The key of the window showing the capture `id`.
fn window_showing(root: &Root, id: &str) -> Option<String> {
    root.windows
        .editor
        .editors
        .iter()
        .find(|(_, editor)| editor.id == id)
        .map(|(key, _)| key.clone())
}

fn refresh_history(root: &mut Root) {
    root.windows.editor.history = actions::history(root);
}

/// The stage's size in a window of `viewport` points: what the rail, the
/// panel, the header and the footer leave.
fn stage_size((width, height): (f32, f32), rail: bool) -> (f32, f32) {
    let rail = if rail { rail::RAIL_WIDTH } else { 0.0 };
    (
        width - panel::WIDTH - rail,
        height - TITLEBAR_HEIGHT - FOOTER_HEIGHT,
    )
}

/// Points `window` at the capture `id`: its image is read and decoded off
/// the UI thread and [`poll`] shows it. The style carries over.
fn point_at(root: &mut Root, window: &str, id: &str) {
    let capture = actions::find(root, id).filter(|capture| capture.kind == CaptureKind::Image);
    let state = &mut root.windows.editor;
    state.shown += 1;
    let showing = state.shown;
    let Some(editor) = state.editors.get_mut(window) else {
        return;
    };
    editor.id = id.to_owned();
    editor.picks = collage::Picks::single(id);
    editor.content = Content::Loading;
    editor.arrived = None;
    editor.showing = showing;
    editor.raster = Raster::new(showing);
    if let Some(content) = collage_mode::capture_shown(editor) {
        // One of the collage it leaves: that image is here already.
        return set_content(root, window, content);
    }
    let Some(capture) = capture else {
        editor.content = Content::Failed;
        return;
    };
    if editor.blocking {
        return set_content(root, window, stage::load(&capture.path).into());
    }
    let window = window.to_owned();
    root.spawn(
        "editor-load",
        move || stage::load(&capture.path),
        move |root, loaded, _| {
            if let Some(editor) = root.windows.editor.editors.get_mut(&window)
                && editor.showing == showing
            {
                editor.arrived = Some(loaded.into());
            }
        },
    );
}

/// [`point_at`] from a handler: the text layer starts on the capture too.
fn show_capture(root: &mut Root, window: &str, id: &str, tx: &mut Tx) {
    point_at(root, window, id);
    text::capture_shown(root, window, tx);
}

fn set_content(root: &mut Root, window: &str, content: Content) {
    if let Some(editor) = root.windows.editor.editors.get_mut(window) {
        editor.content = content;
        editor.arrived = None;
    }
    stage::refresh(root, window);
}

/// A plain click in the rail: this window goes to that image, unless
/// another window already shows it, which comes forward instead. Recordings
/// open the way the preview card opens them, in Finder.
fn navigate(root: &mut Root, capture: &Capture, tx: &mut Tx) {
    let Some(window) = tx.window_key().map(str::to_owned) else {
        return;
    };
    if capture.kind == CaptureKind::Video {
        return root.shell.reveal(&capture.path);
    }
    let Some(editor) = root.windows.editor.editors.get(&window) else {
        return;
    };
    if !editor.picks.is_collage() && editor.picks.contains(&capture.id) {
        return;
    }
    if let Some(other) = window_showing(root, &capture.id)
        && other != window
    {
        if let Some(handle) = windows::handle(root, &other) {
            handle.open();
        }
        return;
    }
    show_capture(root, &window, &capture.id, tx);
}

/// Changes the style of the window `tx` runs in.
fn update_style(root: &mut Root, tx: &Tx, change: impl FnOnce(&mut EditorStyle)) {
    if let Some(window) = tx.window_key().map(str::to_owned) {
        update_style_of(root, &window, change);
    }
}

/// Applies a style change to `window` and renders it; [`poll`] saves the
/// style [`PERSIST_DELAY`] after the last change.
fn update_style_of(root: &mut Root, window: &str, change: impl FnOnce(&mut EditorStyle)) {
    let Some(editor) = root.windows.editor.editors.get_mut(window) else {
        return;
    };
    let before = editor.style.clone();
    change(&mut editor.style);
    if editor.style == before {
        return;
    }
    editor.unsaved = Unsaved::Changed;
    stage::refresh(root, window);
}

fn save_style(root: &mut Root, style: EditorStyle) {
    let saved = root.update_settings(SettingsPatch {
        editor: Some(style),
        ..SettingsPatch::default()
    });
    if let Err(error) = saved {
        tracing::error!(%error, "could not save the editor style");
    }
}

/// Shows `message` in `window`'s toast, replacing the one on screen.
fn notify(root: &mut Root, window: &str, message: impl Into<String>) {
    if let Some(editor) = root.windows.editor.editors.get_mut(window) {
        editor.notice = Some(message.into());
    }
}

/// ⌘B and the titlebar toggle: shows or hides the rail in every editor and
/// remembers it (`editorRail`).
fn toggle_rail(root: &mut Root, _: &mut Tx) {
    let shown = !root.settings().editor_rail;
    let saved = root.update_settings(SettingsPatch {
        editor_rail: Some(shown),
        ..SettingsPatch::default()
    });
    if let Err(error) = saved {
        tracing::error!(%error, "could not save the rail's visibility");
    }
    if shown {
        rail::request_thumbnails(root, false);
    }
    // The stage is as wide as the rail leaves it.
    let windows: Vec<String> = root.windows.editor.editors.keys().cloned().collect();
    for window in windows {
        stage::refresh(root, &window);
    }
}

/// The window was laid out at a new size.
fn laid_out(root: &mut Root, [_, _, width, height]: [f32; 4], tx: &mut Tx) {
    let Some(window) = tx.window_key().map(str::to_owned) else {
        return;
    };
    let scale = tx.scale();
    if let Some(editor) = root.windows.editor.editors.get_mut(&window) {
        editor.viewport = Some((width, height));
        editor.scale_factor = scale;
    }
    stage::refresh(root, &window);
}

/// The window's `poll`, on its own clock: lands what jobs brought (the
/// loaded capture, a toast), takes the toast away again and saves the style
/// once it has rested.
fn poll(root: &mut Root, clock: f64, tx: &mut Tx) -> bool {
    let Some(window) = tx.window_key().map(str::to_owned) else {
        return false;
    };
    let scale = tx.scale();
    let Some(editor) = root.windows.editor.editors.get_mut(&window) else {
        return false;
    };
    let mut changed = false;
    if editor.scale_factor != scale {
        editor.scale_factor = scale;
        changed = true;
    }
    if let Some(content) = editor.arrived.take() {
        editor.content = content;
        // The composition rises in.
        tx.animated();
        changed = true;
    }
    if let Some(message) = editor.notice.take() {
        editor.toasts += 1;
        editor.toast = Some(Toast {
            generation: editor.toasts,
            message,
            until: clock + TOAST_VISIBLE.as_secs_f64(),
        });
        tx.animated();
        changed = true;
    } else if editor
        .toast
        .as_ref()
        .is_some_and(|toast| toast.until <= clock)
    {
        editor.toast = None;
        tx.animated();
        changed = true;
    }
    let mut save = None;
    match editor.unsaved {
        Unsaved::No => {}
        Unsaved::Changed => {
            editor.unsaved = Unsaved::At(clock + PERSIST_DELAY.as_secs_f64());
        }
        Unsaved::At(due) if due <= clock => {
            editor.unsaved = Unsaved::No;
            save = Some(editor.style.clone());
        }
        Unsaved::At(_) => {}
    }
    // Whatever is still to come wakes this again.
    let pending = [
        editor.toast.as_ref().map(|toast| toast.until),
        match editor.unsaved {
            Unsaved::At(due) => Some(due),
            Unsaved::No | Unsaved::Changed => None,
        },
    ];
    if let Some(next) = pending.into_iter().flatten().reduce(f64::min) {
        tx.wake_at(next);
    }
    if let Some(style) = save {
        save_style(root, style);
    }
    if changed {
        stage::refresh(root, &window);
    }
    changed
}

/// The window's keys, then every window's (⌘W, ⌘Q, ⌘H).
fn on_key(root: &mut Root, event: &KeyEvent, tx: &mut Tx) -> bool {
    collage_mode::on_key(root, event, tx)
        || text::on_key(root, event, tx)
        || own_key(root, event, tx)
        || crate::app::on_key(root, event, tx)
}

/// The editor's own shortcuts; `true` for a key taken.
fn own_key(root: &mut Root, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(window) = tx.window_key().map(str::to_owned) else {
        return false;
    };
    let Some(editor) = root.windows.editor.editors.get(&window) else {
        return false;
    };
    let mods = event.mods;
    if event.key == Key::Escape {
        if mods.cmd || mods.alt || mods.ctrl {
            return false;
        }
        tx.close_window();
        return true;
    }
    let Some(keystroke) = windows::keys::shortcut(event, tx) else {
        return false;
    };
    let key = keystroke.key.as_str();
    if mods.cmd {
        match key {
            "b" if !mods.shift => toggle_rail(root, tx),
            // ⇧⌘C is the text layer's: copy all text.
            "c" if !mods.shift => export::copy(root, tx),
            "s" if mods.shift => export::save_as(root, tx),
            "s" => export::save(root, tx),
            _ => return false,
        }
        return true;
    }
    if mods.alt || mods.ctrl {
        return false;
    }
    match key {
        "r" => {
            let next = panel::next_ratio(editor.style.ratio);
            update_style(root, tx, |style| style.ratio = next);
        }
        "[" | "]" => {
            let padding = panel::stepped_padding(editor.style.padding, key == "]");
            update_style(root, tx, |style| style.padding = padding);
        }
        _ => match panel::background_for_digit(key) {
            Some(background) => update_style(root, tx, |style| style.background = background),
            None => return false,
        },
    }
    true
}

/// The window's `on_close`: saves a style still waiting to be, and forgets
/// the editor; what its jobs bring back finds nothing and is dropped.
fn closed(root: &mut Root, tx: &mut Tx) {
    if let Some(key) = tx.window_key().map(str::to_owned) {
        let state = &mut root.windows.editor;
        let editor = state.editors.remove(&key);
        if state.color_panel.as_deref() == Some(key.as_str()) {
            state.color_panel = None;
        }
        if state.editors.is_empty() {
            state.history.clear();
            state.thumbs.clear();
            state.decoding.clear();
        }
        if let Some(editor) = editor
            && editor.unsaved != Unsaved::No
        {
            save_style(root, editor.style);
        }
    }
    windows::closed(root, tx);
}

fn view(root: &Root, cx: &mut Cx<Root>) -> El {
    let frame = window_frame().on_layout_tx(laid_out);
    let Some(editor) = cx
        .window_key()
        .and_then(|key| root.windows.editor.editors.get(key))
    else {
        return frame;
    };
    let rail = root.settings().editor_rail;
    let body = match editor.showing() {
        // No header yet, so the strip above the stage moves the window.
        Showing::Loading => row()
            .key("body")
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .child(stage::loading())
            .child(panel::empty())
            .child(drag_strip()),
        Showing::Failed => row()
            .key("body")
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .child(stage::failed())
            .child(drag_strip()),
        Showing::Subject(subject) => {
            let stage_size = stage_size(cx.window_size(), rail);
            let scale_factor = cx.env().scale;
            let placement = stage::place(stage_size, subject.size(&editor.style), scale_factor);
            let zoom = (placement.scale * scale_factor * 100.0).round();
            let header = row()
                .key("header")
                .h(TITLEBAR_HEIGHT)
                .w_full()
                .center()
                .window_drag()
                .child(label(subject.title(), TEXT_SM, MEDIUM, rgb(MUTED)).key("title"));
            let main = col()
                .key("main")
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .child(header)
                .child(stage::view(editor, &subject, placement))
                .child(export::footer(zoom));
            row()
                .key("body")
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .child(main)
                .child(panel::view(editor, &subject))
        }
    };
    let toggle_left = if rail {
        rail::RAIL_WIDTH + TOGGLE_GAP
    } else {
        TRAFFIC_LIGHT_INSET + TRAFFIC_LIGHTS_WIDTH + TOGGLE_GAP
    };
    let toggle = el()
        .key("rail-toggle-place")
        .absolute(toggle_left, (TITLEBAR_HEIGHT - TOOLBAR_TOGGLE_HEIGHT) / 2.0)
        .child(titlebar_toggle(
            "rail-toggle",
            "sidebar.left",
            "⌘B",
            "Recent captures",
            rail,
            toggle_rail,
        ));
    let content = row()
        .key("editor")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .children(rail.then(|| rail::view(root, editor)))
        .child(body)
        .child(toggle);
    let frame = frame.child(content);
    match &editor.toast {
        Some(shown) => frame.child(toast(shown.generation, shown.message.clone())),
        None => frame,
    }
}

/// The titlebar's height of the body, to move the window by, where no
/// header does.
fn drag_strip() -> El {
    el().key("drag-strip")
        .pin(Some(0.0), Some(0.0), Some(0.0), None)
        .h(TITLEBAR_HEIGHT)
        .window_drag()
}

#[cfg(test)]
mod tests;

//! The editor window on a `Fixture`: captures `a`, `b`, … of their own
//! widths and a recording in the history, each window driven by its key.

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use rune::{Mods, Runtime};

use super::*;
use crate::actions::Folder;
use crate::app::test::{Fixture, settle};
use crate::settings::{AspectRatio, BackgroundId};
use crate::shell::{FakeShell, ShellCall};
use crate::windows::test::{self, DT};

/// The recording in every test history: between `a` and `b`, as the
/// history is ordered by id.
pub(super) const MOVIE: &str = "am";
const MOVIE_PATH: &str = "/nonexistent/v.mov";

/// What `image` gives the capture `id`: `a` is 100 px wide, `b` 110, …
pub(super) fn width_of(id: &str) -> u32 {
    100 + 10 * u32::from(id.as_bytes()[0] - b'a')
}

pub(super) fn image(folder: &Path, id: &str) -> Capture {
    let path = folder.join(format!("{id}.png"));
    image::RgbaImage::from_pixel(width_of(id), 80, image::Rgba([20, 120, 220, 255]))
        .save(&path)
        .unwrap();
    Capture {
        id: id.into(),
        kind: CaptureKind::Image,
        path,
    }
}

pub(super) fn register(runtime: &mut Runtime<Root>, captures: Vec<Capture>) {
    // Their text is known already, so nothing asks Vision for it.
    let text = Arc::new(crate::preview::fixture_ocr().unwrap());
    runtime.update(move |root, _| {
        for capture in captures {
            actions::remember_text(root, &capture.id, text.clone());
            actions::register(root, capture);
        }
    });
}

/// The app with the images `ids` and a recording in its history.
pub(super) fn app(ids: &[&str]) -> (Runtime<Root>, Rc<FakeShell>) {
    let fixture = Fixture::new();
    let shell = fixture.shell.clone();
    let folder = fixture.data().join("shots");
    std::fs::create_dir_all(&folder).unwrap();
    let mut captures: Vec<Capture> = ids.iter().map(|id| image(&folder, id)).collect();
    captures.push(Capture {
        id: MOVIE.into(),
        kind: CaptureKind::Video,
        path: MOVIE_PATH.into(),
    });
    let mut runtime = fixture.runtime();
    register(&mut runtime, captures);
    (runtime, shell)
}

pub(super) fn key_of(id: &str) -> String {
    format!("{KEY_PREFIX}{id}")
}

/// Lets every job land and the window show what it brought, until a
/// frame starts nothing more: a loaded capture is shown by the window's
/// `poll`, and the frame that lays it out starts its render.
pub(super) fn sync(runtime: &mut Runtime<Root>, window: &str) {
    let mut quiet = 0;
    for _ in 0..20 {
        settle(runtime);
        if runtime
            .with_window(window, |window| window.frame(DT))
            .is_none()
        {
            return;
        }
        quiet = if runtime.state.jobs() == 0 {
            quiet + 1
        } else {
            0
        };
        if quiet == 2 {
            return;
        }
    }
    panic!("the {window} window keeps starting work");
}

/// Opens the editor on `id` and waits for its first raster.
pub(super) fn open_editor(runtime: &mut Runtime<Root>, id: &str) -> String {
    let (capture, window) = (id.to_owned(), key_of(id));
    runtime.update(move |root, tx| open(root, &capture, tx));
    sync(runtime, &window);
    window
}

pub(super) fn editor<'a>(runtime: &'a Runtime<Root>, window: &str) -> &'a Editor {
    &runtime.state.windows.editor.editors[window]
}

pub(super) fn style(runtime: &Runtime<Root>, window: &str) -> EditorStyle {
    editor(runtime, window).style.clone()
}

/// The capture a window shows and its image's width.
pub(super) fn shown(runtime: &Runtime<Root>, window: &str) -> (String, u32) {
    let editor = editor(runtime, window);
    let width = match &editor.content {
        Content::Ready { source, .. } => source.width(),
        Content::Loading | Content::Failed => 0,
    };
    (editor.id.clone(), width)
}

pub(super) fn toast_text(runtime: &Runtime<Root>, window: &str) -> Option<String> {
    editor(runtime, window)
        .toast
        .as_ref()
        .map(|toast| toast.message.clone())
}

pub(super) fn character(text: &str) -> Key {
    Key::Text(text.into())
}

pub(super) fn command() -> Mods {
    Mods {
        cmd: true,
        ..Mods::default()
    }
}

/// Presses each key in turn, unmodified.
pub(super) fn keys(runtime: &mut Runtime<Root>, window: &str, pressed: &str) {
    for key in pressed.split(' ') {
        test::press(runtime, window, character(key), Mods::default());
    }
}

/// A key, then everything it started and what the window shows of it.
pub(super) fn press(runtime: &mut Runtime<Root>, window: &str, key: Key, mods: Mods) {
    test::press(runtime, window, key, mods);
    sync(runtime, window);
}

pub(super) fn click(runtime: &mut Runtime<Root>, window: &str, element: &str) {
    test::click(runtime, window, element);
    sync(runtime, window);
}

pub(super) fn contains(outer: [f32; 4], inner: [f32; 4]) -> bool {
    outer[0] <= inner[0]
        && inner[0] + inner[2] <= outer[0] + outer[2]
        && outer[1] <= inner[1]
        && inner[1] + inner[3] <= outer[1] + outer[3]
}

pub(super) fn open_windows(runtime: &Runtime<Root>) -> usize {
    runtime.state.windows.editor.editors.len()
}

#[test]
fn digits_ratio_and_brackets_edit_the_style() {
    let (mut runtime, _) = app(&["a"]);
    let window = open_editor(&mut runtime, "a");
    keys(&mut runtime, &window, "2");
    assert_eq!(style(&runtime, &window).background, BackgroundId::Cool);
    keys(&mut runtime, &window, "0");
    assert_eq!(style(&runtime, &window).background, BackgroundId::Custom);
    keys(&mut runtime, &window, "9");
    assert_eq!(style(&runtime, &window).background, BackgroundId::None);

    keys(&mut runtime, &window, "r");
    assert_eq!(style(&runtime, &window).ratio, AspectRatio::R16x9);
    keys(&mut runtime, &window, "r r r r");
    assert_eq!(style(&runtime, &window).ratio, AspectRatio::Auto);

    keys(&mut runtime, &window, "[");
    assert_eq!(style(&runtime, &window).padding, 32.0);
    keys(&mut runtime, &window, "] ] ]");
    assert_eq!(style(&runtime, &window).padding, 44.0);
    let padding = |runtime: &mut Runtime<Root>, padding: f64| {
        let editors = &mut runtime.state.windows.editor.editors;
        editors.get_mut(&key_of("a")).unwrap().style.padding = padding;
    };
    padding(&mut runtime, 98.0);
    keys(&mut runtime, &window, "]");
    assert_eq!(style(&runtime, &window).padding, 100.0);
    padding(&mut runtime, 2.0);
    keys(&mut runtime, &window, "[");
    assert_eq!(style(&runtime, &window).padding, 0.0);

    // Other modifiers are not shortcuts.
    let alt = Mods {
        alt: true,
        ..Mods::default()
    };
    test::press(&mut runtime, &window, character("2"), alt);
    assert_eq!(style(&runtime, &window).background, BackgroundId::None);
}

#[test]
fn the_panel_edits_the_style() {
    let (mut runtime, _) = app(&["a"]);
    let window = open_editor(&mut runtime, "a");

    // The fourth swatch is Morning, the third ratio 4:3.
    click(&mut runtime, &window, "swatch-3");
    assert_eq!(style(&runtime, &window).background, BackgroundId::Morning);
    assert!(test::is(&mut runtime, &window, "swatch-3", "checked"));
    click(&mut runtime, &window, "ratio/segment-2");
    assert_eq!(style(&runtime, &window).ratio, AspectRatio::R4x3);

    // A press on a slider's track sets the value under the pointer.
    let [x, y, width, height] = test::rect(&mut runtime, &window, "shadow");
    let at = (x + width / 2.0, y + height / 2.0);
    test::window(&mut runtime, &window, |window| {
        window.pointer_move(at.0, at.1);
        window.pointer_down(at.0, at.1);
        window.pointer_up(at.0, at.1);
        window.frame(DT);
    });
    assert_eq!(style(&runtime, &window).shadow, 50.0);

    // What the colour panel reports becomes the custom background of the
    // window it was opened for.
    let key = window.clone();
    runtime.update(move |root, _| {
        panel::color_picked(root, &key, "#445566".into());
        assert_ne!(
            root.windows.editor.editors[&key].style.custom_color,
            "#445566"
        );
        root.windows.editor.color_panel = Some(key.clone());
        panel::color_picked(root, &key, "#112233".into());
    });
    let style = style(&runtime, &window);
    assert_eq!(style.background, BackgroundId::Custom);
    assert_eq!(style.custom_color, "#112233");

    // The panel outlives the window: it reports to no one, and not to the
    // window that opens under the same key next.
    assert!(runtime.request_close_window(&window));
    settle(&mut runtime);
    assert_eq!(runtime.state.windows.editor.color_panel, None);
    let reopened = open_editor(&mut runtime, "a");
    assert_eq!(reopened, window);
    let key = window.clone();
    runtime.update(move |root, _| panel::color_picked(root, &key, "#000000".into()));
    assert_eq!(self::style(&runtime, &window).custom_color, "#112233");
}

#[test]
fn escape_closes_the_window() {
    let (mut runtime, _) = app(&["a"]);
    let window = open_editor(&mut runtime, "a");
    test::press(&mut runtime, &window, Key::Escape, Mods::default());
    assert!(runtime.with_window(&window, |_| ()).is_none());
    assert_eq!(open_windows(&runtime), 0);
    assert!(!windows::is_open(&runtime.state, &window));
}

#[test]
fn command_c_copies_the_image() {
    let (mut runtime, shell) = app(&["a"]);
    let window = open_editor(&mut runtime, "a");
    press(&mut runtime, &window, character("c"), command());
    let calls = shell.calls();
    assert!(
        matches!(&calls[..], [ShellCall::CopyPng(bytes)] if *bytes > 0),
        "{calls:?}"
    );
    assert_eq!(
        toast_text(&runtime, &window).as_deref(),
        Some("Image copied")
    );
    assert!(test::presented(&mut runtime, &window, "toast-1").is_some());

    // The toast leaves by itself.
    test::run(&mut runtime, &window, TOAST_VISIBLE.as_secs_f64() + 0.1);
    assert_eq!(toast_text(&runtime, &window), None);
    test::run(&mut runtime, &window, 0.5);
    assert!(test::presented(&mut runtime, &window, "toast-1").is_none());

    // The Copy button does the same, with a toast of its own.
    click(&mut runtime, &window, "copy");
    assert_eq!(shell.calls().len(), 2);
    assert!(test::presented(&mut runtime, &window, "toast-2").is_some());
}

#[test]
fn command_s_saves_to_the_images_folder() {
    let (mut runtime, shell) = app(&["a"]);
    let window = open_editor(&mut runtime, "a");
    press(&mut runtime, &window, character("s"), command());

    let folder = actions::folder(&runtime.state, Folder::Images);
    let saved: Vec<_> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(saved.len(), 1, "{saved:?}");
    let name = saved[0].file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.starts_with("ss ") && name.ends_with(".png"), "{name}");
    // The composition, not the capture: the padding is around it.
    let (width, height) = image::image_dimensions(&saved[0]).unwrap();
    assert!(width > width_of("a") && height > 80, "{width} × {height}");
    let toast = toast_text(&runtime, &window).unwrap();
    assert!(
        toast.starts_with("Saved to ") && toast.ends_with(&name),
        "{toast}"
    );
    // Saving leaves the clipboard alone, and a single capture is already
    // in the history.
    assert_eq!(shell.calls(), []);
    assert_eq!(actions::history(&runtime.state).len(), 2);
}

#[test]
fn save_as_writes_a_png_where_the_panel_says() {
    let (mut runtime, _) = app(&["a"]);
    let window = open_editor(&mut runtime, "a");
    let shift_command = Mods {
        shift: true,
        ..command()
    };
    let folder = actions::folder(&runtime.state, Folder::Images);

    test::press(&mut runtime, &window, character("s"), shift_command);
    test::window(&mut runtime, &window, |window| {
        let (_, options) = window.file_dialog().expect("the save panel is open");
        assert_eq!(options.directory.as_deref(), Some(folder.as_path()));
        let name = options.file_name.clone().unwrap();
        assert!(name.starts_with("ss ") && name.ends_with(".png"), "{name}");
        // Cancelled: nothing is written.
        window.resolve_file_dialog(None).unwrap();
        window.frame(DT);
    });
    sync(&mut runtime, &window);
    assert_eq!(toast_text(&runtime, &window), None);

    let target = folder.join("chosen");
    test::press(&mut runtime, &window, character("s"), shift_command);
    let chosen = target.clone();
    test::window(&mut runtime, &window, |window| {
        window.resolve_file_dialog(Some(chosen)).unwrap();
        window.frame(DT);
    });
    sync(&mut runtime, &window);
    assert!(target.with_extension("png").is_file());
    let toast = toast_text(&runtime, &window).unwrap();
    assert!(toast.ends_with("chosen.png"), "{toast}");
}

#[test]
fn double_clicking_the_backdrop_copies_and_closes() {
    let (mut runtime, shell) = app(&["a"]);
    let window = open_editor(&mut runtime, "a");
    let double_click = |runtime: &mut Runtime<Root>, x: f32, y: f32| {
        runtime.with_window(&key_of("a"), |window| {
            window.pointer_move(x, y);
            for _ in 0..2 {
                window.pointer_down(x, y);
                window.pointer_up(x, y);
            }
            window.frame(DT);
        });
        settle(runtime);
    };

    // On the image: nothing.
    let [x, y, width, height] = test::rect(&mut runtime, &window, "composition");
    double_click(&mut runtime, x + width / 2.0, y + height / 2.0);
    assert_eq!(shell.calls(), []);
    assert_eq!(open_windows(&runtime), 1);

    // Beside it: the image is copied and the window goes.
    let [stage_x, stage_y, ..] = test::rect(&mut runtime, &window, "stage");
    double_click(&mut runtime, stage_x + 8.0, stage_y + 8.0);
    let calls = shell.calls();
    assert!(matches!(&calls[..], [ShellCall::CopyPng(_)]), "{calls:?}");
    assert_eq!(open_windows(&runtime), 0);
    assert!(runtime.with_window(&window, |_| ()).is_none());
}

#[test]
fn style_changes_persist_400ms_after_the_last_one() {
    let (mut runtime, _) = app(&["a"]);
    let window = open_editor(&mut runtime, "a");
    let saved = |runtime: &Runtime<Root>| runtime.state.settings().editor.padding;
    let before = saved(&runtime);

    keys(&mut runtime, &window, "]");
    test::run(&mut runtime, &window, 0.3);
    keys(&mut runtime, &window, "]");
    test::run(&mut runtime, &window, 0.3);
    assert_eq!(
        saved(&runtime),
        before,
        "still within 400 ms of the last change"
    );
    test::run(&mut runtime, &window, 0.15);
    assert_eq!(saved(&runtime), before + 8.0);
    assert_eq!(saved(&runtime), style(&runtime, &window).padding);
}

#[test]
fn closing_saves_a_style_still_waiting() {
    let (mut runtime, _) = app(&["a"]);
    let window = open_editor(&mut runtime, "a");
    keys(&mut runtime, &window, "2");
    assert_eq!(
        runtime.state.settings().editor.background,
        BackgroundId::Sky
    );
    assert!(runtime.request_close_window(&window));
    settle(&mut runtime);
    assert_eq!(
        runtime.state.settings().editor.background,
        BackgroundId::Cool
    );
}

#[test]
fn one_window_per_capture() {
    let (mut runtime, _) = app(&["a", "b"]);
    let first = open_editor(&mut runtime, "a");
    let again = open_editor(&mut runtime, "a");
    let other = open_editor(&mut runtime, "b");
    assert_eq!(first, again);
    assert_ne!(first, other);
    assert_eq!(open_windows(&runtime), 2);
    // Opening it again started nothing: the capture was not reloaded.
    assert_eq!(editor(&runtime, &first).raster.renders, 1);
    assert_eq!(shown(&runtime, &first), ("a".into(), 100));
    assert_eq!(shown(&runtime, &other), ("b".into(), 110));
}

#[test]
fn a_capture_that_is_gone_says_so() {
    let (mut runtime, shell) = app(&["a"]);
    // One whose file was deleted, and one the history never had.
    register(
        &mut runtime,
        vec![Capture {
            id: "b".into(),
            kind: CaptureKind::Image,
            path: "/nonexistent/b.png".into(),
        }],
    );
    for id in ["b", "zz"] {
        let window = open_editor(&mut runtime, id);
        assert!(matches!(editor(&runtime, &window).content, Content::Failed));
        assert!(test::presented(&mut runtime, &window, "stage-failed").is_some());
        assert!(test::presented(&mut runtime, &window, "panel").is_none());
        // There is nothing to copy or save.
        press(&mut runtime, &window, character("c"), command());
        press(&mut runtime, &window, character("s"), command());
        assert_eq!(toast_text(&runtime, &window), None);
    }
    assert_eq!(shell.calls(), []);
    assert_eq!(runtime.state.jobs(), 0);
}

#[test]
fn a_capture_shimmers_until_it_is_loaded() {
    let (mut runtime, _) = app(&["a"]);
    runtime.update(|root, tx| open(root, "a", tx));
    let window = key_of("a");
    // The job has not landed: the window is up, loading.
    test::run(&mut runtime, &window, DT);
    assert!(matches!(
        editor(&runtime, &window).content,
        Content::Loading
    ));
    assert!(test::presented(&mut runtime, &window, "stage-loading").is_some());
    assert!(test::presented(&mut runtime, &window, "composition").is_none());

    sync(&mut runtime, &window);
    assert_eq!(shown(&runtime, &window), ("a".into(), 100));
    assert!(test::presented(&mut runtime, &window, "stage-loading").is_none());
    assert!(editor(&runtime, &window).raster.drawn);
    assert_eq!(test::says(&mut runtime, &window, "title"), ["100 × 80"]);
}

#[test]
fn changes_during_a_render_cost_one_more_render() {
    let (mut runtime, _) = app(&["a"]);
    let window = open_editor(&mut runtime, "a");
    assert_eq!(editor(&runtime, &window).raster.renders, 1);

    // A slider's drag: many changes before the first render is back.
    let key = window.clone();
    runtime.update(move |root, _| {
        for padding in 40..60 {
            update_style_of(root, &key, |style| style.padding = f64::from(padding));
        }
        assert_eq!(root.jobs(), 1, "one render at a time");
    });
    assert_eq!(editor(&runtime, &window).raster.renders, 2);
    sync(&mut runtime, &window);
    // The first change, then where the drag ended.
    assert_eq!(editor(&runtime, &window).raster.renders, 3);

    // Nothing changed: nothing is rendered.
    let key = window.clone();
    runtime.update(move |root, _| {
        update_style_of(root, &key, |style| style.padding = 59.0);
        stage::refresh(root, &key);
    });
    sync(&mut runtime, &window);
    assert_eq!(editor(&runtime, &window).raster.renders, 3);
}

#[test]
fn closing_during_a_load_or_a_render_drops_what_comes_back() {
    let (mut runtime, _) = app(&["a"]);
    // While the capture loads.
    runtime.update(|root, tx| open(root, "a", tx));
    let window = key_of("a");
    assert!(runtime.state.jobs() > 0, "the capture is loading");
    test::run(&mut runtime, &window, DT);
    assert!(runtime.request_close_window(&window));
    settle(&mut runtime);
    assert_eq!(open_windows(&runtime), 0);
    assert!(runtime.state.windows.editor.thumbs.is_empty());

    // While a render is in flight.
    let window = open_editor(&mut runtime, "a");
    let key = window.clone();
    runtime.update(move |root, _| {
        update_style_of(root, &key, |style| style.padding = 80.0);
        assert_eq!(root.jobs(), 1);
    });
    assert!(runtime.request_close_window(&window));
    settle(&mut runtime);
    assert_eq!(open_windows(&runtime), 0);

    // The window opens again on the same key, with nothing left over.
    let window = open_editor(&mut runtime, "a");
    assert_eq!(shown(&runtime, &window), ("a".into(), 100));
    assert_eq!(editor(&runtime, &window).raster.renders, 1);
    // The style it was closed with was saved, and is the new window's.
    assert_eq!(style(&runtime, &window).padding, 80.0);
}

#[test]
fn the_rail_is_96pt_and_shrinks_the_stage() {
    let (mut runtime, _) = app(&["a", "b"]);
    let window = open_editor(&mut runtime, "a");
    let rail = test::rect(&mut runtime, &window, "rail");
    assert_eq!((rail[0], rail[2]), (0.0, 96.0), "the rail shows by default");
    let stage = test::rect(&mut runtime, &window, "stage");
    assert_eq!((stage[0], stage[2]), (96.0, 1240.0 - 300.0 - 96.0));
    // The composition is centred on what is left.
    let composition = test::rect(&mut runtime, &window, "composition");
    let centre = composition[0] + composition[2] / 2.0;
    assert!(
        (centre - (96.0 + 844.0 / 2.0)).abs() <= 0.5,
        "{composition:?}"
    );
    let rendered_with_the_rail = editor(&runtime, &window).raster.renders;

    press(&mut runtime, &window, character("b"), command());
    assert!(test::presented(&mut runtime, &window, "rail").is_none());
    assert_eq!(test::rect(&mut runtime, &window, "stage")[2], 940.0);
    assert!(!runtime.state.settings().editor_rail);
    // The toggle moves next to the traffic lights.
    assert!(test::rect(&mut runtime, &window, "rail-toggle")[0] >= 78.0);
    // This small capture is shown at its own size either way.
    assert_eq!(
        editor(&runtime, &window).raster.renders,
        rendered_with_the_rail
    );

    click(&mut runtime, &window, "rail-toggle");
    assert_eq!(test::rect(&mut runtime, &window, "rail")[2], 96.0);
    assert!(runtime.state.settings().editor_rail);
}

#[test]
fn the_open_capture_has_the_selection_ring() {
    let (mut runtime, _) = app(&["a", "b", "c"]);
    let window = open_editor(&mut runtime, "a");
    let ring = test::rect(&mut runtime, &window, "rail-selected");
    assert!(contains(
        test::rect(&mut runtime, &window, "rail-item-a"),
        ring
    ));
    assert!(!contains(
        test::rect(&mut runtime, &window, "rail-item-b"),
        ring
    ));
    // Newest first: b above the recording above a.
    let mut top = |element: &str| test::rect(&mut runtime, &window, element)[1];
    assert!(top("rail-item-c") < top("rail-item-b"));
    assert!(top("rail-item-b") < top("rail-item-am"));
    assert!(top("rail-item-am") < top("rail-item-a"));
}

#[test]
fn clicking_the_rail_switches_captures() {
    let (mut runtime, shell) = app(&["a", "b"]);
    let window = open_editor(&mut runtime, "a");
    keys(&mut runtime, &window, "2");

    click(&mut runtime, &window, "rail-item-b");
    assert_eq!(shown(&runtime, &window), ("b".into(), 110));
    // The style carries over.
    assert_eq!(style(&runtime, &window).background, BackgroundId::Cool);
    assert!(editor(&runtime, &window).raster.drawn);
    let ring = test::rect(&mut runtime, &window, "rail-selected");
    assert!(contains(
        test::rect(&mut runtime, &window, "rail-item-b"),
        ring
    ));
    // The capture it shows already: nothing is loaded again.
    let renders = editor(&runtime, &window).raster.renders;
    click(&mut runtime, &window, "rail-item-b");
    assert_eq!(editor(&runtime, &window).raster.renders, renders);

    // A recording opens like the preview card opens it.
    click(&mut runtime, &window, "rail-item-am");
    assert_eq!(shell.calls(), [ShellCall::Reveal(MOVIE_PATH.into())]);
    assert_eq!(shown(&runtime, &window).0, "b");

    // And back.
    click(&mut runtime, &window, "rail-item-a");
    assert_eq!(shown(&runtime, &window).0, "a");
}

#[test]
fn the_rail_keeps_one_window_per_capture() {
    let (mut runtime, _) = app(&["a", "b", "c"]);
    let first = open_editor(&mut runtime, "a");
    let second = open_editor(&mut runtime, "b");

    // b is open elsewhere: this window stays on a. (That window comes
    // forward, which a headless run cannot see.)
    click(&mut runtime, &first, "rail-item-b");
    assert_eq!(shown(&runtime, &first).0, "a");
    assert_eq!(shown(&runtime, &second).0, "b");

    // Switching hands the capture over: c is this window now, and a
    // opens a new one.
    click(&mut runtime, &first, "rail-item-c");
    assert_eq!(shown(&runtime, &first), ("c".into(), 120));
    runtime.update(|root, tx| open(root, "c", tx));
    settle(&mut runtime);
    assert_eq!(open_windows(&runtime), 2);
    runtime.update(|root, tx| open(root, "a", tx));
    let third = "editor:a#2";
    sync(&mut runtime, third);
    assert_eq!(open_windows(&runtime), 3);
    assert_eq!(shown(&runtime, third), ("a".into(), 100));
    assert_eq!(shown(&runtime, &first).0, "c");
}

#[test]
fn rail_thumbnails_are_decoded_a_few_at_a_time() {
    let ids = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l"];
    let (mut runtime, _) = app(&ids);
    runtime.update(|root, tx| open(root, "a", tx));
    // The capture itself, and four thumbnails: the rest wait their turn.
    let jobs = runtime.state.jobs();
    assert!((1..=5).contains(&jobs), "{jobs} jobs at once");

    let window = key_of("a");
    sync(&mut runtime, &window);
    let state = &runtime.state.windows.editor;
    assert_eq!(state.thumbs.len(), ids.len() + 1);
    assert!(
        ids.iter()
            .all(|id| matches!(state.thumbs[*id], rail::Thumb::Ready { .. })),
        "every thumbnail arrives in the end"
    );
}

#[test]
fn a_capture_that_lands_late_is_not_shown() {
    let (mut runtime, _) = app(&["a", "b"]);
    let window = open_editor(&mut runtime, "a");
    // To b and back before b has loaded.
    let key = window.clone();
    runtime.update(move |root, tx| {
        show_capture(root, &key, "b", tx);
        show_capture(root, &key, "a", tx);
    });
    sync(&mut runtime, &window);
    assert_eq!(shown(&runtime, &window), ("a".into(), 100));
    assert!(editor(&runtime, &window).raster.drawn);
}

#[test]
fn new_captures_appear_at_the_top_of_open_rails() {
    let (mut runtime, _) = app(&["a", "b"]);
    let window = open_editor(&mut runtime, "a");
    assert!(test::presented(&mut runtime, &window, "rail-item-d").is_none());

    let folder = runtime.state.windows.editor.history[0]
        .path
        .parent()
        .unwrap()
        .to_owned();
    let capture = image(&folder, "d");
    register(&mut runtime, vec![capture]);
    runtime.update(history_changed);
    sync(&mut runtime, &window);
    let top = test::rect(&mut runtime, &window, "rail-item-d")[1];
    assert!(top < test::rect(&mut runtime, &window, "rail-item-b")[1]);
    assert!(matches!(
        runtime.state.windows.editor.thumbs["d"],
        rail::Thumb::Ready { .. }
    ));
    // The recording's file is gone: it keeps its placeholder.
    assert!(matches!(
        runtime.state.windows.editor.thumbs[MOVIE],
        rail::Thumb::Failed
    ));

    // With no editor open there is no rail to keep.
    assert!(runtime.request_close_window(&window));
    settle(&mut runtime);
    runtime.update(history_changed);
    assert!(runtime.state.windows.editor.history.is_empty());
    assert_eq!(runtime.state.jobs(), 0);
}

#[test]
fn footer_buttons_are_spaced() {
    let (mut runtime, _) = app(&["a"]);
    let window = open_editor(&mut runtime, "a");
    let copy = test::rect(&mut runtime, &window, "copy");
    let save = test::rect(&mut runtime, &window, "save");
    assert!(save[0] - (copy[0] + copy[2]) >= 7.9, "{copy:?} {save:?}");
    // The footer says what the composition is scaled by on screen.
    assert_eq!(
        test::says(&mut runtime, &window, "zoom"),
        ["Double-click the background to copy & close · 200%"]
    );
}

#[test]
fn editor_window_is_centred_and_bounded() {
    use crate::displays::Rect;
    assert_eq!(
        editor_frame(Rect::new(0.0, 33.0, 1512.0, 856.0)),
        Rect::new(136.0, 73.0, 1240.0, 776.0)
    );
    assert_eq!(
        editor_frame(Rect::new(-1000.0, 0.0, 1000.0, 700.0)),
        Rect::new(-960.0, 40.0, 920.0, 620.0)
    );
}

#[test]
fn the_preview_fixture_shows_what_its_flags_ask_for() {
    let open_preview = |options: Options| {
        let mut runtime = Fixture::new().runtime();
        runtime.update(move |root, tx| {
            let spec = preview(root, &options).unwrap();
            tx.open_shared_window(spec);
        });
        let window = key_of("preview");
        // Nothing is waited for: the first frame is the whole window.
        test::run(&mut runtime, &window, DT);
        assert_eq!(runtime.state.jobs(), 0);
        (runtime, window)
    };

    let (mut runtime, window) = open_preview(Options {
        background: Some("none".into()),
        ratio: Some("16:9".into()),
        ..Options::none()
    });
    let style = style(&runtime, &window);
    assert_eq!(style.background, BackgroundId::None);
    assert_eq!(style.ratio, AspectRatio::R16x9);
    assert!(editor(&runtime, &window).raster.drawn);
    assert!(test::presented(&mut runtime, &window, "rail").is_none());
    assert!(test::presented(&mut runtime, &window, "composition").is_some());

    let (mut runtime, window) = open_preview(Options {
        loading: true,
        ..Options::none()
    });
    assert!(test::presented(&mut runtime, &window, "stage-loading").is_some());

    let (mut runtime, window) = open_preview(Options {
        load_failed: true,
        ..Options::none()
    });
    assert!(test::presented(&mut runtime, &window, "stage-failed").is_some());
}

#[test]
fn the_preview_fixture_has_a_rail_of_thumbnails() {
    let mut runtime = Fixture::new().runtime();
    let options = Options {
        rail: true,
        ..Options::none()
    };
    runtime.update(move |root, tx| {
        let spec = preview(root, &options).unwrap();
        tx.open_shared_window(spec);
    });
    assert_eq!(runtime.state.jobs(), 0);
    let state = &runtime.state.windows.editor;
    assert_eq!(state.history.len(), 9);
    assert_eq!(state.thumbs.len(), 9);
    let window = state.editors.keys().next().unwrap().clone();
    test::run(&mut runtime, &window, DT);
    assert_eq!(test::rect(&mut runtime, &window, "rail")[2], 96.0);
    assert!(test::presented(&mut runtime, &window, "rail-group-Today").is_some());
}

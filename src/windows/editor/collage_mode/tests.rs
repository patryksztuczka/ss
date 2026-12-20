//! Collage mode on a `Fixture`, over the editor's test history: captures
//! `a`, `b`, … (100, 110, … px wide, all landscape) and a recording.

use rune::{Cursor, Key, KeyEvent, Mods, PhysicalInput, Runtime};

use super::super::tests::{
    MOVIE, app, character, click, command, contains, editor, image, key_of, keys, open_editor,
    press, register, shown, style, sync, toast_text,
};
use super::*;
use crate::actions;
use crate::app::test::Fixture;
use crate::compose::collage::Focus;
use crate::preview::Options;
use crate::settings::BackgroundId;
use crate::shell::ShellCall;
use crate::windows::test::{self, DT};

fn hold(runtime: &mut Runtime<Root>, window: &str, mods: Mods) {
    test::window(runtime, window, |window| {
        window.physical_input(PhysicalInput::Modifiers(mods));
    });
}

/// A ⌘-click on `element`, then everything it started.
fn command_click(runtime: &mut Runtime<Root>, window: &str, element: &str) {
    hold(runtime, window, command());
    click(runtime, window, element);
    hold(runtime, window, Mods::default());
}

fn picked(runtime: &Runtime<Root>, window: &str) -> Vec<String> {
    editor(runtime, window).picks.picked().to_vec()
}

fn cells(runtime: &Runtime<Root>, window: &str) -> Vec<String> {
    editor(runtime, window).picks.cells().to_vec()
}

fn arrangement(runtime: &Runtime<Root>, window: &str) -> Option<Collage> {
    editor(runtime, window).collage.arrangement.clone()
}

fn preset(runtime: &Runtime<Root>, window: &str) -> Option<Preset> {
    arrangement(runtime, window).map(|collage| collage.preset)
}

fn title(runtime: &mut Runtime<Root>, window: &str) -> Vec<String> {
    test::says(runtime, window, "title")
}

fn centre(runtime: &mut Runtime<Root>, window: &str, element: &str) -> (f32, f32) {
    let [x, y, width, height] = test::rect(runtime, window, element);
    (x + width / 2.0, y + height / 2.0)
}

/// Whether `element` is drawn around the point.
fn around(runtime: &mut Runtime<Root>, window: &str, element: &str, (x, y): (f32, f32)) -> bool {
    contains(test::rect(runtime, window, element), [x, y, 0.0, 0.0])
}

fn pointer_down(runtime: &mut Runtime<Root>, window: &str, (x, y): (f32, f32)) {
    test::window(runtime, window, |window| {
        window.pointer_move(x, y);
        window.pointer_down(x, y);
        window.frame(DT);
    });
}

fn pointer_to(runtime: &mut Runtime<Root>, window: &str, (x, y): (f32, f32)) {
    test::window(runtime, window, |window| {
        window.pointer_move(x, y);
        window.frame(DT);
    });
}

fn pointer_up(runtime: &mut Runtime<Root>, window: &str, (x, y): (f32, f32)) {
    test::window(runtime, window, |window| {
        window.pointer_up(x, y);
        window.frame(DT);
    });
    sync(runtime, window);
}

fn cursor(runtime: &mut Runtime<Root>, window: &str) -> Cursor {
    test::window(runtime, window, |window| window.cursor())
}

#[test]
fn command_click_builds_a_numbered_collage_of_up_to_four() {
    let (mut runtime, _) = app(&["a", "b", "c", "d", "e"]);
    let window = open_editor(&mut runtime, "a");
    command_click(&mut runtime, &window, "rail-item-b");
    assert_eq!(picked(&runtime, &window), ["a", "b"]);
    assert!(
        test::presented(&mut runtime, &window, "collage-cell-1").is_some(),
        "the stage shows the collage"
    );
    assert_eq!(title(&mut runtime, &window), ["Collage · 2 captures"]);
    assert!(editor(&runtime, &window).raster.drawn);
    // The window still answers for the capture it opened on.
    assert_eq!(shown(&runtime, &window).0, "a");
    for (badge, item) in [
        ("rail-badge-1", "rail-item-a"),
        ("rail-badge-2", "rail-item-b"),
    ] {
        let badge = centre(&mut runtime, &window, badge);
        assert!(around(&mut runtime, &window, item, badge), "{item}");
    }
    // The layout picker offers the two-capture layouts, above the rest.
    let side = test::rect(&mut runtime, &window, "layout-side");
    assert!(test::presented(&mut runtime, &window, "layout-stacked").is_some());
    assert!(side[1] < test::rect(&mut runtime, &window, "swatch-0")[1]);
    // A collage's cards each have their own edge colour, and no text.
    assert!(test::presented(&mut runtime, &window, "edge-color").is_none());

    command_click(&mut runtime, &window, "rail-item-d");
    command_click(&mut runtime, &window, "rail-item-c");
    assert_eq!(picked(&runtime, &window), ["a", "b", "d", "c"]);
    let badge = centre(&mut runtime, &window, "rail-badge-3");
    assert!(around(&mut runtime, &window, "rail-item-d", badge));
    assert_eq!(title(&mut runtime, &window), ["Collage · 4 captures"]);

    command_click(&mut runtime, &window, "rail-item-e");
    assert_eq!(picked(&runtime, &window).len(), 4);
    assert_eq!(
        toast_text(&runtime, &window).as_deref(),
        Some("Up to 4 captures")
    );

    command_click(&mut runtime, &window, &format!("rail-item-{MOVIE}"));
    assert_eq!(picked(&runtime, &window).len(), 4, "recordings can't join");
    assert_eq!(
        toast_text(&runtime, &window).as_deref(),
        Some("Only screenshots can join a collage")
    );
}

#[test]
fn every_way_out_of_a_collage() {
    let (mut runtime, _) = app(&["a", "b", "c"]);
    let window = open_editor(&mut runtime, "a");

    // Esc goes back to the first capture picked and keeps the window. Its
    // image is the collage's: nothing is read again.
    command_click(&mut runtime, &window, "rail-item-c");
    command_click(&mut runtime, &window, "rail-item-b");
    test::window(&mut runtime, &window, |window| {
        window.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        window.frame(DT);
    });
    assert_eq!(shown(&runtime, &window), ("a".into(), 100));
    assert_eq!(picked(&runtime, &window), ["a"]);
    sync(&mut runtime, &window);
    assert_eq!(title(&mut runtime, &window), ["100 × 80"]);
    assert!(test::presented(&mut runtime, &window, "collage-layer").is_none());
    assert!(test::presented(&mut runtime, &window, "panel-layout").is_none());
    assert!(editor(&runtime, &window).raster.drawn);

    // A plain click shows that capture alone.
    command_click(&mut runtime, &window, "rail-item-b");
    click(&mut runtime, &window, "rail-item-c");
    assert_eq!(shown(&runtime, &window), ("c".into(), 120));
    assert_eq!(picked(&runtime, &window), ["c"]);

    // ⌘-clicking until one is left.
    command_click(&mut runtime, &window, "rail-item-a");
    command_click(&mut runtime, &window, "rail-item-b");
    command_click(&mut runtime, &window, "rail-item-c");
    assert_eq!(picked(&runtime, &window), ["a", "b"]);
    command_click(&mut runtime, &window, "rail-item-a");
    assert_eq!(shown(&runtime, &window), ("b".into(), 110));
    // The last one stays.
    command_click(&mut runtime, &window, "rail-item-b");
    assert_eq!(picked(&runtime, &window), ["b"]);
    assert_eq!(shown(&runtime, &window), ("b".into(), 110));
    // Nothing of the collage is left behind.
    assert!(editor(&runtime, &window).collage.members.is_empty());
    assert_eq!(runtime.state.jobs(), 0);
}

#[test]
fn layouts_follow_the_count_and_r_cycles_them() {
    let (mut runtime, _) = app(&["a", "b", "c"]);
    let window = open_editor(&mut runtime, "a");
    command_click(&mut runtime, &window, "rail-item-b");
    // Landscape captures start stacked.
    assert_eq!(preset(&runtime, &window), Some(Preset::Stacked));
    assert!(test::is(&mut runtime, &window, "layout-stacked", "checked"));
    let ratio = style(&runtime, &window).ratio;
    keys(&mut runtime, &window, "r");
    assert_eq!(preset(&runtime, &window), Some(Preset::SideBySide));
    assert_eq!(
        style(&runtime, &window).ratio,
        ratio,
        "R no longer changes the size"
    );
    click(&mut runtime, &window, "layout-stacked");
    assert_eq!(preset(&runtime, &window), Some(Preset::Stacked));

    // A third capture starts again from the default for three.
    command_click(&mut runtime, &window, "rail-item-c");
    assert_eq!(preset(&runtime, &window), Some(Preset::LargeLeft));
    assert!(test::presented(&mut runtime, &window, "layout-row").is_some());
    assert!(test::presented(&mut runtime, &window, "layout-stacked").is_none());
    keys(&mut runtime, &window, "r r");
    assert_eq!(preset(&runtime, &window), Some(Preset::Row));
    sync(&mut runtime, &window);
    assert!(test::is(&mut runtime, &window, "layout-row", "checked"));
    // Three in a row: the cards sit side by side.
    let first = test::rect(&mut runtime, &window, "collage-cell-0");
    let last = test::rect(&mut runtime, &window, "collage-cell-2");
    assert!(first[0] + first[2] < last[0], "{first:?} {last:?}");
    assert_eq!(first[1], last[1]);
}

#[test]
fn dragging_on_the_stage_swaps_and_splits() {
    let (mut runtime, shell) = app(&["a", "b"]);
    let window = open_editor(&mut runtime, "a");
    command_click(&mut runtime, &window, "rail-item-b");
    assert_eq!(cells(&runtime, &window), ["a", "b"]);

    let from = centre(&mut runtime, &window, "collage-cell-0");
    let to = centre(&mut runtime, &window, "collage-cell-1");
    pointer_to(&mut runtime, &window, from);
    assert_eq!(cursor(&mut runtime, &window), Cursor::Grab);
    pointer_down(&mut runtime, &window, from);
    assert_eq!(cursor(&mut runtime, &window), Cursor::Grabbing);
    assert!(test::presented(&mut runtime, &window, TARGET).is_none());
    pointer_to(&mut runtime, &window, to);
    // The cell it would land in is outlined and the one carried is veiled.
    assert!(around(&mut runtime, &window, TARGET, to));
    assert!(around(&mut runtime, &window, GHOST, from));
    pointer_up(&mut runtime, &window, to);
    assert_eq!(cells(&runtime, &window), ["b", "a"]);
    assert_eq!(
        picked(&runtime, &window),
        ["a", "b"],
        "badges keep the pick order"
    );
    assert!(test::presented(&mut runtime, &window, TARGET).is_none());
    assert!(test::presented(&mut runtime, &window, GHOST).is_none());

    // Stacked: the gap is horizontal; dragging it down grows the top cell.
    let top = test::rect(&mut runtime, &window, "collage-cell-0")[3];
    let gap = centre(&mut runtime, &window, "collage-gap-0");
    pointer_to(&mut runtime, &window, gap);
    assert_eq!(cursor(&mut runtime, &window), Cursor::ResizeNs);
    pointer_down(&mut runtime, &window, gap);
    pointer_to(&mut runtime, &window, (gap.0, gap.1 + 40.0));
    pointer_up(&mut runtime, &window, (gap.0, gap.1 + 40.0));
    let ratio = arrangement(&runtime, &window).unwrap().ratios[0];
    assert!(ratio > 0.55, "{ratio}");
    assert!(test::rect(&mut runtime, &window, "collage-cell-0")[3] > top + 20.0);
    assert_eq!(cells(&runtime, &window), ["b", "a"], "a split never swaps");

    // Presses on the collage are its own: a double-click there copies
    // nothing and the window stays.
    let on_card = centre(&mut runtime, &window, "collage-cell-0");
    for _ in 0..2 {
        pointer_down(&mut runtime, &window, on_card);
        pointer_up(&mut runtime, &window, on_card);
    }
    assert_eq!(shell.calls(), []);
    assert_eq!(cells(&runtime, &window), ["b", "a"]);
}

#[test]
fn dragging_inside_a_cell_moves_its_crop() {
    let (mut runtime, _) = app(&["a", "b"]);
    let window = open_editor(&mut runtime, "a");
    command_click(&mut runtime, &window, "rail-item-b");
    // Side by side, each cell is narrower than its capture: there is
    // picture to either side to pan to.
    keys(&mut runtime, &window, "r");
    sync(&mut runtime, &window);
    assert_eq!(preset(&runtime, &window), Some(Preset::SideBySide));
    let renders = editor(&runtime, &window).raster.renders;

    // b is 110 px wide in a 105 px cell.
    let from = centre(&mut runtime, &window, "collage-cell-1");
    pointer_down(&mut runtime, &window, from);
    // Dragging the picture left shows what is further right.
    pointer_to(&mut runtime, &window, (from.0 - 6.0, from.1));
    let panned = arrangement(&runtime, &window).unwrap().focus[1];
    assert!(panned.x > 0.5, "{panned:?}");
    assert!(test::presented(&mut runtime, &window, TARGET).is_none());
    pointer_up(&mut runtime, &window, (from.0 - 6.0, from.1));
    let collage = arrangement(&runtime, &window).unwrap();
    assert_eq!(
        collage.focus[1], panned,
        "the crop stays where it was let go"
    );
    assert_eq!(collage.focus[0], Focus::default());
    assert_eq!(cells(&runtime, &window), ["a", "b"]);
    assert!(editor(&runtime, &window).raster.renders > renders);

    // Esc during a drag puts the collage back and stays in it.
    pointer_down(&mut runtime, &window, from);
    pointer_to(&mut runtime, &window, (from.0 + 6.0, from.1));
    assert_ne!(arrangement(&runtime, &window).unwrap(), collage);
    press(&mut runtime, &window, Key::Escape, Mods::default());
    assert_eq!(arrangement(&runtime, &window).unwrap(), collage);
    assert_eq!(picked(&runtime, &window), ["a", "b"]);
    pointer_up(&mut runtime, &window, from);
    assert_eq!(arrangement(&runtime, &window).unwrap(), collage);
}

#[test]
fn the_gap_slider_is_the_windows_and_outlives_the_collage() {
    let (mut runtime, _) = app(&["a", "b", "c"]);
    let window = open_editor(&mut runtime, "a");
    command_click(&mut runtime, &window, "rail-item-b");
    assert_eq!(arrangement(&runtime, &window).unwrap().gap, DEFAULT_GAP);
    let apart = |runtime: &mut Runtime<Root>| {
        let top = test::rect(runtime, &key_of("a"), "collage-cell-0");
        let bottom = test::rect(runtime, &key_of("a"), "collage-cell-1");
        bottom[1] - (top[1] + top[3])
    };
    let before = apart(&mut runtime);
    let renders = editor(&runtime, &window).raster.renders;
    let saved = runtime.state.settings().editor.clone();

    // A press on the track sets the value under the pointer.
    let middle = centre(&mut runtime, &window, "gap");
    pointer_down(&mut runtime, &window, middle);
    pointer_up(&mut runtime, &window, middle);
    assert_eq!(arrangement(&runtime, &window).unwrap().gap, 50.0);
    assert!(apart(&mut runtime) > before * 2.0);
    assert!(editor(&runtime, &window).raster.renders > renders);
    // The gap is not a style: nothing is saved.
    test::run(&mut runtime, &window, 0.6);
    assert_eq!(runtime.state.settings().editor, saved);

    // Another capture, another layout: the gap stays.
    command_click(&mut runtime, &window, "rail-item-c");
    assert_eq!(arrangement(&runtime, &window).unwrap().gap, 50.0);
    keys(&mut runtime, &window, "r");
    assert_eq!(arrangement(&runtime, &window).unwrap().gap, 50.0);
    // And the next collage in this window starts from it.
    press(&mut runtime, &window, Key::Escape, Mods::default());
    command_click(&mut runtime, &window, "rail-item-b");
    assert_eq!(arrangement(&runtime, &window).unwrap().gap, 50.0);
}

#[test]
fn a_copied_collage_joins_the_history_once() {
    let (mut runtime, shell) = app(&["a", "b"]);
    let window = open_editor(&mut runtime, "a");
    let history = |runtime: &Runtime<Root>| actions::history(&runtime.state).len();
    let before = history(&runtime);
    press(&mut runtime, &window, character("c"), command());
    assert_eq!(
        history(&runtime),
        before,
        "a single image is already a capture"
    );

    command_click(&mut runtime, &window, "rail-item-b");
    press(&mut runtime, &window, character("c"), command());
    let calls = shell.calls();
    assert!(
        matches!(&calls[..], [ShellCall::CopyPng(_), ShellCall::CopyPng(bytes)] if *bytes > 0),
        "{calls:?}"
    );
    assert_eq!(history(&runtime), before + 1);
    assert_eq!(
        toast_text(&runtime, &window).as_deref(),
        Some("Image copied")
    );
    // It is in the rail like any capture, and the collage is as it was.
    assert_eq!(runtime.state.windows.editor.history.len(), before + 1);
    assert_eq!(picked(&runtime, &window), ["a", "b"]);

    press(&mut runtime, &window, character("c"), command());
    assert_eq!(history(&runtime), before + 1, "the same collage again");
    keys(&mut runtime, &window, "2");
    assert_eq!(style(&runtime, &window).background, BackgroundId::Cool);
    press(&mut runtime, &window, character("c"), command());
    assert_eq!(history(&runtime), before + 2);
    // Another arrangement is another picture; saving keeps it too.
    keys(&mut runtime, &window, "r");
    press(&mut runtime, &window, character("s"), command());
    assert_eq!(history(&runtime), before + 3);
    let toast = toast_text(&runtime, &window).unwrap();
    assert!(toast.starts_with("Saved to "), "{toast}");

    // No text in a collage.
    let shift_command = Mods {
        shift: true,
        ..command()
    };
    let copies = shell.calls().len();
    press(&mut runtime, &window, character("c"), shift_command);
    keys(&mut runtime, &window, "h");
    assert_eq!(shell.calls().len(), copies);
}

#[test]
fn a_collage_built_again_after_leaving_it_is_not_kept_twice() {
    let (mut runtime, _) = app(&["a", "b"]);
    let window = open_editor(&mut runtime, "a");
    let history = |runtime: &Runtime<Root>| actions::history(&runtime.state).len();
    let before = history(&runtime);

    command_click(&mut runtime, &window, "rail-item-b");
    press(&mut runtime, &window, character("c"), command());
    assert_eq!(history(&runtime), before + 1);

    press(&mut runtime, &window, Key::Escape, Mods::default());
    assert_eq!(picked(&runtime, &window), ["a"]);
    command_click(&mut runtime, &window, "rail-item-b");
    assert_eq!(picked(&runtime, &window), ["a", "b"]);
    press(&mut runtime, &window, character("c"), command());
    assert_eq!(history(&runtime), before + 1, "the same collage again");
}

#[test]
fn a_collage_copied_just_before_its_window_closes_still_joins_the_history() {
    let (mut runtime, shell) = app(&["a", "b"]);
    let window = open_editor(&mut runtime, "a");
    let before = actions::history(&runtime.state).len();
    command_click(&mut runtime, &window, "rail-item-b");

    // ⌘C, and the window is gone before the export is done.
    test::window(&mut runtime, &window, |window| {
        window.key(rune::KeyEvent {
            key: character("c"),
            mods: command(),
        });
        window.frame(1.0 / 60.0);
    });
    assert!(runtime.request_close_window(&window));
    crate::app::test::settle(&mut runtime);
    assert!(
        matches!(&shell.calls()[..], [ShellCall::CopyPng(bytes)] if *bytes > 0),
        "{:?}",
        shell.calls()
    );
    assert_eq!(actions::history(&runtime.state).len(), before + 1);
}

#[test]
fn a_collage_shimmers_until_every_member_is_in() {
    let (mut runtime, _) = app(&["a", "b"]);
    let window = open_editor(&mut runtime, "a");
    // ⌘-click, without waiting for what it started.
    let at = centre(&mut runtime, &window, "rail-item-b");
    hold(&mut runtime, &window, command());
    pointer_down(&mut runtime, &window, at);
    test::window(&mut runtime, &window, |window| {
        window.pointer_up(at.0, at.1);
        window.frame(DT);
    });
    hold(&mut runtime, &window, Mods::default());

    assert_eq!(picked(&runtime, &window), ["a", "b"]);
    assert!(runtime.state.jobs() > 0, "b is being read");
    assert!(parts(editor(&runtime, &window)).is_none());
    assert_eq!(preset(&runtime, &window), None);
    assert!(test::presented(&mut runtime, &window, "stage-loading").is_some());
    assert!(test::presented(&mut runtime, &window, "composition").is_none());
    assert!(test::presented(&mut runtime, &window, "panel-layout").is_none());
    // The rail numbers the picks at once.
    assert!(test::presented(&mut runtime, &window, "rail-badge-2").is_some());

    sync(&mut runtime, &window);
    assert!(test::presented(&mut runtime, &window, "stage-loading").is_none());
    assert_eq!(preset(&runtime, &window), Some(Preset::Stacked));
    assert!(test::presented(&mut runtime, &window, "collage-cell-1").is_some());
    assert!(editor(&runtime, &window).raster.drawn);
    assert_eq!(title(&mut runtime, &window), ["Collage · 2 captures"]);
}

#[test]
fn a_member_that_lands_after_the_collage_is_left_is_dropped() {
    let (mut runtime, _) = app(&["a", "b", "c"]);
    let window = open_editor(&mut runtime, "a");
    let key = window.clone();
    runtime.update(move |root, tx| {
        let find = |root: &Root, id: &str| actions::find(root, id).unwrap();
        let (b, c) = (find(root, "b"), find(root, "c"));
        // b and c are picked and b is taken out again before either is in.
        assert_eq!(toggle_pick(root, &key, &b), None);
        assert_eq!(toggle_pick(root, &key, &c), None);
        assert_eq!(toggle_pick(root, &key, &b), None);
        assert_eq!(root.jobs(), 2);
        // Then the collage is left altogether.
        let left = toggle_pick(root, &key, &c);
        assert_eq!(left.as_deref(), Some("a"));
        super::super::show_capture(root, &key, "a", tx);
    });
    sync(&mut runtime, &window);
    assert_eq!(shown(&runtime, &window), ("a".into(), 100));
    assert!(editor(&runtime, &window).collage.members.is_empty());
    assert_eq!(title(&mut runtime, &window), ["100 × 80"]);
}

#[test]
fn a_member_whose_capture_is_gone_leaves_the_collage() {
    let (mut runtime, _) = app(&["a", "b"]);
    // Pruned behind a rail that still lists it.
    let gone = |id: &str| Capture {
        id: id.into(),
        kind: CaptureKind::Image,
        path: format!("/nonexistent/{id}.png").into(),
    };
    register(&mut runtime, vec![gone("c"), gone("d")]);
    let window = open_editor(&mut runtime, "a");

    // The only other capture: back to the one there was.
    command_click(&mut runtime, &window, "rail-item-c");
    assert_eq!(picked(&runtime, &window), ["a"]);
    assert_eq!(shown(&runtime, &window), ("a".into(), 100));
    assert_eq!(
        toast_text(&runtime, &window).as_deref(),
        Some("This capture is no longer available.")
    );
    assert_eq!(title(&mut runtime, &window), ["100 × 80"]);

    // One of three: the other two stay a collage.
    command_click(&mut runtime, &window, "rail-item-b");
    test::run(
        &mut runtime,
        &window,
        crate::desktop_ui::TOAST_VISIBLE.as_secs_f64() + 0.1,
    );
    assert_eq!(toast_text(&runtime, &window), None);
    command_click(&mut runtime, &window, "rail-item-d");
    assert_eq!(picked(&runtime, &window), ["a", "b"]);
    assert_eq!(
        toast_text(&runtime, &window).as_deref(),
        Some("This capture is no longer available.")
    );
    assert_eq!(preset(&runtime, &window), Some(Preset::Stacked));
    assert_eq!(title(&mut runtime, &window), ["Collage · 2 captures"]);
    assert!(test::presented(&mut runtime, &window, "rail-badge-3").is_none());
    assert!(editor(&runtime, &window).raster.drawn);
}

#[test]
fn a_loaded_member_outlives_its_file() {
    let (mut runtime, shell) = app(&["a", "b"]);
    let window = open_editor(&mut runtime, "a");
    command_click(&mut runtime, &window, "rail-item-b");
    // The history moves on and b's file is deleted: the collage has its
    // picture already, as a single capture's window would.
    let file = actions::find(&runtime.state, "b").unwrap().path;
    std::fs::remove_file(&file).unwrap();
    let capture = image(file.parent().unwrap(), "d");
    register(&mut runtime, vec![capture]);
    runtime.update(super::super::history_changed);
    sync(&mut runtime, &window);
    assert_eq!(picked(&runtime, &window), ["a", "b"]);
    assert_eq!(title(&mut runtime, &window), ["Collage · 2 captures"]);
    assert_eq!(toast_text(&runtime, &window), None);

    press(&mut runtime, &window, character("c"), command());
    let calls = shell.calls();
    assert!(matches!(&calls[..], [ShellCall::CopyPng(_)]), "{calls:?}");
    // Leaving for b shows the picture the collage had.
    click(&mut runtime, &window, "rail-item-b");
    assert_eq!(shown(&runtime, &window), ("b".into(), 110));
}

#[test]
fn the_style_applies_to_the_collage() {
    let (mut runtime, _) = app(&["a", "b"]);
    let window = open_editor(&mut runtime, "a");
    command_click(&mut runtime, &window, "rail-item-b");
    let composition = test::rect(&mut runtime, &window, "composition");
    let renders = editor(&runtime, &window).raster.renders;

    // More padding: a larger composition around the same cards.
    keys(&mut runtime, &window, "] ] ]");
    sync(&mut runtime, &window);
    let padded = test::rect(&mut runtime, &window, "composition");
    assert!(padded[2] > composition[2] && padded[3] > composition[3]);
    assert!(editor(&runtime, &window).raster.renders > renders);
    keys(&mut runtime, &window, "9");
    assert_eq!(style(&runtime, &window).background, BackgroundId::None);
    click(&mut runtime, &window, "ratio/segment-4");
    let square = test::rect(&mut runtime, &window, "composition");
    assert!((square[2] - square[3]).abs() <= 0.5, "{square:?}");
    // The drag layer covers the composition wherever it is.
    assert_eq!(test::rect(&mut runtime, &window, LAYER), square);
    // And the style is saved like a single capture's.
    test::run(&mut runtime, &window, 0.6);
    assert_eq!(runtime.state.settings().editor, style(&runtime, &window));
}

#[test]
fn the_preview_fixture_lays_out_a_collage() {
    for (count, layout, chosen) in [
        (2, Preset::Stacked, "layout-stacked"),
        (3, Preset::LargeLeft, "layout-1+2"),
        (4, Preset::LargeAndThree, "layout-1+3"),
    ] {
        let mut runtime = Fixture::new().runtime();
        let options = Options {
            collage: Some(count),
            ..Options::none()
        };
        runtime.update(move |root, tx| {
            let spec = super::super::preview(root, &options).unwrap();
            tx.open_shared_window(spec);
        });
        // Nothing is waited for: the first frame is the whole window.
        assert_eq!(runtime.state.jobs(), 0);
        let editors = &runtime.state.windows.editor.editors;
        let window = editors.keys().next().unwrap().clone();
        test::run(&mut runtime, &window, DT);
        assert_eq!(runtime.state.jobs(), 0);

        assert_eq!(picked(&runtime, &window).len(), count);
        assert_eq!(preset(&runtime, &window), Some(layout));
        assert!(editor(&runtime, &window).raster.drawn);
        assert_eq!(
            title(&mut runtime, &window),
            [format!("Collage · {count} captures")]
        );
        assert!(test::is(&mut runtime, &window, chosen, "checked"));
        let last = format!("collage-cell-{}", count - 1);
        assert!(test::presented(&mut runtime, &window, &last).is_some());
        // The rail shows, with every pick numbered.
        assert_eq!(test::rect(&mut runtime, &window, "rail")[2], 96.0);
        let badge = format!("rail-badge-{count}");
        assert!(test::presented(&mut runtime, &window, &badge).is_some());
    }
}

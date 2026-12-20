//! The text layer on the editor window: the parent's fixture (captures `a`,
//! `b`, … of 100 pt and up by 80), with a text of two lines over them.

use std::rc::Rc;
use std::sync::Arc;

use rune::{Cursor, Key, KeyEvent, Mods, Runtime};

use super::super::stage::{self, Content};
use super::super::tests::{
    app, character, click, command, editor, image, key_of, keys, open_editor, open_windows, press,
    shown, sync, toast_text,
};
use super::*;
use crate::app::test::{Fixture, settle};
use crate::ocr::{TextBox, TextLine};
use crate::shell::{FakeShell, ShellCall};
use crate::windows::test::{self, DT};

/// "Hello world" over "Bye", on a 100 × 80 px capture: glyphs 0 and 1 on the
/// first line, 2 on the second.
fn two_lines() -> TextLayout {
    let word = |text: &str, x: f64, y: f64, width: f64| TextBox {
        text: text.into(),
        x: x / 100.0,
        y: y / 80.0,
        w: width / 100.0,
        h: 10.0 / 80.0,
    };
    let line = |words: Vec<TextBox>| {
        let (first, last) = (&words[0], &words[words.len() - 1]);
        TextLine {
            text: words
                .iter()
                .map(|word| word.text.as_str())
                .collect::<Vec<_>>()
                .join(" "),
            x: first.x,
            y: first.y,
            w: last.x + last.w - first.x,
            h: first.h,
            words,
        }
    };
    TextLayout {
        width: 100.0,
        height: 80.0,
        lines: vec![
            line(vec![
                word("Hello", 10.0, 10.0, 30.0),
                word("world", 50.0, 10.0, 30.0),
            ]),
            line(vec![word("Bye", 10.0, 40.0, 20.0)]),
        ],
    }
}

/// Makes `layout` what the capture `id` reads as.
fn read_as(runtime: &mut Runtime<Root>, id: &str, layout: TextLayout) {
    let id = id.to_owned();
    runtime.update(move |root, _| actions::remember_text(root, &id, Arc::new(layout)));
}

/// The app with the captures `ids`, each reading as [`two_lines`], and the
/// editor open on the first.
fn open(ids: &[&str]) -> (Runtime<Root>, Rc<FakeShell>, String) {
    let (mut runtime, shell) = app(ids);
    for id in ids {
        read_as(&mut runtime, id, two_lines());
    }
    let window = open_editor(&mut runtime, ids[0]);
    (runtime, shell, window)
}

/// Adds a capture whose text has not been read yet. It reads as the first
/// line of [`two_lines`], from the cache beside the captures, so the
/// recognition runs off the UI thread without asking Vision.
fn add_unread(runtime: &mut Runtime<Root>, id: &str) {
    let shots = actions::find(&runtime.state, "a").unwrap().path;
    let shots = shots.parent().unwrap().to_owned();
    let captures = shots.parent().unwrap().join("captures");
    std::fs::create_dir_all(&captures).unwrap();
    let mut one = two_lines();
    one.lines.truncate(1);
    std::fs::write(
        captures.join(format!("{id}.ocr.json")),
        serde_json::to_vec(&one).unwrap(),
    )
    .unwrap();
    let capture = image(&shots, id);
    runtime.update(move |root, _| actions::register(root, capture));
}

fn text<'a>(runtime: &'a Runtime<Root>, window: &str) -> &'a State {
    &editor(runtime, window).text
}

fn text_mut<'a>(runtime: &'a mut Runtime<Root>, window: &str) -> &'a mut State {
    let editors = &mut runtime.state.windows.editor.editors;
    &mut editors.get_mut(window).unwrap().text
}

/// Sets the window's text state and shows it.
fn set(runtime: &mut Runtime<Root>, window: &str, change: impl FnOnce(&mut State)) {
    change(text_mut(runtime, window));
    // A change from outside the window: say so, as a handler's would be.
    runtime.update(|_, _| {});
    test::run(runtime, window, DT);
}

fn selection(runtime: &Runtime<Root>, window: &str) -> Option<(usize, usize)> {
    text(runtime, window)
        .selection
        .map(|selection| (selection.anchor, selection.focus))
}

fn status(runtime: &mut Runtime<Root>, window: &str) -> String {
    test::says(runtime, window, "text-status").join("")
}

/// The middle of a glyph's box, in window points.
fn middle(runtime: &mut Runtime<Root>, window: &str, glyph: usize) -> (f32, f32) {
    let [x, y, width, height] = test::rect(runtime, window, &format!("glyph-{glyph}"));
    (x + width / 2.0, y + height / 2.0)
}

/// `count` clicks at a point, one straight after the other.
fn click_at(runtime: &mut Runtime<Root>, window: &str, (x, y): (f32, f32), count: usize) {
    test::window(runtime, window, |window| {
        window.pointer_move(x, y);
        for _ in 0..count {
            window.pointer_down(x, y);
            window.pointer_up(x, y);
        }
        window.frame(DT);
    });
    settle(runtime);
}

/// Lets a run of clicks end.
fn wait(runtime: &mut Runtime<Root>, window: &str) {
    test::run(runtime, window, 1.5);
}

fn shift_command() -> Mods {
    Mods {
        shift: true,
        ..command()
    }
}

fn is_fill(runtime: &mut Runtime<Root>, window: &str, glyph: usize) -> bool {
    let key = format!("glyph-{glyph}");
    test::window(runtime, window, |window| {
        window
            .elements()
            .iter()
            .find(|element| element.key.as_deref() == Some(key.as_str()))
            .unwrap_or_else(|| panic!("no {key}"))
            .fill
            .a
            > 0.0
    })
}

#[test]
fn h_toggles_the_highlight_and_escape_clears_then_closes() {
    let (mut runtime, _, window) = open(&["a"]);
    assert!(!test::is(&mut runtime, &window, "show-text", "checked"));
    keys(&mut runtime, &window, "h");
    assert!(text(&runtime, &window).highlight);
    assert!(test::is(&mut runtime, &window, "show-text", "checked"));
    keys(&mut runtime, &window, "h");
    assert!(!text(&runtime, &window).highlight);

    // The Show button is the same switch.
    click(&mut runtime, &window, "show-text");
    assert!(text(&runtime, &window).highlight);
    click(&mut runtime, &window, "show-text");
    assert!(!text(&runtime, &window).highlight);

    set(&mut runtime, &window, |text| {
        text.selection = Some(Selection::word(0));
    });
    test::press(&mut runtime, &window, Key::Escape, Mods::default());
    assert_eq!(selection(&runtime, &window), None);
    assert_eq!(open_windows(&runtime), 1, "the first Esc only deselects");
    test::press(&mut runtime, &window, Key::Escape, Mods::default());
    assert_eq!(open_windows(&runtime), 0);
}

#[test]
fn command_c_copies_the_selection_or_the_image() {
    let (mut runtime, shell, window) = open(&["a"]);
    // Dragged backwards: the text is in reading order all the same.
    set(&mut runtime, &window, |text| {
        text.selection = Some(Selection::new(1, 0));
    });
    press(&mut runtime, &window, character("c"), command());
    assert_eq!(shell.calls(), [ShellCall::CopyText("Hello world".into())]);
    assert_eq!(
        toast_text(&runtime, &window).as_deref(),
        Some("Text copied")
    );

    set(&mut runtime, &window, |text| text.selection = None);
    press(&mut runtime, &window, character("c"), command());
    let calls = shell.calls();
    assert!(
        matches!(&calls[..], [_, ShellCall::CopyPng(bytes)] if *bytes > 0),
        "no selection copies the image: {calls:?}"
    );
    assert_eq!(
        toast_text(&runtime, &window).as_deref(),
        Some("Image copied")
    );
}

#[test]
fn shift_command_c_and_copy_all_copy_every_line() {
    let (mut runtime, shell, window) = open(&["a"]);
    // Whatever is selected.
    set(&mut runtime, &window, |text| {
        text.selection = Some(Selection::word(2));
    });
    press(&mut runtime, &window, character("c"), shift_command());
    assert_eq!(
        shell.calls(),
        [ShellCall::CopyText("Hello world\nBye".into())]
    );
    assert_eq!(
        toast_text(&runtime, &window).as_deref(),
        Some("All text copied")
    );
    assert_eq!(selection(&runtime, &window), Some((2, 2)));

    click(&mut runtime, &window, "copy-all");
    assert_eq!(shell.calls().len(), 2);
    assert_eq!(shell.calls()[1], shell.calls()[0]);
    assert!(test::presented(&mut runtime, &window, "toast-2").is_some());
}

#[test]
fn the_status_line_says_what_was_recognised() {
    let (mut runtime, _, window) = open(&["a"]);
    assert_eq!(
        status(&mut runtime, &window),
        "2 lines · select it right on the image"
    );
    assert!(!test::is(&mut runtime, &window, "copy-all", "disabled"));
    assert!(!test::is(&mut runtime, &window, "show-text", "disabled"));

    let mut one = two_lines();
    one.lines.truncate(1);
    set(&mut runtime, &window, |text| {
        text.recognition = Ok(Arc::new(one)).into();
    });
    assert_eq!(
        status(&mut runtime, &window),
        "1 line · select it right on the image"
    );

    let mut none = two_lines();
    none.lines.clear();
    set(&mut runtime, &window, |text| {
        text.recognition = Ok(Arc::new(none)).into();
    });
    assert_eq!(status(&mut runtime, &window), "No text found");

    set(&mut runtime, &window, |text| {
        text.recognition = Err("no Vision".to_owned()).into();
    });
    assert_eq!(
        status(&mut runtime, &window),
        "Text recognition unavailable"
    );

    set(&mut runtime, &window, |text| {
        text.recognition = Recognition::Loading;
    });
    assert_eq!(status(&mut runtime, &window), "Recognizing text…");
    // It pulses while it waits.
    let mut seen = Vec::new();
    for _ in 0..8 {
        test::run(&mut runtime, &window, 0.2);
        let (_, opacity) = test::presented(&mut runtime, &window, "text-status/pulse").unwrap();
        seen.push(opacity);
    }
    let (low, high) = seen
        .iter()
        .fold((1.0_f32, 0.0_f32), |(low, high), &opacity| {
            (low.min(opacity), high.max(opacity))
        });
    assert!(low < 0.2 && high > 0.8, "{seen:?}");
    // Nothing else in the window shows the layer meanwhile.
    assert!(test::presented(&mut runtime, &window, LAYER).is_none());
}

#[test]
fn without_text_the_buttons_are_dimmed_and_do_nothing() {
    let (mut runtime, shell, window) = open(&["a"]);
    let with_text = test::rect(&mut runtime, &window, "copy-all");
    for recognition in [
        Recognition::Loading,
        Recognition::Failed,
        Recognition::from(Ok(Arc::new(TextLayout {
            lines: Vec::new(),
            ..two_lines()
        }))),
    ] {
        set(&mut runtime, &window, |text| {
            text.recognition = recognition;
        });
        for button in ["copy-all", "show-text"] {
            assert!(test::is(&mut runtime, &window, button, "disabled"));
            click(&mut runtime, &window, button);
        }
        assert_eq!(shell.calls(), []);
        assert_eq!(toast_text(&runtime, &window), None);
        assert!(!text(&runtime, &window).highlight);
        // Dimmed, they are the same buttons in the same place.
        assert_eq!(test::rect(&mut runtime, &window, "copy-all"), with_text);
    }

    // ⇧⌘C says why nothing was copied; H still remembers what to show.
    press(&mut runtime, &window, character("c"), shift_command());
    assert_eq!(shell.calls(), []);
    assert_eq!(
        toast_text(&runtime, &window).as_deref(),
        Some("No text found")
    );
    keys(&mut runtime, &window, "h");
    assert!(text(&runtime, &window).highlight);
}

#[test]
fn copy_all_fills_the_row_beside_show() {
    let (mut runtime, _, window) = open(&["a"]);
    let section = test::rect(&mut runtime, &window, "panel-text");
    let copy_all = test::rect(&mut runtime, &window, "copy-all");
    let show = test::rect(&mut runtime, &window, "show-text");
    // The panel's 300 pt less its hairline and 20 pt of padding either side.
    assert!((section[2] - 259.0).abs() < 0.6, "{section:?}");
    assert!((copy_all[0] - section[0]).abs() < 0.6);
    assert!((show[0] - (copy_all[0] + copy_all[2]) - 8.0).abs() < 0.6);
    assert!((show[0] + show[2] - (section[0] + section[2])).abs() < 0.6);
    assert_eq!((copy_all[3], show[3]), (32.0, 32.0));
    // The status sits above them, and the section is the panel's last.
    let status = test::rect(&mut runtime, &window, "text-status");
    assert!(status[1] + status[3] <= copy_all[1]);
    let size = test::rect(&mut runtime, &window, "panel-size");
    assert!(size[1] + size[3] < section[1]);
}

#[test]
fn a_recognition_lands_while_its_capture_is_shown() {
    let (mut runtime, _) = app(&["a"]);
    read_as(&mut runtime, "a", two_lines());
    let window = open_editor(&mut runtime, "a");
    add_unread(&mut runtime, "b");

    let key = window.clone();
    runtime.update(move |root, tx| super::super::show_capture(root, &key, "b", tx));
    assert!(matches!(
        text(&runtime, &window).recognition,
        Recognition::Loading
    ));
    sync(&mut runtime, &window);
    assert_eq!(shown(&runtime, &window).0, "b");
    assert_eq!(text(&runtime, &window).lines(), 1);
    assert_eq!(
        status(&mut runtime, &window),
        "1 line · select it right on the image"
    );
}

#[test]
fn a_recognition_that_lands_late_is_dropped() {
    let (mut runtime, _) = app(&["a"]);
    read_as(&mut runtime, "a", two_lines());
    let window = open_editor(&mut runtime, "a");
    add_unread(&mut runtime, "b");

    // To b and back before b has been read.
    let key = window.clone();
    runtime.update(move |root, tx| {
        super::super::show_capture(root, &key, "b", tx);
        super::super::show_capture(root, &key, "a", tx);
        assert!(root.jobs() > 0, "b is being read");
    });
    sync(&mut runtime, &window);
    assert_eq!(shown(&runtime, &window).0, "a");
    assert_eq!(text(&runtime, &window).lines(), 2, "a's text, not b's");
    // What was read is kept for the next time b is shown.
    assert_eq!(
        actions::recognized(&runtime.state, "b").map(|layout| layout.lines.len()),
        Some(1)
    );

    // A capture the history never had has no text to recognise.
    let gone = open_editor(&mut runtime, "zz");
    assert!(matches!(
        text(&runtime, &gone).recognition,
        Recognition::Failed
    ));
    // And a window that closed is waiting for nothing.
    let key = window.clone();
    runtime.update(move |root, tx| super::super::show_capture(root, &key, "b", tx));
    assert!(runtime.request_close_window(&window));
    settle(&mut runtime);
    assert_eq!(runtime.state.jobs(), 0);
}

#[test]
fn a_drag_from_a_word_selects_to_the_word_under_the_pointer() {
    let (mut runtime, _, window) = open(&["a"]);
    let from = middle(&mut runtime, &window, 0);
    let to = middle(&mut runtime, &window, 2);
    let image = test::rect(&mut runtime, &window, "composition");

    test::window(&mut runtime, &window, |window| {
        window.pointer_move(from.0, from.1);
        window.pointer_down(from.0, from.1);
        window.frame(DT);
    });
    assert_eq!(
        selection(&runtime, &window),
        None,
        "a press selects nothing"
    );
    assert!(text(&runtime, &window).press.is_some());

    let drag_to = |runtime: &mut Runtime<Root>, x: f32, y: f32| {
        test::window(runtime, &key_of("a"), |window| {
            window.pointer_move(x, y);
            window.frame(DT);
        });
    };
    // Not yet 2 pt from the press.
    drag_to(&mut runtime, from.0 + 1.0, from.1 + 1.0);
    assert_eq!(selection(&runtime, &window), None);
    drag_to(&mut runtime, from.0 + 2.0, from.1);
    assert_eq!(selection(&runtime, &window), Some((0, 0)));
    // Once moving, it follows the pointer back inside the 2 pt too.
    drag_to(&mut runtime, to.0, to.1);
    assert_eq!(selection(&runtime, &window), Some((0, 2)));
    for glyph in 0..3 {
        assert!(is_fill(&mut runtime, &window, glyph), "glyph {glyph}");
    }
    drag_to(&mut runtime, from.0 + 0.5, from.1);
    assert_eq!(selection(&runtime, &window), Some((0, 0)));
    assert!(!is_fill(&mut runtime, &window, 1));
    // Off every word, and off the image: the nearest word.
    let outside = (image[0] + image[2] + 40.0, from.1);
    drag_to(&mut runtime, outside.0, outside.1);
    assert_eq!(selection(&runtime, &window), Some((0, 1)));

    test::window(&mut runtime, &window, |window| {
        window.pointer_up(outside.0, outside.1);
        window.frame(DT);
    });
    assert_eq!(selection(&runtime, &window), Some((0, 1)));
    assert!(text(&runtime, &window).press.is_none());
    // The pointer moving on selects nothing more.
    drag_to(&mut runtime, to.0, to.1);
    assert_eq!(selection(&runtime, &window), Some((0, 1)));

    // A drag that starts beside the words selects nothing, and a press
    // there clears what was selected.
    wait(&mut runtime, &window);
    let beside = (from.0, to.1 + 14.0);
    test::window(&mut runtime, &window, |window| {
        window.pointer_move(beside.0, beside.1);
        window.pointer_down(beside.0, beside.1);
        window.frame(DT);
        window.pointer_move(to.0, to.1);
        window.frame(DT);
        window.pointer_up(to.0, to.1);
        window.frame(DT);
    });
    assert_eq!(selection(&runtime, &window), None);
    assert_eq!(open_windows(&runtime), 1);
}

#[test]
fn a_double_click_selects_the_word_and_a_triple_click_the_line() {
    let (mut runtime, shell, window) = open(&["a"]);
    let world = middle(&mut runtime, &window, 1);

    click_at(&mut runtime, &window, world, 1);
    assert_eq!(
        selection(&runtime, &window),
        None,
        "a click selects nothing"
    );
    wait(&mut runtime, &window);

    click_at(&mut runtime, &window, world, 2);
    assert_eq!(selection(&runtime, &window), Some((1, 1)));
    assert!(is_fill(&mut runtime, &window, 1));
    assert!(!is_fill(&mut runtime, &window, 0));
    wait(&mut runtime, &window);

    click_at(&mut runtime, &window, world, 3);
    assert_eq!(selection(&runtime, &window), Some((0, 1)));
    assert!(!is_fill(&mut runtime, &window, 2));
    wait(&mut runtime, &window);

    // A click on a word starts over; the image was never copied or closed.
    click_at(&mut runtime, &window, world, 1);
    assert_eq!(selection(&runtime, &window), None);
    assert_eq!(shell.calls(), []);
    assert_eq!(open_windows(&runtime), 1);
}

#[test]
fn a_press_on_the_backdrop_clears_the_selection() {
    let (mut runtime, shell, window) = open(&["a"]);
    let stage = test::rect(&mut runtime, &window, "stage");
    set(&mut runtime, &window, |text| {
        text.selection = Some(Selection::word(0));
    });
    click_at(&mut runtime, &window, (stage[0] + 8.0, stage[1] + 8.0), 1);
    assert_eq!(selection(&runtime, &window), None);
    // One click: nothing is copied and the window stays.
    assert_eq!(shell.calls(), []);
    assert_eq!(open_windows(&runtime), 1);
}

#[test]
fn the_highlight_outlines_every_word_and_carries_over() {
    let (mut runtime, _, window) = open(&["a", "b"]);
    // The boxes are there to point at, drawn or not.
    assert!(!is_fill(&mut runtime, &window, 0));
    keys(&mut runtime, &window, "h");
    for glyph in 0..3 {
        assert!(is_fill(&mut runtime, &window, glyph), "glyph {glyph}");
    }
    // Each word's box is where the word is in the image, at 1 pt a pixel.
    let image = test::rect(&mut runtime, &window, "composition");
    let style = editor(&runtime, &window).style.clone();
    let layout = compose::compute_layout(&style, 100, 80);
    let hello = test::rect(&mut runtime, &window, "glyph-0");
    assert_eq!(
        hello,
        [
            image[0] + layout.image.x as f32 + 10.0,
            image[1] + layout.image.y as f32 + 10.0,
            30.0,
            10.0
        ]
    );

    set(&mut runtime, &window, |text| {
        text.selection = Some(Selection::word(0));
    });
    click(&mut runtime, &window, "rail-item-b");
    assert_eq!(shown(&runtime, &window), ("b".into(), 110));
    assert_eq!(
        selection(&runtime, &window),
        None,
        "the selection is the capture's"
    );
    assert!(text(&runtime, &window).highlight, "the highlight stays on");
    assert!(matches!(
        text(&runtime, &window).recognition,
        Recognition::Ready { .. }
    ));
    assert!(is_fill(&mut runtime, &window, 0));
    assert!(test::is(&mut runtime, &window, "show-text", "checked"));
}

#[test]
fn the_text_cursor_shows_over_words_only() {
    let (mut runtime, _, window) = open(&["a"]);
    let word = middle(&mut runtime, &window, 0);
    let cursor_at = |runtime: &mut Runtime<Root>, x: f32, y: f32| {
        test::window(runtime, &key_of("a"), |window| {
            window.pointer_move(x, y);
            window.frame(DT);
            window.cursor()
        })
    };
    assert_eq!(cursor_at(&mut runtime, word.0, word.1), Cursor::Text);
    // Between the lines.
    assert_ne!(cursor_at(&mut runtime, word.0, word.1 + 14.0), Cursor::Text);
}

#[test]
fn a_collage_has_no_text_keys() {
    let (mut runtime, shell, window) = open(&["a", "b"]);
    set(&mut runtime, &window, |text| {
        text.selection = Some(Selection::word(0));
    });
    // The layer's keys as the window's `on_key` hands them over.
    let send = |runtime: &mut Runtime<Root>, key: Key, mods: Mods| {
        test::window(runtime, &key_of("a"), |window| {
            let mut taken = false;
            window.update(|root, tx| taken = on_key(root, &KeyEvent { key, mods }, tx));
            taken
        })
    };
    assert!(send(&mut runtime, character("h"), Mods::default()));
    assert!(text(&runtime, &window).highlight);

    let editors = &mut runtime.state.windows.editor.editors;
    editors.get_mut(&window).unwrap().picks.toggle("b");
    for (key, mods) in [
        (character("h"), Mods::default()),
        (character("c"), command()),
        (character("c"), shift_command()),
        (Key::Escape, Mods::default()),
    ] {
        assert!(!send(&mut runtime, key.clone(), mods), "{key:?}");
    }
    assert!(text(&runtime, &window).highlight);
    assert_eq!(selection(&runtime, &window), Some((0, 0)));
    assert_eq!(shell.calls(), []);
}

#[test]
fn boxes_sit_on_the_device_pixels_gpui_gave_them() {
    // The welcome screenshot in a 1240 × 768 window: 1310 × 1010 px shown at
    // 0.5386, the image 85 px in. Measured on the GPUI render, where the
    // stage starts 48 pt down: three words whose right edge taffy put a
    // pixel past where it rounds.
    let placement = stage::place((940.0, 656.0), (1310, 1010), 2.0);
    let scale = placement.scale;
    let device = |glyph: [f64; 4]| {
        let [x, y, width, height] = on_device_pixels(
            placement,
            [
                f64::from((85.0 + glyph[0] as f32) * scale),
                f64::from((85.0 + glyph[1] as f32) * scale),
                f64::from(glyph[2] as f32 * scale),
                f64::from(glyph[3] as f32 * scale),
            ],
        );
        let left = (placement.x + x) * 2.0;
        let top = (48.0 + placement.y + y) * 2.0;
        [left, top, left + width * 2.0, top + height * 2.0]
    };
    assert_eq!(
        device([142.0, 506.0, 93.5, 22.0]),
        [479.0, 845.0, 580.0, 868.0]
    );
    assert_eq!(
        device([142.0, 544.0, 50.0, 20.0]),
        [479.0, 886.0, 533.0, 907.0]
    );
    assert_eq!(
        device([
            183.031_998_583_642_18,
            599.583_009_684_654_4,
            83.177_589_416_503_89,
            23.667_392_730_712_894
        ]),
        [523.0, 945.0, 613.0, 971.0]
    );
}

#[test]
fn the_preview_fixture_shows_its_text() {
    let open_preview = |options: Options| {
        let mut runtime = Fixture::new().runtime();
        runtime.update(move |root, tx| {
            let spec = super::super::preview(root, &options).unwrap();
            tx.open_shared_window(spec);
        });
        let window = key_of("preview");
        test::run(&mut runtime, &window, DT);
        assert_eq!(runtime.state.jobs(), 0, "nothing is waited for");
        (runtime, window)
    };
    let fixture = crate::preview::fixture_ocr().unwrap();
    let glyphs = text_selection::glyphs(&fixture);

    // At rest: the text is known, nothing is drawn over the image.
    let (mut runtime, window) = open_preview(Options::none());
    assert_eq!(
        status(&mut runtime, &window),
        format!(
            "{} lines · select it right on the image",
            fixture.lines.len()
        )
    );
    assert!(!is_fill(&mut runtime, &window, 0));
    assert!(matches!(
        editor(&runtime, &window).content,
        Content::Ready { .. }
    ));

    let (mut runtime, window) = open_preview(Options {
        highlight: true,
        ..Options::none()
    });
    assert!(test::is(&mut runtime, &window, "show-text", "checked"));
    let image = test::rect(&mut runtime, &window, "composition");
    for glyph in 0..glyphs.len() {
        assert!(is_fill(&mut runtime, &window, glyph), "glyph {glyph}");
        let [x, y, width, height] = test::rect(&mut runtime, &window, &format!("glyph-{glyph}"));
        assert!(
            x >= image[0] - 0.5
                && y >= image[1] - 0.5
                && x + width <= image[0] + image[2] + 0.5
                && y + height <= image[1] + image[3] + 0.5,
            "glyph {glyph} is on the image"
        );
    }

    let (mut runtime, window) = open_preview(Options {
        select: Some(2),
        ..Options::none()
    });
    let selected: Vec<usize> = (0..glyphs.len())
        .filter(|&glyph| is_fill(&mut runtime, &window, glyph))
        .collect();
    let line: Vec<usize> = (0..glyphs.len())
        .filter(|&glyph| glyphs[glyph].line == 2)
        .collect();
    assert!(!line.is_empty());
    assert_eq!(selected, line);
    assert!(!text(&runtime, &window).highlight);

    // A line the text does not have selects nothing.
    let (runtime, window) = open_preview(Options {
        select: Some(999),
        ..Options::none()
    });
    assert_eq!(selection(&runtime, &window), None);
}

#[test]
fn escape_during_a_drag_ends_it_and_clears_the_selection() {
    let (mut runtime, _, window) = open(&["a"]);
    let from = middle(&mut runtime, &window, 0);
    let to = middle(&mut runtime, &window, 1);
    test::window(&mut runtime, &window, |window| {
        window.pointer_move(from.0, from.1);
        window.pointer_down(from.0, from.1);
        window.frame(DT);
        window.pointer_move(to.0, to.1);
        window.frame(DT);
    });
    assert_eq!(selection(&runtime, &window), Some((0, 1)));

    // Rune ends the drag with the key, which never reaches the window.
    test::press(&mut runtime, &window, Key::Escape, Mods::default());
    assert_eq!(selection(&runtime, &window), None);
    assert!(text(&runtime, &window).press.is_none());
    assert_eq!(open_windows(&runtime), 1);
    // Still held, the pointer selects nothing more.
    test::window(&mut runtime, &window, |window| {
        window.pointer_move(from.0, from.1);
        window.frame(DT);
        window.pointer_up(from.0, from.1);
        window.frame(DT);
    });
    assert_eq!(selection(&runtime, &window), None);
    assert_eq!(open_windows(&runtime), 1);
}

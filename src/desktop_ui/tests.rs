//! The kit's rules, checked on Rune's headless runtime: no window, real
//! layout, text shaping, input and time.
//!
//! A test builds a view over [`Fixture`], asks for frames by key
//! (`presented`), drives it with the pointer and keys, and steps time with
//! `frame(seconds)`.

use rune::rune_json::Value;
use rune::{App, AppSpec, Cx, El, Env, Key, KeyEvent, Runtime, col, el, row};

use super::*;

/// One 60 Hz frame.
const DT: f64 = 1.0 / 60.0;
/// Layout is compared to within a device pixel at 2x.
const EPSILON: f32 = 0.51;

const LONG_COPY: &str = "Required to capture your screen. macOS asks once; you can change it later \
                         in System Settings under Privacy & Security.";

#[derive(Default)]
struct Fixture {
    on: bool,
    mode: u8,
    value: f64,
    presses: usize,
    toast: Option<usize>,
}

type View = fn(&Fixture, &mut Cx<Fixture>) -> El;

fn runtime(view: View, size: (f32, f32)) -> Runtime<Fixture> {
    let spec = AppSpec::<Fixture> {
        families: FONT_FAMILIES,
        ..AppSpec::new("desktop_ui tests", size, Fixture::default, view)
    };
    let mut runtime = App::new(spec).headless_runtime(size, Env::new(false, 2.0));
    runtime.frame(0.0);
    runtime
}

/// `key`'s frame as drawn: `[x, y, width, height]` in window points.
#[track_caller]
fn frame(runtime: &Runtime<Fixture>, key: &str) -> [f32; 4] {
    runtime
        .presented(key)
        .unwrap_or_else(|| panic!("no element keyed {key:?}"))
        .0
}

fn right(frame: [f32; 4]) -> f32 {
    frame[0] + frame[2]
}

fn bottom(frame: [f32; 4]) -> f32 {
    frame[1] + frame[3]
}

#[track_caller]
fn assert_close(actual: f32, expected: f32, what: &str) {
    assert!(
        (actual - expected).abs() <= EPSILON,
        "{what}: {actual} is not {expected}"
    );
}

#[track_caller]
fn click(runtime: &mut Runtime<Fixture>, key: &str) {
    let [x, y, width, height] = frame(runtime, key);
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(DT);
}

fn press_key(runtime: &mut Runtime<Fixture>, key: Key) {
    runtime.key(KeyEvent::from(key));
    runtime.frame(DT);
}

/// Steps `seconds` of time in frames.
fn run(runtime: &mut Runtime<Fixture>, seconds: f64) {
    for _ in 0..(seconds / DT).ceil() as usize {
        runtime.frame(DT);
    }
}

fn resize(runtime: &mut Runtime<Fixture>, size: (f32, f32)) {
    runtime.set_viewport(size, 2.0);
    runtime.frame(DT);
}

fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree.get("key").and_then(Value::as_str) == Some(key) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn has_state(node: &Value, state: &str) -> bool {
    node.get("states")
        .and_then(Value::as_array)
        .is_some_and(|states| states.iter().any(|entry| entry.as_str() == Some(state)))
}

/// The key of the element with keyboard focus.
fn focused(runtime: &Runtime<Fixture>) -> Option<String> {
    fn find(tree: &Value) -> Option<String> {
        if has_state(tree, "focused") {
            return tree.get("key").and_then(Value::as_str).map(str::to_owned);
        }
        tree.get("children")?.as_array()?.iter().find_map(find)
    }
    find(&runtime.accessibility_json())
}

fn count(state: &mut Fixture, _: &mut Tx) {
    state.presses += 1;
}

/// A window body with the Settings window's padding.
fn page(content: El) -> El {
    window_frame().child(
        col()
            .key("page")
            .grow(1.0)
            .padding(CONTENT_PADDING)
            .child(content),
    )
}

// Tokens and pure helpers.

#[test]
fn easings_start_at_zero_and_end_at_one() {
    for easing in [
        ease_out_soft(),
        ease_spring(),
        cubic_bezier(0.0, 0.0, 1.0, 1.0),
    ] {
        assert!(easing.eval(0.0).abs() < 1e-4);
        assert!((easing.eval(1.0) - 1.0).abs() < 1e-4);
    }
}

#[test]
fn a_linear_bezier_is_the_identity() {
    let linear = cubic_bezier(0.0, 0.0, 1.0, 1.0);
    for step in 0..=10 {
        let delta = step as f32 / 10.0;
        assert!((linear.eval(delta) - delta).abs() < 1e-3);
    }
}

#[test]
fn ease_out_soft_is_front_loaded_and_never_overshoots() {
    let easing = ease_out_soft();
    assert!(easing.eval(0.25) > 0.6);
    let mut previous = 0.0;
    for step in 1..=100 {
        let value = easing.eval(step as f32 / 100.0);
        assert!(value >= previous - 1e-4 && value <= 1.0 + 1e-4);
        previous = value;
    }
}

#[test]
fn ease_spring_overshoots_and_settles() {
    let easing = ease_spring();
    let peak = (1..100)
        .map(|step| easing.eval(step as f32 / 100.0))
        .fold(0.0_f32, f32::max);
    assert!(peak > 1.02 && peak < 1.2, "peak {peak}");
}

#[test]
fn slider_value_maps_the_knob_centre_to_0_through_100() {
    // A 218 pt track: the knob's centre travels from 9 to 209.
    assert_eq!(slider_value(218.0, 9.0), 0.0);
    assert_eq!(slider_value(218.0, -50.0), 0.0);
    assert_eq!(slider_value(218.0, 109.0), 50.0);
    assert_eq!(slider_value(218.0, 209.0), 100.0);
    assert_eq!(slider_value(218.0, 300.0), 100.0);
    assert_eq!(slider_value(218.0, 59.4), 25.0);
}

#[test]
fn mix_color_blends_the_encoded_values() {
    let (from, to) = (rgb(0x000000), rgb(0xffffff));
    assert_eq!(mix_color(from, to, 0.0), from);
    assert_eq!(mix_color(from, to, -1.0), from);
    let end = mix_color(from, to, 2.0);
    assert!((end.r - 1.0).abs() < 1e-4 && (end.a - 1.0).abs() < 1e-6);
    // Halfway from black to white is #808080, not linear 50% (#bcbcbc).
    let middle = mix_color(from, to, 0.5);
    let grey = rgb(0x808080);
    assert!(
        (middle.r - grey.r).abs() < 2e-3,
        "{} vs {}",
        middle.r,
        grey.r
    );
    let faded = mix_color(alpha(0x000000, 0.12), rgb(ACCENT), 0.5);
    assert!((faded.a - 0.56).abs() < 1e-4);
}

#[test]
fn a_fill_over_its_shadow_composites_like_the_two_layers() {
    // White at 70% over black at 14.5% over white.
    let over = |top: f32, top_alpha: f32, under: f32| top * top_alpha + under * (1.0 - top_alpha);
    let layered = over(1.0, 0.7, over(0.0, 0.145, 1.0));
    let merged = over_shadow(alpha(WHITE, 0.7), 0.145);
    let [value, ..] = encoded(merged);
    assert!((over(value, merged.a, 1.0) - layered).abs() < 1e-4);
}

#[test]
fn rich_text_markup_splits_into_plain_copy_and_bold_ranges() {
    let (plain, bold) = parse_bold("macOS asks **T3 Code** for **access**.");
    assert_eq!(plain, "macOS asks T3 Code for access.");
    assert_eq!(bold, vec![11..18, 23..29]);
    assert_eq!(&plain[bold[0].clone()], "T3 Code");
    let (plain, bold) = parse_bold("No markup");
    assert_eq!(plain, "No markup");
    assert!(bold.is_empty());
}

#[test]
fn window_sizes_match_the_gpui_windows() {
    assert_eq!(settings_window_size(), (560.0, 760.0));
    assert_eq!(onboarding_window_size(), (760.0, 600.0));
    assert_eq!(TITLEBAR_HEIGHT, 48.0);
    assert_eq!(TRAFFIC_LIGHT_INSET, 18.0);
}

// Layout.

fn lines_view(_: &Fixture, _: &mut Cx<Fixture>) -> El {
    page(
        col()
            .items_start()
            .child(label("Capture screen", TEXT_BASE, REGULAR, rgb(INK)).key("base"))
            .child(label("Capture screen", TEXT_HINT, REGULAR, rgb(MUTED)).key("hint"))
            .child(label("Capture screen", TEXT_TITLE, SEMIBOLD, rgb(INK)).key("title")),
    )
}

#[test]
fn a_line_of_text_is_as_tall_as_gpui_made_it() {
    let runtime = runtime(lines_view, (400.0, 300.0));
    for (key, size) in [
        ("base", TEXT_BASE),
        ("hint", TEXT_HINT),
        ("title", TEXT_TITLE),
    ] {
        let height = frame(&runtime, key)[3];
        assert!(
            (height - size * std::f32::consts::GOLDEN_RATIO).abs() < 0.26,
            "{key}: {height} for {size} pt"
        );
    }
}

fn frame_view(_: &Fixture, _: &mut Cx<Fixture>) -> El {
    window_frame()
        .child(titlebar(Some("Settings")).key("titlebar"))
        .child(col().key("body").grow(1.0))
}

#[test]
fn the_window_frame_fills_the_window_under_a_48_pt_titlebar() {
    let mut runtime = runtime(frame_view, (560.0, 760.0));
    assert_eq!(frame(&runtime, "window"), [0.0, 0.0, 560.0, 760.0]);
    assert_eq!(
        frame(&runtime, "titlebar"),
        [0.0, 0.0, 560.0, TITLEBAR_HEIGHT]
    );
    assert_eq!(frame(&runtime, "body"), [0.0, 48.0, 560.0, 712.0]);
    resize(&mut runtime, (700.0, 500.0));
    assert_eq!(frame(&runtime, "window"), [0.0, 0.0, 700.0, 500.0]);
    assert_eq!(frame(&runtime, "body"), [0.0, 48.0, 700.0, 452.0]);
}

fn settings_row_view(_: &Fixture, _: &mut Cx<Fixture>) -> El {
    page(divided_card([settings_row(
        "Screen Recording",
        Some(row_description(LONG_COPY)),
        el().key("control").size(120.0, 32.0),
    )
    .key("row")]))
}

#[test]
fn settings_row_wraps_copy_without_moving_the_control() {
    let mut runtime = runtime(settings_row_view, (560.0, 400.0));
    let mut heights = Vec::new();
    for width in [560.0, 420.0, 300.0] {
        resize(&mut runtime, (width, 400.0));
        let row = frame(&runtime, "row");
        let copy = frame(&runtime, "settings-copy");
        let control = frame(&runtime, "control");
        assert_close(row[0], CONTENT_PADDING, "row left");
        assert_close(right(row), width - CONTENT_PADDING, "row right");
        assert_close(control[2], 120.0, "control width");
        assert_close(control[3], 32.0, "control height");
        assert_close(right(control), right(row) - SPACE_4, "control right");
        assert_close(copy[0], row[0] + SPACE_4, "copy left");
        assert_close(right(copy), control[0] - SPACE_4, "copy right");
        // The control stays centred on the copy beside it.
        assert_close(
            control[1] + control[3] / 2.0,
            row[1] + row[3] / 2.0,
            "control centre",
        );
        assert!(
            runtime.overflow_warnings().is_empty(),
            "overflow at {width}"
        );
        heights.push(row[3]);
    }
    assert!(
        heights[0] < heights[1] && heights[1] < heights[2],
        "the row grows as its copy wraps: {heights:?}"
    );
}

fn segmented_view(state: &Fixture, _: &mut Cx<Fixture>) -> El {
    page(segmented(
        "mode",
        &[(0_u8, "Show preview"), (1, "Open editor"), (2, "Just copy")],
        state.mode,
        |state: &mut Fixture, mode, _| state.mode = mode,
    ))
}

#[test]
fn segmented_items_share_the_track_equally() {
    // 560 less the padding on both sides: the Settings window's 504 pt track.
    let runtime = runtime(segmented_view, (560.0, 200.0));
    let track = frame(&runtime, "mode");
    assert_close(track[2], 504.0, "track width");
    assert_close(track[3], SEGMENT_HEIGHT + 4.0, "track height");
    let items = [0, 1, 2].map(|index| frame(&runtime, &format!("segment-{index}")));
    for item in items {
        assert_close(item[2], items[0][2], "item width");
        assert_close(item[3], SEGMENT_HEIGHT, "item height");
        assert_close(item[1], track[1] + 2.0, "item top");
    }
    assert_close(items[0][0], track[0] + 2.0, "first item left");
    assert_close(right(items[2]), right(track) - 2.0, "last item right");
    assert_close(items[1][0], right(items[0]), "items touch");
}

#[test]
fn pressing_a_segment_selects_it() {
    let mut runtime = runtime(segmented_view, (560.0, 200.0));
    click(&mut runtime, "segment-2");
    assert_eq!(runtime.state.mode, 2);
    let tree = runtime.accessibility_json();
    let chosen = node(&tree, "segment-2").expect("the segment is in the tree");
    assert!(has_state(chosen, "checked"), "{chosen:?}");
    let other = node(&tree, "segment-0").expect("the segment is in the tree");
    assert!(!has_state(other, "checked"), "{other:?}");
}

fn compact_row_view(_: &Fixture, _: &mut Cx<Fixture>) -> El {
    page(divided_card([
        compact_row("Capture screen", el().key("short-control").size(92.0, 28.0)).key("short"),
        compact_row(
            "A label far too long for one line of a row this narrow, so it ends in an ellipsis",
            el().key("control").size(92.0, 28.0),
        )
        .key("long"),
    ]))
}

#[test]
fn compact_row_truncates_its_label_and_keeps_the_control() {
    let mut runtime = runtime(compact_row_view, (560.0, 300.0));
    for width in [560.0, 300.0] {
        resize(&mut runtime, (width, 300.0));
        let row = frame(&runtime, "long");
        let control = frame(&runtime, "control");
        let label = frame(&runtime, "long/compact-label");
        assert_close(row[3], COMPACT_ROW_HEIGHT, "row height");
        assert_close(right(control), right(row) - SPACE_4, "control right");
        assert_close(control[2], 92.0, "control width");
        assert_close(label[0], row[0] + SPACE_4, "label left");
        assert_close(right(label), control[0] - SPACE_4, "label right");
        assert!(label[3] < 1.5 * line_height(TEXT_BASE), "one line");
        assert!(runtime.overflow_warnings().is_empty());
    }
}

#[test]
fn divided_card_rows_are_a_hairline_apart() {
    let runtime = runtime(compact_row_view, (560.0, 300.0));
    let (first, second) = (frame(&runtime, "short"), frame(&runtime, "long"));
    let divider = frame(&runtime, "divider-1");
    assert_close(divider[3], 1.0, "divider height");
    assert_close(divider[2], first[2], "divider width");
    assert_close(divider[1], bottom(first), "divider top");
    assert_close(second[1], bottom(first) + 1.0, "second row top");
    assert!(runtime.presented("divider-0").is_none());
}

fn section_view(_: &Fixture, _: &mut Cx<Fixture>) -> El {
    page(
        section(
            "System",
            Some(link_button("guide", "Open Setup Guide", count)),
        )
        .key("section")
        .child(card().key("card").h(40.0))
        .child(hint(LONG_COPY).key("hint")),
    )
}

#[test]
fn a_section_puts_its_aside_at_the_right_and_its_children_10_pt_apart() {
    let runtime = runtime(section_view, (360.0, 400.0));
    let section = frame(&runtime, "section");
    let (aside, card, hint) = (
        frame(&runtime, "guide"),
        frame(&runtime, "card"),
        frame(&runtime, "hint"),
    );
    assert_close(right(aside), right(section), "aside right");
    assert_close(card[2], section[2], "card width");
    assert_close(card[1], bottom(aside).max(section[1]) + 10.0, "card top");
    assert_close(hint[1], bottom(card) + 10.0, "hint top");
    // The hint wraps inside the section.
    assert!(hint[2] <= section[2] + EPSILON);
    assert!(hint[3] > 1.5 * line_height(TEXT_HINT));
    assert!(runtime.overflow_warnings().is_empty());
}

// What GPUI did differently: the pitfalls a port runs into.

fn wrapping_view(_: &Fixture, _: &mut Cx<Fixture>) -> El {
    page(
        col()
            .items_start()
            .gap(8.0)
            // A row sizes its children to their content: the copy has no
            // width to wrap in.
            .child(
                row()
                    .key("in-row")
                    .w(200.0)
                    .child(hint(LONG_COPY).key("loose")),
            )
            // A column stretches them to its width.
            .child(
                col()
                    .key("in-col")
                    .w(200.0)
                    .child(hint(LONG_COPY).key("stretched")),
            )
            // In a row, the copy takes the room that is left.
            .child(
                row()
                    .key("beside")
                    .w(200.0)
                    .gap(8.0)
                    .child(hint(LONG_COPY).key("grown").grow(1.0).min_w(0.0))
                    .child(el().key("fixed").size(40.0, 20.0)),
            ),
    )
}

#[test]
fn copy_wraps_only_where_it_is_given_a_width() {
    let runtime = runtime(wrapping_view, (900.0, 600.0));
    let one_line = line_height(TEXT_HINT);
    let loose = frame(&runtime, "loose");
    assert!(loose[2] > 200.0, "a row's text child keeps its full width");
    assert!(loose[3] < 1.5 * one_line);
    let stretched = frame(&runtime, "stretched");
    assert_close(stretched[2], 200.0, "a column's child takes its width");
    assert!(stretched[3] > 2.5 * one_line);
    let (grown, fixed) = (frame(&runtime, "grown"), frame(&runtime, "fixed"));
    assert_close(grown[2], 200.0 - 8.0 - 40.0, "copy beside a control");
    assert_close(
        right(fixed),
        right(frame(&runtime, "beside")),
        "the control",
    );
}

fn shrinking_view(_: &Fixture, _: &mut Cx<Fixture>) -> El {
    let long = || label(LONG_COPY, TEXT_BASE, REGULAR, rgb(INK));
    page(
        col()
            .items_start()
            .gap(8.0)
            .child(
                row()
                    .key("rigid")
                    .w(200.0)
                    .child(long())
                    .child(el().key("pushed").size(40.0, 20.0)),
            )
            .child(
                row()
                    .key("fitted")
                    .w(200.0)
                    .child(long().key("cut").grow(1.0).truncate())
                    .child(el().key("kept").size(40.0, 20.0)),
            ),
    )
}

#[test]
fn nothing_shrinks_until_it_is_told_to() {
    let runtime = runtime(shrinking_view, (900.0, 300.0));
    // GPUI's flex children shrank by default; Rune's do not.
    assert!(right(frame(&runtime, "pushed")) > right(frame(&runtime, "rigid")) + 100.0);
    assert_close(
        right(frame(&runtime, "kept")),
        right(frame(&runtime, "fitted")),
        "a control beside truncated text",
    );
    assert_close(frame(&runtime, "cut")[2], 160.0, "truncated text");
}

// Controls.

fn controls_view(state: &Fixture, _: &mut Cx<Fixture>) -> El {
    let frame = page(
        col()
            .items_start()
            .gap(12.0)
            .child(button(
                "save",
                "Save",
                ButtonVariant::Ghost,
                Some("⌘S"),
                count,
            ))
            .child(button("copy", "Copy", ButtonVariant::Primary, None, count))
            .child(switch_toggle(
                "launch",
                "Launch at login",
                state.on,
                false,
                |state: &mut Fixture, _| state.on = !state.on,
            ))
            .child(switch_toggle(
                "locked",
                "Unavailable",
                false,
                true,
                |state: &mut Fixture, _| state.on = !state.on,
            ))
            .child(status_pill(true, "Granted").key("granted"))
            .child(status_pill(false, "Not granted").key("missing"))
            .child(col().w(218.0).child(slider(
                "gap",
                "Gap",
                state.value,
                None,
                |state: &mut Fixture, value, _| state.value = value,
            )))
            .child(titlebar_toggle(
                "rail",
                "sidebar.left",
                "⌘B",
                "Recent captures",
                state.on,
                count,
            ))
            .child(key_caps(
                &["⌃".to_owned(), "⇧".to_owned(), "4".to_owned()],
                KeyCapSize::Medium,
            )),
    );
    match state.toast {
        Some(generation) => frame.child(toast(generation, "Image copied")),
        None => frame,
    }
}

#[test]
fn controls_have_the_sizes_of_the_gpui_kit() {
    let runtime = runtime(controls_view, (560.0, 600.0));
    assert_close(frame(&runtime, "save")[3], BUTTON_HEIGHT, "button height");
    assert_close(frame(&runtime, "copy")[3], BUTTON_HEIGHT, "button height");
    let switch = frame(&runtime, "launch");
    assert_eq!([switch[2], switch[3]], [SWITCH_WIDTH, SWITCH_HEIGHT]);
    let knob = frame(&runtime, "launch/knob");
    assert_eq!([knob[2], knob[3]], [SWITCH_KNOB, SWITCH_KNOB]);
    assert_close(knob[0], switch[0] + 2.0, "knob left when off");
    assert_close(knob[1], switch[1] + 2.0, "knob top");
    assert_close(
        frame(&runtime, "granted")[3],
        STATUS_PILL_HEIGHT,
        "pill height",
    );
    assert_close(
        frame(&runtime, "rail")[3],
        TOOLBAR_TOGGLE_HEIGHT,
        "toggle height",
    );
    assert!(runtime.overflow_warnings().is_empty());
}

#[test]
fn a_press_reaches_a_button_and_space_presses_the_focused_one() {
    let mut runtime = runtime(controls_view, (560.0, 600.0));
    // Tab reaches the controls in order; GPUI's could not be focused.
    assert_eq!(focused(&runtime), None);
    press_key(&mut runtime, Key::Tab);
    assert_eq!(focused(&runtime).as_deref(), Some("save"));
    press_key(&mut runtime, Key::Text(" ".into()));
    assert_eq!(runtime.state.presses, 1);
    press_key(&mut runtime, Key::Tab);
    press_key(&mut runtime, Key::Tab);
    assert_eq!(focused(&runtime).as_deref(), Some("launch"));
    press_key(&mut runtime, Key::Text(" ".into()));
    assert!(runtime.state.on);
    click(&mut runtime, "save");
    click(&mut runtime, "copy");
    assert_eq!(runtime.state.presses, 3);
}

#[test]
fn the_switch_knob_crosses_16_pt_over_its_transition() {
    let mut runtime = runtime(controls_view, (560.0, 600.0));
    let start = frame(&runtime, "launch/knob")[0];
    click(&mut runtime, "launch");
    assert!(runtime.state.on);
    // `window_frame` turns Rune's default animations off; the switch keeps
    // its own.
    run(&mut runtime, 0.1);
    let moving = frame(&runtime, "launch/knob")[0] - start;
    assert!(moving > 1.0 && moving < 16.0, "mid-transition at {moving}");
    run(&mut runtime, SWITCH_TRANSITION.as_secs_f64());
    assert_close(
        frame(&runtime, "launch/knob")[0],
        start + 16.0,
        "knob when on",
    );
    click(&mut runtime, "launch");
    run(&mut runtime, 0.5);
    assert!(!runtime.state.on);
    assert_close(frame(&runtime, "launch/knob")[0], start, "knob when off");
}

#[test]
fn a_disabled_switch_ignores_presses_and_focus() {
    let mut runtime = runtime(controls_view, (560.0, 600.0));
    click(&mut runtime, "locked");
    assert!(!runtime.state.on);
    for _ in 0..12 {
        press_key(&mut runtime, Key::Tab);
        assert_ne!(focused(&runtime).as_deref(), Some("locked"));
    }
}

#[test]
fn controls_tell_assistive_technology_what_they_are() {
    let mut runtime = runtime(controls_view, (560.0, 600.0));
    let tree = runtime.accessibility_json();
    let role = |key: &str| {
        let found = node(&tree, key).unwrap_or_else(|| panic!("{key} is not in the tree"));
        (
            found
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            found
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        )
    };
    assert_eq!(role("save"), ("button".into(), "Save".into()));
    assert_eq!(role("launch"), ("switch".into(), "Launch at login".into()));
    assert_eq!(role("gap"), ("slider".into(), "Gap".into()));
    assert_eq!(role("rail").1, "Recent captures");
    assert!(has_state(node(&tree, "locked").unwrap(), "disabled"));
    assert!(!has_state(node(&tree, "launch").unwrap(), "checked"));
    click(&mut runtime, "launch");
    let tree = runtime.accessibility_json();
    assert!(has_state(node(&tree, "launch").unwrap(), "checked"));
}

#[test]
fn the_slider_follows_the_pointer_and_the_arrow_keys() {
    let mut runtime = runtime(controls_view, (560.0, 600.0));
    let track = frame(&runtime, "gap");
    assert_close(track[2], 218.0, "track width");
    let y = track[1] + track[3] / 2.0;
    // A press lands the knob's centre under the pointer.
    runtime.pointer_move(track[0] + 109.0, y);
    runtime.pointer_down(track[0] + 109.0, y);
    runtime.frame(DT);
    assert_eq!(runtime.state.value, 50.0);
    // The drag keeps going outside the track.
    runtime.pointer_move(track[0] + 59.0, y + 80.0);
    runtime.frame(DT);
    assert_eq!(runtime.state.value, 25.0);
    runtime.pointer_move(track[0] + 400.0, y);
    runtime.frame(DT);
    assert_eq!(runtime.state.value, 100.0);
    runtime.pointer_up(track[0] + 400.0, y);
    runtime.frame(DT);
    // Released, the knob is its own size again at once, as in GPUI.
    let knob = frame(&runtime, "gap/travel/knob");
    assert_close(right(knob), right(track), "knob at 100");
    press_key(&mut runtime, Key::Left);
    assert_eq!(runtime.state.value, 99.0);
    press_key(&mut runtime, Key::Right);
    press_key(&mut runtime, Key::Right);
    assert_eq!(runtime.state.value, 100.0);
}

#[test]
fn the_toast_rises_in_and_fades_out() {
    let mut runtime = runtime(controls_view, (560.0, 600.0));
    assert!(runtime.presented("toast-0").is_none());
    runtime.update(|state, tx| {
        state.toast = Some(0);
        tx.animated();
    });
    runtime.frame(DT);
    run(&mut runtime, 0.05);
    let (entering, opacity) = runtime.presented("toast-0").expect("the toast is mounted");
    assert!(opacity > 0.0 && opacity < 1.0, "entering at {opacity}");
    run(&mut runtime, 0.4);
    let (rested, opacity) = runtime.presented("toast-0").expect("the toast is shown");
    assert_close(opacity, 1.0, "opacity at rest");
    assert!(
        entering[1] > rested[1],
        "it rises: {} to {}",
        entering[1],
        rested[1]
    );
    assert_close(bottom(rested), 600.0 - 80.0, "80 pt above the bottom");
    assert_close(rested[0] + rested[2] / 2.0, 280.0, "centred");
    runtime.update(|state, tx| {
        state.toast = None;
        tx.animated();
    });
    runtime.frame(DT);
    run(&mut runtime, 0.1);
    let (_, opacity) = runtime.presented("toast-0").expect("the toast is leaving");
    assert!(opacity < 1.0, "leaving at {opacity}");
    run(&mut runtime, 0.6);
    assert!(runtime.presented("toast-0").is_none());
}

#[test]
fn a_standard_window_has_a_fixed_size_and_the_48_pt_titlebar() {
    let spec = standard_window(SharedWindowSpec::<Fixture>::new(
        "settings",
        "ss Settings",
        settings_window_size(),
        frame_view,
    ));
    assert!(!spec.options.resizable);
    let titlebar = spec.titlebar.expect("the view draws under the titlebar");
    assert_eq!(titlebar.height(), TITLEBAR_HEIGHT);
    assert_eq!(titlebar.traffic_lights_origin(), Some((18.0, 18.0)));
    assert_eq!(spec.size, (560.0, 760.0));
}

fn shortcut_fields_view(state: &Fixture, _: &mut Cx<Fixture>) -> El {
    let field = |key: &str, value: &str, field_state| {
        shortcut_field(key, "Capture area", value, field_state, count)
    };
    page(
        col()
            .items_end()
            .gap(12.0)
            .child(field("set", "⌃⇧4", ShortcutState::Set))
            .child(field("unset", "Not set", ShortcutState::Unset))
            .child(field("failed", "⌃⌥⇧⌘Backspace", ShortcutState::Failed))
            .child(field(
                "recording",
                "Press keys…",
                if state.on {
                    ShortcutState::Set
                } else {
                    ShortcutState::Recording
                },
            )),
    )
}

#[test]
fn a_shortcut_field_is_28_pt_high_and_at_least_92_pt_wide() {
    let mut runtime = runtime(shortcut_fields_view, (560.0, 400.0));
    for key in ["set", "unset"] {
        let [_, _, width, height] = frame(&runtime, key);
        assert_close(width, 92.0, key);
        assert_close(height, 28.0, key);
    }
    // A longer shortcut widens its field, 10 pt either side of the text.
    let [_, _, width, height] = frame(&runtime, "failed");
    assert!(width > 92.0, "failed is {width} wide");
    assert_close(height, 28.0, "failed height");
    // Every field ends at the same edge.
    for key in ["unset", "failed", "recording"] {
        assert_close(
            right(frame(&runtime, key)),
            right(frame(&runtime, "set")),
            key,
        );
    }
    // GPUI's recording border took a point of room on each side.
    let recording = frame(&runtime, "recording")[2];
    runtime.update(|state, _| state.on = true);
    runtime.frame(DT);
    assert_close(recording - frame(&runtime, "recording")[2], 2.0, "border");
    assert!(runtime.overflow_warnings().is_empty());
}

#[test]
fn a_shortcut_field_is_a_button_named_after_its_shortcut() {
    let mut runtime = runtime(shortcut_fields_view, (560.0, 400.0));
    let tree = runtime.accessibility_json();
    let field = node(&tree, "set").expect("the field is in the tree");
    assert_eq!(field.get("role").and_then(Value::as_str), Some("button"));
    assert_eq!(
        field.get("name").and_then(Value::as_str),
        Some("Capture area, ⌃⇧4")
    );
    click(&mut runtime, "unset");
    assert_eq!(runtime.state.presses, 1);
    press_key(&mut runtime, Key::Text(" ".into()));
    assert_eq!(runtime.state.presses, 2, "the click left it focused");
    assert_eq!(focused(&runtime).as_deref(), Some("unset"));
}

fn rise_in_view(state: &Fixture, _: &mut Cx<Fixture>) -> El {
    let frame = window_frame().child(titlebar(None));
    if state.on {
        frame.child(rise_in(col().key("body").grow(1.0)))
    } else {
        frame
    }
}

#[test]
fn rise_in_fades_up_8_pt_and_leaves_at_once() {
    let mut runtime = runtime(rise_in_view, (560.0, 400.0));
    assert!(runtime.presented("body").is_none());
    runtime.update(|state, tx| {
        state.on = true;
        tx.animated();
    });
    runtime.frame(DT);
    let (start, opacity) = runtime.presented("body").expect("the body is mounted");
    assert!(opacity < 0.2, "starts faded: {opacity}");
    assert!(
        start[1] > 48.0 + 6.0 && start[1] <= 48.0 + 8.0,
        "starts 8 pt low: {}",
        start[1]
    );
    run(&mut runtime, RISE_IN.as_secs_f64() / 2.0);
    let (moving, opacity) = runtime.presented("body").expect("the body is entering");
    // ease-out-soft is front-loaded: most of the way by half time.
    assert!(opacity > 0.5 && opacity < 1.0, "entering at {opacity}");
    assert!(moving[1] < start[1] && moving[1] > 48.0, "at {}", moving[1]);
    run(&mut runtime, RISE_IN.as_secs_f64() / 2.0 + 0.05);
    let (rested, opacity) = runtime.presented("body").expect("the body is shown");
    assert_close(opacity, 1.0, "opacity at rest");
    assert_eq!(rested, [0.0, 48.0, 560.0, 352.0]);

    runtime.update(|state, tx| {
        state.on = false;
        tx.animated();
    });
    runtime.frame(DT);
    assert!(runtime.presented("body").is_none(), "no exit animation");
}

fn row_path_view(_: &Fixture, _: &mut Cx<Fixture>) -> El {
    let folder = |key: &str, path: &str| {
        settings_row(
            "Saved screenshots (⌘S)",
            Some(row_path(path).key(format!("{key}-path"))),
            el().key(format!("{key}-control")).size(81.0, 32.0),
        )
        .key(key.to_owned())
    };
    page(divided_card([
        folder("short", "~/Pictures/ss"),
        folder(
            "long",
            "/Volumes/External Drive/Archive/2026/Screenshots/Work/Clients/Acme/Final/Approved/ss",
        ),
    ]))
}

#[test]
fn a_row_path_stays_on_one_line_and_keeps_the_control() {
    let runtime = runtime(row_path_view, (560.0, 400.0));
    let (short, long) = (frame(&runtime, "short"), frame(&runtime, "long"));
    assert_close(long[3], short[3], "a long path adds no line");
    let path = frame(&runtime, "long-path");
    assert_close(path[3], line_height(TEXT_XS), "one line of mono");
    let control = frame(&runtime, "long-control");
    assert_close(control[2], 81.0, "the control keeps its width");
    assert_close(
        right(control),
        right(frame(&runtime, "short-control")),
        "controls line up",
    );
    assert!(
        right(path) <= control[0] - 16.0 + EPSILON,
        "the path ends {} before the control at {}",
        right(path),
        control[0]
    );
    assert!(runtime.overflow_warnings().is_empty());
}

fn guide_view(state: &Fixture, _: &mut Cx<Fixture>) -> El {
    let choice = |mode: u8, title: &'static str| {
        option_card(
            format!("choice-{mode}"),
            title,
            state.mode == mode,
            move |state: &mut Fixture, _: &mut Tx| state.mode = mode,
        )
        .grow(1.0)
        .min_w(0.0)
        .padding(SPACE_4)
        .child(
            row()
                .gap(SPACE_2)
                .items_center()
                .child(label(title, TEXT_BODY, SEMIBOLD, rgb(INK)))
                .children((mode == 0).then(|| badge("Recommended").key("badge"))),
        )
        .child(card_copy(LONG_COPY).key(format!("copy-{mode}")))
    };
    let keys = ["⌃".to_owned(), "⇧".to_owned(), "5".to_owned()];
    page(
        col()
            .gap(SPACE_4)
            .child(symbol_tile("display").key("tile"))
            .child(
                centered_copy(
                    "In System Settings, switch on **ss** under Screen & System Audio Recording. \
                     This page updates by itself.",
                    font(TEXT_CONTROL, REGULAR).lh(20.0),
                    rgb(INK_SOFT),
                )
                .key("note"),
            )
            .child(
                row()
                    .key("choices")
                    .gap(SPACE_3)
                    .child(choice(0, "Replace"))
                    .child(choice(1, "Keep")),
            )
            .child(divided_card([
                shortcut_row("Record area", None, &keys).key("free"),
                shortcut_row("Record screen", Some("taken by another app"), &keys).key("taken"),
            ]))
            .child(
                row()
                    .key("footer")
                    .items_center()
                    .justify_between()
                    .child(quiet_button("back", "Back", count))
                    .child(step_button("busy", "Continue", true, count))
                    .child(step_button("go", "Continue", false, count)),
            ),
    )
}

#[test]
fn a_step_button_is_36_pt_high_and_dead_while_busy() {
    let mut runtime = runtime(guide_view, (560.0, 640.0));
    let (go, busy) = (frame(&runtime, "go"), frame(&runtime, "busy"));
    assert_close(go[3], 36.0, "height");
    // Dimmed, it is the same button: nothing around it moves.
    assert_eq!(busy[2..], go[2..]);
    // 16 pt either side of the title and the Return hint, 8 pt apart.
    assert!(go[2] > 2.0 * SPACE_4 + SPACE_2, "{} wide", go[2]);

    click(&mut runtime, "busy");
    assert_eq!(runtime.state.presses, 0);
    assert_ne!(focused(&runtime).as_deref(), Some("busy"));
    click(&mut runtime, "go");
    assert_eq!(runtime.state.presses, 1);

    let tree = runtime.accessibility_json();
    for key in ["go", "busy"] {
        let button = node(&tree, key).expect("the button is in the tree");
        assert_eq!(button.get("role").and_then(Value::as_str), Some("button"));
        // The hint is not part of its name.
        assert_eq!(button.get("name").and_then(Value::as_str), Some("Continue"));
        assert_eq!(has_state(button, "disabled"), key == "busy", "{key}");
    }
    assert!(runtime.overflow_warnings().is_empty());
}

#[test]
fn a_quiet_button_is_only_its_title() {
    let mut runtime = runtime(guide_view, (560.0, 640.0));
    let back = frame(&runtime, "back");
    assert_close(back[3], line_height(TEXT_BASE), "one line");
    assert!(back[2] < 40.0, "it hugs its title: {}", back[2]);
    click(&mut runtime, "back");
    assert_eq!(runtime.state.presses, 1);
    press_key(&mut runtime, Key::Text(" ".into()));
    assert_eq!(runtime.state.presses, 2, "the click left it focused");
    let tree = runtime.accessibility_json();
    let button = node(&tree, "back").expect("the button is in the tree");
    assert_eq!(button.get("role").and_then(Value::as_str), Some("button"));
    assert_eq!(button.get("name").and_then(Value::as_str), Some("Back"));
}

#[test]
fn option_cards_share_their_row_and_say_which_is_chosen() {
    let mut runtime = runtime(guide_view, (560.0, 640.0));
    let (first, second) = (frame(&runtime, "choice-0"), frame(&runtime, "choice-1"));
    let row = frame(&runtime, "choices");
    assert_close(first[2], (row[2] - SPACE_3) / 2.0, "half the row");
    assert_close(second[2], first[2], "equal widths");
    assert_close(second[3], first[3], "equal heights");
    // Its copy wraps inside the card, on 19.5 pt lines.
    let copy = frame(&runtime, "copy-1");
    assert_close(copy[2], second[2] - 2.0 * SPACE_4, "inside the padding");
    let lines = copy[3] / 19.5;
    assert!(lines > 1.5, "{LONG_COPY:?} is on {lines} lines");
    assert_close(lines, lines.round(), "whole lines");
    // The badge is a pill around a 10 pt label.
    assert_close(
        frame(&runtime, "badge")[3],
        line_height(TEXT_2XS) + 4.0,
        "badge height",
    );

    let checked = |runtime: &Runtime<Fixture>| {
        let tree = runtime.accessibility_json();
        ["choice-0", "choice-1"].map(|key| {
            let card = node(&tree, key).expect("the card is in the tree");
            let role = card.get("role").and_then(Value::as_str);
            assert_eq!(role, Some("radio-button"));
            has_state(card, "checked")
        })
    };
    assert_eq!(checked(&runtime), [true, false]);
    click(&mut runtime, "choice-1");
    assert_eq!(runtime.state.mode, 1);
    assert_eq!(checked(&runtime), [false, true]);
    // Choosing moves nothing: the ring is a shadow.
    assert_eq!(frame(&runtime, "choice-1"), second);
    let tree = runtime.accessibility_json();
    let card = node(&tree, "choice-1").expect("the card is in the tree");
    assert_eq!(card.get("name").and_then(Value::as_str), Some("Keep"));
    assert!(runtime.overflow_warnings().is_empty());
}

#[test]
fn a_shortcut_row_is_36_pt_and_says_why_its_shortcut_is_taken() {
    let runtime = runtime(guide_view, (560.0, 640.0));
    let (free, taken) = (frame(&runtime, "free"), frame(&runtime, "taken"));
    assert_close(free[3], 36.0, "height");
    assert_close(taken[3], 36.0, "height");
    assert_close(taken[1] - bottom(free), 1.0, "a hairline apart");
    let tree = runtime.accessibility_json();
    let said = |key: &str| {
        let row = node(&tree, key).expect("the row is in the tree");
        let label = node(row, "shortcut-label").expect("the row has a label");
        label.get("name").and_then(Value::as_str).map(str::to_owned)
    };
    assert_eq!(said("free").as_deref(), Some("Record area"));
    assert_eq!(
        said("taken").as_deref(),
        Some("Record screen — taken by another app")
    );
    assert_close(frame(&runtime, "tile")[2], 44.0, "tile width");
    assert_close(frame(&runtime, "tile")[3], 44.0, "tile height");
}

#[test]
fn centred_copy_wraps_and_reads_as_written() {
    let runtime = runtime(guide_view, (560.0, 640.0));
    let note = frame(&runtime, "note");
    assert_close(note[2], 560.0 - 2.0 * CONTENT_PADDING, "the page's width");
    assert_close(note[3], 40.0, "two 20 pt lines");
    // No markup and none of the spaces that hold its lines in place.
    let tree = runtime.accessibility_json();
    let copy = node(&tree, "note").expect("the copy is in the tree");
    assert_eq!(
        copy.get("name").and_then(Value::as_str),
        Some(
            "In System Settings, switch on ss under Screen & System Audio Recording. This page \
             updates by itself."
        )
    );
    assert!(runtime.overflow_warnings().is_empty());
}

fn entrances_view(state: &Fixture, _: &mut Cx<Fixture>) -> El {
    let frame = window_frame().child(titlebar(None));
    if !state.on {
        return frame;
    }
    let block = |key: &str| el().key(key.to_owned()).size(64.0, 64.0);
    frame.child(rise_in_by(
        col()
            .key("body")
            .grow(1.0)
            .child(pop_in(block("popped"), 4.0, true))
            .child(pop_in(block("carried"), 4.0, false)),
        4.0,
    ))
}

#[test]
fn pop_in_springs_past_its_place_and_fades_by_itself() {
    let mut runtime = runtime(entrances_view, (560.0, 400.0));
    runtime.update(|state, tx| {
        state.on = true;
        tx.animated();
    });
    runtime.frame(DT);
    let (body, rising) = runtime.presented("body").expect("the body is mounted");
    assert!(
        body[1] > 48.0 + 3.0 && body[1] < 48.0 + 4.0,
        "the body starts 4 pt low: {}",
        body[1]
    );
    let (popped, fading) = runtime.presented("popped").expect("it is mounted");
    let (carried, riding) = runtime.presented("carried").expect("it is mounted");
    // Each starts its own 4 pt under the body's.
    assert!(
        popped[1] > 48.0 + 6.0 && popped[1] < 48.0 + 8.0,
        "starts at {}",
        popped[1]
    );
    assert_close(carried[1] - popped[1], 64.0, "they move together");
    // One fades on its own curve under the body's; the other only rides it.
    assert!(fading < rising / 2.0, "{fading} under {rising}");
    assert_eq!(riding, rising);

    let mut highest = popped[1];
    for _ in 0..(POP_IN.as_secs_f64() / DT) as usize {
        runtime.frame(DT);
        highest = highest.min(frame(&runtime, "popped")[1]);
    }
    run(&mut runtime, 0.5);
    for (key, top) in [("popped", 48.0), ("carried", 48.0 + 64.0)] {
        let (rested, opacity) = runtime.presented(key).expect("it is shown");
        assert_close(rested[1], top, key);
        assert_close(opacity, 1.0, key);
    }
    assert!(highest < 48.0 - 0.1, "it overshoots: {highest}");

    runtime.update(|state, tx| {
        state.on = false;
        tx.animated();
    });
    runtime.frame(DT);
    assert!(runtime.presented("popped").is_none(), "no exit animation");
}

// The editor's panes and controls.

fn panes_view(state: &Fixture, _: &mut Cx<Fixture>) -> El {
    let image = rune::Pixels::from_rgba(1, 1, vec![40, 120, 220, 255]);
    let swatches = (0..5u8).map(|index| {
        swatch(
            format!("swatch-{index}"),
            "Sky",
            &image,
            state.mode == index,
            (index == 4).then(|| rgb(WHITE)),
            move |state: &mut Fixture, _: &mut Tx| state.mode = index,
        )
    });
    window_frame().child(
        row()
            .key("panes")
            .grow(1.0)
            .min_h(0.0)
            .child(
                side_pane(96.0, PaneEdge::Right)
                    .key("rail")
                    .child(el().key("rail-content").w_full().h(20.0)),
            )
            .child(
                col()
                    .key("middle")
                    .grow(1.0)
                    .min_w(0.0)
                    .padding(20.0)
                    .gap(20.0)
                    .child(shimmer(16.0).key("shimmer").w_full().h(80.0))
                    .child(color_dot([0x11, 0x22, 0x33]).key("dot")),
            )
            .child(
                side_pane(300.0, PaneEdge::Left)
                    .key("panel")
                    .child(row().key("swatches").mx(20.0).gap(8.0).children(swatches)),
            ),
    )
}

#[test]
fn a_side_pane_is_as_wide_as_asked_with_its_hairline_inside() {
    let runtime = runtime(panes_view, (800.0, 400.0));
    let (rail, panel) = (frame(&runtime, "rail"), frame(&runtime, "panel"));
    assert_eq!((rail[0], rail[2], rail[3]), (0.0, 96.0, 400.0));
    assert_eq!((panel[0], panel[2], panel[3]), (500.0, 300.0, 400.0));
    assert_close(frame(&runtime, "middle")[2], 404.0, "what the panes leave");
    // The hairline has a point of the width, on the canvas side.
    let content = frame(&runtime, "rail-content");
    assert_close(content[0], 0.0, "from the window's edge");
    assert_close(content[2], 95.0, "the rail's content");
    let swatches = frame(&runtime, "swatches");
    assert_close(swatches[0], 500.0 + 1.0 + 20.0, "after the hairline");
    assert_close(swatches[2], 300.0 - 1.0 - 40.0, "the panel's content");
}

#[test]
fn swatches_share_their_row_and_say_which_is_chosen() {
    let mut runtime = runtime(panes_view, (800.0, 400.0));
    let row = frame(&runtime, "swatches");
    let each = (row[2] - 4.0 * 8.0) / 5.0;
    let (first, last) = (frame(&runtime, "swatch-0"), frame(&runtime, "swatch-4"));
    assert_close(first[2], each, "a fifth of the row");
    assert_close(right(last), right(row), "the last ends the row");
    // A 44 pt tile over its title, 6 pt apart.
    let tile = frame(&runtime, "swatch-1/tile");
    assert_close(tile[2], each, "as wide as its swatch");
    assert_close(tile[3], 44.0, "tile height");
    assert_close(
        frame(&runtime, "swatch-1")[3],
        44.0 + 6.0 + line_height(TEXT_2XS),
        "tile, gap and title",
    );
    // The image is square, inside the hairline at the top and the sides.
    let image = frame(&runtime, "swatch-1/tile/image");
    assert_close(image[0], tile[0] + 1.0, "inside the left hairline");
    assert_close(image[1], tile[1] + 1.0, "inside the top hairline");
    assert_close(image[2], each - 2.0, "inside both hairlines");
    assert_close(image[3], image[2], "square");

    let checked = |runtime: &Runtime<Fixture>| {
        let tree = runtime.accessibility_json();
        ["swatch-0", "swatch-3"].map(|key| {
            let swatch = node(&tree, key).expect("the swatch is in the tree");
            assert_eq!(swatch.get("name").and_then(Value::as_str), Some("Sky"));
            has_state(swatch, "checked")
        })
    };
    assert_eq!(checked(&runtime), [true, false]);
    click(&mut runtime, "swatch-3");
    assert_eq!(runtime.state.mode, 3);
    assert_eq!(checked(&runtime), [false, true]);
    // Choosing moves nothing: the ring is a shadow.
    assert_eq!(frame(&runtime, "swatch-1/tile"), tile);
    assert!(runtime.overflow_warnings().is_empty());
}

#[test]
fn a_shimmer_pulses_and_a_colour_dot_is_12_pt() {
    let mut runtime = runtime(panes_view, (800.0, 400.0));
    let shimmer = frame(&runtime, "shimmer");
    assert_close(shimmer[2], 404.0 - 40.0, "as wide as it is given");
    assert_close(shimmer[3], 80.0, "as high as it is given");
    // The lighter grey covers it, fading in and out once a period.
    let mut seen = Vec::new();
    for _ in 0..(SHIMMER.as_secs_f64() / DT).ceil() as usize {
        runtime.frame(DT);
        let (pulse, opacity) = runtime.presented("shimmer/pulse").expect("it is mounted");
        assert_eq!(pulse, shimmer);
        seen.push(opacity);
    }
    let lowest = seen.iter().copied().fold(f32::INFINITY, f32::min);
    let highest = seen.iter().copied().fold(0.0, f32::max);
    assert!(lowest < 0.1 && highest > 0.9, "{lowest} to {highest}");

    let dot = frame(&runtime, "dot");
    assert_eq!((dot[2], dot[3]), (12.0, 12.0));
}

fn drag_marks_view(_: &Fixture, _: &mut Cx<Fixture>) -> El {
    let cell = |key: &str, mark: El| {
        el().key(key)
            .size(120.0, 80.0)
            .radius(9.0)
            .child(mark.key(format!("{key}/mark")))
    };
    window_frame().child(
        row()
            .padding(20.0)
            .gap(20.0)
            .child(cell("target", drop_target(9.0)))
            .child(cell("carried", carried_veil(9.0))),
    )
}

#[test]
fn a_drop_target_and_a_veil_cover_what_they_are_laid_over() {
    let runtime = runtime(drag_marks_view, (400.0, 200.0));
    for key in ["target", "carried"] {
        let cell = frame(&runtime, key);
        assert_eq!((cell[2], cell[3]), (120.0, 80.0));
        // The ring is a shadow: it takes no room.
        assert_eq!(frame(&runtime, &format!("{key}/mark")), cell, "{key}");
    }
    assert!(runtime.overflow_warnings().is_empty());
}

fn button_looks_view(state: &Fixture, _: &mut Cx<Fixture>) -> El {
    let count = |state: &mut Fixture, _: &mut Tx| state.presses += 1;
    let toggle = |state: &mut Fixture, _: &mut Tx| state.on = !state.on;
    let wide = |key: &str, disabled: bool| {
        let look = ButtonLook {
            disabled,
            fill: true,
            ..ButtonLook::default()
        };
        button_with(
            key,
            "Copy all",
            ButtonVariant::Ghost,
            Some("⇧⌘C"),
            look,
            count,
        )
    };
    let switch = |key: &str, disabled: bool| {
        let look = ButtonLook {
            on: Some(state.on),
            disabled,
            ..ButtonLook::default()
        };
        button_with(key, "Show", ButtonVariant::Ghost, Some("H"), look, toggle)
    };
    window_frame().child(
        col()
            .w(300.0)
            .padding(20.0)
            .gap(8.0)
            .child(
                row()
                    .gap(SPACE_2)
                    .child(wide("wide", false))
                    .child(switch("switch", false)),
            )
            .child(
                row()
                    .gap(SPACE_2)
                    .child(wide("wide-off", true))
                    .child(switch("switch-off", true)),
            )
            .child(row().child(button(
                "plain",
                "Show",
                ButtonVariant::Ghost,
                Some("H"),
                count,
            )))
            .child(pulsing_copy("Recognizing text…").key("pulsing"))
            .child(card_copy("Recognizing text…").key("still")),
    )
}

/// What tools see of the element keyed `key`.
#[track_caller]
fn element(runtime: &Runtime<Fixture>, key: &str) -> rune::ElementInfo {
    runtime
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no element keyed {key:?}"))
}

/// The colour of the text `copy` inside the element keyed `key`.
#[track_caller]
fn text_color(runtime: &Runtime<Fixture>, key: &str, copy: &str) -> Color {
    let path = element(runtime, key).path;
    runtime
        .elements()
        .into_iter()
        .find(|element| element.path.starts_with(&path) && element.text.as_deref() == Some(copy))
        .and_then(|element| element.text_color)
        .unwrap_or_else(|| panic!("{key} does not say {copy:?}"))
}

#[test]
fn a_button_can_fill_its_row_toggle_and_be_disabled() {
    let mut runtime = runtime(button_looks_view, (300.0, 300.0));
    let (wide, switch) = (frame(&runtime, "wide"), frame(&runtime, "switch"));
    // The one that fills takes what the other leaves of the 260 pt row.
    assert_close(wide[0], 20.0, "the row's left edge");
    assert_close(right(switch), 280.0, "the row's right edge");
    assert_close(switch[0] - right(wide), SPACE_2, "the gap");
    assert_eq!(
        switch[2..],
        frame(&runtime, "plain")[2..],
        "it hugs its title"
    );
    // Its title and hint sit together in the middle.
    let tree = runtime.accessibility_json();
    assert_eq!(
        node(&tree, "wide").and_then(|button| button.get("name")?.as_str()),
        Some("Copy all")
    );
    // Dimmed, both are the same buttons in the same places.
    assert_eq!(frame(&runtime, "wide-off")[2..], wide[2..]);
    assert_eq!(frame(&runtime, "switch-off")[2..], switch[2..]);
    assert_eq!(frame(&runtime, "switch-off")[0], switch[0]);

    // Off, a toggle looks like any ghost button; on, it is accent on
    // accent-soft, over the shadows GPUI drew under it.
    assert_eq!(element(&runtime, "switch").fill, rgb(WHITE));
    assert_eq!(text_color(&runtime, "switch", "Show"), rgb(INK));
    assert!(!has_state(node(&tree, "switch").unwrap(), "checked"));
    click(&mut runtime, "switch");
    assert!(runtime.state.on);
    let (fill, expected) = (
        element(&runtime, "switch").fill,
        over_shadow(accent_soft(), 0.145),
    );
    let channels = |color: Color| [color.r, color.g, color.b, color.a];
    for (actual, expected) in channels(fill).into_iter().zip(channels(expected)) {
        assert!(
            (actual - expected).abs() < 1e-5,
            "{fill:?} is not {expected:?}"
        );
    }
    assert_eq!(text_color(&runtime, "switch", "Show"), rgb(ACCENT));
    assert_eq!(text_color(&runtime, "switch", "H"), rgb(MUTED));
    let tree = runtime.accessibility_json();
    assert!(has_state(node(&tree, "switch").unwrap(), "checked"));
    assert_eq!(frame(&runtime, "switch"), switch, "on, it is the same size");

    // Disabled: every colour at 40%, and nothing presses or focuses it.
    assert!(has_state(node(&tree, "switch-off").unwrap(), "disabled"));
    assert!(has_state(node(&tree, "wide-off").unwrap(), "disabled"));
    assert!(!has_state(node(&tree, "wide").unwrap(), "disabled"));
    assert_eq!(
        text_color(&runtime, "switch-off", "Show"),
        alpha(ACCENT, 0.4)
    );
    assert_eq!(
        text_color(&runtime, "wide-off", "Copy all"),
        alpha(INK, 0.4)
    );
    assert_eq!(text_color(&runtime, "wide-off", "⇧⌘C"), alpha(MUTED, 0.4));
    let dimmed = element(&runtime, "wide-off").fill;
    assert!(
        dimmed.a > 0.4 && dimmed.a < 0.5,
        "white at 40% over its shadows: {dimmed:?}"
    );
    click(&mut runtime, "wide-off");
    click(&mut runtime, "switch-off");
    assert_eq!(runtime.state.presses, 0);
    assert!(runtime.state.on, "the disabled switch did not turn it off");
    click(&mut runtime, "wide");
    assert_eq!(runtime.state.presses, 1);
    // Tab, from the button just pressed, passes the disabled ones by.
    let mut stops = Vec::new();
    for _ in 0..4 {
        press_key(&mut runtime, Key::Tab);
        stops.extend(focused(&runtime));
    }
    assert_eq!(stops, ["switch", "plain", "wide", "switch"]);
    assert!(runtime.overflow_warnings().is_empty());
}

#[test]
fn pulsing_copy_is_card_copy_that_pulses() {
    let mut runtime = runtime(button_looks_view, (300.0, 300.0));
    let (pulsing, still) = (frame(&runtime, "pulsing"), frame(&runtime, "still"));
    assert_close(pulsing[3], 19.5, "one 19.5 pt line");
    assert_eq!(pulsing[3], still[3]);
    assert_eq!(
        text_color(&runtime, "pulsing", "Recognizing text…"),
        rgb(MUTED)
    );
    // The lighter copy lies on the muted one, fading in and out once a period.
    let mut seen = Vec::new();
    for _ in 0..(SHIMMER.as_secs_f64() / DT).ceil() as usize {
        runtime.frame(DT);
        let (pulse, opacity) = runtime.presented("pulsing/pulse").expect("it is mounted");
        assert_eq!(pulse[..2], pulsing[..2]);
        assert_eq!(pulse[3], pulsing[3]);
        seen.push(opacity);
    }
    let lowest = seen.iter().copied().fold(f32::INFINITY, f32::min);
    let highest = seen.iter().copied().fold(0.0, f32::max);
    assert!(lowest < 0.1 && highest > 0.9, "{lowest} to {highest}");
    // Assistive technology reads it once.
    let tree = runtime.accessibility_json();
    let mut said = Vec::new();
    fn collect(node: &Value, said: &mut Vec<String>) {
        said.extend(node.get("name").and_then(Value::as_str).map(str::to_owned));
        for child in node
            .get("children")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            collect(child, said);
        }
    }
    collect(
        node(&tree, "pulsing").expect("it is in the tree"),
        &mut said,
    );
    assert_eq!(said, ["Recognizing text…"]);
}

//! Driving one window in tests. A `Fixture`'s runtime is the app's unopened
//! primary window; these reach the window under `key`, by its elements' keys.

use rune::rune_json::Value;
use rune::{Key, KeyEvent, Mods, Runtime};

use crate::app::Root;
use crate::app::test::settle;

/// One 60 Hz frame.
pub const DT: f64 = 1.0 / 60.0;

/// The window under `key`, to drive and to read.
#[track_caller]
pub fn window<R>(
    runtime: &mut Runtime<Root>,
    key: &str,
    f: impl FnOnce(&mut Runtime<Root>) -> R,
) -> R {
    runtime
        .with_window(key, f)
        .unwrap_or_else(|| panic!("the {key} window is not open"))
}

/// Steps `seconds` of the window's time in frames.
#[track_caller]
pub fn run(runtime: &mut Runtime<Root>, key: &str, seconds: f64) {
    window(runtime, key, |window| {
        for _ in 0..(seconds / DT).ceil() as usize {
            window.frame(DT);
        }
    });
}

/// `element`'s frame as drawn, `[x, y, width, height]` in window points, and
/// its opacity; `None` when it is not on screen.
#[track_caller]
pub fn presented(runtime: &mut Runtime<Root>, key: &str, element: &str) -> Option<([f32; 4], f32)> {
    window(runtime, key, |window| window.presented(element))
}

#[track_caller]
pub fn rect(runtime: &mut Runtime<Root>, key: &str, element: &str) -> [f32; 4] {
    presented(runtime, key, element)
        .unwrap_or_else(|| panic!("no element keyed {element:?}"))
        .0
}

/// A click on `element`, then whatever it started off the UI thread.
#[track_caller]
pub fn click(runtime: &mut Runtime<Root>, key: &str, element: &str) {
    let [x, y, width, height] = rect(runtime, key, element);
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    window(runtime, key, |window| {
        window.pointer_move(x, y);
        window.pointer_down(x, y);
        window.pointer_up(x, y);
        window.frame(DT);
    });
    settle(runtime);
    if runtime.with_window(key, |_| ()).is_some() {
        run(runtime, key, DT);
    }
}

/// A key press in the window, then whatever it started off the UI thread.
/// Keys are handled in the next frame.
pub fn press(runtime: &mut Runtime<Root>, key: &str, pressed: Key, mods: Mods) {
    let sent = runtime.with_window(key, |window| {
        window.key(KeyEvent { key: pressed, mods });
        window.frame(DT);
    });
    if sent.is_some() {
        settle(runtime);
    }
}

fn node<'a>(tree: &'a Value, element: &str) -> Option<&'a Value> {
    if tree.get("key").and_then(Value::as_str) == Some(element) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| node(child, element))
}

fn own_name(node: &Value) -> Option<&str> {
    node.get("name").and_then(Value::as_str)
}

/// What assistive technology calls `element`.
#[track_caller]
pub fn name(runtime: &mut Runtime<Root>, key: &str, element: &str) -> String {
    let tree = window(runtime, key, |window| window.accessibility_json());
    let node = node(&tree, element).unwrap_or_else(|| panic!("{element} is not in the tree"));
    own_name(node).unwrap_or_default().to_owned()
}

/// Everything assistive technology reads in `element`, in order.
#[track_caller]
pub fn says(runtime: &mut Runtime<Root>, key: &str, element: &str) -> Vec<String> {
    fn collect(node: &Value, said: &mut Vec<String>) {
        said.extend(own_name(node).map(str::to_owned));
        for child in node
            .get("children")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            collect(child, said);
        }
    }
    let tree = window(runtime, key, |window| window.accessibility_json());
    let node = node(&tree, element).unwrap_or_else(|| panic!("{element} is not in the tree"));
    let mut said = Vec::new();
    collect(node, &mut said);
    said
}

/// Whether assistive technology is told `element` is in `state`
/// ("checked", "disabled", …).
#[track_caller]
pub fn is(runtime: &mut Runtime<Root>, key: &str, element: &str, state: &str) -> bool {
    let tree = window(runtime, key, |window| window.accessibility_json());
    let node = node(&tree, element).unwrap_or_else(|| panic!("{element} is not in the tree"));
    node.get("states")
        .and_then(Value::as_array)
        .is_some_and(|states| states.iter().any(|value| value.as_str() == Some(state)))
}

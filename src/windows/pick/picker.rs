//! Pick window's pure rules over one window list: which window is
//! highlighted as the pointer moves and ⇥ cycles, the keys, and where the
//! label goes. Everything is in top-left global points, like
//! [`crate::window_list`].

use crate::displays::Rect;
use crate::window_list::{self, WindowInfo};

/// Longest window title the label shows before eliding it.
const TITLE_CHARS: usize = 40;

/// The windows of one snapshot, front to back, and the highlighted one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picker {
    windows: Vec<WindowInfo>,
    highlighted: Option<usize>,
    /// The window the pointer was last found over (its id), so moving
    /// within it keeps a window ⇥ chose.
    under_pointer: Option<u32>,
}

impl Picker {
    pub fn new(windows: Vec<WindowInfo>) -> Self {
        Self {
            windows,
            highlighted: None,
            under_pointer: None,
        }
    }

    pub fn windows(&self) -> &[WindowInfo] {
        &self.windows
    }

    pub fn highlighted(&self) -> Option<&WindowInfo> {
        self.windows.get(self.highlighted?)
    }

    /// The pointer is at a point: once it crosses into another window (or
    /// off every window), that window is highlighted. Returns whether the
    /// highlight changed.
    pub fn pointer_at(&mut self, x: f64, y: f64) -> bool {
        let hit = window_list::hit_test(&self.windows, x, y).map(|window| window.id);
        if hit == self.under_pointer {
            return false;
        }
        self.under_pointer = hit;
        let index = hit.and_then(|id| self.windows.iter().position(|window| window.id == id));
        let changed = index != self.highlighted;
        self.highlighted = index;
        changed
    }

    /// ⇥: the next window back, wrapping to the front.
    pub fn next(&mut self) {
        self.highlighted = cycle(self.windows.len(), self.highlighted, true);
    }

    /// ⇧⇥: the next window forward, wrapping to the back.
    pub fn previous(&mut self) {
        self.highlighted = cycle(self.windows.len(), self.highlighted, false);
    }
}

/// The index ⇥ (`forward`) or ⇧⇥ moves to in a list of `len` windows. From
/// nothing it starts at the front (or the back going backwards).
pub fn cycle(len: usize, current: Option<usize>, forward: bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    Some(match (current, forward) {
        (None, true) => 0,
        (None, false) => len - 1,
        (Some(index), true) => (index + 1) % len,
        (Some(index), false) => (index + len - 1) % len,
    })
}

/// What a key does. Keys are named `tab`, `enter` and `escape`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyCommand {
    Next,
    Previous,
    Capture,
    Back,
}

pub fn key_command(key: &str, shift: bool) -> Option<KeyCommand> {
    match key {
        "tab" if shift => Some(KeyCommand::Previous),
        "tab" => Some(KeyCommand::Next),
        "enter" => Some(KeyCommand::Capture),
        "escape" => Some(KeyCommand::Back),
        _ => None,
    }
}

/// The overlap of two rectangles, if they share any area.
pub fn intersection(a: Rect, b: Rect) -> Option<Rect> {
    let left = a.x.max(b.x);
    let top = a.y.max(b.y);
    let right = (a.x + a.width).min(b.x + b.width);
    let bottom = (a.y + a.height).min(b.y + b.height);
    (right > left && bottom > top).then(|| Rect::new(left, top, right - left, bottom - top))
}

/// `rect` in the local points of a display (or window) at `origin`.
pub fn local(rect: Rect, origin: Rect) -> Rect {
    Rect::new(
        rect.x - origin.x,
        rect.y - origin.y,
        rect.width,
        rect.height,
    )
}

/// The display that shows a window's label: the one with the largest
/// visible part of the window. `None` when the window is on no display.
pub fn label_display(window: Rect, displays: &[Rect]) -> Option<usize> {
    displays
        .iter()
        .enumerate()
        .filter_map(|(index, display)| {
            intersection(window, *display).map(|part| (index, part.width * part.height))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

/// The label's second line: the title and the capture's size in pixels.
pub fn detail(window: &WindowInfo, scale: f64) -> String {
    let size = format!(
        "{} × {}",
        (window.bounds.width * scale).round() as i64,
        (window.bounds.height * scale).round() as i64
    );
    let title = window.title.trim();
    if title.is_empty() {
        size
    } else {
        format!(
            "{} · {size}",
            crate::windows::hud::elide(title, TITLE_CHARS)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(id: u32, bounds: Rect) -> WindowInfo {
        WindowInfo {
            id,
            pid: id as i32,
            app_name: format!("App {id}"),
            title: format!("Window {id}"),
            bounds,
        }
    }

    /// Front to back: 1 overlaps 2, 3 is apart, 4 sits under 1 entirely.
    fn picker() -> Picker {
        Picker::new(vec![
            window(1, Rect::new(100.0, 100.0, 400.0, 300.0)),
            window(2, Rect::new(300.0, 200.0, 400.0, 300.0)),
            window(3, Rect::new(900.0, 100.0, 200.0, 200.0)),
            window(4, Rect::new(150.0, 150.0, 100.0, 100.0)),
        ])
    }

    fn highlighted(picker: &Picker) -> Option<u32> {
        picker.highlighted().map(|window| window.id)
    }

    #[test]
    fn the_pointer_highlights_the_frontmost_window_under_it() {
        let mut picker = picker();
        assert_eq!(
            highlighted(&picker),
            None,
            "nothing until the pointer is known"
        );
        assert!(picker.pointer_at(350.0, 250.0));
        assert_eq!(highlighted(&picker), Some(1), "1 is in front of 2 there");
        assert!(picker.pointer_at(600.0, 450.0));
        assert_eq!(highlighted(&picker), Some(2));
        // Window 4 is fully covered by 1, so the pointer never reaches it.
        assert!(picker.pointer_at(200.0, 200.0));
        assert_eq!(highlighted(&picker), Some(1));
        assert!(picker.pointer_at(800.0, 800.0));
        assert_eq!(highlighted(&picker), None, "the desktop highlights nothing");
        assert!(!picker.pointer_at(810.0, 810.0));
    }

    #[test]
    fn tab_walks_front_to_back_and_wraps() {
        let mut picker = picker();
        picker.next();
        assert_eq!(
            highlighted(&picker),
            Some(1),
            "from nothing, the front window"
        );
        picker.next();
        picker.next();
        picker.next();
        assert_eq!(
            highlighted(&picker),
            Some(4),
            "covered windows are reachable"
        );
        picker.next();
        assert_eq!(highlighted(&picker), Some(1), "wraps to the front");
        picker.previous();
        assert_eq!(highlighted(&picker), Some(4), "⇧⇥ wraps to the back");
    }

    #[test]
    fn tab_continues_from_the_window_under_the_pointer() {
        let mut picker = picker();
        picker.pointer_at(600.0, 450.0);
        picker.next();
        assert_eq!(highlighted(&picker), Some(3), "the one after 2");
    }

    #[test]
    fn moving_within_a_window_keeps_what_tab_chose() {
        let mut picker = picker();
        picker.pointer_at(600.0, 450.0);
        picker.next();
        assert!(!picker.pointer_at(610.0, 455.0), "still over 2");
        assert_eq!(highlighted(&picker), Some(3));
        // Crossing into another window takes over again.
        assert!(picker.pointer_at(350.0, 250.0));
        assert_eq!(highlighted(&picker), Some(1));
        // …and so does going back to the window the pointer left.
        picker.next();
        picker.next();
        assert_eq!(highlighted(&picker), Some(3));
        assert!(picker.pointer_at(600.0, 450.0));
        assert_eq!(highlighted(&picker), Some(2));
    }

    #[test]
    fn an_empty_list_highlights_nothing() {
        let mut picker = Picker::new(Vec::new());
        picker.next();
        assert_eq!(picker.highlighted(), None);
        picker.previous();
        assert_eq!(picker.highlighted(), None);
        assert!(!picker.pointer_at(10.0, 10.0));
        assert_eq!(cycle(0, Some(3), true), None);
    }

    #[test]
    fn keys() {
        assert_eq!(key_command("tab", false), Some(KeyCommand::Next));
        assert_eq!(key_command("tab", true), Some(KeyCommand::Previous));
        assert_eq!(key_command("enter", false), Some(KeyCommand::Capture));
        assert_eq!(key_command("escape", false), Some(KeyCommand::Back));
        assert_eq!(key_command("a", false), None);
    }

    #[test]
    fn the_label_goes_on_the_display_showing_most_of_the_window() {
        let displays = [
            Rect::new(0.0, 0.0, 1440.0, 900.0),
            Rect::new(1440.0, -200.0, 1920.0, 1080.0),
        ];
        // 240 pt on the first display, 560 pt on the second.
        let spanning = Rect::new(1200.0, 100.0, 800.0, 500.0);
        assert_eq!(label_display(spanning, &displays), Some(1));
        let left = Rect::new(-300.0, 100.0, 800.0, 500.0);
        assert_eq!(label_display(left, &displays), Some(0), "partly off screen");
        let lost = Rect::new(-3000.0, 100.0, 800.0, 500.0);
        assert_eq!(label_display(lost, &displays), None);
    }

    #[test]
    fn a_window_partly_off_screen_is_clipped_to_the_display() {
        let display = Rect::new(1440.0, -200.0, 1920.0, 1080.0);
        let window = Rect::new(3000.0, 600.0, 800.0, 500.0);
        let visible = intersection(window, display).unwrap();
        assert_eq!(visible, Rect::new(3000.0, 600.0, 360.0, 280.0));
        assert_eq!(
            local(visible, display),
            Rect::new(1560.0, 800.0, 360.0, 280.0)
        );
        assert_eq!(
            intersection(
                Rect::new(0.0, 0.0, 10.0, 10.0),
                Rect::new(10.0, 0.0, 5.0, 5.0)
            ),
            None
        );
    }

    #[test]
    fn the_detail_line_names_the_title_and_pixel_size() {
        let mut notes = window(1, Rect::new(0.0, 0.0, 420.0, 520.0));
        notes.title = "Release checklist".into();
        assert_eq!(detail(&notes, 2.0), "Release checklist · 840 × 1040");
        notes.title = " ".into();
        assert_eq!(detail(&notes, 1.0), "420 × 520");
        notes.title = "A".repeat(60);
        assert!(detail(&notes, 2.0).starts_with(&format!("{}…", "A".repeat(39))));
    }
}

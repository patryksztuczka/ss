//! The editor's text layer (port of `TextLayer.tsx`): the text recognised in
//! a single capture, selected right on the image and copied from there.
//!
//! [`State`], one per editor window (`Editor::text`), holds the recognition,
//! the selection, the press that may become a drag and whether the text is
//! highlighted. The pure parts are elsewhere: `text_selection` (the glyphs,
//! hit-testing, word-granular selection), `ocr` and `actions::recognize`
//! (one recognition per capture, shared by everyone asking).
//!
//! Where it attaches:
//!
//! - [`capture_shown`]: the window shows another capture. The selection goes,
//!   the highlight stays, and the capture's text is asked for; an answer for
//!   a capture the window has since left is dropped (`Editor::showing`). A
//!   collage has no text: coming back from one to a single capture goes
//!   through `super::show_capture` too.
//! - [`layer`]: over the composition, one box per glyph (drawn when
//!   highlighted or selected, the text cursor over each) and one `on_drag`
//!   that selects: a drag from a word, a double-click (the word), a
//!   triple-click (the line).
//! - [`backdrop_pressed`]: a press beside the image clears the selection.
//! - [`on_key`]: H, Esc with a selection, ⌘C with a selection, ⇧⌘C.
//! - [`panel_section`]: the Text section, last in the panel.
//! - [`preview`]: `ss preview editor --highlight` / `--select N`.

use std::sync::Arc;

use rune::{Cursor, Drag, El, Key, KeyEvent, Phase, Tx, el, row};

use super::stage::{Placement, Subject};
use super::{Editor, notify};
use crate::actions::{self, OcrResult};
use crate::app::Root;
use crate::compose;
use crate::desktop_ui::{
    ACCENT, ButtonLook, ButtonVariant, SPACE_2, TEXT_HIGHLIGHT_ALPHA, TEXT_SELECTION_ALPHA, alpha,
    button_with, card_copy, pulsing_copy, section,
};
use crate::ocr::TextLayout;
use crate::preview::Options;
use crate::text_selection::{self, Glyph, Selection};
use crate::windows;

/// The layer's key on the composition; a glyph's box is `glyph-<index>` on it.
pub(super) const LAYER: &str = "text-layer";
/// A press on a word selects once it has moved this far, in points.
const SELECT_THRESHOLD: f32 = 2.0;
/// A glyph box's corner radius, as a part of its height.
const BOX_RADIUS: f32 = 0.15;

/// What the window knows of its capture's text.
#[derive(Default)]
pub(super) struct State {
    recognition: Recognition,
    selection: Option<Selection>,
    /// The press on a word that a drag turns into a selection.
    press: Option<Press>,
    /// Whether every glyph is outlined. Carries over from capture to capture.
    highlight: bool,
}

#[derive(Default)]
enum Recognition {
    #[default]
    Loading,
    Failed,
    Ready {
        layout: Arc<TextLayout>,
        /// Its selectable boxes in reading order, in image pixels.
        glyphs: Vec<Glyph>,
    },
}

impl From<OcrResult> for Recognition {
    fn from(result: OcrResult) -> Self {
        match result {
            Ok(layout) => Self::Ready {
                glyphs: text_selection::glyphs(&layout),
                layout,
            },
            Err(error) => {
                tracing::warn!(%error, "text recognition failed");
                Self::Failed
            }
        }
    }
}

struct Press {
    /// The glyph under the press.
    anchor: usize,
    /// Whether the pointer has gone [`SELECT_THRESHOLD`] from the press.
    moved: bool,
}

impl State {
    /// The recognised lines; none until there is text.
    fn lines(&self) -> usize {
        match &self.recognition {
            Recognition::Ready { layout, .. } => layout.lines.len(),
            Recognition::Loading | Recognition::Failed => 0,
        }
    }

    /// What ⌘C copies: the selected words, if any are.
    fn selected_text(&self) -> Option<String> {
        let (Recognition::Ready { glyphs, .. }, Some(selection)) =
            (&self.recognition, self.selection)
        else {
            return None;
        };
        let text = text_selection::selected_text(glyphs, selection);
        (!text.is_empty()).then_some(text)
    }
}

/// The editor of the window `tx` runs in, while it shows a single capture.
fn single<'a>(root: &'a mut Root, tx: &Tx) -> Option<(String, &'a mut Editor)> {
    let window = tx.window_key()?.to_owned();
    let editor = root.windows.editor.editors.get_mut(&window)?;
    (!editor.picks.is_collage()).then_some((window, editor))
}

/// The window `window` now shows the capture `Editor::id`.
pub(super) fn capture_shown(root: &mut Root, window: &str, tx: &mut Tx) {
    let Some(editor) = root.windows.editor.editors.get_mut(window) else {
        return;
    };
    editor.text = State {
        highlight: editor.text.highlight,
        ..State::default()
    };
    let (id, showing) = (editor.id.clone(), editor.showing);
    let window = window.to_owned();
    actions::recognize(root, &id, tx, move |root, result, _| {
        // Only the showing that asked is waiting for it.
        if let Some(editor) = root.windows.editor.editors.get_mut(&window)
            && editor.showing == showing
        {
            editor.text.recognition = result.into();
        }
    });
}

/// Where a point on the layer is in the capture: image pixels from the
/// layer's points.
#[derive(Clone, Copy)]
struct ToImage {
    /// Points per composition pixel.
    scale: f32,
    /// The layer's corner from the composition's own, in points.
    offset: (f32, f32),
    /// Where the image sits in the composition, in pixels.
    image: (f64, f64),
}

impl ToImage {
    fn point(self, x: f32, y: f32) -> (f64, f64) {
        let scale = f64::from(self.scale);
        (
            f64::from(x + self.offset.0) / scale - self.image.0,
            f64::from(y + self.offset.1) / scale - self.image.1,
        )
    }
}

/// A box over the composition on the device pixels GPUI's layout gave it:
/// `[x, y, width, height]` in points from the placement's corner, for a box
/// `[left, top, width, height]` in points from the composition's own.
///
/// GPUI rounded as taffy does: a position by itself, relative to its parent
/// (the composition, whose own corner rounded the same way), and a size as
/// the difference of its two edges rounded where they fall in the window.
/// Rune rounds each edge where it falls, which puts a third of the boxes a
/// device pixel off, so the boxes are handed over already whole.
fn on_device_pixels(placement: Placement, [left, top, width, height]: [f64; 4]) -> [f32; 4] {
    let device = f64::from(placement.device);
    let axis = |origin: f32, corner: f32, start: f64, length: f64| {
        let (origin, start) = (f64::from(origin) * device, start * device);
        let near = origin.round() + start.round();
        // The stage is on whole device pixels, so its place does not count.
        let unrounded = origin + start;
        let length = (unrounded + length * device).round() - unrounded.round();
        (
            ((near - f64::from(corner) * device) / device) as f32,
            (length / device) as f32,
        )
    };
    let (x, width) = axis(placement.origin.0, placement.x, left, width);
    let (y, height) = axis(placement.origin.1, placement.y, top, height);
    [x, y, width, height]
}

/// The highlight, the selection and the selecting drag, over the
/// composition. Only a single capture whose text is known has one.
pub(super) fn layer(editor: &Editor, subject: &Subject, placement: Placement) -> Option<El> {
    let Subject::Single { source, .. } = subject else {
        return None;
    };
    let text = &editor.text;
    let Recognition::Ready { glyphs, .. } = &text.recognition else {
        return None;
    };
    let layout = compose::compute_layout(&editor.style, source.width(), source.height());
    let to_image = ToImage {
        scale: placement.scale,
        offset: (
            placement.x - placement.origin.0,
            placement.y - placement.origin.1,
        ),
        image: (layout.image.x as f64, layout.image.y as f64),
    };
    // As GPUI placed them: in `f32` points from the composition's corner.
    let scale = placement.scale;
    let (image_x, image_y) = (layout.image.x as f32 * scale, layout.image.y as f32 * scale);
    let boxes = glyphs.iter().enumerate().map(|(index, glyph)| {
        let selected = text
            .selection
            .is_some_and(|selection| selection.contains(index));
        let [x, y, width, height] = on_device_pixels(
            placement,
            [
                f64::from(image_x + glyph.x as f32 * scale),
                f64::from(image_y + glyph.y as f32 * scale),
                f64::from(glyph.width as f32 * scale),
                f64::from(glyph.height as f32 * scale),
            ],
        );
        let glyph_box = el()
            .key(format!("glyph-{index}"))
            .absolute(x, y)
            .size(width, height)
            .radius(glyph.height as f32 * scale * BOX_RADIUS)
            .cursor(Cursor::Text)
            .a11y_hidden();
        if selected {
            glyph_box.fill(alpha(ACCENT, TEXT_SELECTION_ALPHA))
        } else if text.highlight {
            glyph_box.fill(alpha(ACCENT, TEXT_HIGHLIGHT_ALPHA))
        } else {
            glyph_box
        }
    });
    Some(
        el().key(LAYER)
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            // The composition rises in; its boxes change at once.
            .instant_changes()
            .on_drag(move |root: &mut Root, drag: &mut Drag, tx: &mut Tx| {
                dragged(root, drag, to_image, tx);
            })
            .children(boxes),
    )
}

/// A press on the image and the drag that follows. A press on a word may
/// become a drag selection; the second press of a double-click selects the
/// word, the third the line; a press on no word clears the selection.
fn dragged(root: &mut Root, drag: &Drag, to_image: ToImage, tx: &mut Tx) {
    let Some((_, editor)) = single(root, tx) else {
        return;
    };
    let State {
        recognition: Recognition::Ready { glyphs, .. },
        selection,
        press,
        ..
    } = &mut editor.text
    else {
        return;
    };
    let (x, y) = to_image.point(drag.x, drag.y);
    match drag.phase {
        Phase::Down => {
            *press = None;
            *selection = match (text_selection::hit_test(glyphs, x, y), drag.clicks) {
                (Some(index), 2) => Some(Selection::word(index)),
                (Some(index), clicks) if clicks >= 3 => Some(Selection::line(glyphs, index)),
                (Some(index), _) => {
                    *press = Some(Press {
                        anchor: index,
                        moved: false,
                    });
                    None
                }
                (None, _) => None,
            };
        }
        Phase::Move => {
            let Some(press) = press else {
                return;
            };
            if !press.moved && drag.dx.hypot(drag.dy) < SELECT_THRESHOLD {
                return;
            }
            press.moved = true;
            if let Some(focus) = text_selection::nearest(glyphs, x, y) {
                *selection = Some(Selection::new(press.anchor, focus));
            }
            tx.instant();
        }
        Phase::Up => {
            *press = None;
            // Esc during a drag ends the drag and never reaches `on_key`.
            if drag.escaped() {
                *selection = None;
            }
        }
    }
}

/// A press on the stage outside the image, in the window `tx` runs in.
pub(super) fn backdrop_pressed(root: &mut Root, tx: &mut Tx) {
    if let Some((_, editor)) = single(root, tx) {
        editor.text.selection = None;
        editor.text.press = None;
    }
}

/// The text layer's keys: H, Esc with a selection, ⌘C with a selection,
/// ⇧⌘C. `true` for a key taken.
pub(super) fn on_key(root: &mut Root, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some((window, editor)) = single(root, tx) else {
        return false;
    };
    let mods = event.mods;
    if event.key == Key::Escape {
        if mods.cmd || mods.alt || mods.ctrl {
            return false;
        }
        // Without a selection Esc is the editor's: it closes the window.
        editor.text.press = None;
        return editor.text.selection.take().is_some();
    }
    let Some(keystroke) = windows::keys::shortcut(event, tx) else {
        return false;
    };
    match keystroke.key.as_str() {
        "c" if mods.cmd && mods.shift => copy_all(root, &window),
        // Without a selection ⌘C is the editor's: it copies the image.
        "c" if mods.cmd => match editor.text.selected_text() {
            Some(text) => copy(root, &window, &text, "Text copied"),
            None => return false,
        },
        "h" if !(mods.cmd || mods.alt || mods.ctrl) => {
            editor.text.highlight = !editor.text.highlight;
        }
        _ => return false,
    }
    true
}

fn copy(root: &mut Root, window: &str, text: &str, message: &'static str) {
    match root.shell.copy_text(text) {
        Ok(()) => notify(root, window, message),
        Err(error) => tracing::error!(%error, "could not copy text"),
    }
}

/// ⇧⌘C and "Copy all": every recognised line, or a word that there is none.
fn copy_all(root: &mut Root, window: &str) {
    let Some(editor) = root.windows.editor.editors.get(window) else {
        return;
    };
    match &editor.text.recognition {
        Recognition::Ready { layout, .. } if !layout.lines.is_empty() => {
            let text = layout.text();
            copy(root, window, &text, "All text copied");
        }
        _ => notify(root, window, "No text found"),
    }
}

/// The panel's Text section, last in the panel: what was recognised, and the
/// two buttons, which need text.
pub(super) fn panel_section(editor: &Editor) -> Option<El> {
    let text = &editor.text;
    let lines = text.lines();
    let status = match &text.recognition {
        Recognition::Loading => pulsing_copy("Recognizing text…"),
        Recognition::Failed => card_copy("Text recognition unavailable"),
        Recognition::Ready { .. } if lines == 0 => card_copy("No text found"),
        Recognition::Ready { .. } => card_copy(format!(
            "{lines} line{} · select it right on the image",
            if lines == 1 { "" } else { "s" }
        )),
    };
    let disabled = lines == 0;
    let copy_all = button_with(
        "copy-all",
        "Copy all",
        ButtonVariant::Ghost,
        Some("⇧⌘C"),
        ButtonLook {
            disabled,
            fill: true,
            ..ButtonLook::default()
        },
        |root: &mut Root, tx: &mut Tx| {
            if let Some((window, _)) = single(root, tx) {
                copy_all(root, &window);
            }
        },
    );
    let show = button_with(
        "show-text",
        "Show",
        ButtonVariant::Ghost,
        Some("H"),
        ButtonLook {
            on: Some(text.highlight),
            disabled,
            ..ButtonLook::default()
        },
        |root: &mut Root, tx: &mut Tx| {
            if let Some((_, editor)) = single(root, tx) {
                editor.text.highlight = !editor.text.highlight;
            }
        },
    );
    Some(
        section("Text", None)
            .key("panel-text")
            .child(status.key("text-status"))
            .child(
                row()
                    .key("text-actions")
                    .gap(SPACE_2)
                    .child(copy_all)
                    .child(show),
            ),
    )
}

/// `ss preview editor --highlight` and `--select N`: the fixture's text is
/// known already (`preview::editor_fixture`), so nothing is waited for.
pub(super) fn preview(root: &mut Root, window: &str, options: &Options) {
    let Some(id) = root
        .windows
        .editor
        .editors
        .get(window)
        .map(|editor| editor.id.clone())
    else {
        return;
    };
    let known = actions::recognized(root, &id).ok_or_else(|| "not recognised".to_owned());
    let Some(editor) = root.windows.editor.editors.get_mut(window) else {
        return;
    };
    let text = &mut editor.text;
    text.highlight = options.highlight;
    text.recognition = known.into();
    if let (Some(line), Recognition::Ready { glyphs, .. }) = (options.select, &text.recognition)
        && let Some(index) = glyphs.iter().position(|glyph| glyph.line == line)
    {
        text.selection = Some(Selection::line(glyphs, index));
    }
}

#[cfg(test)]
mod tests;

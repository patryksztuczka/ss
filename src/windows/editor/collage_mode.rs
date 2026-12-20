//! Collage mode in the editor window: 2–4 captures on one background, picked
//! with ⌘-click in the rail and arranged on the stage.
//!
//! The rules are [`super::collage`]'s (picks, layouts, what a stage drag
//! means) over `compose::collage` (geometry, rendering); this is the window
//! side. `Editor::picks` stays in the parent, as the rail and the stage read
//! it; everything else a collage remembers is this module's [`State`].
//!
//! - A ⌘-click ([`rail_pressed`]) toggles a capture in or out. Each member's
//!   image is decoded off the UI thread ([`Member`]); until all are in the
//!   stage shows the shimmer ([`parts`] is `None`). A member that cannot be
//!   read leaves the collage with a toast.
//! - Once every member has loaded the collage gets its arrangement
//!   ([`State::arrangement`]): the default layout for the members' shapes,
//!   again whenever the members change. The Layout section
//!   ([`panel_sections`]) and R choose another; the Gap slider's value is the
//!   window's and outlives the collage.
//! - [`layer`] lies over the composition and takes the stage's drags: a gap
//!   moves its split, a picture pans inside its cell or, dropped on another
//!   cell, swaps with it.
//! - [`Parts`] is what a collage renders from. `stage::Subject::Collage`
//!   carries it through the raster pipeline, the title and Copy / Save.
//!
//! Leaving is the parent's `show_capture` in every case (Esc, ⌘-clicking
//! back to one capture, a plain click in the rail): [`capture_shown`] then
//! forgets the collage and hands back the image it already had.

use std::collections::HashMap;
use std::sync::Arc;

use image::RgbaImage;
use rune::{Anim, Cursor, El, Key, KeyEvent, Mods, Phase, Tx, el, row};

use super::collage::{self, Toggle};
use super::stage::{self, Content, Loaded, Placement, Raster, Subject};
use super::{Editor, export, notify};
use crate::app::Root;
use crate::capture_store::{Capture, CaptureKind};
use crate::compose::collage::{Axis, Collage, CollageLayout, DEFAULT_GAP, Preset};
use crate::compose::{self, Source};
use crate::desktop_ui::{SPACE_2, carried_veil, drop_target, kbd, layout_tile, section, slider};
use crate::settings::EditorStyle;

/// The layer over the composition, and what it draws.
pub(super) const LAYER: &str = "collage-layer";
pub(super) const TARGET: &str = "collage-target";
pub(super) const GHOST: &str = "collage-ghost";
/// A gap is grabbed from this far outside it, in points: gaps can be
/// thinner than a pointer.
const GAP_SLACK: f32 = 6.0;

/// A collage's captures in cell order and its arrangement: what tells two
/// collages apart, for the raster and for "kept once per arrangement".
pub(super) type Arrangement = (Vec<String>, Collage);

/// What the window remembers of its collage.
pub(super) struct State {
    /// The members' images by capture id.
    members: HashMap<String, Member>,
    /// How the collage is arranged, once every member has loaded.
    arrangement: Option<Collage>,
    /// The Gap slider's value: it stays while captures come and go.
    gap: f64,
    /// The drag on the stage.
    held: Option<Held>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            members: HashMap::new(),
            arrangement: None,
            gap: DEFAULT_GAP,
            held: None,
        }
    }
}

/// A collage capture's image.
enum Member {
    Loading,
    Failed,
    Ready { source: Arc<Source>, inset: [u8; 3] },
}

impl From<Loaded> for Member {
    fn from(loaded: Loaded) -> Self {
        match loaded {
            Some((source, inset)) => Self::Ready { source, inset },
            None => Self::Failed,
        }
    }
}

/// A press on the stage that is still down.
struct Held {
    drag: collage::Drag,
    /// The arrangement when it went down, for a drag that is cancelled.
    before: Collage,
}

/// What a collage renders from: its members in cell order and its
/// arrangement.
#[derive(Clone)]
pub(super) struct Parts {
    ids: Vec<String>,
    sources: Vec<Arc<Source>>,
    /// Each card's edge colour, which Inset frames it in.
    insets: Vec<[u8; 3]>,
    sizes: Vec<(u32, u32)>,
    collage: Collage,
}

impl Parts {
    fn layout(&self, style: &EditorStyle) -> Option<CollageLayout> {
        compose::collage::layout(&self.collage, style, &self.sizes)
            .inspect_err(|error| tracing::error!(%error, "could not lay out the collage"))
            .ok()
    }

    fn sources(&self) -> Vec<&Source> {
        self.sources.iter().map(Arc::as_ref).collect()
    }

    /// The composition's size in pixels under `style`.
    pub(super) fn size(&self, style: &EditorStyle) -> (i64, i64) {
        self.layout(style)
            .map_or((1, 1), |layout| (layout.width, layout.height))
    }

    /// "Collage · N captures".
    pub(super) fn title(&self) -> String {
        format!("Collage · {} captures", self.ids.len())
    }

    /// The on-screen raster at `scale`. Blocking; `None` (logged) when it
    /// fails.
    pub(super) fn render(&self, style: &EditorStyle, scale: f64) -> Option<RgbaImage> {
        compose::collage::render_preview(&self.sources(), &self.collage, style, &self.insets, scale)
            .inspect_err(|error| tracing::error!(%error, "could not render the collage"))
            .ok()
    }

    /// The full-size PNG that Copy and Save write. Blocking.
    pub(super) fn export_png(&self, style: &EditorStyle) -> color_eyre::Result<Vec<u8>> {
        compose::collage::export_png(&self.sources(), &self.collage, style, &self.insets)
    }

    pub(super) fn arrangement(&self) -> Arrangement {
        (self.ids.clone(), self.collage.clone())
    }
}

/// The collage `editor` shows, once every member has loaded.
pub(super) fn parts(editor: &Editor) -> Option<Parts> {
    let state = &editor.collage;
    let ids = editor.picks.cells();
    let collage = state
        .arrangement
        .as_ref()
        .filter(|collage| editor.picks.is_collage() && collage.preset.count() == ids.len())?;
    let mut sources = Vec::with_capacity(ids.len());
    let mut insets = Vec::with_capacity(ids.len());
    for id in ids {
        let Some(Member::Ready { source, inset }) = state.members.get(id) else {
            return None;
        };
        sources.push(source.clone());
        insets.push(*inset);
    }
    Some(Parts {
        ids: ids.to_vec(),
        sizes: sources
            .iter()
            .map(|source| (source.width(), source.height()))
            .collect(),
        sources,
        insets,
        collage: collage.clone(),
    })
}

/// Whether the panel is a collage's: no edge colour, no "R" beside Size, no
/// Text section.
pub(super) fn is_active(editor: &Editor) -> bool {
    editor.picks.is_collage()
}

/// A press on `capture`'s thumbnail in the rail of the window `tx` runs in.
/// `true` when collage mode took it: a ⌘-click. A plain click is the
/// parent's, which shows that capture alone.
pub(super) fn rail_pressed(root: &mut Root, capture: &Capture, mods: Mods, tx: &mut Tx) -> bool {
    if !mods.cmd {
        return false;
    }
    let Some(window) = tx.window_key().map(str::to_owned) else {
        return false;
    };
    if let Some(left) = toggle_pick(root, &window, capture) {
        super::show_capture(root, &window, &left, tx);
    }
    true
}

/// ⌘-click: `capture` joins `window`'s collage or leaves it. Only images
/// can join. `Some` is the one capture left when that ended the collage,
/// for the caller to show.
#[must_use]
fn toggle_pick(root: &mut Root, window: &str, capture: &Capture) -> Option<String> {
    if capture.kind == CaptureKind::Video {
        notify(root, window, "Only screenshots can join a collage");
        return None;
    }
    let state = &mut root.windows.editor;
    let editor = state.editors.get_mut(window)?;
    let entering = !editor.picks.is_collage();
    match editor.picks.toggle(&capture.id) {
        Toggle::Full => {
            notify(root, window, format!("Up to {} captures", collage::LIMIT));
            return None;
        }
        Toggle::Unchanged => return None,
        Toggle::Removed if !editor.picks.is_collage() => {
            return Some(editor.picks.first().to_owned());
        }
        Toggle::Added | Toggle::Removed => {}
    }
    let members = &mut editor.collage.members;
    if entering && let Content::Ready { source, inset } = &editor.content {
        // The image already on screen is the first member.
        members.insert(
            editor.picks.first().to_owned(),
            Member::Ready {
                source: source.clone(),
                inset: *inset,
            },
        );
    }
    members.retain(|id, _| editor.picks.contains(id));
    let missing: Vec<Capture> = editor
        .picks
        .picked()
        .iter()
        .filter(|id| !members.contains_key(*id))
        .map(|id| {
            state
                .history
                .iter()
                .chain([capture])
                .find(|known| known.id == *id)
                .cloned()
                // No longer in the history: it fails to load and is dropped.
                .unwrap_or_else(|| Capture {
                    id: id.clone(),
                    kind: CaptureKind::Image,
                    path: std::path::PathBuf::new(),
                })
        })
        .collect();
    members_changed(root, window);
    for member in missing {
        load_member(root, window, member);
    }
    settle(root, window)
}

/// The members changed: a new count starts again from the default layout,
/// and the raster of the collage before is not this one's.
fn members_changed(root: &mut Root, window: &str) {
    let state = &mut root.windows.editor;
    let Some(editor) = state.editors.get_mut(window) else {
        return;
    };
    editor.collage.arrangement = None;
    editor.collage.held = None;
    // A number of its own, so a render still in flight is dropped.
    state.shown += 1;
    editor.raster = Raster::new(state.shown);
}

/// Reads a member's image off the UI thread (on it for `ss preview`).
fn load_member(root: &mut Root, window: &str, capture: Capture) {
    let Some(editor) = root.windows.editor.editors.get_mut(window) else {
        return;
    };
    if editor.blocking {
        let member = stage::load(&capture.path).into();
        editor.collage.members.insert(capture.id, member);
        return;
    }
    editor
        .collage
        .members
        .insert(capture.id.clone(), Member::Loading);
    let (window, id) = (window.to_owned(), capture.id);
    root.spawn(
        "editor-collage-member",
        move || stage::load(&capture.path),
        move |root, loaded, tx| {
            let waiting = root
                .windows
                .editor
                .editors
                .get_mut(&window)
                .and_then(|editor| editor.collage.members.get_mut(&id))
                // Only a member still in the collage is waiting for it.
                .filter(|member| matches!(member, Member::Loading));
            let Some(member) = waiting else {
                return;
            };
            *member = loaded.into();
            if let Some(left) = settle(root, &window) {
                super::show_capture(root, &window, &left, tx);
            }
        },
    );
}

/// Brings `window`'s collage in line with its members: those that could not
/// load leave it, and once all the others are in it gets its arrangement
/// and its raster. `Some` is the one capture left when that ended the
/// collage, for the caller to show.
#[must_use]
fn settle(root: &mut Root, window: &str) -> Option<String> {
    let editor = root.windows.editor.editors.get_mut(window)?;
    if !editor.picks.is_collage() {
        return None;
    }
    let state = &mut editor.collage;
    let failed: Vec<String> = editor
        .picks
        .picked()
        .iter()
        .filter(|id| matches!(state.members.get(*id), Some(Member::Failed)))
        .cloned()
        .collect();
    for id in &failed {
        editor.picks.toggle(id);
        state.members.remove(id);
    }
    if !failed.is_empty() {
        let left = (!editor.picks.is_collage()).then(|| editor.picks.first().to_owned());
        notify(root, window, "This capture is no longer available.");
        if left.is_some() {
            return left;
        }
        members_changed(root, window);
    }
    arrange(root.windows.editor.editors.get_mut(window)?);
    stage::refresh(root, window);
    None
}

/// Gives a collage whose members have all loaded the default layout for
/// their shapes, unless it has an arrangement already.
fn arrange(editor: &mut Editor) {
    let state = &mut editor.collage;
    if state.arrangement.is_some() {
        return;
    }
    let aspects: Option<Vec<f64>> = editor
        .picks
        .cells()
        .iter()
        .map(|id| match state.members.get(id) {
            Some(Member::Ready { source, .. }) => {
                Some(f64::from(source.width()) / f64::from(source.height().max(1)))
            }
            _ => None,
        })
        .collect();
    let Some(preset) = aspects.and_then(|aspects| compose::collage::default_layout(&aspects))
    else {
        return;
    };
    let mut collage = Collage::new(preset);
    collage.gap = state.gap;
    state.arrangement = Some(collage);
}

/// `editor` now shows one capture: the collage is forgotten, but for the Gap
/// slider's value. `Some` is that capture's image when the collage had it,
/// so leaving a collage reads nothing again.
pub(super) fn capture_shown(editor: &mut Editor) -> Option<Content> {
    let state = std::mem::take(&mut editor.collage);
    editor.collage.gap = state.gap;
    match state.members.get(&editor.id) {
        Some(Member::Ready { source, inset }) => Some(Content::Ready {
            source: source.clone(),
            inset: *inset,
        }),
        _ => None,
    }
}

/// The collage's keys, for the window `tx` runs in: Esc leaves it for the
/// first capture picked and R cycles the layouts. A collage has no text, so
/// ⌘C is always the image, and H and ⇧⌘C do nothing. `true` for a key taken.
pub(super) fn on_key(root: &mut Root, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(window) = tx.window_key().map(str::to_owned) else {
        return false;
    };
    let Some(editor) = root.windows.editor.editors.get(&window) else {
        return false;
    };
    if !editor.picks.is_collage() {
        return false;
    }
    let mods = event.mods;
    if event.key == Key::Escape {
        if mods.cmd || mods.alt || mods.ctrl {
            return false;
        }
        let first = editor.picks.first().to_owned();
        super::show_capture(root, &window, &first, tx);
        return true;
    }
    let Some(keystroke) = crate::windows::keys::shortcut(event, tx) else {
        return false;
    };
    match keystroke.key.as_str() {
        "c" if mods.cmd && mods.shift => {}
        "c" if mods.cmd => export::copy(root, tx),
        "r" | "h" if mods.cmd || mods.alt || mods.ctrl => return false,
        "r" => {
            if let Some(preset) = editor.collage.arrangement.as_ref().map(|c| c.preset) {
                set_preset(root, collage::next_preset(preset), tx);
            }
        }
        "h" => {}
        _ => return false,
    }
    true
}

/// A layout tile, or R.
fn set_preset(root: &mut Root, preset: Preset, tx: &mut Tx) {
    change(root, tx, |state| {
        if let Some(current) = &mut state.arrangement
            && current.preset != preset
        {
            *current = collage::with_preset(current, preset);
        }
    });
}

/// The Gap slider. The value is the window's: `settings.json` has no
/// collage fields.
fn set_gap(root: &mut Root, gap: f64, tx: &mut Tx) {
    change(root, tx, |state| {
        state.gap = gap;
        if let Some(collage) = &mut state.arrangement {
            collage.gap = gap;
        }
    });
}

/// Changes the collage of the window `tx` runs in and renders it.
fn change(root: &mut Root, tx: &Tx, change: impl FnOnce(&mut State)) {
    let Some(window) = tx.window_key().map(str::to_owned) else {
        return;
    };
    if let Some(editor) = root.windows.editor.editors.get_mut(&window) {
        change(&mut editor.collage);
    }
    stage::refresh(root, &window);
}

/// The panel's Layout section, first in the panel: the layouts for this many
/// captures and the Gap slider.
pub(super) fn panel_sections(editor: &Editor) -> Option<El> {
    let current = editor
        .collage
        .arrangement
        .as_ref()
        .filter(|_| editor.picks.is_collage())?;
    let tiles = Preset::for_count(current.preset.count()).map(|preset| {
        layout_tile(
            format!("layout-{}", preset.id()),
            &preset.diagram(),
            collage::label(preset),
            preset == current.preset,
            move |root: &mut Root, tx: &mut Tx| set_preset(root, preset, tx),
        )
    });
    Some(
        section("Layout", Some(kbd("R")))
            .key("panel-layout")
            .gap(14.0)
            .child(row().key("layouts").gap(SPACE_2).children(tiles))
            .child(slider("gap", "Gap", current.gap, None, set_gap)),
    )
}

/// The drag layer over the composition: a handle over every card and gap,
/// the cell a carried picture would swap with outlined, and the carried one
/// veiled.
pub(super) fn layer(editor: &Editor, subject: &Subject, placement: Placement) -> Option<El> {
    let Subject::Collage(parts) = subject else {
        return None;
    };
    let layout = parts.layout(&editor.style)?;
    let scale = placement.scale;
    let held = editor.collage.held.as_ref().map(|held| held.drag);
    let (carried, target) = match held {
        Some(collage::Drag::Cell { cell, target, .. }) => (Some(cell), target),
        _ => (None, None),
    };
    let resize = |axis: Axis| match axis {
        Axis::X => Cursor::ResizeEw,
        Axis::Y => Cursor::ResizeNs,
    };
    let radius = layout.radius as f32 * scale;
    let cells = layout.cells.iter().enumerate().map(|(index, cell)| {
        let card = cell.card;
        let handle = el()
            .key(format!("collage-cell-{index}"))
            .absolute(card.x as f32 * scale, card.y as f32 * scale)
            .size(card.width as f32 * scale, card.height as f32 * scale)
            .radius(radius)
            .cursor(if carried == Some(index) {
                Cursor::Grabbing
            } else {
                Cursor::Grab
            });
        if target == Some(index) {
            handle.child(drop_target(radius).key(TARGET))
        } else if target.is_some() && carried == Some(index) {
            handle.child(carried_veil(radius).key(GHOST))
        } else {
            handle
        }
    });
    let gaps = layout.gaps.iter().enumerate().map(|(index, gap)| {
        let rect = gap.rect;
        el().key(format!("collage-gap-{index}"))
            .absolute(
                rect.x as f32 * scale - GAP_SLACK,
                rect.y as f32 * scale - GAP_SLACK,
            )
            .size(
                rect.width as f32 * scale + GAP_SLACK * 2.0,
                rect.height as f32 * scale + GAP_SLACK * 2.0,
            )
            .cursor(resize(gap.axis))
    });
    let layer = el()
        .key(LAYER)
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        // The composition rises in, and what rises in eases its changes:
        // the handles and the outline are where they are at once, and the
        // layer is gone with the collage.
        .instant_changes()
        .transition_motion(Anim::INSTANT, Anim::INSTANT)
        .on_drag(move |root: &mut Root, drag: &mut rune::Drag, tx: &mut Tx| {
            dragged(root, drag, scale, tx);
        })
        .children(cells)
        .children(gaps);
    // A press holds the pointer on the layer, whatever it passes over.
    Some(match held {
        Some(collage::Drag::Cell { .. }) => layer.cursor(Cursor::Grabbing),
        Some(collage::Drag::Split(gap)) => layer.cursor(resize(gap.axis)),
        None => layer,
    })
}

/// A press on the layer, its moves and its end. `scale` is points per
/// composition pixel.
fn dragged(root: &mut Root, drag: &rune::Drag, scale: f32, tx: &mut Tx) {
    let Some(window) = tx.window_key().map(str::to_owned) else {
        return;
    };
    let Some(editor) = root.windows.editor.editors.get_mut(&window) else {
        return;
    };
    let scale = f64::from(scale.max(f32::EPSILON));
    let (x, y) = (f64::from(drag.x) / scale, f64::from(drag.y) / scale);
    match drag.phase {
        Phase::Down => pressed(editor, x, y, f64::from(GAP_SLACK) / scale),
        Phase::Move => moved(editor, x, y),
        Phase::Up => released(editor, drag.cancelled()),
    }
    // The pointer holds what it moves: nothing eases after it.
    tx.instant();
    stage::refresh(root, &window);
}

/// A press at (`x`, `y`) in composition pixels: a gap to move, or a picture
/// to pan or swap.
fn pressed(editor: &mut Editor, x: f64, y: f64, slack: f64) {
    let held = parts(editor).and_then(|parts| {
        let layout = parts.layout(&editor.style)?;
        let drag = collage::Drag::start(&parts.collage, &layout, x, y, slack)?;
        Some(Held {
            drag,
            before: parts.collage,
        })
    });
    editor.collage.held = held;
}

fn moved(editor: &mut Editor, x: f64, y: f64) {
    let Some(parts) = parts(editor) else {
        return;
    };
    let Some(layout) = parts.layout(&editor.style) else {
        return;
    };
    let Some(held) = &mut editor.collage.held else {
        return;
    };
    let mut collage = parts.collage;
    held.drag.update(&mut collage, &layout, &parts.sizes, x, y);
    editor.collage.arrangement = Some(collage);
}

/// The press ended: a picture dropped on another cell swaps with it. A drag
/// that was cancelled (Esc, the window losing the pointer) puts the collage
/// back as it was.
fn released(editor: &mut Editor, cancelled: bool) {
    let Some(held) = editor.collage.held.take() else {
        return;
    };
    let Some(collage) = &mut editor.collage.arrangement else {
        return;
    };
    if cancelled {
        *collage = held.before;
    } else if let Some((a, b)) = held.drag.finish() {
        editor.picks.swap(a, b);
        collage::swap_focus(collage, a, b);
    }
}

/// `ss preview editor --collage N`: ⌘-clicks `captures`, the fixture's in
/// pick order, in turn; nothing for a single capture.
pub(super) fn preview(root: &mut Root, window: &str, captures: &[String]) {
    for id in captures {
        let state = &root.windows.editor;
        let picked = state
            .editors
            .get(window)
            .is_some_and(|editor| editor.picks.contains(id));
        let capture = state.history.iter().find(|capture| capture.id == *id);
        let Some(capture) = capture.filter(|_| !picked).cloned() else {
            continue;
        };
        if let Some(left) = toggle_pick(root, window, &capture) {
            super::point_at(root, window, &left);
        }
    }
}

#[cfg(test)]
mod tests;

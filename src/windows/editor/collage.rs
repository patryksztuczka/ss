//! Collage mode's rules, apart from the UI: which captures a window shows and
//! in what order, the layout picker, and what a drag on the stage does. The
//! geometry is `compose::collage`'s; this only decides what a pointer means.

use crate::compose::collage::{Axis, Collage, CollageLayout, Focus, Gap, Preset, pan_focus};

/// The most captures one collage takes.
pub(super) const LIMIT: usize = 4;

/// What a ⌘-click on a rail thumbnail did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Toggle {
    Added,
    Removed,
    /// Already at [`LIMIT`]: "Up to 4 captures".
    Full,
    /// The only capture shown stays: there is always one.
    Unchanged,
}

/// The captures a window shows: one, or 2–[`LIMIT`] in a collage. `picked`
/// is the order they were ⌘-clicked in (the rail's badges); `cells` the order
/// the collage places them in, which swaps change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Picks {
    picked: Vec<String>,
    cells: Vec<String>,
}

impl Picks {
    pub(super) fn single(id: impl Into<String>) -> Self {
        let id = id.into();
        Self {
            picked: vec![id.clone()],
            cells: vec![id],
        }
    }

    pub(super) fn picked(&self) -> &[String] {
        &self.picked
    }

    /// Source order for the collage: cell `i` shows `cells()[i]`.
    pub(super) fn cells(&self) -> &[String] {
        &self.cells
    }

    pub(super) fn is_collage(&self) -> bool {
        self.picked.len() > 1
    }

    pub(super) fn contains(&self, id: &str) -> bool {
        self.picked.iter().any(|picked| picked == id)
    }

    /// The rail badge, 1-based in pick order; only a collage shows badges.
    pub(super) fn badge(&self, id: &str) -> Option<usize> {
        if !self.is_collage() {
            return None;
        }
        self.picked
            .iter()
            .position(|picked| picked == id)
            .map(|index| index + 1)
    }

    /// The first capture picked: what Esc goes back to.
    pub(super) fn first(&self) -> &str {
        &self.picked[0]
    }

    /// ⌘-click: adds the capture at the end, or removes it.
    pub(super) fn toggle(&mut self, id: &str) -> Toggle {
        if self.contains(id) {
            if self.picked.len() == 1 {
                return Toggle::Unchanged;
            }
            self.picked.retain(|picked| picked != id);
            self.cells.retain(|cell| cell != id);
            return Toggle::Removed;
        }
        if self.picked.len() >= LIMIT {
            return Toggle::Full;
        }
        self.picked.push(id.to_string());
        self.cells.push(id.to_string());
        Toggle::Added
    }

    /// Swaps two cells' captures; the badges keep the pick order.
    pub(super) fn swap(&mut self, a: usize, b: usize) {
        if a < self.cells.len() && b < self.cells.len() {
            self.cells.swap(a, b);
        }
    }
}

/// The layout picker's label for a preset.
pub(super) fn label(preset: Preset) -> &'static str {
    match preset {
        Preset::SideBySide => "Side",
        Preset::Stacked => "Stacked",
        Preset::LargeLeft => "1 + 2",
        Preset::LargeRight => "2 + 1",
        Preset::Row => "Row",
        Preset::Grid => "2 × 2",
        Preset::LargeAndThree => "1 + 3",
    }
}

/// R: the next layout for the same number of captures, wrapping around.
pub(super) fn next_preset(preset: Preset) -> Preset {
    let presets: Vec<Preset> = Preset::for_count(preset.count()).collect();
    let index = presets
        .iter()
        .position(|candidate| *candidate == preset)
        .unwrap_or(0);
    presets[(index + 1) % presets.len()]
}

/// A new layout keeps the gap and each cell's crop.
pub(super) fn with_preset(collage: &Collage, preset: Preset) -> Collage {
    let mut next = Collage::new(preset);
    next.gap = collage.gap;
    for (index, focus) in next.focus.iter_mut().enumerate() {
        if let Some(&kept) = collage.focus.get(index) {
            *focus = kept;
        }
    }
    next
}

/// Swaps two cells' crops along with their captures.
pub(super) fn swap_focus(collage: &mut Collage, a: usize, b: usize) {
    let count = collage.preset.count();
    collage.focus.resize(count, Focus::default());
    if a < count && b < count {
        collage.focus.swap(a, b);
    }
}

/// A press on the stage and what it becomes as the pointer moves, all in
/// output pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Drag {
    /// Moving the boundary between cells.
    Split(Gap),
    /// Panning a cell's picture; over another cell, carrying it there.
    Cell {
        cell: usize,
        start: (f64, f64),
        focus: Focus,
        /// The cell it would swap with if released now.
        target: Option<usize>,
    },
}

impl Drag {
    /// What a press at (`x`, `y`) grabs: a gap within `slack` first, since
    /// gaps can be thinner than a pointer, then the card under it.
    pub(super) fn start(
        collage: &Collage,
        layout: &CollageLayout,
        x: f64,
        y: f64,
        slack: f64,
    ) -> Option<Self> {
        if let Some(gap) = layout.gap_at(x, y, slack) {
            return Some(Self::Split(*gap));
        }
        let cell = layout.cell_at(x, y)?;
        Some(Self::Cell {
            cell,
            start: (x, y),
            focus: collage.focus.get(cell).copied().unwrap_or_default(),
            target: None,
        })
    }

    /// The pointer moved to (`x`, `y`): moves the boundary or the crop, or
    /// marks the cell under the pointer as the swap target. `sizes` are the
    /// sources' in cell order.
    pub(super) fn update(
        &mut self,
        collage: &mut Collage,
        layout: &CollageLayout,
        sizes: &[(u32, u32)],
        x: f64,
        y: f64,
    ) {
        match self {
            Self::Split(gap) => {
                let pointer = match gap.axis {
                    Axis::X => x,
                    Axis::Y => y,
                };
                collage.set_ratio(gap.boundary, gap.ratio_at(pointer));
            }
            Self::Cell {
                cell,
                start,
                focus,
                target,
            } => {
                let cell = *cell;
                collage
                    .focus
                    .resize(collage.preset.count(), Focus::default());
                *target = layout.cell_at(x, y).filter(|&other| other != cell);
                // Carrying the picture away shows its crop as it was.
                collage.focus[cell] = match (*target, layout.cells.get(cell), sizes.get(cell)) {
                    (None, Some(placed), Some(&(width, height))) => pan_focus(
                        width,
                        height,
                        placed.image.width as f64,
                        placed.image.height as f64,
                        *focus,
                        x - start.0,
                        y - start.1,
                    ),
                    _ => *focus,
                };
            }
        }
    }

    /// The cells to swap when the press ends here.
    pub(super) fn finish(&self) -> Option<(usize, usize)> {
        match *self {
            Self::Cell {
                cell,
                target: Some(target),
                ..
            } => Some((cell, target)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::collage::layout;
    use crate::settings::EditorStyle;

    fn picks(ids: &[&str]) -> Picks {
        let mut picks = Picks::single(ids[0]);
        for id in &ids[1..] {
            assert_eq!(picks.toggle(id), Toggle::Added);
        }
        picks
    }

    #[test]
    fn command_click_adds_in_pick_order_up_to_four() {
        let mut picks = Picks::single("a");
        assert!(!picks.is_collage());
        assert_eq!(picks.badge("a"), None, "a single image has no badge");
        assert_eq!(picks.toggle("c"), Toggle::Added);
        assert!(picks.is_collage());
        assert_eq!(picks.toggle("b"), Toggle::Added);
        assert_eq!(picks.toggle("d"), Toggle::Added);
        assert_eq!(picks.picked(), ["a", "c", "b", "d"]);
        assert_eq!(picks.cells(), ["a", "c", "b", "d"]);
        assert_eq!(
            ["a", "b", "c", "d", "e"].map(|id| picks.badge(id)),
            [Some(1), Some(3), Some(2), Some(4), None]
        );

        assert_eq!(picks.toggle("e"), Toggle::Full);
        assert_eq!(picks.picked().len(), LIMIT);
        assert!(!picks.contains("e"));
    }

    #[test]
    fn removing_renumbers_and_swaps_keep_the_badges() {
        let mut picks = picks(&["a", "b", "c"]);
        picks.swap(0, 2);
        assert_eq!(picks.cells(), ["c", "b", "a"]);
        assert_eq!(picks.badge("a"), Some(1), "badges follow the pick order");

        assert_eq!(picks.toggle("b"), Toggle::Removed);
        assert_eq!(picks.picked(), ["a", "c"]);
        assert_eq!(picks.cells(), ["c", "a"]);
        assert_eq!(picks.badge("c"), Some(2));
        // Room again for another.
        assert_eq!(picks.toggle("b"), Toggle::Added);
        assert_eq!(picks.cells(), ["c", "a", "b"]);
        picks.swap(1, 7);
        assert_eq!(picks.cells(), ["c", "a", "b"], "out of range is ignored");
    }

    #[test]
    fn every_way_back_to_one_image() {
        // ⌘-click until one is left.
        let mut picks = picks(&["a", "b", "c"]);
        assert_eq!(picks.toggle("a"), Toggle::Removed);
        assert_eq!(picks.toggle("c"), Toggle::Removed);
        assert!(!picks.is_collage());
        assert_eq!(picks.picked(), ["b"]);
        assert_eq!(picks, Picks::single("b"));
        // The last one stays.
        assert_eq!(picks.toggle("b"), Toggle::Unchanged);
        assert_eq!(picks.picked(), ["b"]);

        // Esc shows the first pick, even after swaps.
        let mut picks = picks_after_swap();
        assert_eq!(picks.first(), "a");
        picks = Picks::single(picks.first());
        assert_eq!(picks.picked(), ["a"]);

        // A plain click shows that capture alone, picked or not.
        assert_eq!(Picks::single("z").picked(), ["z"]);
    }

    fn picks_after_swap() -> Picks {
        let mut picks = picks(&["a", "b"]);
        picks.swap(0, 1);
        picks
    }

    #[test]
    fn r_cycles_the_layouts_for_the_count() {
        assert_eq!(next_preset(Preset::SideBySide), Preset::Stacked);
        assert_eq!(next_preset(Preset::Stacked), Preset::SideBySide);
        assert_eq!(next_preset(Preset::LargeLeft), Preset::LargeRight);
        assert_eq!(next_preset(Preset::LargeRight), Preset::Row);
        assert_eq!(next_preset(Preset::Row), Preset::LargeLeft);
        assert_eq!(next_preset(Preset::Grid), Preset::LargeAndThree);
        assert_eq!(next_preset(Preset::LargeAndThree), Preset::Grid);
    }

    #[test]
    fn a_new_layout_keeps_the_gap_and_crops() {
        let mut collage = Collage::new(Preset::LargeLeft);
        collage.gap = 40.0;
        collage.focus[2] = Focus { x: 0.1, y: 0.9 };
        collage.set_ratio(0, 0.7);
        let next = with_preset(&collage, Preset::Row);
        assert_eq!(next.gap, 40.0);
        assert_eq!(next.focus[2], Focus { x: 0.1, y: 0.9 });
        assert_eq!(next.ratios, Preset::Row.even_ratios());
    }

    /// 2 × 2 of 200 × 100 sources with no padding or inset: cells are
    /// 200 × 100 with an 8 px gap → content 408 × 208.
    fn grid() -> (Collage, CollageLayout, Vec<(u32, u32)>) {
        let style = EditorStyle {
            padding: 0.0,
            inset: 0.0,
            ..EditorStyle::default()
        };
        let sizes = vec![(200, 100); 4];
        let mut collage = Collage::new(Preset::Grid);
        // 0.24 · √80000 · g / 100 = 8 → g ≈ 11.785.
        collage.gap = 8.0 / (0.24 * 80000f64.sqrt()) * 100.0;
        let placed = layout(&collage, &style, &sizes).unwrap();
        assert_eq!(placed.gap, 8);
        (collage, placed, sizes)
    }

    #[test]
    fn presses_grab_gaps_before_cells() {
        let (collage, placed, _) = grid();
        let (x, y) = (placed.content.x as f64, placed.content.y as f64);
        let vertical = placed.gaps.iter().find(|gap| gap.axis == Axis::X).unwrap();
        let middle = vertical.rect.x as f64 + vertical.rect.width as f64 / 2.0;

        let grabbed = Drag::start(&collage, &placed, middle, y + 20.0, 4.0);
        assert!(matches!(grabbed, Some(Drag::Split(gap)) if gap.axis == Axis::X));
        // Within the slack of a gap, the gap wins over the card under it.
        let near = Drag::start(
            &collage,
            &placed,
            vertical.rect.x as f64 - 3.0,
            y + 20.0,
            4.0,
        );
        assert!(matches!(near, Some(Drag::Split(_))));
        let horizontal = Drag::start(&collage, &placed, x + 20.0, y + 104.0, 4.0);
        assert!(matches!(horizontal, Some(Drag::Split(gap)) if gap.axis == Axis::Y));

        let cell = Drag::start(&collage, &placed, x + 300.0, y + 150.0, 4.0);
        assert!(matches!(cell, Some(Drag::Cell { cell: 3, .. })));
        // Outside every card: nothing to drag.
        assert_eq!(Drag::start(&collage, &placed, x - 50.0, y, 4.0), None);
    }

    #[test]
    fn dragging_a_gap_moves_the_split() {
        let (mut collage, placed, sizes) = grid();
        let y = placed.content.y as f64 + 20.0;
        let gap = placed.gaps.iter().find(|gap| gap.axis == Axis::X).unwrap();
        let x = gap.rect.x as f64 + 4.0;
        let mut drag = Drag::start(&collage, &placed, x, y, 4.0).unwrap();
        // 100 px right of the middle of a 400 px track: 0.75.
        drag.update(&mut collage, &placed, &sizes, x + 100.0, y);
        assert!((collage.ratios[gap.boundary] - 0.75).abs() < 1e-9);
        // Kept MIN_SHARE from the edge.
        drag.update(&mut collage, &placed, &sizes, x + 1000.0, y);
        assert!((collage.ratios[gap.boundary] - 0.9).abs() < 1e-9);
        assert_eq!(drag.finish(), None, "a split never swaps");
    }

    #[test]
    fn dragging_inside_a_cell_moves_its_crop() {
        let (mut collage, _, sizes) = grid();
        // Ratio 0.25 makes cell 0 100 × 100 of a 200 × 100 source: the
        // crop is 100 × 100 at scale 1, so a 30 px drag moves it 30 px.
        collage.set_ratio(0, 0.25);
        let style = EditorStyle {
            padding: 0.0,
            inset: 0.0,
            ..EditorStyle::default()
        };
        let placed = layout(&collage, &style, &sizes).unwrap();
        let (x, y) = (
            placed.cells[0].card.x as f64 + 50.0,
            placed.cells[0].card.y as f64 + 50.0,
        );
        let mut drag = Drag::start(&collage, &placed, x, y, 4.0).unwrap();
        drag.update(&mut collage, &placed, &sizes, x - 30.0, y + 20.0);
        let focus = collage.focus[0];
        assert!((focus.x - 0.65).abs() < 1e-9, "{focus:?}");
        assert_eq!(focus.y, 0.5, "the crop does not cut the height");
        assert_eq!(collage.focus[1], Focus::default());
        assert_eq!(drag.finish(), None);
    }

    #[test]
    fn dropping_on_another_cell_swaps() {
        let (mut collage, placed, sizes) = grid();
        let cell = |index: usize| {
            let card = placed.cells[index].card;
            (card.x as f64 + 30.0, card.y as f64 + 30.0)
        };
        let (x, y) = cell(0);
        let mut drag = Drag::start(&collage, &placed, x, y, 4.0).unwrap();
        // A small move inside the cell pans…
        drag.update(&mut collage, &placed, &sizes, x + 5.0, y);
        assert_eq!(drag.finish(), None);
        // …over another cell it targets that cell and puts the crop back.
        let (tx, ty) = cell(3);
        drag.update(&mut collage, &placed, &sizes, tx, ty);
        assert_eq!(drag.finish(), Some((0, 3)));
        assert_eq!(collage.focus[0], Focus::default());
        // Back over its own cell, it pans again.
        drag.update(&mut collage, &placed, &sizes, x, y);
        assert_eq!(drag.finish(), None);
        // Between cards (in a gap) there is no target.
        let gap = placed.gaps[0].rect;
        drag.update(
            &mut collage,
            &placed,
            &sizes,
            gap.x as f64 + 1.0,
            gap.y as f64 + 1.0,
        );
        assert_eq!(drag.finish(), None);

        collage.focus[0] = Focus { x: 0.2, y: 0.5 };
        swap_focus(&mut collage, 0, 3);
        assert_eq!(collage.focus[3], Focus { x: 0.2, y: 0.5 });
        assert_eq!(collage.focus[0], Focus::default());
    }
}

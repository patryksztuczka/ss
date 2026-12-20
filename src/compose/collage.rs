//! Collages: 2–4 captures on one background, each in its own rounded card.
//! Pure and blocking like the single-image path, and drawn with the same
//! helpers, so colour handling (ICC → sRGB in `Source`), cards, shadows and
//! backgrounds match it. The geometry (`layout`, `crop`, `pan_focus`, the
//! hit-tests on `CollageLayout`) needs no rendering, so the editor can call
//! it on every pointer move.
//!
//! Sizes follow the single-image rules: padding and the gap scale with the
//! geometric mean of the whole collage, card radius, inset and shadow with
//! the mean card, so a style reads the same with one capture or four.

use color_eyre::eyre::{Result, bail, eyre};
use image::RgbaImage;
use tiny_skia::{
    Color, FillRule, FilterQuality, Mask, Paint, PathBuilder, Pixmap, PixmapPaint, Rect, Shader,
    Transform,
};

use super::{Box, Source, draw_at, draw_shadow, js_round, ratio, rounded_rect, unpremultiplied};
use crate::backgrounds;
use crate::settings::EditorStyle;

/// The gap slider's default, in the same 0–100 units as padding: equal
/// values give equal spacing.
pub const DEFAULT_GAP: f64 = 16.0;

/// The smallest share of its split a cell keeps when a boundary moves.
pub const MIN_SHARE: f64 = 0.1;

/// How the cells are arranged. Cell `i` shows source `i`; in the "one large"
/// presets the large cell is always cell 0, so switching the large side keeps
/// the same capture large.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    /// 2: side by side.
    SideBySide,
    /// 2: one above the other.
    Stacked,
    /// 3: large on the left, two stacked on the right.
    LargeLeft,
    /// 3: two stacked on the left, large on the right.
    LargeRight,
    /// 3: three in a row.
    Row,
    /// 4: 2 × 2.
    Grid,
    /// 4: large on the left, three stacked on the right.
    LargeAndThree,
}

/// The direction a split runs in: `X` places its children left to right (its
/// boundaries are vertical gaps), `Y` top to bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
}

/// A split of a box into children along `axis`; `ratios[j]` indexes the
/// collage ratio for the boundary after child `j`.
enum Node {
    Cell(usize),
    Split {
        axis: Axis,
        ratios: &'static [usize],
        children: Vec<Node>,
    },
}

fn split(axis: Axis, ratios: &'static [usize], children: Vec<Node>) -> Node {
    Node::Split {
        axis,
        ratios,
        children,
    }
}

impl Preset {
    pub const ALL: [Self; 7] = [
        Self::SideBySide,
        Self::Stacked,
        Self::LargeLeft,
        Self::LargeRight,
        Self::Row,
        Self::Grid,
        Self::LargeAndThree,
    ];

    /// The id `ss debug collage --layout` takes.
    pub fn id(self) -> &'static str {
        match self {
            Self::SideBySide => "side",
            Self::Stacked => "stacked",
            Self::LargeLeft => "1+2",
            Self::LargeRight => "2+1",
            Self::Row => "row",
            Self::Grid => "2x2",
            Self::LargeAndThree => "1+3",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.id() == id)
    }

    /// How many sources the preset places.
    pub fn count(self) -> usize {
        match self {
            Self::SideBySide | Self::Stacked => 2,
            Self::LargeLeft | Self::LargeRight | Self::Row => 3,
            Self::Grid | Self::LargeAndThree => 4,
        }
    }

    /// The presets for `count` sources, in picker order.
    pub fn for_count(count: usize) -> impl Iterator<Item = Self> {
        Self::ALL
            .into_iter()
            .filter(move |preset| preset.count() == count)
    }

    /// How many ratios the preset takes: one per boundary, except that a
    /// grid's two columns share one.
    pub fn boundaries(self) -> usize {
        self.groups().iter().map(|group| group.len()).sum()
    }

    /// Ratios that split every box evenly.
    pub fn even_ratios(self) -> Vec<f64> {
        let mut ratios = vec![0.0; self.boundaries()];
        for group in self.groups() {
            let parts = (group.len() + 1) as f64;
            for (position, &index) in group.iter().enumerate() {
                ratios[index] = (position + 1) as f64 / parts;
            }
        }
        ratios
    }

    /// The cells as fractions (x, y, width, height) of a unit box split
    /// evenly with no gaps, in cell order: the shape of a layout picker tile.
    pub fn diagram(self) -> Vec<[f64; 4]> {
        fn place(node: &Node, area: [f64; 4], cells: &mut [[f64; 4]]) {
            let (axis, children) = match node {
                Node::Cell(index) => {
                    cells[*index] = area;
                    return;
                }
                Node::Split { axis, children, .. } => (axis, children),
            };
            let share = 1.0 / children.len() as f64;
            for (position, child) in children.iter().enumerate() {
                let offset = position as f64 * share;
                let [x, y, width, height] = area;
                let child_area = match axis {
                    Axis::X => [x + offset * width, y, share * width, height],
                    Axis::Y => [x, y + offset * height, width, share * height],
                };
                place(child, child_area, cells);
            }
        }
        let mut cells = vec![[0.0; 4]; self.count()];
        place(&self.tree(), [0.0, 0.0, 1.0, 1.0], &mut cells);
        cells
    }

    /// Ratio indexes that position boundaries of the same split, in order.
    fn groups(self) -> &'static [&'static [usize]] {
        match self {
            Self::SideBySide | Self::Stacked => &[&[0]],
            Self::LargeLeft | Self::LargeRight | Self::Grid => &[&[0], &[1]],
            Self::Row => &[&[0, 1]],
            Self::LargeAndThree => &[&[0], &[1, 2]],
        }
    }

    fn tree(self) -> Node {
        use Node::Cell;
        match self {
            Self::SideBySide => split(Axis::X, &[0], vec![Cell(0), Cell(1)]),
            Self::Stacked => split(Axis::Y, &[0], vec![Cell(0), Cell(1)]),
            Self::LargeLeft => split(
                Axis::X,
                &[0],
                vec![Cell(0), split(Axis::Y, &[1], vec![Cell(1), Cell(2)])],
            ),
            Self::LargeRight => split(
                Axis::X,
                &[0],
                vec![split(Axis::Y, &[1], vec![Cell(1), Cell(2)]), Cell(0)],
            ),
            Self::Row => split(Axis::X, &[0, 1], vec![Cell(0), Cell(1), Cell(2)]),
            Self::Grid => split(
                Axis::Y,
                &[1],
                vec![
                    split(Axis::X, &[0], vec![Cell(0), Cell(1)]),
                    split(Axis::X, &[0], vec![Cell(2), Cell(3)]),
                ],
            ),
            Self::LargeAndThree => split(
                Axis::X,
                &[0],
                vec![
                    Cell(0),
                    split(Axis::Y, &[1, 2], vec![Cell(1), Cell(2), Cell(3)]),
                ],
            ),
        }
    }
}

/// `default_layout`: portrait sources side by side, landscape ones stacked.
/// The sources count as landscape when the geometric mean of their aspect
/// ratios (width / height) is above 1; squares go side by side.
pub fn default_layout(aspect_ratios: &[f64]) -> Option<Preset> {
    let logs: Vec<f64> = aspect_ratios
        .iter()
        .filter(|ratio| ratio.is_finite() && **ratio > 0.0)
        .map(|ratio| ratio.ln())
        .collect();
    let landscape = !logs.is_empty() && logs.iter().sum::<f64>() / logs.len() as f64 > 0.0;
    match (aspect_ratios.len(), landscape) {
        (2, false) => Some(Preset::SideBySide),
        (2, true) => Some(Preset::Stacked),
        (3, false) => Some(Preset::Row),
        (3, true) => Some(Preset::LargeLeft),
        (4, false) => Some(Preset::Grid),
        (4, true) => Some(Preset::LargeAndThree),
        _ => None,
    }
}

/// The source point (fractions of its width and height) a cell centres on,
/// as far as the crop allows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Focus {
    pub x: f64,
    pub y: f64,
}

impl Default for Focus {
    fn default() -> Self {
        Self { x: 0.5, y: 0.5 }
    }
}

/// What the user chose for a collage. `ratios` are boundary positions as
/// fractions of their split's length (gaps excluded), `focus` is per cell.
/// Missing or invalid entries fall back to even ratios and centred focus.
#[derive(Clone, Debug, PartialEq)]
pub struct Collage {
    pub preset: Preset,
    /// 0–100, scaled like `EditorStyle::padding`.
    pub gap: f64,
    pub ratios: Vec<f64>,
    pub focus: Vec<Focus>,
}

impl Collage {
    pub fn new(preset: Preset) -> Self {
        Self {
            preset,
            gap: DEFAULT_GAP,
            ratios: preset.even_ratios(),
            focus: vec![Focus::default(); preset.count()],
        }
    }

    /// Moves one boundary, kept at least `MIN_SHARE` from its neighbours.
    pub fn set_ratio(&mut self, boundary: usize, value: f64) {
        self.ratios = self.normalized_ratios();
        let Some(group) = self
            .preset
            .groups()
            .iter()
            .find(|group| group.contains(&boundary))
        else {
            return;
        };
        let position = group.iter().position(|&index| index == boundary).unwrap();
        let low = position
            .checked_sub(1)
            .map_or(0.0, |previous| self.ratios[group[previous]])
            + MIN_SHARE;
        let high = group
            .get(position + 1)
            .map_or(1.0, |&next| self.ratios[next])
            - MIN_SHARE;
        if value.is_finite() {
            self.ratios[boundary] = value.clamp(low, high);
        }
    }

    /// The ratios with defaults filled in, each boundary ordered and at least
    /// `MIN_SHARE` from its neighbours and the ends.
    pub fn normalized_ratios(&self) -> Vec<f64> {
        let mut ratios = self.preset.even_ratios();
        for group in self.preset.groups() {
            let mut previous = 0.0;
            for (position, &index) in group.iter().enumerate() {
                let wanted = self
                    .ratios
                    .get(index)
                    .copied()
                    .filter(|value| value.is_finite())
                    .unwrap_or(ratios[index]);
                let high = 1.0 - MIN_SHARE * (group.len() - position) as f64;
                ratios[index] = wanted.clamp(previous + MIN_SHARE, high);
                previous = ratios[index];
            }
        }
        ratios
    }

    fn focus(&self, cell: usize) -> Focus {
        let focus = self.focus.get(cell).copied().unwrap_or_default();
        let fraction = |value: f64| {
            if value.is_finite() {
                value.clamp(0.0, 1.0)
            } else {
                0.5
            }
        };
        Focus {
            x: fraction(focus.x),
            y: fraction(focus.y),
        }
    }
}

/// The part of a source a cell shows, in source pixels, and the scale from
/// source to output pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crop {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub scale: f64,
}

/// Fills a `width` × `height` box with the source ("cover"), centred on
/// `focus` as far as the source reaches.
pub fn crop(source_width: u32, source_height: u32, width: f64, height: f64, focus: Focus) -> Crop {
    let (source_width, source_height) = (
        f64::from(source_width.max(1)),
        f64::from(source_height.max(1)),
    );
    let scale = (width / source_width).max(height / source_height);
    let (crop_width, crop_height) = (
        (width / scale).min(source_width),
        (height / scale).min(source_height),
    );
    let place = |focus: f64, crop: f64, source: f64| {
        (focus * source - crop / 2.0).clamp(0.0, source - crop)
    };
    Crop {
        x: place(focus.x, crop_width, source_width),
        y: place(focus.y, crop_height, source_height),
        width: crop_width,
        height: crop_height,
        scale,
    }
}

/// The focus after dragging a cell's picture by (`dx`, `dy`) output pixels:
/// the picture follows the pointer. An axis the crop does not cut keeps its
/// focus.
pub fn pan_focus(
    source_width: u32,
    source_height: u32,
    width: f64,
    height: f64,
    focus: Focus,
    dx: f64,
    dy: f64,
) -> Focus {
    let current = crop(source_width, source_height, width, height, focus);
    let pan = |focus: f64, start: f64, crop: f64, source: f64, delta: f64| {
        if source - crop < 1e-9 {
            return focus;
        }
        let start = (start - delta / current.scale).clamp(0.0, source - crop);
        (start + crop / 2.0) / source
    };
    Focus {
        x: pan(
            focus.x,
            current.x,
            current.width,
            f64::from(source_width.max(1)),
            dx,
        ),
        y: pan(
            focus.y,
            current.y,
            current.height,
            f64::from(source_height.max(1)),
            dy,
        ),
    }
}

/// One cell, in output pixels at full resolution.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    /// The rounded card: picture plus inset.
    pub card: Box,
    /// Where the picture lands.
    pub image: Box,
    pub crop: Crop,
}

/// The gap after child `index` of a split, in output pixels. Its `rect` can
/// be zero-wide when the gap is 0; hit-test it with some slack.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gap {
    /// Index into `Collage::ratios`.
    pub boundary: usize,
    /// The split's direction: an `X` gap is a vertical strip moved sideways.
    pub axis: Axis,
    pub rect: Box,
    index: usize,
    track_start: i64,
    track_length: i64,
    gap: i64,
}

impl Gap {
    /// The ratio that puts this gap's centre at `pointer` (an x for `X`
    /// gaps, a y for `Y` gaps). Unclamped: pass it to `Collage::set_ratio`.
    pub fn ratio_at(&self, pointer: f64) -> f64 {
        let position = pointer
            - self.track_start as f64
            - (self.index as i64 * self.gap) as f64
            - self.gap as f64 / 2.0;
        position / self.track_length.max(1) as f64
    }
}

/// Everything in output pixels at full resolution.
#[derive(Clone, Debug, PartialEq)]
pub struct CollageLayout {
    pub width: i64,
    pub height: i64,
    /// The cells and gaps together.
    pub content: Box,
    /// Indexed by source.
    pub cells: Vec<Cell>,
    pub gaps: Vec<Gap>,
    pub radius: f64,
    pub inset: i64,
    pub gap: i64,
    /// The mean card's size (geometric mean of its sides), for the shadow.
    card_base: f64,
}

fn contains(area: Box, x: f64, y: f64) -> bool {
    x >= area.x as f64
        && x < (area.x + area.width) as f64
        && y >= area.y as f64
        && y < (area.y + area.height) as f64
}

impl CollageLayout {
    /// The cell whose card contains the point.
    pub fn cell_at(&self, x: f64, y: f64) -> Option<usize> {
        self.cells.iter().position(|cell| contains(cell.card, x, y))
    }

    /// The gap within `slack` pixels of the point.
    pub fn gap_at(&self, x: f64, y: f64, slack: f64) -> Option<&Gap> {
        self.gaps.iter().find(|gap| {
            let rect = gap.rect;
            x >= rect.x as f64 - slack
                && x < (rect.x + rect.width) as f64 + slack
                && y >= rect.y as f64 - slack
                && y < (rect.y + rect.height) as f64 + slack
        })
    }
}

/// The aspect ratio of `node` with every cell at its source's aspect and
/// siblings matched in height (`X`) or width (`Y`).
fn natural_aspect(node: &Node, aspects: &[f64]) -> f64 {
    match node {
        Node::Cell(index) => aspects[*index],
        Node::Split { axis, children, .. } => {
            let child = children.iter().map(|child| natural_aspect(child, aspects));
            match axis {
                Axis::X => child.sum(),
                Axis::Y => 1.0 / child.map(|aspect| 1.0 / aspect).sum::<f64>(),
            }
        }
    }
}

/// How much width and height the gaps add to `node`.
fn gap_extent(node: &Node, gap: i64) -> (i64, i64) {
    let Node::Split { axis, children, .. } = node else {
        return (0, 0);
    };
    let between = (children.len() as i64 - 1) * gap;
    let extents = children.iter().map(|child| gap_extent(child, gap));
    let (along, across) = extents.fold((0, 0), |(along, across), (width, height)| match axis {
        Axis::X => (along + width, across.max(height)),
        Axis::Y => (along + height, across.max(width)),
    });
    match axis {
        Axis::X => (along + between, across),
        Axis::Y => (across, along + between),
    }
}

struct Placement<'a> {
    ratios: &'a [f64],
    gap: i64,
    cells: Vec<Box>,
    gaps: Vec<Gap>,
}

impl Placement<'_> {
    fn place(&mut self, node: &Node, area: Box) {
        let (axis, ratios, children) = match node {
            Node::Cell(index) => {
                self.cells[*index] = area;
                return;
            }
            Node::Split {
                axis,
                ratios,
                children,
            } => (axis, ratios, children),
        };
        let count = children.len() as i64;
        let (start, length) = match axis {
            Axis::X => (area.x, area.width),
            Axis::Y => (area.y, area.height),
        };
        let available = (length - (count - 1) * self.gap).max(count);
        let mut edges = vec![0];
        for (position, &ratio) in ratios.iter().enumerate() {
            let previous = *edges.last().unwrap();
            let remaining = count - position as i64 - 1;
            let edge = js_round(available as f64 * self.ratios[ratio]) as i64;
            edges.push(edge.clamp(previous + 1, available - remaining));
        }
        edges.push(available);
        for (index, child) in children.iter().enumerate() {
            let offset = start + edges[index] + index as i64 * self.gap;
            let size = edges[index + 1] - edges[index];
            let child_area = match axis {
                Axis::X => Box {
                    x: offset,
                    width: size,
                    ..area
                },
                Axis::Y => Box {
                    y: offset,
                    height: size,
                    ..area
                },
            };
            self.place(child, child_area);
            if let Some(&boundary) = ratios.get(index) {
                let gap_start = offset + size;
                let rect = match axis {
                    Axis::X => Box {
                        x: gap_start,
                        width: self.gap,
                        ..area
                    },
                    Axis::Y => Box {
                        y: gap_start,
                        height: self.gap,
                        ..area
                    },
                };
                self.gaps.push(Gap {
                    boundary,
                    axis: *axis,
                    rect,
                    index,
                    track_start: start,
                    track_length: available,
                    gap: self.gap,
                });
            }
        }
    }
}

/// Lays out `collage` for sources of `sizes` (width, height), in order. The
/// cells together have the sources' total area and the aspect they would
/// have at their natural shapes; even ratios then crop each a little.
pub fn layout(
    collage: &Collage,
    style: &EditorStyle,
    sizes: &[(u32, u32)],
) -> Result<CollageLayout> {
    let count = collage.preset.count();
    if sizes.len() != count {
        bail!(
            "the {} layout takes {count} images, not {}",
            collage.preset.id(),
            sizes.len()
        );
    }
    let sizes: Vec<(f64, f64)> = sizes
        .iter()
        .map(|&(width, height)| (f64::from(width.max(1)), f64::from(height.max(1))))
        .collect();
    let area: f64 = sizes.iter().map(|(width, height)| width * height).sum();
    let base = area.sqrt();
    let card_base = (area / count as f64).sqrt();
    let padding = js_round(style.padding / 100.0 * 0.24 * base);
    let gap = js_round(collage.gap.clamp(0.0, 100.0) / 100.0 * 0.24 * base) as i64;
    let inset = js_round(style.inset / 100.0 * 0.1 * card_base) as i64;
    let radius = style.radius / 100.0 * 0.045 * card_base;

    let tree = collage.preset.tree();
    let aspects: Vec<f64> = sizes.iter().map(|(width, height)| width / height).collect();
    let aspect = natural_aspect(&tree, &aspects);
    let (gap_width, gap_height) = gap_extent(&tree, gap);
    let content_width = (js_round((area * aspect).sqrt()) as i64).max(1) + gap_width;
    let content_height = (js_round((area / aspect).sqrt()) as i64).max(1) + gap_height;

    let mut width = content_width as f64 + padding * 2.0;
    let mut height = content_height as f64 + padding * 2.0;
    if let Some(ratio) = ratio(style.ratio) {
        if width / height < ratio {
            width = js_round(height * ratio);
        } else {
            height = js_round(width / ratio);
        }
    }
    let content = Box {
        x: js_round((width - content_width as f64) / 2.0) as i64,
        y: js_round((height - content_height as f64) / 2.0) as i64,
        width: content_width,
        height: content_height,
    };

    let ratios = collage.normalized_ratios();
    let mut placement = Placement {
        ratios: &ratios,
        gap,
        cells: vec![content; count],
        gaps: Vec::new(),
    };
    placement.place(&tree, content);
    let cells = placement
        .cells
        .iter()
        .zip(&sizes)
        .enumerate()
        .map(|(index, (&card, &(source_width, source_height)))| {
            let image = Box {
                x: card.x + inset,
                y: card.y + inset,
                width: (card.width - inset * 2).max(1),
                height: (card.height - inset * 2).max(1),
            };
            Cell {
                card,
                image,
                crop: crop(
                    source_width as u32,
                    source_height as u32,
                    image.width as f64,
                    image.height as f64,
                    collage.focus(index),
                ),
            }
        })
        .collect();
    Ok(CollageLayout {
        width: width as i64,
        height: height as i64,
        content,
        cells,
        gaps: placement.gaps,
        radius,
        inset,
        gap,
        card_base,
    })
}

/// Renders the collage at `scale` (1 = full-resolution export). `sources`
/// are in cell order; `inset_colors` too (white where missing).
pub fn render(
    sources: &[&Source],
    collage: &Collage,
    style: &EditorStyle,
    inset_colors: &[[u8; 3]],
    scale: f64,
) -> Result<Pixmap> {
    let sizes: Vec<(u32, u32)> = sources
        .iter()
        .map(|source| (source.width(), source.height()))
        .collect();
    let layout = layout(collage, style, &sizes)?;
    let width = js_round(layout.width as f64 * scale).max(1.0) as u32;
    let height = js_round(layout.height as f64 * scale).max(1.0) as u32;
    let mut canvas = Pixmap::new(width, height).ok_or_else(|| eyre!("collage too large"))?;
    backgrounds::paint(
        &mut canvas,
        backgrounds::by_id(style.background),
        &style.custom_color,
    );

    let cards: Vec<Pixmap> = layout
        .cells
        .iter()
        .zip(sources)
        .enumerate()
        .map(|(index, (cell, source))| {
            let inset_color = inset_colors.get(index).copied().unwrap_or([255; 3]);
            render_card(cell, source, &layout, inset_color, scale)
        })
        .collect();
    let origin = |cell: &Cell| (cell.card.x as f64 * scale, cell.card.y as f64 * scale);

    // Shadows fall on the background only, never on a neighbouring card.
    let strength = style.shadow / 100.0;
    if strength > 0.0 {
        let blur = strength * 0.07 * layout.card_base * scale;
        let offset_y = strength * 0.022 * layout.card_base * scale;
        let alpha = 0.12 + strength * 0.33;
        for (cell, card) in layout.cells.iter().zip(&cards) {
            let (x, y) = origin(cell);
            draw_shadow(&mut canvas, card, x, y + offset_y, blur / 2.0, alpha);
        }
    }
    for (cell, card) in layout.cells.iter().zip(&cards) {
        let (x, y) = origin(cell);
        draw_at(&mut canvas, card, x, y);
    }
    Ok(canvas)
}

/// One card off-screen, so its shadow follows its exact silhouette.
fn render_card(
    cell: &Cell,
    source: &Source,
    layout: &CollageLayout,
    inset_color: [u8; 3],
    scale: f64,
) -> Pixmap {
    let card_width = (cell.card.width as f64 * scale).ceil().max(1.0) as u32;
    let card_height = (cell.card.height as f64 * scale).ceil().max(1.0) as u32;
    let mut card = Pixmap::new(card_width, card_height).expect("non-empty");
    let scale32 = scale as f32;
    let to_canvas = Transform::from_scale(scale32, scale32);
    let mut clip = Mask::new(card_width, card_height).expect("non-empty");
    if let Some(path) = rounded_rect(
        cell.card.width as f32,
        cell.card.height as f32,
        layout.radius as f32,
    ) {
        clip.fill_path(&path, FillRule::Winding, true, to_canvas);
    }
    if layout.inset > 0 {
        let [r, g, b] = inset_color;
        let paint = Paint {
            shader: Shader::SolidColor(Color::from_rgba8(r, g, b, 255)),
            ..Paint::default()
        };
        if let Some(area) = Rect::from_xywh(0.0, 0.0, card_width as f32, card_height as f32) {
            card.fill_rect(area, &paint, Transform::identity(), Some(&clip));
        }
    }

    // The picture is cropped to its box inside the inset.
    let inset = layout.inset as f32;
    let mut image_clip = clip;
    if let Some(rect) = Rect::from_xywh(
        inset,
        inset,
        cell.image.width as f32,
        cell.image.height as f32,
    ) {
        image_clip.intersect_path(
            &PathBuilder::from_rect(rect),
            FillRule::Winding,
            true,
            to_canvas,
        );
    }
    let crop = cell.crop;
    let target = crop.scale * scale;
    // Mipmapped: start from the smallest level still at least the target size.
    let mut level = 0;
    while level + 1 < source.levels.len() && target * f64::powi(2.0, level as i32 + 1) <= 1.0 {
        level += 1;
    }
    let factor = target * f64::powi(2.0, level as i32);
    let dx = inset as f64 * scale - crop.x * target;
    let dy = inset as f64 * scale - crop.y * target;
    let exact = factor == 1.0 && dx.fract() == 0.0 && dy.fract() == 0.0;
    let paint = PixmapPaint {
        quality: if exact {
            FilterQuality::Nearest
        } else {
            FilterQuality::Bicubic
        },
        ..PixmapPaint::default()
    };
    card.draw_pixmap(
        0,
        0,
        source.levels[level].as_ref(),
        &paint,
        Transform::from_scale(factor as f32, factor as f32).post_translate(dx as f32, dy as f32),
        Some(&image_clip),
    );
    card
}

/// The full-resolution collage as PNG.
pub fn export_png(
    sources: &[&Source],
    collage: &Collage,
    style: &EditorStyle,
    inset_colors: &[[u8; 3]],
) -> Result<Vec<u8>> {
    render(sources, collage, style, inset_colors, 1.0)?
        .encode_png()
        .map_err(|error| eyre!("cannot encode PNG: {error}"))
}

/// The on-screen raster, unpremultiplied (what the UI draws).
pub fn render_preview(
    sources: &[&Source],
    collage: &Collage,
    style: &EditorStyle,
    inset_colors: &[[u8; 3]],
    scale: f64,
) -> Result<RgbaImage> {
    render(sources, collage, style, inset_colors, scale.min(1.0)).map(unpremultiplied)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::settings::{AspectRatio, BackgroundId};

    /// No padding, so the content starts at the origin.
    fn bare() -> EditorStyle {
        EditorStyle {
            padding: 0.0,
            ..EditorStyle::default()
        }
    }

    fn area(rect: Box) -> i64 {
        rect.width * rect.height
    }

    fn overlaps(a: Box, b: Box) -> bool {
        a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
    }

    #[test]
    fn presets_by_count() {
        let ids = |count| Preset::for_count(count).map(Preset::id).collect::<Vec<_>>();
        assert_eq!(ids(2), ["side", "stacked"]);
        assert_eq!(ids(3), ["1+2", "2+1", "row"]);
        assert_eq!(ids(4), ["2x2", "1+3"]);
        assert!(ids(1).is_empty() && ids(5).is_empty());
        for preset in Preset::ALL {
            assert_eq!(Preset::from_id(preset.id()), Some(preset));
            assert_eq!(preset.even_ratios().len(), preset.boundaries());
        }
        assert_eq!(Preset::from_id("3x3"), None);
    }

    #[test]
    fn diagrams_tile_the_unit_box() {
        assert_eq!(
            Preset::LargeRight.diagram(),
            [
                [0.5, 0.0, 0.5, 1.0],
                [0.0, 0.0, 0.5, 0.5],
                [0.0, 0.5, 0.5, 0.5]
            ]
        );
        for preset in Preset::ALL {
            let cells = preset.diagram();
            assert_eq!(cells.len(), preset.count());
            let area: f64 = cells.iter().map(|[_, _, w, h]| w * h).sum();
            assert!((area - 1.0).abs() < 1e-9, "{preset:?}");
        }
    }

    #[test]
    fn even_ratios_split_each_box_evenly() {
        assert_eq!(Preset::SideBySide.even_ratios(), [0.5]);
        assert_eq!(Preset::LargeLeft.even_ratios(), [0.5, 0.5]);
        assert_eq!(Preset::Row.even_ratios(), [1.0 / 3.0, 2.0 / 3.0]);
        assert_eq!(Preset::Grid.even_ratios(), [0.5, 0.5]);
        assert_eq!(
            Preset::LargeAndThree.even_ratios(),
            [0.5, 1.0 / 3.0, 2.0 / 3.0]
        );
    }

    /// Every preset tiles its content exactly with cells and gaps.
    #[test]
    fn cells_and_gaps_tile_the_content() {
        let sizes = [(400, 300), (300, 500), (640, 360), (200, 200)];
        for preset in Preset::ALL {
            for gap in [0.0, 16.0, 60.0] {
                let collage = Collage {
                    gap,
                    ..Collage::new(preset)
                };
                let layout = layout(&collage, &bare(), &sizes[..preset.count()]).unwrap();
                let rects: Vec<Box> = layout
                    .cells
                    .iter()
                    .map(|cell| cell.card)
                    .chain(layout.gaps.iter().map(|gap| gap.rect))
                    .collect();
                for (index, a) in rects.iter().enumerate() {
                    assert!(
                        a.x >= layout.content.x
                            && a.y >= layout.content.y
                            && a.x + a.width <= layout.content.x + layout.content.width
                            && a.y + a.height <= layout.content.y + layout.content.height,
                        "{preset:?}: {a:?} outside the content"
                    );
                    for b in &rects[index + 1..] {
                        assert!(!overlaps(*a, *b), "{preset:?}: {a:?} overlaps {b:?}");
                    }
                }
                assert_eq!(
                    rects.iter().copied().map(area).sum::<i64>(),
                    area(layout.content),
                    "{preset:?}, gap {gap}"
                );
                for gap_rect in &layout.gaps {
                    let thickness = match gap_rect.axis {
                        Axis::X => gap_rect.rect.width,
                        Axis::Y => gap_rect.rect.height,
                    };
                    assert_eq!(thickness, layout.gap);
                }
            }
        }
    }

    #[test]
    fn side_by_side_geometry() {
        let layout = layout(
            &Collage::new(Preset::SideBySide),
            &EditorStyle::default(),
            &[(400, 300), (400, 300)],
        )
        .unwrap();
        // area 240000: base 489.9; padding round(0.0864 · base) = 42,
        // gap round(0.0384 · base) = 19. Aspect 8:3 → cells 800 × 300.
        assert_eq!(layout.gap, 19);
        assert_eq!(
            layout.content,
            Box {
                x: 42,
                y: 42,
                width: 819,
                height: 300
            }
        );
        assert_eq!((layout.width, layout.height), (903, 384));
        assert_eq!(
            layout.cells[0].card,
            Box {
                x: 42,
                y: 42,
                width: 400,
                height: 300
            }
        );
        assert_eq!(
            layout.cells[1].card,
            Box {
                x: 461,
                y: 42,
                width: 400,
                height: 300
            }
        );
        assert_eq!(
            layout.gaps[0].rect,
            Box {
                x: 442,
                y: 42,
                width: 19,
                height: 300
            }
        );
        // Same shape as the sources: nothing is cropped.
        let crop = layout.cells[1].crop;
        assert_eq!(
            (crop.x, crop.y, crop.width, crop.height, crop.scale),
            (0.0, 0.0, 400.0, 300.0, 1.0)
        );
    }

    #[test]
    fn stacked_geometry() {
        let layout = layout(
            &Collage::new(Preset::Stacked),
            &bare(),
            &[(400, 300), (400, 300)],
        )
        .unwrap();
        assert_eq!(
            layout.content,
            Box {
                x: 0,
                y: 0,
                width: 400,
                height: 619
            }
        );
        assert_eq!(
            layout.cells[0].card,
            Box {
                x: 0,
                y: 0,
                width: 400,
                height: 300
            }
        );
        assert_eq!(
            layout.cells[1].card,
            Box {
                x: 0,
                y: 319,
                width: 400,
                height: 300
            }
        );
        assert_eq!(layout.gaps[0].axis, Axis::Y);
    }

    #[test]
    fn large_cell_is_cell_zero_on_either_side() {
        let sizes = [(400, 300); 3];
        let left = layout(&Collage::new(Preset::LargeLeft), &bare(), &sizes).unwrap();
        let right = layout(&Collage::new(Preset::LargeRight), &bare(), &sizes).unwrap();
        for layout in [&left, &right] {
            let [large, top, bottom] = [0, 1, 2].map(|index| layout.cells[index].card);
            assert_eq!(large.height, layout.content.height);
            assert_eq!(top.x, bottom.x);
            assert_eq!(top.width, bottom.width);
            assert_eq!(top.y + top.height + layout.gap, bottom.y);
            assert!((large.width - top.width).abs() <= 1, "even split");
        }
        assert_eq!(left.cells[0].card.x, 0);
        assert!(right.cells[0].card.x > right.cells[1].card.x);
    }

    #[test]
    fn grid_columns_share_one_ratio() {
        let mut collage = Collage::new(Preset::Grid);
        collage.set_ratio(0, 0.3);
        collage.set_ratio(1, 0.6);
        let layout = layout(&collage, &bare(), &[(400, 300); 4]).unwrap();
        let cards: Vec<Box> = layout.cells.iter().map(|cell| cell.card).collect();
        assert_eq!(cards[0].width, cards[2].width);
        assert_eq!(cards[1].x, cards[3].x);
        assert_eq!(cards[0].y, cards[1].y);
        assert!(cards[0].width < cards[1].width);
        assert!(cards[0].height > cards[2].height);
        // Two vertical gap pieces (one per row) for boundary 0.
        let column_gaps = layout.gaps.iter().filter(|gap| gap.boundary == 0).count();
        assert_eq!(column_gaps, 2);
    }

    #[test]
    fn ratios_move_boundaries() {
        let mut collage = Collage::new(Preset::SideBySide);
        collage.gap = 0.0;
        collage.ratios = vec![0.25];
        let layout = layout(&collage, &bare(), &[(400, 300), (400, 300)]).unwrap();
        assert_eq!(layout.cells[0].card.width, 200);
        assert_eq!(
            layout.cells[1].card,
            Box {
                x: 200,
                y: 0,
                width: 600,
                height: 300
            }
        );
    }

    #[test]
    fn ratios_are_clamped_and_ordered() {
        let mut row = Collage::new(Preset::Row);
        row.set_ratio(0, 0.9);
        assert!((row.ratios[0] - (2.0 / 3.0 - MIN_SHARE)).abs() < 1e-12);
        row.set_ratio(1, 0.0);
        assert!((row.ratios[1] - (row.ratios[0] + MIN_SHARE)).abs() < 1e-12);
        row.set_ratio(7, 0.5);
        row.set_ratio(0, f64::NAN);
        assert!(row.ratios[0].is_finite());

        let garbage = Collage {
            ratios: vec![0.95, f64::NAN, -1.0],
            ..Collage::new(Preset::LargeAndThree)
        };
        let ratios = garbage.normalized_ratios();
        assert!((ratios[0] - 0.9).abs() < 1e-12);
        assert!((ratios[1] - 1.0 / 3.0).abs() < 1e-12);
        assert!((ratios[2] - (ratios[1] + MIN_SHARE)).abs() < 1e-12);
        let missing = Collage {
            ratios: Vec::new(),
            focus: Vec::new(),
            ..Collage::new(Preset::Row)
        };
        assert_eq!(missing.normalized_ratios(), Preset::Row.even_ratios());
        assert_eq!(missing.focus(2), Focus::default());
    }

    #[test]
    fn gap_ratio_at_inverts_the_layout() {
        for preset in Preset::ALL {
            let mut collage = Collage::new(preset);
            for boundary in 0..preset.boundaries() {
                collage.set_ratio(boundary, collage.normalized_ratios()[boundary] + 0.05);
            }
            let layout = layout(&collage, &bare(), &vec![(500, 400); preset.count()]).unwrap();
            for gap in &layout.gaps {
                let centre = match gap.axis {
                    Axis::X => gap.rect.x as f64 + gap.rect.width as f64 / 2.0,
                    Axis::Y => gap.rect.y as f64 + gap.rect.height as f64 / 2.0,
                };
                let ratio = gap.ratio_at(centre);
                assert!(
                    (ratio - collage.ratios[gap.boundary]).abs() < 0.01,
                    "{preset:?} boundary {}: {ratio}",
                    gap.boundary
                );
            }
        }
    }

    #[test]
    fn hit_tests() {
        let layout = layout(
            &Collage::new(Preset::SideBySide),
            &EditorStyle::default(),
            &[(400, 300), (400, 300)],
        )
        .unwrap();
        assert_eq!(layout.cell_at(50.0, 50.0), Some(0));
        assert_eq!(layout.cell_at(500.0, 100.0), Some(1));
        assert_eq!(layout.cell_at(450.0, 100.0), None, "in the gap");
        assert_eq!(layout.cell_at(10.0, 10.0), None, "in the padding");
        assert_eq!(
            layout.gap_at(450.0, 100.0, 0.0).map(|gap| gap.boundary),
            Some(0)
        );
        assert!(layout.gap_at(440.0, 100.0, 0.0).is_none());
        assert!(layout.gap_at(440.0, 100.0, 4.0).is_some());
    }

    #[test]
    fn crop_covers_and_follows_the_focus() {
        // 400 × 300 into 100 × 100: scale 1/3, a 300 × 300 window.
        let centre = crop(400, 300, 100.0, 100.0, Focus::default());
        assert!((centre.scale - 1.0 / 3.0).abs() < 1e-12);
        assert!((centre.width - 300.0).abs() < 1e-9 && (centre.height - 300.0).abs() < 1e-9);
        assert!((centre.x - 50.0).abs() < 1e-9 && centre.y == 0.0);
        let left = crop(400, 300, 100.0, 100.0, Focus { x: 0.0, y: 0.0 });
        assert_eq!(left.x, 0.0);
        let right = crop(400, 300, 100.0, 100.0, Focus { x: 1.0, y: 1.0 });
        assert!((right.x - 100.0).abs() < 1e-9 && right.y == 0.0);
        let quarter = crop(400, 300, 100.0, 100.0, Focus { x: 0.6, y: 0.5 });
        assert!((quarter.x - 90.0).abs() < 1e-9);
        // Taller box: the width fits, the height is cropped.
        let tall = crop(400, 300, 100.0, 300.0, Focus { x: 0.5, y: 0.0 });
        assert!((tall.scale - 1.0).abs() < 1e-12);
        assert!((tall.width - 100.0).abs() < 1e-9 && tall.height == 300.0);
    }

    #[test]
    fn panning_moves_the_focus_with_the_pointer() {
        let focus = Focus::default();
        // Dragging right by 10 output px reveals 30 source px more on the left.
        let moved = pan_focus(400, 300, 100.0, 100.0, focus, 10.0, 25.0);
        assert!((moved.x - (20.0 + 150.0) / 400.0).abs() < 1e-12);
        assert_eq!(moved.y, focus.y, "the height is not cropped");
        let clamped = pan_focus(400, 300, 100.0, 100.0, focus, 1000.0, 0.0);
        assert!((clamped.x - 150.0 / 400.0).abs() < 1e-12);
        let window = crop(400, 300, 100.0, 100.0, clamped);
        assert_eq!(window.x, 0.0);
    }

    #[test]
    fn default_layout_follows_the_source_shapes() {
        assert_eq!(default_layout(&[0.6, 0.7]), Some(Preset::SideBySide));
        assert_eq!(default_layout(&[1.6, 1.5]), Some(Preset::Stacked));
        assert_eq!(default_layout(&[1.0, 1.0]), Some(Preset::SideBySide));
        // Geometric mean of 0.5 and 1.8 is 0.95: portrait.
        assert_eq!(default_layout(&[0.5, 1.8]), Some(Preset::SideBySide));
        assert_eq!(default_layout(&[0.5, 2.2]), Some(Preset::Stacked));
        assert_eq!(default_layout(&[0.7; 3]), Some(Preset::Row));
        assert_eq!(default_layout(&[1.6; 3]), Some(Preset::LargeLeft));
        assert_eq!(default_layout(&[0.7; 4]), Some(Preset::Grid));
        assert_eq!(default_layout(&[1.6; 4]), Some(Preset::LargeAndThree));
        assert_eq!(default_layout(&[1.6]), None);
        assert_eq!(default_layout(&[1.6; 5]), None);
    }

    #[test]
    fn style_applies_to_the_whole_collage() {
        let sizes = [(400, 300), (400, 300)];
        let wide = EditorStyle {
            ratio: AspectRatio::R1x1,
            inset: 20.0,
            ..EditorStyle::default()
        };
        let layout = layout(&Collage::new(Preset::SideBySide), &wide, &sizes).unwrap();
        assert_eq!(layout.width, layout.height);
        assert_eq!(layout.content.x, 42);
        // inset = round(0.02 · card base 346.4) = 7
        assert_eq!(layout.inset, 7);
        let cell = layout.cells[0];
        assert_eq!(cell.image.x, cell.card.x + 7);
        assert_eq!(cell.image.width, cell.card.width - 14);
        assert!(layout.radius > 0.0);
    }

    #[test]
    fn wrong_image_count_is_an_error() {
        let error = layout(&Collage::new(Preset::Row), &bare(), &[(10, 10); 2]).unwrap_err();
        assert!(error.to_string().contains("takes 3 images"));
    }

    fn pattern(width: u32, height: u32, tint: [u8; 3]) -> Source {
        Source::from_rgba(RgbaImage::from_fn(width, height, |x, y| {
            let grid = x % 20 < 2 || y % 20 < 2;
            let [r, g, b] = tint;
            let shade = |channel: u8, along: u32, length: u32| {
                (u32::from(channel) * (length + along) / (length * 2)) as u8
            };
            if grid {
                image::Rgba([30, 30, 40, 255])
            } else {
                image::Rgba([
                    shade(r, x, width),
                    shade(g, y, height),
                    shade(b, x + y, width + height),
                    255,
                ])
            }
        }))
    }

    fn fixtures() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
    }

    /// The golden cases: see `tests/fixtures/collage/README.md`.
    fn golden_cases() -> Vec<(&'static str, Vec<Source>, Collage, EditorStyle)> {
        let photo = || {
            Source::from_png(&std::fs::read(fixtures().join("compose/source.png")).unwrap())
                .unwrap()
        };
        vec![
            (
                "collage-2.png",
                vec![pattern(90, 140, [240, 120, 60]), photo()],
                Collage::new(Preset::SideBySide),
                EditorStyle::default(),
            ),
            (
                "collage-3.png",
                vec![
                    photo(),
                    pattern(160, 100, [60, 200, 120]),
                    pattern(90, 140, [90, 110, 250]),
                ],
                Collage {
                    ratios: vec![0.6, 0.4],
                    focus: vec![
                        Focus { x: 0.2, y: 0.5 },
                        Focus::default(),
                        Focus { x: 0.5, y: 1.0 },
                    ],
                    ..Collage::new(Preset::LargeLeft)
                },
                EditorStyle {
                    inset: 30.0,
                    radius: 60.0,
                    background: BackgroundId::Cool,
                    ..EditorStyle::default()
                },
            ),
            (
                "collage-4.png",
                vec![
                    pattern(120, 90, [250, 80, 80]),
                    photo(),
                    pattern(90, 120, [80, 250, 80]),
                    pattern(100, 100, [80, 80, 250]),
                ],
                Collage {
                    gap: 40.0,
                    ratios: vec![0.45, 0.55],
                    ..Collage::new(Preset::Grid)
                },
                EditorStyle {
                    shadow: 70.0,
                    background: BackgroundId::None,
                    ratio: AspectRatio::R16x9,
                    ..EditorStyle::default()
                },
            ),
        ]
    }

    /// Renders the goldens; `SS_BLESS_COLLAGE=1 cargo test collage` rewrites
    /// them instead.
    #[test]
    fn collage_goldens() {
        let folder = fixtures().join("collage");
        let bless = std::env::var_os("SS_BLESS_COLLAGE").is_some();
        for (file, sources, collage, style) in golden_cases() {
            let edges: Vec<[u8; 3]> = sources
                .iter()
                .map(super::super::detect_edge_color)
                .collect();
            let sources: Vec<&Source> = sources.iter().collect();
            let png = export_png(&sources, &collage, &style, &edges).unwrap();
            if bless {
                std::fs::write(folder.join(file), &png).unwrap();
                continue;
            }
            let ours = image::load_from_memory(&png).unwrap().into_rgba8();
            let golden = image::load_from_memory(&std::fs::read(folder.join(file)).unwrap())
                .unwrap()
                .into_rgba8();
            assert_eq!(ours.dimensions(), golden.dimensions(), "{file}");
            let (mean, worst) = super::super::tests::difference(&ours, &golden);
            assert!(
                mean < 0.05 && worst <= 2,
                "{file}: mean {mean:.3}, max {worst}"
            );
        }
    }

    #[test]
    fn preview_scale_shrinks_the_raster() {
        let sources = [
            pattern(300, 200, [200, 100, 50]),
            pattern(200, 300, [50, 100, 200]),
        ];
        let sources: Vec<&Source> = sources.iter().collect();
        let collage = Collage::new(Preset::SideBySide);
        let style = EditorStyle::default();
        let full = layout(&collage, &style, &[(300, 200), (200, 300)]).unwrap();
        let preview = render_preview(&sources, &collage, &style, &[], 0.5).unwrap();
        assert_eq!(
            preview.dimensions(),
            (
                js_round(full.width as f64 * 0.5) as u32,
                js_round(full.height as f64 * 0.5) as u32
            )
        );
    }

    #[test]
    fn cards_show_the_cropped_source() {
        let mut left = RgbaImage::from_pixel(200, 100, image::Rgba([255, 0, 0, 255]));
        for x in 100..200 {
            for y in 0..100 {
                left.put_pixel(x, y, image::Rgba([0, 0, 255, 255]));
            }
        }
        let sources = [
            Source::from_rgba(left),
            Source::from_rgba(RgbaImage::from_pixel(
                100,
                200,
                image::Rgba([0, 255, 0, 255]),
            )),
        ];
        let sources: Vec<&Source> = sources.iter().collect();
        let style = EditorStyle {
            background: BackgroundId::None,
            shadow: 0.0,
            radius: 0.0,
            ..EditorStyle::default()
        };
        for (focus, colour) in [(0.0, [255, 0, 0]), (1.0, [0, 0, 255])] {
            let collage = Collage {
                focus: vec![Focus { x: focus, y: 0.5 }, Focus::default()],
                ..Collage::new(Preset::SideBySide)
            };
            let layout = layout(&collage, &style, &[(200, 100), (100, 200)]).unwrap();
            let pixmap = render(&sources, &collage, &style, &[], 1.0).unwrap();
            let card = layout.cells[0].card;
            let pixel = |x: i64, y: i64| {
                let pixel = pixmap.pixel(x as u32, y as u32).unwrap();
                [pixel.red(), pixel.green(), pixel.blue()]
            };
            assert_eq!(
                pixel(card.x + card.width / 2, card.y + card.height / 2),
                colour
            );
            let gap = layout.gaps[0].rect;
            assert_eq!(
                pixmap
                    .pixel(
                        (gap.x + gap.width / 2) as u32,
                        (gap.y + gap.height / 2) as u32
                    )
                    .unwrap()
                    .alpha(),
                0
            );
            let other = layout.cells[1].card;
            assert_eq!(pixel(other.x + 3, other.y + 3), [0, 255, 0]);
        }
    }
}

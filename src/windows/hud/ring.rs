//! The capture HUD's ring as plain geometry: which mode sits where, what a
//! point is over and which keys choose. Offsets are points from the ring's
//! centre with y down, sized like the Paper design (a 320 pt disc).

/// The glass disc.
pub const DISC_RADIUS: f64 = 160.0;
/// The hub: hovering it chooses nothing, clicking it closes.
pub const HUB_RADIUS: f64 = 58.0;
/// Where each segment's icon, label and key are centred.
pub const LABEL_RADIUS: f64 = 108.0;
/// The hovered wedge runs from just outside the hub to just inside the disc.
pub const WEDGE_INNER: f64 = 62.0;
pub const WEDGE_OUTER: f64 = 154.0;
/// Space between a wedge's straight edges and the dividers.
const WEDGE_GAP: f64 = 4.0;
const WEDGE_CORNER: f64 = 6.0;
/// The hairlines between segments.
pub const DIVIDER_INNER: f64 = 70.0;
pub const DIVIDER_OUTER: f64 = 152.0;
pub const SEGMENT_DEGREES: f64 = 60.0;
/// Half the square the ring is drawn in (the disc plus room for its shadow).
pub const FRAME_RADIUS: f64 = 170.0;
/// From the ring's centre to the top of the legend under it.
pub const LEGEND_OFFSET: f64 = 198.0;
pub const LEGEND_HEIGHT: f64 = 36.0;
pub const LEGEND_WIDTH: f64 = 180.0;
/// Space kept between the ring (or legend) and the display's edges.
const EDGE_MARGIN: f64 = 12.0;

/// A capture mode on the ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    Area,
    Window,
    PickWindow,
    Screen,
    RecordScreen,
    RecordArea,
}

impl Mode {
    /// Clockwise from the top.
    pub const ALL: [Self; 6] = [
        Self::Area,
        Self::Window,
        Self::PickWindow,
        Self::Screen,
        Self::RecordScreen,
        Self::RecordArea,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Area => "Area",
            Self::Window => "Window",
            Self::PickWindow => "Pick window",
            Self::Screen => "Screen",
            Self::RecordScreen => "Record screen",
            Self::RecordArea => "Record area",
        }
    }

    /// The number key that chooses it. Record area comes before Record
    /// screen, although it sits after it on the ring.
    pub fn key(self) -> &'static str {
        match self {
            Self::Area => "1",
            Self::Window => "2",
            Self::PickWindow => "3",
            Self::Screen => "4",
            Self::RecordArea => "5",
            Self::RecordScreen => "6",
        }
    }

    /// Position on the ring, clockwise from the top.
    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|mode| *mode == self)
            .expect("every mode is on the ring")
    }

    /// The segment's centre line in degrees clockwise from 12 o'clock.
    pub fn angle(self) -> f64 {
        self.index() as f64 * SEGMENT_DEGREES
    }
}

/// What a point near the ring is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Hub,
    Segment(Mode),
    Outside,
}

/// Degrees clockwise from 12 o'clock of an offset from the centre, in 0..360.
pub fn angle(dx: f64, dy: f64) -> f64 {
    let degrees = dx.atan2(-dy).to_degrees();
    if degrees < 0.0 {
        degrees + 360.0
    } else {
        degrees
    }
}

/// The segment covering an angle. Each covers [centre − 30°, centre + 30°):
/// a boundary belongs to the segment clockwise of it.
pub fn segment_at(degrees: f64) -> Mode {
    let shifted = (degrees + SEGMENT_DEGREES / 2.0).rem_euclid(360.0);
    Mode::ALL[(shifted / SEGMENT_DEGREES) as usize % Mode::ALL.len()]
}

/// The hovered segment: by angle alone, anywhere outside the hub, so a
/// held shortcut can flick past the disc and still choose.
pub fn hover(dx: f64, dy: f64) -> Option<Mode> {
    (dx.hypot(dy) > HUB_RADIUS).then(|| segment_at(angle(dx, dy)))
}

/// What a click lands on: a segment only on the disc. The hub's and the
/// disc's edges count as inside them.
pub fn hit(dx: f64, dy: f64) -> Hit {
    let distance = dx.hypot(dy);
    if distance <= HUB_RADIUS {
        Hit::Hub
    } else if distance > DISC_RADIUS {
        Hit::Outside
    } else {
        Hit::Segment(segment_at(angle(dx, dy)))
    }
}

/// The offset of the point `radius` from the centre at `degrees`.
pub fn polar(radius: f64, degrees: f64) -> (f64, f64) {
    let radians = degrees.to_radians();
    (radius * radians.sin(), -radius * radians.cos())
}

/// One step of a path, in offsets from the ring's centre.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathStep {
    Move((f64, f64)),
    Line((f64, f64)),
    /// A circular arc around the centre; clockwise on screen when `clockwise`.
    Arc {
        radius: f64,
        to: (f64, f64),
        clockwise: bool,
    },
    /// A quadratic curve rounding a corner.
    Corner {
        control: (f64, f64),
        to: (f64, f64),
    },
    Close,
}

/// The divider before each segment (its counter-clockwise edge), as a line.
pub fn dividers() -> [((f64, f64), (f64, f64)); 6] {
    Mode::ALL.map(|mode| {
        let edge = mode.angle() - SEGMENT_DEGREES / 2.0;
        (polar(DIVIDER_INNER, edge), polar(DIVIDER_OUTER, edge))
    })
}

/// The hovered segment's fill: an annular sector inset from the dividers,
/// with rounded corners.
pub fn wedge(mode: Mode) -> Vec<PathStep> {
    let start = mode.angle() - SEGMENT_DEGREES / 2.0;
    let end = mode.angle() + SEGMENT_DEGREES / 2.0;
    // A point on a straight edge, `WEDGE_GAP` inside the divider at `edge`.
    let on_edge = |edge: f64, radius: f64, inward: f64| {
        polar(
            radius,
            edge + inward * (WEDGE_GAP / radius).asin().to_degrees(),
        )
    };
    // A point on an arc, `WEDGE_CORNER` along it from the straight edge.
    let on_arc = |edge: f64, radius: f64, inward: f64| {
        let offset = (WEDGE_GAP / radius).asin() + WEDGE_CORNER / radius;
        polar(radius, edge + inward * offset.to_degrees())
    };
    let (inner, outer) = (WEDGE_INNER, WEDGE_OUTER);
    vec![
        PathStep::Move(on_arc(start, outer, 1.0)),
        PathStep::Arc {
            radius: outer,
            to: on_arc(end, outer, -1.0),
            clockwise: true,
        },
        PathStep::Corner {
            control: on_edge(end, outer, -1.0),
            to: on_edge(end, outer - WEDGE_CORNER, -1.0),
        },
        PathStep::Line(on_edge(end, inner + WEDGE_CORNER, -1.0)),
        PathStep::Corner {
            control: on_edge(end, inner, -1.0),
            to: on_arc(end, inner, -1.0),
        },
        PathStep::Arc {
            radius: inner,
            to: on_arc(start, inner, 1.0),
            clockwise: false,
        },
        PathStep::Corner {
            control: on_edge(start, inner, 1.0),
            to: on_edge(start, inner + WEDGE_CORNER, 1.0),
        },
        PathStep::Line(on_edge(start, outer - WEDGE_CORNER, 1.0)),
        PathStep::Corner {
            control: on_edge(start, outer, 1.0),
            to: on_arc(start, outer, 1.0),
        },
        PathStep::Close,
    ]
}

/// What a key press does while the ring is up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyCommand {
    Choose(Mode),
    Close,
}

/// GPUI key names: `1`–`6` choose, Escape closes.
pub fn key_command(key: &str) -> Option<KeyCommand> {
    if key == "escape" {
        return Some(KeyCommand::Close);
    }
    Mode::ALL
        .into_iter()
        .find(|mode| mode.key() == key)
        .map(KeyCommand::Choose)
}

/// Where the ring's centre goes for a pointer at `pointer` on a display of
/// `size` (both local points): on the pointer, moved in just enough that
/// the ring and the legend under it stay on the display.
pub fn place(pointer: (f64, f64), size: (f64, f64)) -> (f64, f64) {
    let clamp = |value: f64, low: f64, high: f64| {
        if low > high {
            (low + high) / 2.0
        } else {
            value.clamp(low, high)
        }
    };
    let (width, height) = size;
    let left = FRAME_RADIUS + EDGE_MARGIN;
    let top = FRAME_RADIUS + EDGE_MARGIN;
    let bottom = height - LEGEND_OFFSET - LEGEND_HEIGHT - EDGE_MARGIN;
    (
        clamp(pointer.0, left, width - left),
        clamp(pointer.1, top, bottom),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An offset `radius` from the centre at `degrees`.
    fn at(radius: f64, degrees: f64) -> Hit {
        let (dx, dy) = polar(radius, degrees);
        hit(dx, dy)
    }

    #[test]
    fn modes_run_clockwise_from_the_top() {
        assert_eq!(at(100.0, 0.0), Hit::Segment(Mode::Area));
        assert_eq!(at(100.0, 60.0), Hit::Segment(Mode::Window));
        assert_eq!(at(100.0, 120.0), Hit::Segment(Mode::PickWindow));
        assert_eq!(at(100.0, 180.0), Hit::Segment(Mode::Screen));
        assert_eq!(at(100.0, 240.0), Hit::Segment(Mode::RecordScreen));
        assert_eq!(at(100.0, 300.0), Hit::Segment(Mode::RecordArea));
        // Screen axes: straight right is 90°, straight down 180°.
        assert_eq!(angle(10.0, 0.0), 90.0);
        assert_eq!(angle(0.0, 10.0), 180.0);
        assert_eq!(angle(-10.0, 0.0), 270.0);
    }

    #[test]
    fn boundaries_belong_to_the_clockwise_segment() {
        let cases = [
            (330.0, Mode::Area),
            (30.0, Mode::Window),
            (90.0, Mode::PickWindow),
            (150.0, Mode::Screen),
            (210.0, Mode::RecordScreen),
            (270.0, Mode::RecordArea),
        ];
        for (boundary, after) in cases {
            assert_eq!(segment_at(boundary), after, "at {boundary}°");
            let before = Mode::ALL[(after.index() + 5) % 6];
            assert_eq!(
                segment_at(boundary - 0.01),
                before,
                "just before {boundary}°"
            );
        }
        assert_eq!(segment_at(359.99), Mode::Area);
        assert_eq!(segment_at(0.0), Mode::Area);
        assert_eq!(segment_at(29.99), Mode::Area);
    }

    #[test]
    fn the_hub_is_a_dead_zone() {
        assert_eq!(hit(0.0, 0.0), Hit::Hub);
        assert_eq!(hit(HUB_RADIUS, 0.0), Hit::Hub);
        for degrees in [0.0, 45.0, 90.0, 200.0, 315.0] {
            assert_eq!(
                at(HUB_RADIUS - 1e-9, degrees),
                Hit::Hub,
                "hub edge at {degrees}°"
            );
            assert_eq!(at(HUB_RADIUS - 1.0, degrees), Hit::Hub);
            assert!(matches!(at(HUB_RADIUS + 0.5, degrees), Hit::Segment(_)));
        }
    }

    #[test]
    fn past_the_disc_is_outside() {
        assert_eq!(at(DISC_RADIUS, 60.0), Hit::Segment(Mode::Window));
        assert_eq!(at(DISC_RADIUS + 0.5, 60.0), Hit::Outside);
        assert_eq!(hit(500.0, -500.0), Hit::Outside);
    }

    #[test]
    fn hover_follows_the_angle_outside_the_hub() {
        let hover_at = |radius: f64, degrees: f64| {
            let (dx, dy) = polar(radius, degrees);
            hover(dx, dy)
        };
        assert_eq!(hover(0.0, 0.0), None);
        assert_eq!(hover_at(HUB_RADIUS, 60.0), None);
        assert_eq!(hover_at(HUB_RADIUS + 0.5, 60.0), Some(Mode::Window));
        // Past the disc the angle still decides (a held shortcut flicks out).
        assert_eq!(hover_at(DISC_RADIUS + 200.0, 60.0), Some(Mode::Window));
        assert_eq!(hover_at(DISC_RADIUS + 200.0, 180.0), Some(Mode::Screen));
        // Boundaries as for clicks.
        assert_eq!(hover_at(100.0, 330.0), Some(Mode::Area));
        assert_eq!(hover_at(100.0, 329.9), Some(Mode::RecordArea));
    }

    /// Every point the wedge passes through lies on its own segment,
    /// between the hub and the disc's edge.
    #[test]
    fn wedges_stay_inside_their_segment() {
        for mode in Mode::ALL {
            let steps = wedge(mode);
            assert_eq!(
                steps.first().map(|step| matches!(step, PathStep::Move(_))),
                Some(true)
            );
            assert_eq!(steps.last(), Some(&PathStep::Close));
            for step in steps {
                let points = match step {
                    PathStep::Move(point) | PathStep::Line(point) => vec![point],
                    PathStep::Arc { to, radius, .. } => {
                        assert!((to.0.hypot(to.1) - radius).abs() < 1e-9);
                        vec![to]
                    }
                    PathStep::Corner { control, to } => vec![control, to],
                    PathStep::Close => vec![],
                };
                for (dx, dy) in points {
                    let distance = dx.hypot(dy);
                    assert!(
                        (WEDGE_INNER - 1e-9..=WEDGE_OUTER + 1e-9).contains(&distance),
                        "{mode:?} at {distance}"
                    );
                    assert!(distance > HUB_RADIUS && distance < DISC_RADIUS);
                    assert_eq!(hit(dx, dy), Hit::Segment(mode), "{mode:?}");
                }
            }
        }
    }

    #[test]
    fn dividers_sit_on_the_boundaries() {
        let lines = dividers();
        for (mode, (inner, outer)) in Mode::ALL.into_iter().zip(lines) {
            let boundary = (mode.angle() - 30.0).rem_euclid(360.0);
            assert!((angle(inner.0, inner.1) - boundary).abs() < 1e-6);
            assert!((inner.0.hypot(inner.1) - DIVIDER_INNER).abs() < 1e-9);
            assert!((outer.0.hypot(outer.1) - DIVIDER_OUTER).abs() < 1e-9);
        }
    }

    #[test]
    fn keys_follow_the_legend() {
        let keys: Vec<_> = ["1", "2", "3", "4", "5", "6"]
            .into_iter()
            .map(key_command)
            .collect();
        assert_eq!(
            keys,
            [
                Some(KeyCommand::Choose(Mode::Area)),
                Some(KeyCommand::Choose(Mode::Window)),
                Some(KeyCommand::Choose(Mode::PickWindow)),
                Some(KeyCommand::Choose(Mode::Screen)),
                Some(KeyCommand::Choose(Mode::RecordArea)),
                Some(KeyCommand::Choose(Mode::RecordScreen)),
            ]
        );
        assert_eq!(key_command("escape"), Some(KeyCommand::Close));
        for other in ["0", "7", "a", "enter", "space", "tab"] {
            assert_eq!(key_command(other), None, "{other}");
        }
    }

    #[test]
    fn labels_sit_on_their_segments() {
        for mode in Mode::ALL {
            let (dx, dy) = polar(LABEL_RADIUS, mode.angle());
            assert_eq!(hit(dx, dy), Hit::Segment(mode));
        }
        // Area is straight above the centre, as in the design.
        let (dx, dy) = polar(LABEL_RADIUS, Mode::Area.angle());
        assert!(dx.abs() < 1e-9 && (dy + LABEL_RADIUS).abs() < 1e-9);
    }

    #[test]
    fn the_ring_follows_the_pointer_but_stays_on_the_display() {
        let display = (1440.0, 900.0);
        assert_eq!(place((720.0, 450.0), display), (720.0, 450.0));
        // Top-left corner: pushed in by the frame and the margin.
        assert_eq!(place((0.0, 0.0), display), (182.0, 182.0));
        // Bottom-right: the legend under the ring stays on screen too.
        assert_eq!(place((1440.0, 900.0), display), (1258.0, 654.0));
        // A display too small to fit centres the ring.
        assert_eq!(place((10.0, 10.0), (300.0, 300.0)), (150.0, 118.0));
    }
}

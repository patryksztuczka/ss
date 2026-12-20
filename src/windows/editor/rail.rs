//! The editor's recent captures rail: a 96 pt column of thumbnails grouped
//! by day, newest first. The traffic lights sit in its header.
//!
//! The history and its thumbnails are every editor's (`State::history`,
//! `State::thumbs`): [`request_thumbnails`] decodes the missing ones off the
//! UI thread, a few at a time ([`Decoding`]). A press goes to collage mode first (⌘-click picks), then
//! navigates this window (`super::navigate`).

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use rune::{Anim, El, Pixels, ScrollSpec, TextStyle, Tx, col, el, row, text};

use super::{Editor, collage_mode};
use crate::app::Root;
use crate::capture_store::{Capture, CaptureKind};
use crate::desktop_ui::{
    INK, INK_SOFT, MEDIUM, MUTED, PANEL, PaneEdge, REGULAR, SEMIBOLD, STAGE, Symbol, TEXT_2XS,
    WHITE, alpha, count_badge, rgb, side_pane, thumbnail_ring, titlebar, with_shadows,
};
use crate::thumbnail::Rgba;

pub(super) const RAIL_WIDTH: f32 = 96.0;
/// The scrolling list.
pub(super) const LIST: &str = "rail-list";
const ITEM_WIDTH: f32 = 80.0;
const THUMB_WIDTH: f32 = 72.0;
/// Thumbnails are decoded at 2× for Retina.
const THUMB_PIXELS: u32 = 144;
/// Very wide or tall captures are cropped to these heights.
const THUMB_MIN_HEIGHT: f32 = 24.0;
const THUMB_MAX_HEIGHT: f32 = 128.0;
/// Until the thumbnail arrives (and if it never does): 72 × 45, 16:10.
const PLACEHOLDER_HEIGHT: f32 = 45.0;
const THUMB_RADIUS: f32 = 8.0;

/// One line of the rail.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Row {
    /// "Today", "Yesterday", "Nov 28".
    Group(String),
    Item {
        capture: Capture,
        /// "10:42".
        time: String,
    },
}

/// Groups `history` (newest first) by local day relative to `now`.
pub(super) fn rows(history: &[Capture], now: &jiff::Zoned) -> Vec<Row> {
    let today = now.date();
    let yesterday = today.yesterday().ok();
    let mut rows = Vec::with_capacity(history.len() + 4);
    let mut current: Option<String> = None;
    for capture in history {
        let taken = crate::capture_store::id_time(&capture.id)
            .map(|time| time.to_zoned(now.time_zone().clone()));
        let (group, time) = match &taken {
            Some(taken) => {
                let date = taken.date();
                let group = if date == today {
                    "Today".to_string()
                } else if Some(date) == yesterday {
                    "Yesterday".to_string()
                } else if date.year() == today.year() {
                    taken.strftime("%b %-d").to_string()
                } else {
                    taken.strftime("%b %-d, %Y").to_string()
                };
                (group, taken.strftime("%H:%M").to_string())
            }
            None => ("Earlier".to_string(), String::new()),
        };
        if current.as_ref() != Some(&group) {
            rows.push(Row::Group(group.clone()));
            current = Some(group);
        }
        rows.push(Row::Item {
            capture: capture.clone(),
            time,
        });
    }
    rows
}

/// A rail thumbnail, by capture id.
pub(super) enum Thumb {
    Loading,
    Ready {
        pixels: Pixels,
        width: u32,
        height: u32,
        /// Recordings only.
        duration: Option<Duration>,
    },
    Failed,
}

/// A thumbnail decoded off the UI thread; `None` when there is none.
type Decoded = Option<(Rgba, Option<Duration>)>;

/// Decodes a capture's rail thumbnail: the PNG, or a recording's poster and
/// length. Blocking.
fn decode(capture: &Capture) -> Decoded {
    let result = match capture.kind {
        CaptureKind::Image => std::fs::read(&capture.path)
            .map_err(color_eyre::Report::from)
            .and_then(|png| crate::thumbnail::from_png(&png, THUMB_PIXELS))
            .map(|image| (image, None)),
        // A recording that was moved or deleted has no poster: QuickLook is
        // not asked, as it takes its time to say so.
        CaptureKind::Video if !capture.path.exists() => {
            Err(color_eyre::eyre::eyre!("the recording is gone"))
        }
        CaptureKind::Video => {
            crate::thumbnail::video_poster(&capture.path, THUMB_PIXELS).map(|poster| {
                let duration = crate::thumbnail::movie_duration(&capture.path)
                    .inspect_err(|error| tracing::debug!(%error, "no recording length"))
                    .ok();
                (poster, duration)
            })
        }
    };
    match result {
        Ok((image, duration)) => {
            // Very wide or tall captures are clamped, so crop them to the box.
            let height = thumb_height(image.width(), image.height());
            let image = crate::thumbnail::crop_to_aspect(&image, THUMB_WIDTH, height);
            Some((Rgba::from(image), duration))
        }
        Err(error) => {
            tracing::debug!(id = %capture.id, %error, "no rail thumbnail");
            None
        }
    }
}

impl From<Decoded> for Thumb {
    fn from(decoded: Decoded) -> Self {
        match decoded {
            Some((image, duration)) => Self::Ready {
                pixels: Pixels::from_shared(image.width, image.height, image.pixels),
                width: image.width,
                height: image.height,
                duration,
            },
            None => Self::Failed,
        }
    }
}

/// `72 · h / w`, kept between the minimum and maximum heights.
pub(super) fn thumb_height(width: u32, height: u32) -> f32 {
    (THUMB_WIDTH * height as f32 / width.max(1) as f32).clamp(THUMB_MIN_HEIGHT, THUMB_MAX_HEIGHT)
}

/// How many thumbnails are decoded at once. A full history is 60 captures
/// and each decode holds a whole image, so they take turns.
const DECODING_AT_ONCE: usize = 4;

/// The thumbnails still to decode, newest first, and how many are being
/// decoded now.
#[derive(Default)]
pub(super) struct Decoding {
    waiting: VecDeque<Capture>,
    running: Arc<AtomicUsize>,
}

impl Decoding {
    /// The last editor closed: nothing waits for a thumbnail any more.
    pub(super) fn clear(&mut self) {
        self.waiting.clear();
    }
}

/// One decode's turn, given back when its job ends, however it ends.
struct Turn(Arc<AtomicUsize>);

impl Drop for Turn {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Starts waiting decodes while there are turns for them.
fn decode_waiting(root: &mut Root) {
    loop {
        let state = &mut root.windows.editor;
        if state.decoding.running.load(Ordering::Relaxed) >= DECODING_AT_ONCE {
            return;
        }
        let Some(capture) = state.decoding.waiting.pop_front() else {
            return;
        };
        if !matches!(state.thumbs.get(&capture.id), Some(Thumb::Loading)) {
            // Its capture left the rail while it waited.
            continue;
        }
        state.decoding.running.fetch_add(1, Ordering::Relaxed);
        let turn = Turn(state.decoding.running.clone());
        let id = capture.id.clone();
        root.spawn(
            "editor-rail-thumbnail",
            move || decode(&capture),
            move |root, decoded, _| {
                drop(turn);
                // Only a capture still in the rail is waiting for it.
                if let Some(thumb) = root.windows.editor.thumbs.get_mut(&id) {
                    *thumb = Thumb::from(decoded);
                }
                decode_waiting(root);
            },
        );
    }
}

/// Decodes the thumbnails the rail has not asked for yet and forgets those
/// of captures no longer in the history. `blocking` decodes here, for
/// `ss preview`'s headless pictures.
pub(super) fn request_thumbnails(root: &mut Root, blocking: bool) {
    let state = &mut root.windows.editor;
    let history = &state.history;
    state
        .thumbs
        .retain(|id, _| history.iter().any(|capture| capture.id == *id));
    let missing: Vec<Capture> = history
        .iter()
        .filter(|capture| !state.thumbs.contains_key(&capture.id))
        .cloned()
        .collect();
    for capture in missing {
        if blocking {
            let thumb = Thumb::from(decode(&capture));
            root.windows.editor.thumbs.insert(capture.id, thumb);
            continue;
        }
        let state = &mut root.windows.editor;
        state.thumbs.insert(capture.id.clone(), Thumb::Loading);
        state.decoding.waiting.push_back(capture);
    }
    decode_waiting(root);
}

/// The rail of `editor`'s window: the captures it shows are ringed and, in a
/// collage, numbered in pick order.
pub(super) fn view(root: &Root, editor: &Editor) -> El {
    let state = &root.windows.editor;
    let mut first_group = true;
    let children = rows(&state.history, &jiff::Zoned::now())
        .into_iter()
        .map(|line| match line {
            Row::Group(title) => {
                let first = std::mem::replace(&mut first_group, false);
                el().key(format!("rail-group-{title}"))
                    .w_full()
                    .px(4.0)
                    .pt(if first { 2.0 } else { 8.0 })
                    .pb(2.0)
                    .child(
                        text(title.to_uppercase())
                            .font(TextStyle::new(TEXT_2XS, SEMIBOLD).lh(16.0))
                            .color(rgb(MUTED)),
                    )
            }
            Row::Item { capture, time } => item(
                &capture,
                time,
                state.thumbs.get(&capture.id),
                editor.picks.contains(&capture.id),
                editor.picks.badge(&capture.id),
            ),
        });
    side_pane(RAIL_WIDTH, PaneEdge::Right)
        .key("rail")
        .child(titlebar(None))
        .child(
            col()
                .key(LIST)
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .items_center()
                .gap(6.0)
                .px(8.0)
                .pb(12.0)
                .children(children),
        )
}

fn item(
    capture: &Capture,
    time: String,
    thumb: Option<&Thumb>,
    selected: bool,
    badge: Option<usize>,
) -> El {
    let (pixels, height, duration) = match thumb {
        Some(Thumb::Ready {
            pixels,
            width,
            height,
            duration,
        }) => (Some(pixels), thumb_height(*width, *height), *duration),
        _ => (None, PLACEHOLDER_HEIGHT, None),
    };
    let thumbnail = with_shadows(
        el().key(if selected { "rail-selected" } else { "thumb" })
            .size(THUMB_WIDTH, height)
            .radius(THUMB_RADIUS)
            .fill(rgb(STAGE)),
        thumbnail_ring(selected, PANEL),
    );
    let thumbnail = match pixels {
        Some(pixels) => thumbnail.child(
            el().key("image")
                .w_full()
                .h_full()
                .radius(THUMB_RADIUS)
                .pixels(pixels),
        ),
        None => thumbnail,
    };
    let thumbnail = if capture.kind == CaptureKind::Video {
        recording_marks(thumbnail, duration)
    } else {
        thumbnail
    };
    let caption = text(time)
        .font(TextStyle::new(TEXT_2XS, MEDIUM).lh(14.0))
        .color(rgb(if selected { INK } else { MUTED }))
        .a11y_hidden();
    let pressed = capture.clone();
    let item = col()
        .key(format!("rail-item-{}", capture.id))
        .role("button")
        .label(match capture.kind {
            CaptureKind::Image => "Screenshot",
            CaptureKind::Video => "Recording",
        })
        .checked(selected)
        .w(ITEM_WIDTH)
        .items_center()
        .gap(5.0)
        .px(4.0)
        .pt(5.0)
        .pb(4.0)
        .radius(10.0)
        .on_press(move |root: &mut Root, tx: &mut Tx| press(root, &pressed, tx));
    let item = if selected {
        item.child(thumbnail).child(caption)
    } else {
        item.hover_fill(alpha(0x000000, 0.05))
            .hover_motion(Anim::INSTANT, Anim::INSTANT)
            .hover_group()
            .child(thumbnail)
            .child(
                caption
                    .group_color(rgb(INK_SOFT))
                    .group_motion(Anim::INSTANT, Anim::INSTANT),
            )
    };
    match badge {
        Some(badge) => item.child(
            el().key(format!("rail-badge-{badge}"))
                .pin(None, Some(-1.0), Some(-1.0), None)
                .child(count_badge(badge, PANEL)),
        ),
        None => item,
    }
}

/// A recording's play disc and, when known, its length.
fn recording_marks(thumbnail: El, duration: Option<Duration>) -> El {
    let play = el()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .child(
            el().size(20.0, 20.0)
                .center()
                .radius(crate::desktop_ui::RADIUS_FULL)
                .fill(alpha(0x000000, 0.55))
                .child(Symbol::new("play.fill").size(8.0).color(rgb(WHITE)).el()),
        );
    let thumbnail = thumbnail.child(play);
    match duration {
        Some(duration) => thumbnail.child(
            row()
                .key("duration")
                .pin(None, None, Some(4.0), Some(4.0))
                .h(14.0)
                .px(4.0)
                .items_center()
                .radius(4.0)
                .fill(alpha(0x000000, 0.6))
                .child(
                    text(crate::tray::format_elapsed(duration))
                        .font(TextStyle::new(9.0, REGULAR).lh(12.0).mono())
                        .color(rgb(WHITE)),
                ),
        ),
        None => thumbnail,
    }
}

/// A press on a thumbnail: collage mode's with ⌘, otherwise the window goes
/// to that capture.
fn press(root: &mut Root, capture: &Capture, tx: &mut Tx) {
    let mods = tx.mods();
    if collage_mode::rail_pressed(root, capture, mods, tx) {
        return;
    }
    if mods.cmd {
        // ⌘-click picks for a collage and never navigates.
        return;
    }
    super::navigate(root, capture, tx);
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn capture(id: String, kind: CaptureKind) -> Capture {
        Capture {
            path: PathBuf::from(format!("/tmp/{id}")),
            id,
            kind,
        }
    }

    fn at(time: &str) -> String {
        let time: jiff::Zoned = time.parse().unwrap();
        crate::capture_store::format_id(time.timestamp().as_millisecond() as u64, 0)
    }

    #[test]
    fn groups_by_local_day_newest_first() {
        let now: jiff::Zoned = "2026-12-01T09:30:00+01:00[Europe/Warsaw]".parse().unwrap();
        let history = [
            capture(
                at("2026-12-01T09:12:00+01:00[Europe/Warsaw]"),
                CaptureKind::Image,
            ),
            capture(
                at("2026-12-01T00:05:00+01:00[Europe/Warsaw]"),
                CaptureKind::Video,
            ),
            capture(
                at("2026-11-30T23:59:00+01:00[Europe/Warsaw]"),
                CaptureKind::Image,
            ),
            capture(
                at("2026-11-28T18:40:00+01:00[Europe/Warsaw]"),
                CaptureKind::Image,
            ),
            capture(
                at("2025-12-31T08:00:00+01:00[Europe/Warsaw]"),
                CaptureKind::Image,
            ),
            capture("preview".into(), CaptureKind::Image),
        ];
        let summary: Vec<String> = rows(&history, &now)
            .into_iter()
            .map(|row| match row {
                Row::Group(label) => format!("# {label}"),
                Row::Item { time, .. } => time,
            })
            .collect();
        assert_eq!(
            summary,
            [
                "# Today",
                "09:12",
                "00:05",
                "# Yesterday",
                "23:59",
                "# Nov 28",
                "18:40",
                "# Dec 31, 2025",
                "08:00",
                "# Earlier",
                "",
            ]
        );
        assert!(rows(&[], &now).is_empty());
    }

    #[test]
    fn thumbnails_keep_their_aspect_within_limits() {
        assert_eq!(thumb_height(1440, 1060), 53.0);
        assert_eq!(thumb_height(1600, 1000), 45.0);
        assert_eq!(thumb_height(4000, 100), THUMB_MIN_HEIGHT);
        assert_eq!(thumb_height(100, 4000), THUMB_MAX_HEIGHT);
    }
}

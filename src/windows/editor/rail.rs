//! The editor's recent captures rail: a 96 pt column of thumbnails grouped
//! by day, newest first. The traffic lights sit in its header.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, Div, FontWeight, ImageSource, RenderImage, Window, div, img, prelude::*, px, rgb};

use super::collage::Picks;
use crate::capture_store::{Capture, CaptureKind};
use crate::desktop_ui::{
    INK, INK_SOFT, MONO_FONT, MUTED, PANEL, STAGE, TEXT_2XS, WHITE, alpha, count_badge, line,
    thumbnail_ring, titlebar,
};

pub(super) const RAIL_WIDTH: f32 = 96.0;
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

/// A rail thumbnail, cached per window by capture id.
#[derive(Clone)]
pub(super) enum Thumb {
    Loading,
    Ready {
        image: Arc<RenderImage>,
        width: u32,
        height: u32,
        /// Recordings only.
        duration: Option<Duration>,
    },
    Failed,
}

/// Decodes a capture's rail thumbnail: the PNG, or a recording's poster and
/// length. Blocking; run on the background executor.
pub(super) fn load(capture: &Capture) -> Thumb {
    let result = match capture.kind {
        CaptureKind::Image => std::fs::read(&capture.path)
            .map_err(color_eyre::Report::from)
            .and_then(|png| crate::thumbnail::from_png(&png, THUMB_PIXELS))
            .map(|image| (image, None)),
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
            Thumb::Ready {
                width: image.width(),
                height: image.height(),
                image: crate::thumbnail::render_image(image),
                duration,
            }
        }
        Err(error) => {
            tracing::debug!(id = %capture.id, %error, "no rail thumbnail");
            Thumb::Failed
        }
    }
}

/// `72 · h / w`, kept between the minimum and maximum heights.
pub(super) fn thumb_height(width: u32, height: u32) -> f32 {
    (THUMB_WIDTH * height as f32 / width.max(1) as f32).clamp(THUMB_MIN_HEIGHT, THUMB_MAX_HEIGHT)
}

/// A click on a thumbnail; the flag is whether ⌘ was held.
pub(super) type Pick = Rc<dyn Fn(&Capture, bool, &mut Window, &mut App)>;

/// The rail. `picks` are the captures this window shows, ringed and, in a
/// collage, numbered in pick order; `pick` runs on click.
pub(super) fn render(
    rows: &[Row],
    thumbs: &HashMap<String, Thumb>,
    picks: &Picks,
    pick: Pick,
) -> Div {
    let mut first_group = true;
    let children = rows.iter().enumerate().map(|(index, row)| match row {
        Row::Group(label) => {
            let first = std::mem::replace(&mut first_group, false);
            div()
                .w_full()
                .px_1()
                .pt(px(if first { 2.0 } else { 8.0 }))
                .pb(px(2.0))
                .text_size(px(TEXT_2XS))
                .line_height(px(16.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(MUTED))
                .child(label.to_uppercase())
                .into_any_element()
        }
        Row::Item { capture, time } => item(
            index,
            capture,
            time,
            thumbs.get(&capture.id),
            picks.contains(&capture.id),
            picks.badge(&capture.id),
            &pick,
        )
        .into_any_element(),
    });
    div()
        .w(px(RAIL_WIDTH))
        .h_full()
        .flex_none()
        .flex()
        .flex_col()
        .border_r_1()
        .border_color(line())
        .bg(rgb(PANEL))
        .debug_selector(|| "rail".into())
        .child(titlebar(None))
        .child(
            div()
                .id("rail-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.0))
                .px_2()
                .pb_3()
                .children(children),
        )
}

fn item(
    index: usize,
    capture: &Capture,
    time: &str,
    thumb: Option<&Thumb>,
    selected: bool,
    badge: Option<usize>,
    pick: &Pick,
) -> impl IntoElement {
    let id = capture.id.clone();
    let (image, height, duration) = match thumb {
        Some(Thumb::Ready {
            image,
            width,
            height,
            duration,
        }) => (
            Some(image.clone()),
            thumb_height(*width, *height),
            *duration,
        ),
        _ => (None, PLACEHOLDER_HEIGHT, None),
    };
    let video = capture.kind == CaptureKind::Video;
    let thumbnail = div()
        .relative()
        .w(px(THUMB_WIDTH))
        .h(px(height))
        .flex_none()
        .rounded(px(THUMB_RADIUS))
        .bg(rgb(STAGE))
        .shadow(thumbnail_ring(selected, PANEL))
        .when(selected, |thumbnail| {
            thumbnail.debug_selector(|| "rail-selected".into())
        })
        .when_some(image, |thumbnail, image| {
            thumbnail.child(
                img(ImageSource::Render(image))
                    .size_full()
                    .object_fit(gpui::ObjectFit::Fill)
                    .rounded(px(THUMB_RADIUS)),
            )
        })
        .when(video, |thumbnail| {
            thumbnail
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .size(px(20.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .bg(alpha(0x000000, 0.55))
                                .child(
                                    gpui_symbols::Icon::new("play.fill")
                                        .size(px(8.0))
                                        .color(rgb(WHITE)),
                                ),
                        ),
                )
                .when_some(duration, |thumbnail, duration| {
                    thumbnail.child(
                        div()
                            .absolute()
                            .right(px(4.0))
                            .bottom(px(4.0))
                            .h(px(14.0))
                            .px_1()
                            .flex()
                            .items_center()
                            .rounded(px(4.0))
                            .bg(alpha(0x000000, 0.6))
                            .font_family(MONO_FONT)
                            .text_size(px(9.0))
                            .line_height(px(12.0))
                            .text_color(rgb(WHITE))
                            .child(crate::tray::format_elapsed(duration)),
                    )
                })
        });
    let pick = pick.clone();
    let capture = capture.clone();
    div()
        .id(("rail-item", index))
        .debug_selector(move || format!("rail-item-{id}"))
        .group("rail-item")
        .relative()
        .w(px(ITEM_WIDTH))
        .flex_none()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(5.0))
        .px_1()
        .pt(px(5.0))
        .pb_1()
        .rounded(px(10.0))
        .when(!selected, |item| {
            item.hover(|item| item.bg(alpha(0x000000, 0.05)))
        })
        .on_click(move |event, window, cx| pick(&capture, event.modifiers().platform, window, cx))
        .child(thumbnail)
        .child(
            div()
                .text_size(px(TEXT_2XS))
                .line_height(px(14.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(if selected { INK } else { MUTED }))
                .when(!selected, |label| {
                    label.group_hover("rail-item", |label| label.text_color(rgb(INK_SOFT)))
                })
                .child(time.to_string()),
        )
        .when_some(badge, |item, badge| {
            item.child(
                div()
                    .absolute()
                    .top(px(-1.0))
                    .right(px(-1.0))
                    .debug_selector(move || format!("rail-badge-{badge}"))
                    .child(count_badge(badge, PANEL)),
            )
        })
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

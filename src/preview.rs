//! `ss preview <window> [fixture flags] [-- <rune flags>]`: one window on
//! fixture data, for UI work and screenshots (debug builds only). It runs
//! the real app state over its own temp data folder, a fake setup backend
//! and a shell that only logs, so it never touches macOS state, the
//! clipboard or real data.
//!
//! Each window's `preview(root, &options)` puts its fixture state in `Root`
//! and returns its spec; an overlay's opens the overlay on fixture state and
//! returns a [`Surface::Overlay`]. Without Rune flags the window opens live,
//! without taking focus, and the process ends when it closes (an overlay
//! quits when it is dismissed). With them the app runs headless on that
//! window or overlay: `-- --snap out.png` renders it, `-- --tree out.json`
//! writes its elements, `-- --script file.json` drives it first.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use clap::ValueEnum;
use color_eyre::eyre::{Result, eyre};
use rune::SharedWindowSpec;

use crate::actions::ActionSender;
use crate::app::{Parts, Root};
use crate::capture_store::{Capture, CaptureKind};
use crate::displays::Rect;
use crate::ocr::TextLayout;
use crate::paths::Paths;
use crate::settings::{EditorStyle, ShortcutAction, Shortcuts};
use crate::setup::FakeSetup;
use crate::shell::FakeShell;
use crate::system::ScreenAccess;
use crate::updater::model::{Status as UpdateStatus, Updater};
use crate::windows::hud::ring::Mode;
use crate::windows::preview::PreviewPayload;

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum Target {
    Settings,
    Onboarding,
    /// The capture preview card.
    Preview,
    /// The editor, on ss's onboarding screenshot and its OCR fixture.
    Editor,
    /// The record-area overlay.
    Region,
    /// The menu bar item showing a running recording's timer (live only).
    TrayRecording,
    /// The capture HUD's ring.
    Hud,
    /// Pick window's overlay over fixture windows.
    PickWindow,
}

/// What a `preview` hook hands back for `ss preview` to show.
pub enum Surface {
    Window(Box<SharedWindowSpec<Root>>),
    /// An overlay the hook has already opened, by its `OverlaySpec` name. A
    /// headless run draws it on a display of `display` points (Rune's
    /// `--size`).
    Overlay {
        name: &'static str,
        display: (f32, f32),
    },
}

impl Surface {
    pub fn window(spec: SharedWindowSpec<Root>) -> Self {
        Self::Window(Box::new(spec))
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum PreviewStep {
    Welcome,
    Permissions,
    Shortcuts,
    Done,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum Scroll {
    Top,
    Bottom,
}

pub struct Options {
    pub step: PreviewStep,
    pub scroll: Scroll,
    /// Screen Recording reported as granted.
    pub granted: bool,
    /// Shortcuts that failed to register (two of them).
    pub failed: bool,
    /// Settings: a shortcut row recording, with the ⌥-only hint.
    pub recording: bool,
    /// Settings: this version waiting to install; otherwise up to date.
    pub update: Option<String>,
    /// Preview: a recording instead of a screenshot.
    pub video: bool,
    /// Preview: hover controls showing (any value). HUD: the hovered mode.
    /// Pick window: the outlined fixture window, 1 (front) to 3.
    pub hover: Option<String>,
    /// Preview: the status chip text.
    pub chip: Option<String>,
    /// Editor: background id ("sky", "none", …).
    pub background: Option<String>,
    /// Editor: aspect ratio ("auto", "16:9", …).
    pub ratio: Option<String>,
    /// Editor: highlight the recognised text.
    pub highlight: bool,
    /// Editor: select this OCR line.
    pub select: Option<usize>,
    /// Editor: stay in the loading state.
    pub loading: bool,
    /// Editor: show the "no longer available" state.
    pub load_failed: bool,
    /// Editor: the recent captures rail, with fixture captures.
    pub rail: bool,
    /// Editor: a collage of the first N fixture screenshots (implies the rail).
    pub collage: Option<usize>,
    /// Region: "x,y,w,h" of a selection in progress.
    pub drag: Option<String>,
    /// Editor: this PNG instead of the OCR fixture.
    pub image: Option<PathBuf>,
    /// HUD: nothing focused. Pick window: nothing outlined.
    pub no_window: bool,
}

impl Options {
    /// `--failed`: the shortcuts shown as failed to register.
    pub fn failed_shortcuts(&self) -> Vec<ShortcutAction> {
        if self.failed {
            vec![ShortcutAction::CaptureScreen, ShortcutAction::RecordScreen]
        } else {
            Vec::new()
        }
    }

    /// Region's `--drag`.
    pub fn drag_rect(&self) -> Result<Option<Rect>> {
        let Some(text) = &self.drag else {
            return Ok(None);
        };
        let values: Vec<f64> = text
            .split(',')
            .map(|value| value.trim().parse())
            .collect::<std::result::Result<_, _>>()?;
        let [x, y, width, height] = values[..] else {
            return Err(eyre!("--drag wants x,y,w,h"));
        };
        Ok(Some(Rect::new(x, y, width, height)))
    }

    /// The HUD's `--hover`: the hovered mode.
    pub fn hud_hover(&self) -> Result<Option<Mode>> {
        match self.hover.as_deref() {
            None | Some("") => Ok(None),
            Some(name) => Mode::ALL
                .into_iter()
                .find(|mode| mode.label().to_lowercase().replace(' ', "-") == name)
                .map(Some)
                .ok_or_else(|| {
                    eyre!("--hover wants area, window, pick-window, screen, record-screen or record-area")
                }),
        }
    }

    /// Pick window's `--hover` and `--no-window`: the outlined fixture
    /// window, 1 (front) to 3.
    pub fn pick_highlight(&self) -> Result<Option<usize>> {
        if self.no_window {
            return Ok(None);
        }
        match self.hover.as_deref() {
            None | Some("") => Ok(Some(1)),
            Some(index) => index
                .parse::<usize>()
                .ok()
                .filter(|index| (1..=3).contains(index))
                .map(Some)
                .ok_or_else(|| eyre!("--hover wants a fixture window, 1 (front) to 3")),
        }
    }
}

pub fn run(target: Target, options: Options, rune_args: Vec<String>) -> Result<()> {
    if matches!(target, Target::TrayRecording) && !rune_args.is_empty() {
        return Err(eyre!(
            "tray-recording is live only: it has no window to draw headless"
        ));
    }
    let data = std::env::temp_dir().join(format!("ss-preview-{}", std::process::id()));
    std::fs::create_dir_all(&data)?;
    let paths = Paths::new(
        data,
        Path::new("/Users/preview/Pictures"),
        Path::new("/Users/preview/Movies"),
    );
    let mut setup = FakeSetup::new(if options.granted {
        ScreenAccess::Granted
    } else {
        ScreenAccess::Denied
    });
    setup.failed = options.failed_shortcuts();
    let status = match &options.update {
        Some(version) => UpdateStatus::Ready {
            version: version.clone(),
        },
        None => UpdateStatus::UpToDate {
            checked: "14:05".into(),
        },
    };
    let parts = Parts {
        paths,
        setup: Arc::new(setup),
        shell: Rc::new(FakeShell::default()),
        updater: Updater::fixed(status),
    };
    let (mut app, surface) = crate::app::build(parts, |root| {
        use crate::windows::{editor, hud, onboarding, pick, preview, region, settings};
        Ok(Some(match target {
            Target::Settings => Surface::window(settings::preview(root, &options)?),
            Target::Onboarding => Surface::window(onboarding::preview(root, &options)?),
            Target::Editor => Surface::window(editor::preview(root, &options)?),
            Target::Preview => preview::preview(root, &options)?,
            Target::Region => region::preview(root, &options)?,
            Target::Hud => hud::preview(root, &options)?,
            Target::PickWindow => pick::preview(root, &options)?,
            Target::TrayRecording => return Ok(None),
        }))
    })?;
    let handle = app.handle();
    let Some(surface) = surface else {
        handle.update(|root, _| tray_recording(root));
        app.args(Vec::new()).run();
        return Ok(());
    };
    let headless = !rune_args.is_empty();
    let (key, display) = match surface {
        Surface::Window(spec) => {
            // Previews never take focus.
            let window = app.shared_window(spec.open_inactive());
            if !headless {
                // The app itself outlives its windows; a preview ends with its one.
                let closed = window.clone();
                std::thread::spawn(move || {
                    while !closed.is_closed() {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    handle.quit();
                });
            }
            (window.key().to_owned(), None)
        }
        // Its hook opened it; dismissed, it quits the preview itself.
        Surface::Overlay { name, display } => (name.to_owned(), Some(display)),
    };
    app.args(headless_args(rune_args, &key, display)).run();
    Ok(())
}

/// Rune's headless flags, aimed at the preview window or overlay: ss is light
/// only and screenshots are Retina unless the flags say otherwise. An
/// overlay is drawn on a display of `display` points.
fn headless_args(mut args: Vec<String>, window: &str, display: Option<(f32, f32)>) -> Vec<String> {
    if args.is_empty() {
        return args;
    }
    let size = display.map(|(width, height)| format!("{width}x{height}"));
    let defaults = [
        ("--window", Some(window)),
        ("--theme", Some("light")),
        ("--scale", Some("2")),
        ("--size", size.as_deref()),
    ];
    for (flag, value) in defaults {
        if let Some(value) = value
            && !args.iter().any(|arg| arg == flag)
        {
            args.extend([flag.to_owned(), value.to_owned()]);
        }
    }
    args
}

/// The tray as it looks 3 s into a recording; menu actions are ignored.
fn tray_recording(root: &Root) {
    if let Err(error) = crate::tray::install(ActionSender::ignoring(), &Shortcuts::default()) {
        return tracing::error!(%error, "could not install the menu bar item");
    }
    crate::tray::set_recording(true);
    tick_tray(root, std::time::Instant::now() - Duration::from_secs(3));
}

fn tick_tray(root: &Root, started: std::time::Instant) {
    crate::tray::set_title(&format!(
        "● {}",
        crate::tray::format_elapsed(started.elapsed())
    ));
    root.after("tray-preview", Duration::from_secs(1), move |root, _| {
        tick_tray(root, started)
    });
}

/// A file in `tests/fixtures`.
pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// The preview card's payload: ss's onboarding screenshot, as an image or
/// (`--video`) a recording.
pub fn card_payload(options: &Options) -> Result<PreviewPayload> {
    let fixture = fixture("ocr-welcome.png");
    let png = std::fs::read(&fixture)?;
    let (width, height) = crate::capture_store::png_size(&png).unwrap_or((1, 1));
    let image = crate::thumbnail::from_png(&png, crate::thumbnail::PREVIEW_THUMBNAIL_WIDTH)?;
    Ok(PreviewPayload {
        id: "preview".into(),
        kind: if options.video {
            CaptureKind::Video
        } else {
            CaptureKind::Image
        },
        path: fixture,
        width,
        height,
        thumbnail: crate::thumbnail::for_preview(&image)?,
    })
}

/// What `ss preview editor` opens on.
pub struct EditorFixture {
    /// The capture to open; it is in `root`'s history with its text known.
    pub id: String,
    /// The saved style with `--background` and `--ratio` applied.
    pub style: EditorStyle,
    /// `--rail` or `--collage`: the history holds [`rail_history`].
    pub rail: bool,
    /// `--collage N`: the captures to lay out, when more than one.
    pub collage: Vec<String>,
}

/// Puts the editor's fixture captures and their recognised text in `root`.
/// `--loading`, `--failed-load`, `--highlight` and `--select` are the
/// window's own to read from `options`.
pub fn editor_fixture(root: &mut Root, options: &Options) -> Result<EditorFixture> {
    let mut style = root.settings().editor.clone();
    if let Some(background) = &options.background {
        style.background = serde_json::from_value(serde_json::json!(background))?;
    }
    if let Some(ratio) = &options.ratio {
        style.ratio = serde_json::from_value(serde_json::json!(ratio))?;
    }
    let rail = options.rail || options.collage.is_some();
    let history = if rail {
        rail_history()
    } else {
        vec![Capture {
            id: "preview".into(),
            kind: CaptureKind::Image,
            path: options
                .image
                .clone()
                .unwrap_or_else(|| fixture("ocr-welcome.png")),
        }]
    };
    let id = history[0].id.clone();
    let collage: Vec<String> = history
        .iter()
        .filter(|capture| capture.kind == CaptureKind::Image)
        .take(options.collage.unwrap_or(0))
        .map(|capture| capture.id.clone())
        .collect();
    let text = Arc::new(fixture_ocr()?);
    // Oldest first, so the capture to open is the latest.
    for capture in history.into_iter().rev() {
        // Every fixture reads as the welcome screenshot: no Vision in previews.
        crate::actions::remember_text(root, &capture.id, text.clone());
        crate::actions::register(root, capture);
    }
    Ok(EditorFixture {
        id,
        style,
        rail,
        collage: if collage.len() > 1 {
            collage
        } else {
            Vec::new()
        },
    })
}

/// The recognised text of `ocr-welcome.png`.
pub fn fixture_ocr() -> Result<TextLayout> {
    let bytes = std::fs::read(fixture("ocr-welcome.ocr.json"))?;
    Ok(serde_json::from_slice(&bytes)?)
}

/// Fixture captures for the rail: today, yesterday and earlier, with a
/// recording third. The first is the welcome screenshot the editor shows.
pub fn rail_history() -> Vec<Capture> {
    let now = jiff::Timestamp::now();
    let entries: [(&str, i64, CaptureKind); 9] = [
        ("ocr-welcome.png", 12, CaptureKind::Image),
        ("compose/case-1.png", 23, CaptureKind::Image),
        ("recording.mov", 36, CaptureKind::Video),
        ("compose/source.png", 61, CaptureKind::Image),
        ("compose/case-4.png", 24 * 60 + 15, CaptureKind::Image),
        ("compose/case-0.png", 24 * 60 + 140, CaptureKind::Image),
        ("compose/case-2.png", 3 * 24 * 60, CaptureKind::Image),
        ("compose/case-5.png", 3 * 24 * 60 + 95, CaptureKind::Image),
        ("compose/case-3.png", 3 * 24 * 60 + 180, CaptureKind::Image),
    ];
    entries
        .into_iter()
        .enumerate()
        .map(|(index, (name, minutes_ago, kind))| {
            let taken = now - jiff::SignedDuration::from_mins(minutes_ago);
            Capture {
                id: crate::capture_store::format_id(taken.as_millisecond() as u64, index as u32),
                kind,
                path: fixture(name),
            }
        })
        .collect()
}

#[cfg(test)]
impl Options {
    /// No flag given, for tests of the `preview` hooks.
    pub fn none() -> Self {
        Self {
            step: PreviewStep::Welcome,
            scroll: Scroll::Top,
            granted: false,
            failed: false,
            recording: false,
            update: None,
            video: false,
            hover: None,
            chip: None,
            background: None,
            ratio: None,
            highlight: false,
            select: None,
            loading: false,
            load_failed: false,
            rail: false,
            collage: None,
            drag: None,
            image: None,
            no_window: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test::Fixture;

    fn options() -> Options {
        Options::none()
    }

    #[test]
    fn an_overlay_is_drawn_on_its_fixture_display() {
        assert_eq!(
            headless_args(
                vec!["--snap".into(), "out.png".into()],
                "region",
                Some((1512.0, 982.0))
            ),
            [
                "--snap", "out.png", "--window", "region", "--theme", "light", "--scale", "2",
                "--size", "1512x982"
            ]
        );
        assert_eq!(
            headless_args(
                vec!["--size".into(), "800x600".into()],
                "region",
                Some((1512.0, 982.0))
            ),
            [
                "--size", "800x600", "--window", "region", "--theme", "light", "--scale", "2"
            ]
        );
    }

    #[test]
    fn headless_flags_aim_at_the_preview_window() {
        assert!(headless_args(Vec::new(), "settings", None).is_empty());
        assert_eq!(
            headless_args(vec!["--snap".into(), "out.png".into()], "settings", None),
            [
                "--snap", "out.png", "--window", "settings", "--theme", "light", "--scale", "2"
            ]
        );
        assert_eq!(
            headless_args(
                vec!["--list-windows".into(), "--scale".into(), "1".into()],
                "hud",
                None
            ),
            [
                "--list-windows",
                "--scale",
                "1",
                "--window",
                "hud",
                "--theme",
                "light"
            ]
        );
    }

    #[test]
    fn flags_parse_into_fixture_values() {
        let mut flags = options();
        assert_eq!(flags.drag_rect().unwrap(), None);
        assert_eq!(flags.pick_highlight().unwrap(), Some(1));
        flags.drag = Some("10, 20,300,200".into());
        flags.hover = Some("record-area".into());
        assert_eq!(
            flags.drag_rect().unwrap(),
            Some(Rect::new(10.0, 20.0, 300.0, 200.0))
        );
        assert_eq!(flags.hud_hover().unwrap(), Some(Mode::RecordArea));
        assert!(flags.pick_highlight().is_err());
        flags.hover = Some("2".into());
        assert_eq!(flags.pick_highlight().unwrap(), Some(2));
        flags.no_window = true;
        assert_eq!(flags.pick_highlight().unwrap(), None);
    }

    #[test]
    fn the_editor_fixture_fills_the_history_and_the_text() {
        let mut runtime = Fixture::new().runtime();
        let mut flags = options();
        flags.collage = Some(3);
        flags.background = Some("none".into());
        let fixture = editor_fixture(&mut runtime.state, &flags).unwrap();

        assert!(fixture.rail);
        assert_eq!(fixture.collage.len(), 3);
        assert_eq!(fixture.collage[0], fixture.id);
        let history = crate::actions::history(&runtime.state);
        assert_eq!(history.len(), 9);
        assert_eq!(history[0].id, fixture.id);
        assert_eq!(history[2].kind, CaptureKind::Video);

        // The text is already known, so it arrives at once.
        let id = fixture.id.clone();
        runtime.update(move |root, tx| {
            crate::actions::recognize(root, &id, tx, |root, text, _| {
                root.test_notes.push(text.unwrap().lines.len().to_string());
            });
        });
        assert_eq!(runtime.state.test_notes.len(), 1);
        assert_ne!(runtime.state.test_notes[0], "0");
    }
}

//! `ss debug …`: headless developer tools, available in debug builds only.

use std::fs;

use color_eyre::eyre::{Result, eyre};

use crate::accelerator;
use crate::capture_store::{new_id, png_size};
use crate::displays::{self, Display, Rect};
use crate::screencapture;
use crate::settings::{Settings, is_usable_accelerator};

pub fn default_settings() {
    println!("{}", Settings::default().to_json());
}

/// Captures the display under the cursor to a temp file and copies it.
pub fn capture_screen() -> Result<()> {
    let display = displays::under_cursor()?;
    let file = std::env::temp_dir().join(format!("ss-debug-{}.png", new_id()));
    screencapture::rect(&file, display.bounds)?;
    let png = fs::read(&file)?;
    crate::clipboard::write_png(&png)?;
    let (width, height) =
        png_size(&png).ok_or_else(|| eyre!("screencapture wrote a non-PNG file"))?;
    println!("{}", file.display());
    println!(
        "{width}×{height} px, {} bytes, display {}",
        png.len(),
        rect(display.bounds)
    );
    println!("copied to the clipboard as public.png");
    Ok(())
}

/// Captures the focused window (or `window_id`) as the app does: the raw
/// capture into the data folder's `captures/`, the framed export (editor
/// style from settings) to `out` or a temp file and the clipboard.
pub fn capture_window(
    paths: &crate::paths::Paths,
    window_id: Option<u32>,
    delay: u64,
    out: Option<&std::path::Path>,
) -> Result<()> {
    use crate::window_list;

    if delay > 0 {
        println!("capturing the focused window in {delay} s…");
        std::thread::sleep(std::time::Duration::from_secs(delay));
    }
    let window = match window_id {
        Some(id) => window_list::windows_on_screen()
            .into_iter()
            .find(|window| window.id == id)
            .ok_or_else(|| eyre!("no capturable window with id {id}"))?,
        None => window_list::focused_window().ok_or_else(|| eyre!("no focused window"))?,
    };
    println!(
        "{} {:?} (id {}) at {}",
        window.app_name,
        window.title,
        window.id,
        rect(window.bounds)
    );
    let store = crate::capture_store::CaptureStore::open(paths.captures.clone())?;
    let capture = store.new_image();
    screencapture::window(&capture.path, window.id)?;
    let png = fs::read(&capture.path)?;
    let started = std::time::Instant::now();
    let source = crate::compose::Source::from_png(&png)?;
    println!(
        "{} ({}×{} px, own shape: {})",
        capture.path.display(),
        source.width(),
        source.height(),
        source.has_own_shape()
    );
    let style = crate::settings::read(&paths.settings_file).settings.editor;
    let framed = crate::compose::frame_png(&png, &style)?;
    let out = out.map_or_else(
        || std::env::temp_dir().join(format!("ss-debug-{}-framed.png", capture.id)),
        std::path::Path::to_path_buf,
    );
    fs::write(&out, &framed)?;
    let (width, height) = png_size(&framed).unwrap_or_default();
    println!(
        "{} ({width}×{height} px, {} bytes) in {:.2} s",
        out.display(),
        framed.len(),
        started.elapsed().as_secs_f64()
    );
    crate::clipboard::write_png(&framed)?;
    println!("copied the framed PNG to the clipboard as public.png");
    Ok(())
}

pub fn displays() -> Result<()> {
    let all = displays::all()?;
    let current = displays::under_cursor()?;
    for (index, display) in all.iter().enumerate() {
        let Display {
            bounds,
            work_area,
            number,
        } = display;
        let marker = if *display == current {
            "  ← cursor"
        } else {
            ""
        };
        let role = if index == 0 { " (primary)" } else { "" };
        println!("display {index}{role} (id {number}){marker}");
        println!("  bounds:    {}", rect(*bounds));
        println!("  work area: {}", rect(*work_area));
    }
    Ok(())
}

/// Lists capturable windows front to back, marking the focused one and the
/// one under the pointer, and checks that CoreGraphics and `displays` agree
/// on the coordinate space. `all` also lists rejected layer-0 windows (such
/// as minimised ones) with the reason, and counts the rest.
pub fn windows(all: bool) -> Result<()> {
    use crate::window_list::{self, WindowInfo};
    use objc2_core_graphics::{CGDisplayBounds, CGWindowListOption};

    let screens = displays::all()?;
    for (index, display) in screens.iter().enumerate() {
        let cg = CGDisplayBounds(display.number);
        let cg = Rect::new(cg.origin.x, cg.origin.y, cg.size.width, cg.size.height);
        let verdict = if cg == display.bounds {
            "matches"
        } else {
            "DIFFERS"
        };
        println!(
            "display {index} {}: CGDisplayBounds {verdict}",
            rect(display.bounds)
        );
    }

    let display_of = |window: &WindowInfo| {
        let bounds = window.bounds;
        let nearest = displays::nearest(
            &screens,
            bounds.x + bounds.width / 2.0,
            bounds.y + bounds.height / 2.0,
        );
        screens
            .iter()
            .position(|display| Some(*display) == nearest)
            .map_or_else(|| "?".to_string(), |index| index.to_string())
    };
    let describe = |window: &WindowInfo| {
        let title = if window.title.is_empty() {
            "(no title)".to_string()
        } else {
            format!("{:?}", window.title)
        };
        format!(
            "{} (pid {}) {title}\n      id {} · display {} · {}",
            window.app_name,
            window.pid,
            window.id,
            display_of(window),
            rect(window.bounds)
        )
    };
    let describe_or_none = |window: Option<WindowInfo>| {
        window.map_or_else(|| "No window".to_string(), |window| describe(&window))
    };

    let (x, y) = displays::cursor()?;
    println!();
    println!(
        "frontmost regular app pid: {}",
        window_list::frontmost_pid().map_or_else(|| "none".to_string(), |pid| pid.to_string())
    );
    println!(
        "focused_window(): {}",
        describe_or_none(window_list::focused_window())
    );
    println!("pointer:          x {x} y {y}");
    println!(
        "window_at():      {}",
        describe_or_none(window_list::window_at(x, y))
    );

    let snapshot = window_list::snapshot();
    let under = snapshot.at(x, y).map(|window| window.id);
    println!();
    println!(
        "{} capturable windows, front to back:",
        snapshot.windows.len()
    );
    for (index, window) in snapshot.windows.iter().enumerate() {
        let mut marks = Vec::new();
        if snapshot.focused_id == Some(window.id) {
            marks.push("focused");
        }
        if under == Some(window.id) {
            marks.push("← pointer");
        }
        let marks = if marks.is_empty() {
            String::new()
        } else {
            format!("  [{}]", marks.join(", "))
        };
        println!("  {index:>2}. {}{marks}", describe(window));
    }

    if all {
        let own = window_list::own_pid();
        let mut others = std::collections::BTreeMap::<&str, usize>::new();
        println!();
        println!("rejected layer-0 windows:");
        for raw in window_list::raw_windows(CGWindowListOption::ExcludeDesktopElements) {
            let Some(reason) = window_list::rejection(&raw, own) else {
                continue;
            };
            if raw.layer == 0 {
                println!(
                    "  - {} (alpha {}): {}",
                    reason.as_str(),
                    raw.alpha,
                    describe(&raw.window)
                );
            } else {
                *others.entry(reason.as_str()).or_default() += 1;
            }
        }
        for (reason, count) in others {
            println!("  + {count} other windows: {reason}");
        }
    }
    Ok(())
}

pub fn setup_state() {
    let state = crate::system::setup_state();
    println!(
        "bundled:                      {}",
        crate::system::is_bundled()
    );
    println!(
        "screen access:                {}",
        state.screen_access.as_str()
    );
    println!(
        "macOS screenshot shortcuts:   {}",
        if state.system_screenshot_shortcuts {
            "on"
        } else {
            "off"
        }
    );
    println!("launch at login:              {:?}", state.launch_at_login);
    println!("permission host:              {:?}", state.permission_host);
}

pub fn ocr(png: &std::path::Path, compare: Option<&std::path::Path>) -> Result<()> {
    let started = std::time::Instant::now();
    let mut layout = crate::ocr::recognize(png)?;
    crate::ocr::sort_lines(&mut layout);
    println!(
        "{}×{} px, {} lines in {:.2} s",
        layout.width,
        layout.height,
        layout.lines.len(),
        started.elapsed().as_secs_f64()
    );
    let Some(reference) = compare else {
        for line in &layout.lines {
            println!("  {}", line.text);
        }
        return Ok(());
    };
    let reference: crate::ocr::TextLayout = serde_json::from_slice(&fs::read(reference)?)?;
    match crate::ocr::compare(&layout, &reference) {
        Ok(worst) => println!(
            "matches {} lines and {} words; largest box difference {worst:e}",
            reference.lines.len(),
            reference
                .lines
                .iter()
                .map(|line| line.words.len())
                .sum::<usize>()
        ),
        Err(difference) => println!("differs: {difference}"),
    }
    Ok(())
}

pub fn compose(
    paths: &crate::paths::Paths,
    png: &std::path::Path,
    out: Option<&std::path::Path>,
    copy: bool,
) -> Result<()> {
    let style = crate::settings::read(&paths.settings_file).settings.editor;
    let started = std::time::Instant::now();
    let source = crate::compose::Source::from_png(&fs::read(png)?)?;
    let edge = crate::compose::detect_edge_color(&source);
    println!(
        "{}×{} px, edge colour {}",
        source.width(),
        source.height(),
        crate::compose::hex_color(edge)
    );
    if copy {
        let export = crate::compose::export_png(&source, &style, edge)?;
        crate::clipboard::write_png(&export)?;
        println!(
            "copied {} bytes to the clipboard as public.png",
            export.len()
        );
    }
    if let Some(out) = out {
        let export = crate::compose::export_png(&source, &style, edge)?;
        fs::write(out, &export)?;
        println!(
            "wrote {} ({} bytes) in {:.2} s",
            out.display(),
            export.len(),
            started.elapsed().as_secs_f64()
        );
    }
    Ok(())
}

pub fn collage(
    paths: &crate::paths::Paths,
    pngs: &[std::path::PathBuf],
    layout: Option<&str>,
    gap: Option<f64>,
    out: &std::path::Path,
) -> Result<()> {
    use crate::compose::collage::{self, Collage, Preset};

    let style = crate::settings::read(&paths.settings_file).settings.editor;
    let started = std::time::Instant::now();
    let sources = pngs
        .iter()
        .map(|png| crate::compose::Source::from_png(&fs::read(png)?))
        .collect::<Result<Vec<_>>>()?;
    let preset = match layout {
        Some(id) => Preset::from_id(id).ok_or_else(|| {
            let ids: Vec<_> = Preset::ALL.iter().map(|preset| preset.id()).collect();
            eyre!("unknown layout {id:?}; use one of {}", ids.join(", "))
        })?,
        None => {
            let aspects: Vec<f64> = sources
                .iter()
                .map(|source| f64::from(source.width()) / f64::from(source.height()))
                .collect();
            collage::default_layout(&aspects)
                .ok_or_else(|| eyre!("a collage takes 2 to 4 images"))?
        }
    };
    let mut collage = Collage::new(preset);
    if let Some(gap) = gap {
        collage.gap = gap;
    }
    let edges: Vec<[u8; 3]> = sources
        .iter()
        .map(crate::compose::detect_edge_color)
        .collect();
    let sources: Vec<_> = sources.iter().collect();
    let layout = collage::layout(
        &collage,
        &style,
        &sources
            .iter()
            .map(|source| (source.width(), source.height()))
            .collect::<Vec<_>>(),
    )?;
    println!(
        "{} layout, {}×{} px, gap {} px",
        preset.id(),
        layout.width,
        layout.height,
        layout.gap
    );
    for (index, cell) in layout.cells.iter().enumerate() {
        let card = cell.card;
        println!(
            "  cell {index}: {}×{} at ({}, {}), edge colour {}",
            card.width,
            card.height,
            card.x,
            card.y,
            crate::compose::hex_color(edges[index])
        );
    }
    let export = collage::export_png(&sources, &collage, &style, &edges)?;
    fs::write(out, &export)?;
    println!(
        "wrote {} ({} bytes) in {:.2} s",
        out.display(),
        export.len(),
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

pub fn record_screen(seconds: u64, out: &std::path::Path) -> Result<()> {
    use crate::capture_store::{Capture, CaptureKind};
    use crate::recorder::Recorder;

    let display = displays::under_cursor()?;
    let recorder = Recorder::new(Default::default());
    let capture = Capture {
        id: new_id(),
        kind: CaptureKind::Video,
        path: out.to_path_buf(),
    };
    let (sender, finished) = std::sync::mpsc::channel();
    recorder.start(
        capture,
        |path| screencapture::record(path, display.bounds),
        move |finished| {
            let _ = sender.send(finished);
        },
    )?;
    println!("recording {} for {seconds} s…", rect(display.bounds));
    std::thread::sleep(std::time::Duration::from_secs(seconds));
    let started = std::time::Instant::now();
    recorder.stop();
    let finished = finished.recv()?;
    let bytes = fs::metadata(out)
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    println!(
        "stopped in {:.2} s: exit {}, file {} ({bytes} bytes)",
        started.elapsed().as_secs_f64(),
        finished.exit_code,
        if finished.produced_file {
            "written"
        } else {
            "missing"
        },
    );
    Ok(())
}

pub fn poster(movie: &std::path::Path, out: &std::path::Path) -> Result<()> {
    let poster = crate::thumbnail::video_poster(movie, crate::thumbnail::PREVIEW_THUMBNAIL_WIDTH)?;
    poster.save(out)?;
    println!(
        "{}×{} poster at {}",
        poster.width(),
        poster.height(),
        out.display()
    );
    Ok(())
}

pub fn parse_accelerator(text: &str) -> Result<()> {
    let parsed = accelerator::parse(text)?;
    println!("accelerator:    {text}");
    println!("display:        {}", accelerator::format_accelerator(text));
    println!("usable:         {}", is_usable_accelerator(text));
    println!("modifiers:      {:?}", parsed.modifiers);
    println!("carbon mask:    0x{:04x}", parsed.modifiers.carbon());
    println!("key code:       0x{:02x}", parsed.key_code);
    println!("menu key:       {:?}", parsed.key_equivalent);
    Ok(())
}

fn rect(rect: Rect) -> String {
    format!(
        "x {} y {} w {} h {}",
        rect.x, rect.y, rect.width, rect.height
    )
}

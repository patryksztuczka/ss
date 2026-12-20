mod accelerator;
#[cfg(target_os = "macos")]
mod actions;
#[cfg(target_os = "macos")]
mod app;
#[cfg(target_os = "macos")]
mod app_icon;
mod backgrounds;
mod capture_store;
#[cfg(target_os = "macos")]
mod clipboard;
#[cfg(target_os = "macos")]
mod color_panel;
mod compose;
#[cfg(target_os = "macos")]
mod debug;
#[cfg(target_os = "macos")]
mod desktop_ui;
mod displays;
#[cfg(target_os = "macos")]
mod hotkeys;
mod instance;
mod js_sort;
mod logging;
#[cfg(target_os = "macos")]
mod login_item;
#[cfg(target_os = "macos")]
mod notify;
#[cfg(target_os = "macos")]
mod ocr;
mod paths;
#[cfg(target_os = "macos")]
mod preview;
#[cfg(target_os = "macos")]
mod recorder;
mod screencapture;
mod settings;
#[cfg(target_os = "macos")]
mod setup;
#[cfg(target_os = "macos")]
mod shell;
#[cfg(target_os = "macos")]
mod system;
mod text_selection;
#[cfg(target_os = "macos")]
mod thumbnail;
#[cfg(target_os = "macos")]
mod tray;
#[cfg(target_os = "macos")]
mod updater;
#[cfg(target_os = "macos")]
mod window_list;
#[cfg(target_os = "macos")]
mod windows;

use std::fs;
use std::path::Path;

use clap::{Parser, Subcommand};
use color_eyre::Result;
use color_eyre::eyre::eyre;

use crate::paths::Paths;

/// Developer subcommands exist only in debug builds, as in HEX.
const DEBUG_COMMANDS_ENABLED: bool = cfg!(debug_assertions);

#[derive(Parser)]
#[command(
    name = "ss",
    version,
    about = "Shortcut-driven screenshots and screen recordings for macOS"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the menu bar app. This is the default.
    App,
    /// Print the data folder, effective settings and capture count.
    Status,
    /// Open one window with fixture data, for UI work (debug builds only).
    #[command(hide = !DEBUG_COMMANDS_ENABLED)]
    Preview {
        #[arg(value_enum)]
        target: preview::Target,
        /// Onboarding step to show.
        #[arg(long, value_enum, default_value = "welcome")]
        step: preview::PreviewStep,
        /// Settings scroll position.
        #[arg(long, value_enum, default_value = "top")]
        scroll: preview::Scroll,
        /// Report Screen Recording as granted.
        #[arg(long)]
        granted: bool,
        /// Show two shortcuts as failed to register.
        #[arg(long)]
        failed: bool,
        /// Settings: show a shortcut row recording, with the ⌥-only hint.
        #[arg(long)]
        recording: bool,
        /// Settings: show this version as ready to install, e.g. 0.2.0.
        #[arg(long)]
        update: Option<String>,
        /// Preview: show the capture as a recording.
        #[arg(long)]
        video: bool,
        /// Preview: show the hover controls. HUD: the hovered mode, e.g.
        /// "window" or "record-area". Pick window: the outlined fixture
        /// window, 1 (front) to 3.
        #[arg(long, num_args = 0..=1, default_missing_value = "")]
        hover: Option<String>,
        /// Preview: the status chip text.
        #[arg(long)]
        chip: Option<String>,
        /// Editor: background id, e.g. "none".
        #[arg(long)]
        background: Option<String>,
        /// Editor: aspect ratio, e.g. "16:9".
        #[arg(long)]
        ratio: Option<String>,
        /// Editor: highlight the recognised text.
        #[arg(long)]
        highlight: bool,
        /// Editor: select this OCR line.
        #[arg(long)]
        select: Option<usize>,
        /// Editor: stay in the loading state.
        #[arg(long)]
        loading: bool,
        /// Editor: show the "no longer available" state.
        #[arg(long = "failed-load")]
        load_failed: bool,
        /// Editor: show the recent captures rail with fixture captures.
        #[arg(long)]
        rail: bool,
        /// Editor: a collage of the first N (2–4) fixture screenshots.
        #[arg(long, value_parser = clap::value_parser!(u8).range(2..=4))]
        collage: Option<u8>,
        /// Region: a selection in progress, as "x,y,w,h" in points.
        #[arg(long)]
        drag: Option<String>,
        /// Editor: this PNG instead of the OCR fixture, e.g. a window capture.
        #[arg(long)]
        image: Option<std::path::PathBuf>,
        /// HUD: nothing focused, so Window is greyed out. Pick window: the
        /// pointer is over no window.
        #[arg(long)]
        no_window: bool,
        /// After `--`: Rune's headless flags, run on the preview window,
        /// e.g. `-- --snap out.png` or `-- --tree out.json`.
        #[arg(last = true)]
        rune: Vec<String>,
    },
    /// Helpers ss runs itself.
    #[command(subcommand, hide = true)]
    Internal(InternalCommand),
    /// Developer tools (debug builds only).
    #[command(subcommand, hide = !DEBUG_COMMANDS_ENABLED)]
    Debug(DebugCommand),
}

#[derive(Subcommand)]
enum InternalCommand {
    /// Print "granted" or "denied" for Screen Recording, from a fresh process.
    ScreenAccess {
        /// Show the macOS prompt if it was never answered.
        #[arg(long)]
        request: bool,
    },
}

#[derive(Subcommand)]
enum DebugCommand {
    /// Print the default settings exactly as they would be written to disk.
    DefaultSettings,
    /// Capture the display under the cursor to a temp file and copy it.
    CaptureScreen,
    /// Capture the focused window as Capture Window does: the raw PNG into
    /// the data folder's captures, the framed one to --out (or a temp file)
    /// and the clipboard.
    CaptureWindow {
        /// A `CGWindowID` from `ss debug windows` instead of the focused window.
        #[arg(long)]
        id: Option<u32>,
        /// Seconds to wait first, to focus another window.
        #[arg(long, default_value_t = 0)]
        delay: u64,
        #[arg(long)]
        out: Option<std::path::PathBuf>,
    },
    /// List displays in top-left global points.
    Displays,
    /// List capturable windows front to back, the focused one and the one
    /// under the pointer.
    Windows {
        /// Also list rejected windows (minimised, menu bar, too small…) with the reason.
        #[arg(long)]
        all: bool,
    },
    /// Composite a PNG with the editor style from settings (or defaults):
    /// prints the edge colour and writes the export.
    Compose {
        png: std::path::PathBuf,
        #[arg(long)]
        out: Option<std::path::PathBuf>,
        /// Put the export on the clipboard, as the editor's Copy does.
        #[arg(long)]
        copy: bool,
    },
    /// Lay 2–4 PNGs out as a collage with the editor style from settings (or
    /// defaults) and write the export.
    Collage {
        #[arg(num_args = 2..=4, required = true)]
        pngs: Vec<std::path::PathBuf>,
        /// side, stacked, 1+2, 2+1, row, 2x2 or 1+3; chosen from the images'
        /// shapes when omitted.
        #[arg(long)]
        layout: Option<String>,
        /// 0–100, like padding.
        #[arg(long)]
        gap: Option<f64>,
        #[arg(long)]
        out: std::path::PathBuf,
    },
    /// Record the display under the pointer through the real recorder,
    /// stopping with SIGINT after `seconds`.
    RecordScreen {
        #[arg(long, default_value_t = 3)]
        seconds: u64,
        #[arg(long)]
        out: std::path::PathBuf,
    },
    /// Write a recording's QuickLook poster frame as PNG.
    Poster {
        movie: std::path::PathBuf,
        #[arg(long)]
        out: std::path::PathBuf,
    },
    /// Put a file reference on the clipboard, as recordings do.
    CopyFile { path: std::path::PathBuf },
    /// Print the setup state (read-only: never prompts or changes settings).
    SetupState,
    /// Recognise text in a PNG with Vision, optionally comparing against an
    /// Electron `.ocr.json`.
    Ocr {
        png: std::path::PathBuf,
        #[arg(long)]
        compare: Option<std::path::PathBuf>,
    },
    /// Show how an Electron accelerator parses.
    ParseAccelerator {
        /// For example "Shift+Command+4".
        accelerator: String,
    },
}

fn main() -> Result<()> {
    color_eyre::install()?;
    let cli = Cli::parse();
    let paths = Paths::resolve()?;
    match cli.command.unwrap_or(Command::App) {
        Command::App => {
            logging::init(Some(&paths.log_file))?;
            let Some(_instance) = instance::acquire(&paths.lock_file)? else {
                tracing::info!(lock = %paths.lock_file.display(), "ss is already running");
                return Ok(());
            };
            app::run(paths)
        }
        // Read-only commands log to stderr only so they never write to the data folder.
        Command::Status => {
            logging::init(None)?;
            print_status(&paths);
            Ok(())
        }
        Command::Internal(InternalCommand::ScreenAccess { request }) => {
            println!("{}", system::probe(request).as_str());
            Ok(())
        }
        Command::Preview {
            target,
            step,
            scroll,
            granted,
            failed,
            recording,
            update,
            video,
            hover,
            chip,
            background,
            ratio,
            highlight,
            select,
            loading,
            load_failed,
            rail,
            collage,
            drag,
            image,
            no_window,
            rune,
        } => {
            if !DEBUG_COMMANDS_ENABLED {
                return Err(eyre!("previews are only available in debug builds"));
            }
            logging::init(None)?;
            preview::run(
                target,
                preview::Options {
                    step,
                    scroll,
                    granted,
                    failed,
                    recording,
                    update,
                    video,
                    hover,
                    chip,
                    background,
                    ratio,
                    highlight,
                    select,
                    loading,
                    load_failed,
                    rail,
                    collage: collage.map(usize::from),
                    drag,
                    image,
                    no_window,
                },
                rune,
            )
        }
        Command::Debug(command) => {
            if !DEBUG_COMMANDS_ENABLED {
                return Err(eyre!("debug commands are only available in debug builds"));
            }
            logging::init(None)?;
            match command {
                DebugCommand::DefaultSettings => {
                    debug::default_settings();
                    Ok(())
                }
                DebugCommand::CaptureScreen => debug::capture_screen(),
                DebugCommand::CaptureWindow { id, delay, out } => {
                    debug::capture_window(&paths, id, delay, out.as_deref())
                }
                DebugCommand::Displays => debug::displays(),
                DebugCommand::Windows { all } => debug::windows(all),
                DebugCommand::Ocr { png, compare } => debug::ocr(&png, compare.as_deref()),
                DebugCommand::RecordScreen { seconds, out } => debug::record_screen(seconds, &out),
                DebugCommand::Poster { movie, out } => debug::poster(&movie, &out),
                DebugCommand::CopyFile { path } => {
                    clipboard::write_file_url(&path)?;
                    println!("copied a file reference to {}", path.display());
                    Ok(())
                }
                DebugCommand::Compose { png, out, copy } => {
                    debug::compose(&paths, &png, out.as_deref(), copy)
                }
                DebugCommand::Collage {
                    pngs,
                    layout,
                    gap,
                    out,
                } => debug::collage(&paths, &pngs, layout.as_deref(), gap, &out),
                DebugCommand::SetupState => {
                    debug::setup_state();
                    Ok(())
                }
                DebugCommand::ParseAccelerator { accelerator } => {
                    debug::parse_accelerator(&accelerator)
                }
            }
        }
    }
}

fn print_status(paths: &Paths) {
    let loaded = settings::read(&paths.settings_file);
    let settings_note = if !paths.settings_file.exists() {
        " (missing, using defaults)"
    } else if loaded.repaired {
        " (⌥-only shortcuts repaired in memory)"
    } else {
        ""
    };
    println!("ss {}", env!("CARGO_PKG_VERSION"));
    println!("Data folder:   {}", paths.data.display());
    println!(
        "Settings file: {}{settings_note}",
        paths.settings_file.display()
    );
    println!(
        "Captures:      {} in {}",
        count_captures(&paths.captures),
        paths.captures.display()
    );
    println!("Log file:      {}", paths.log_file.display());
    println!("Settings:");
    println!("{}", loaded.settings.to_json());
}

/// Captures are `<id>.png` files, each optionally next to `<id>.ocr.json`.
fn count_captures(directory: &Path) -> usize {
    fs::read_dir(directory)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "png"))
                .count()
        })
        .unwrap_or(0)
}

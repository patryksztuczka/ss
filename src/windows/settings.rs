//! The Settings window (port of `renderer/src/windows/Settings.tsx`).
//!
//! It is the model for ss's standard windows:
//!
//! - [`State`] is everything the window remembers, a field of
//!   `root.windows`. [`open_or_focus`] resets it when the window opens.
//! - [`view`] draws from `&Root` alone and is built from `desktop_ui`.
//! - Handlers are functions over `&mut Root`. What blocks runs off the UI
//!   thread (here through `setup`) and comes back as another such function.
//! - The window's hooks ([`land`], [`record_key`], [`focus_changed`],
//!   [`closed`]) are set on its spec, after `windows::standard`.
//! - [`preview`] is the same window on fixture state, for `ss preview`.

use std::path::PathBuf;

use rune::{Cx, El, FileDialogOptions, Key, KeyEvent, ScrollSpec, SharedWindowSpec, Tx, col, row};

use crate::accelerator::{Keystroke, accelerator_from_keystroke, format_accelerator};
use crate::app::Root;
use crate::desktop_ui::{
    ButtonVariant, CONTENT_PADDING, RED_500, REGULAR, SECTION_GAP, SPACE_2, ShortcutState, TEXT_XS,
    button, compact_row, divided_card, hint, label, link_button, rgb, rise_in, row_description,
    row_path, section, segmented, settings_row, settings_window_size, shortcut_field, status_pill,
    switch_toggle, titlebar, window_frame,
};
use crate::paths::tildify;
use crate::preview::{Options, Scroll};
use crate::settings::{
    AfterCapture, SettingsPatch, ShortcutAction, ShortcutPreset, is_usable_accelerator,
};
use crate::setup;
use crate::system::{ScreenAccess, SetupState};
use crate::updater::model::{self as updater, Offer};
use crate::windows;

pub const KEY: &str = "settings";
const TITLE: &str = "ss Settings";
/// The scrolling body.
const CONTENT: &str = "settings-content";

const SHORTCUTS: [(ShortcutAction, &str); 7] = [
    (ShortcutAction::CaptureHud, "Capture HUD"),
    (ShortcutAction::CaptureArea, "Capture area or window"),
    (ShortcutAction::CaptureScreen, "Capture screen"),
    (ShortcutAction::CaptureWindow, "Capture window"),
    (ShortcutAction::RecordArea, "Record area · stop"),
    (ShortcutAction::RecordScreen, "Record screen · stop"),
    (ShortcutAction::OpenLast, "Edit last capture"),
];

const AFTER_CAPTURE: [(AfterCapture, &str); 3] = [
    (AfterCapture::Preview, "Show preview"),
    (AfterCapture::Editor, "Open editor"),
    (AfterCapture::Nothing, "Just copy"),
];

const UNSET_SHORTCUT: &str = "Not set";
const RECORDER_HINT: &str =
    "Click a shortcut and press a new combination. ⌫ clears it, Esc cancels.";
const OPTION_ONLY_HINT: &str = "Include ⌘ or ⌃ — macOS ignores shortcuts that only use ⌥ / ⇧.";

/// What the window remembers while it is open.
#[derive(Default)]
pub struct State {
    /// Blank until the first probe returns, like Electron's window; [`land`]
    /// shows that answer.
    setup: setup::Shown,
    /// The shortcuts the last save or preset could not register.
    failed: Vec<ShortcutAction>,
    /// The row waiting for a key press. Global shortcuts are paused while
    /// there is one: only [`start_recording`] and [`stop_recording`] set it.
    recording: Option<ShortcutAction>,
    /// Why the last key press was not taken.
    hint: Option<&'static str>,
    /// `ss preview settings --scroll bottom`: the body opens at its end.
    opens_at_bottom: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Folder {
    Images,
    Recordings,
}

/// What a key press does while a shortcut row is recording.
#[derive(Clone, Debug, PartialEq, Eq)]
enum RecorderInput {
    Cancel,
    Clear,
    /// Only modifiers so far, or a key that cannot be a shortcut.
    Ignore,
    /// ⌥/⇧-only: macOS would never fire it.
    Rejected,
    Accept(String),
}

/// `keystroke` is `None` for keys no accelerator can hold (`windows::keys`).
fn recorder_input(key: &Key, keystroke: Option<&Keystroke>) -> RecorderInput {
    if *key == Key::Escape {
        return RecorderInput::Cancel;
    }
    let Some(keystroke) = keystroke else {
        return RecorderInput::Ignore;
    };
    let modifiers = keystroke.modifiers;
    if keystroke.key == "backspace" && !modifiers.command && !modifiers.option && !modifiers.control
    {
        return RecorderInput::Clear;
    }
    match accelerator_from_keystroke(keystroke) {
        None => RecorderInput::Ignore,
        Some(accelerator) if !is_usable_accelerator(&accelerator) => RecorderInput::Rejected,
        Some(accelerator) => RecorderInput::Accept(accelerator),
    }
}

/// Opens Settings, or brings it forward.
pub fn open_or_focus(root: &mut Root, tx: &mut Tx) {
    if windows::open_or_focus(root, tx, KEY, spec) {
        root.windows.settings = State::default();
        refresh_setup(root);
    }
}

/// `ss preview settings`: puts the fixture state in `root` and returns the
/// window. Flags: `--scroll`, `--failed`, `--recording`; `--update` is
/// already in `root.updater`, `--granted` in `root.setup`.
pub fn preview(root: &mut Root, options: &Options) -> color_eyre::Result<SharedWindowSpec<Root>> {
    let recording = options.recording;
    root.windows.settings = State {
        // The preview's backend is a fake that answers at once, so a
        // headless picture never races the probe.
        setup: setup::Shown::now(root.setup.state()),
        failed: options.failed_shortcuts(),
        recording: recording.then_some(ShortcutAction::CaptureArea),
        hint: recording.then_some(OPTION_ONLY_HINT),
        opens_at_bottom: matches!(options.scroll, Scroll::Bottom),
    };
    Ok(spec())
}

fn spec() -> SharedWindowSpec<Root> {
    windows::standard(KEY, TITLE, settings_window_size(), view)
        .poll(land)
        .on_key_capture(record_key)
        .on_focus(focus_changed)
        .on_close(closed)
}

fn view(root: &Root, _: &mut Cx<Root>) -> El {
    let state = &root.windows.settings;
    let frame = window_frame().child(titlebar(Some("Settings")));
    let Some(setup) = state.setup.get() else {
        return frame;
    };
    let content = col()
        .key(CONTENT)
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: state.opens_at_bottom,
        })
        .px(CONTENT_PADDING)
        .pt(12.0)
        .pb(CONTENT_PADDING)
        .gap(SECTION_GAP)
        .child(system_section(setup))
        .child(shortcuts_section(root, state))
        .child(after_capture_section(root))
        .child(folders_section(root))
        .child(updates_section(root));
    frame.child(rise_in(content))
}

fn system_section(setup: &SetupState) -> El {
    let screen_recording = settings_row(
        "Screen Recording",
        Some(row_description(match &setup.permission_host {
            None => "Required to capture your screen.".to_owned(),
            Some(host) => format!("In development, granted to {host}."),
        })),
        if setup.screen_access == ScreenAccess::Granted {
            status_pill(true, "Granted")
        } else {
            button(
                "grant-access",
                "Grant Access…",
                ButtonVariant::Ghost,
                None,
                |root: &mut Root, _: &mut Tx| setup::request_screen_access(root, set_setup),
            )
        },
    );
    let (description, title, preset, key) = if setup.system_screenshot_shortcuts {
        (
            "On — ⇧⌘3 / ⇧⌘4 / ⇧⌘5 open the built-in tool.",
            "Use for ss",
            ShortcutPreset::System,
            "use-for-ss",
        )
    } else {
        (
            "Off — ⇧⌘3 / ⇧⌘4 / ⇧⌘5 are free for ss.",
            "Give back to macOS",
            ShortcutPreset::Alongside,
            "give-back",
        )
    };
    let screenshot_shortcuts = settings_row(
        "macOS screenshot shortcuts",
        Some(row_description(description)),
        button(
            key,
            title,
            ButtonVariant::Ghost,
            None,
            move |root: &mut Root, _: &mut Tx| apply_preset(root, preset),
        ),
    );
    let login = setup.launch_at_login;
    let login_description = if login.requires_approval {
        // In a row, so the link is as wide as its words.
        row().child(link_button(
            "approve-login-item",
            "Approve ss in System Settings → Login Items",
            |root: &mut Root, _: &mut Tx| setup::open_login_items(root),
        ))
    } else if login.available {
        row_description("Keeps your shortcuts working after a restart.")
    } else {
        row_description("Available in the installed app.")
    };
    let launch_at_login = settings_row(
        "Launch at login",
        Some(login_description),
        switch_toggle(
            "launch-at-login",
            "Launch at login",
            login.enabled,
            !login.available,
            move |root: &mut Root, _: &mut Tx| {
                setup::set_launch_at_login(root, !login.enabled, set_setup);
            },
        ),
    );
    section(
        "System",
        Some(link_button(
            "open-setup-guide",
            "Open Setup Guide",
            windows::onboarding::open_or_focus,
        )),
    )
    .key("settings-system")
    .child(divided_card([
        screen_recording,
        screenshot_shortcuts,
        launch_at_login,
    ]))
}

fn shortcuts_section(root: &Root, state: &State) -> El {
    let shortcuts = &root.settings().shortcuts;
    let rows = SHORTCUTS
        .iter()
        .enumerate()
        .map(|(index, &(action, title))| {
            let accelerator = shortcuts.get(action);
            let failed = state.failed.contains(&action);
            let (value, field_state) = if state.recording == Some(action) {
                ("Press keys…".to_owned(), ShortcutState::Recording)
            } else if accelerator.is_empty() {
                (UNSET_SHORTCUT.to_owned(), ShortcutState::Unset)
            } else if failed {
                (format_accelerator(accelerator), ShortcutState::Failed)
            } else {
                (format_accelerator(accelerator), ShortcutState::Set)
            };
            let field = shortcut_field(
                format!("shortcut-{index}"),
                title,
                value,
                field_state,
                move |root: &mut Root, _: &mut Tx| toggle_recording(root, action),
            );
            let control = row().items_center().gap(SPACE_2);
            let control = if failed {
                control.child(label("in use elsewhere", TEXT_XS, REGULAR, rgb(RED_500)))
            } else {
                control
            };
            compact_row(title, control.child(field))
        });
    section("Shortcuts", None)
        .key("settings-shortcuts")
        .child(divided_card(rows))
        .child(match state.hint {
            Some(text) => hint(text).key("recorder-hint").color(rgb(RED_500)),
            None => hint(RECORDER_HINT),
        })
}

fn after_capture_section(root: &Root) -> El {
    section("After capture", None)
        .key("settings-after-capture")
        .child(segmented(
            "after-capture",
            &AFTER_CAPTURE,
            root.settings().after_capture,
            |root: &mut Root, after_capture, _: &mut Tx| {
                save(
                    root,
                    SettingsPatch {
                        after_capture: Some(after_capture),
                        ..SettingsPatch::default()
                    },
                );
            },
        ))
        .child(hint(
            "Every capture goes straight to the clipboard. Nothing is ever saved to the Desktop.",
        ))
}

fn folders_section(root: &Root) -> El {
    let settings = root.settings();
    let shown = |chosen: &Option<String>, default: &PathBuf| match chosen {
        Some(path) => tildify(path.as_ref()),
        None => tildify(default),
    };
    section("Folders", None)
        .key("settings-folders")
        .child(divided_card([
            folder_row(
                "Saved screenshots (⌘S)",
                shown(&settings.images_directory, &root.paths.default_images),
                Folder::Images,
            ),
            folder_row(
                "Recordings",
                shown(
                    &settings.recordings_directory,
                    &root.paths.default_recordings,
                ),
                Folder::Recordings,
            ),
        ]))
}

fn folder_row(title: &'static str, path: String, folder: Folder) -> El {
    let key = match folder {
        Folder::Images => "change-images",
        Folder::Recordings => "change-recordings",
    };
    settings_row(
        title,
        Some(row_path(path)),
        button(
            key,
            "Change…",
            ButtonVariant::Ghost,
            None,
            move |_: &mut Root, tx: &mut Tx| pick_folder(folder, tx),
        ),
    )
}

fn updates_section(root: &Root) -> El {
    let status = root.updater.status();
    let row = settings_row(
        concat!("ss ", env!("CARGO_PKG_VERSION")),
        Some(row_description(status.description())),
        match status.offer() {
            // A build that never checks offers nothing.
            None => row(),
            Some(offer) => {
                let (title, variant) = match offer {
                    Offer::Check => ("Check Now", ButtonVariant::Ghost),
                    Offer::Restart => ("Restart to Update", ButtonVariant::Primary),
                    Offer::Download => ("Download…", ButtonVariant::Ghost),
                };
                button(
                    "update-button",
                    title,
                    variant,
                    None,
                    move |root: &mut Root, tx: &mut Tx| take_update_offer(root, offer, tx),
                )
            }
        },
    );
    section("Updates", None)
        .key("settings-updates")
        .child(divided_card([row]))
}

fn take_update_offer(root: &mut Root, offer: Offer, tx: &mut Tx) {
    match offer {
        Offer::Check => updater::check_now(root),
        Offer::Restart => updater::restart_to_update(root, tx),
        Offer::Download => {
            if let Some(url) = root.updater.download_url() {
                root.shell.open_url(&url);
            }
        }
    }
}

/// Asks the system side for its state. Permission and macOS shortcut state
/// can change outside ss, so this also runs when the window becomes active.
fn refresh_setup(root: &Root) {
    setup::state(root, set_setup);
}

fn set_setup(root: &mut Root, setup: SetupState, _: &mut Tx) {
    // The body's first appearance is [`land`]'s.
    root.windows.settings.setup.set(setup);
}

/// The window's `poll`: shows the first probe's answer. A background job's
/// `Tx` is the app's, and what it changes appears in a window at once; only
/// a commit of the window's own can ask for motion, here the body's rise-in.
fn land(root: &mut Root, _: f64, tx: &mut Tx) -> bool {
    let landed = root.windows.settings.setup.land();
    if landed {
        tx.animated();
    }
    landed
}

fn apply_preset(root: &mut Root, preset: ShortcutPreset) {
    setup::apply_preset(root, preset, move |root, result, _| {
        match result {
            Ok(outcome) => root.windows.settings.failed = outcome.failed,
            Err(error) => tracing::error!(%error, ?preset, "could not apply shortcuts"),
        }
        refresh_setup(root);
    });
}

fn save(root: &mut Root, patch: SettingsPatch) {
    // The new value stays on screen either way.
    if let Err(error) = root.update_settings(patch) {
        tracing::error!(%error, "could not save settings");
    }
}

fn toggle_recording(root: &mut Root, action: ShortcutAction) {
    if root.windows.settings.recording == Some(action) {
        stop_recording(root);
    } else {
        start_recording(root, action);
    }
}

fn start_recording(root: &mut Root, action: ShortcutAction) {
    let state = &mut root.windows.settings;
    state.recording = Some(action);
    state.hint = None;
    // Release the global shortcuts so pressing them doesn't fire a capture.
    setup::pause_hotkeys(root, true);
}

/// The one way out of recording: every exit resumes the global shortcuts.
fn stop_recording(root: &mut Root) {
    let state = &mut root.windows.settings;
    state.recording = None;
    state.hint = None;
    setup::pause_hotkeys(root, false);
}

/// The window's `on_key_capture`: while a row is recording, every key press
/// is the recorder's, before the focused control and before ⌘W, ⌘Q and ⌘H.
fn record_key(root: &mut Root, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(action) = root.windows.settings.recording else {
        return false;
    };
    let keystroke = windows::keys::keystroke(event, tx);
    match recorder_input(&event.key, keystroke.as_ref()) {
        RecorderInput::Cancel => stop_recording(root),
        RecorderInput::Clear => {
            save_shortcut(root, action, "");
            stop_recording(root);
        }
        RecorderInput::Ignore => {}
        RecorderInput::Rejected => root.windows.settings.hint = Some(OPTION_ONLY_HINT),
        RecorderInput::Accept(accelerator) => {
            save_shortcut(root, action, &accelerator);
            stop_recording(root);
        }
    }
    true
}

fn save_shortcut(root: &mut Root, action: ShortcutAction, accelerator: &str) {
    let mut shortcuts = root.settings().shortcuts.clone();
    shortcuts.set(action, accelerator);
    root.windows.settings.failed = setup::save_shortcuts(root, shortcuts);
}

fn pick_folder(folder: Folder, tx: &mut Tx) {
    let options = FileDialogOptions {
        confirm_label: Some("Choose".into()),
        ..FileDialogOptions::default()
    };
    tx.open_folder(options, move |root: &mut Root, chosen, _: &mut Tx| {
        let directory = match chosen {
            Ok(Some(directory)) => Some(directory.to_string_lossy().into_owned()),
            Ok(None) => return,
            Err(error) => return tracing::error!(%error, "could not show the folder dialog"),
        };
        save(
            root,
            match folder {
                Folder::Images => SettingsPatch {
                    images_directory: Some(directory),
                    ..SettingsPatch::default()
                },
                Folder::Recordings => SettingsPatch {
                    recordings_directory: Some(directory),
                    ..SettingsPatch::default()
                },
            },
        );
    });
}

/// The window's `on_focus`.
fn focus_changed(root: &mut Root, focused: bool, _: &mut Tx) {
    if focused {
        refresh_setup(root);
    }
}

/// The window's `on_close`. A window closed while recording must not leave
/// the global shortcuts paused.
fn closed(root: &mut Root, tx: &mut Tx) {
    if root.windows.settings.recording.is_some() {
        stop_recording(root);
    }
    windows::closed(root, tx);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::{Mods, Runtime};

    use super::*;
    use crate::accelerator::Modifiers;
    use crate::app::test::{Fixture, settle};
    use crate::desktop_ui::RISE_IN;
    use crate::settings::{self, Settings};
    use crate::setup::FakeSetup;
    use crate::shell::ShellCall;
    use crate::updater::model::{Status, Updater};
    use crate::windows::test::{self, DT};

    /// The window is 560 × 760 pt.
    const HEIGHT: f32 = 760.0;

    /// Settings, open, with its first probe in and the body landed.
    fn open(fixture: Fixture) -> Runtime<Root> {
        let mut runtime = fixture.runtime();
        runtime.update(open_or_focus);
        settle(&mut runtime);
        run(&mut runtime, 0.5);
        runtime
    }

    /// The Settings window, to drive and to read.
    #[track_caller]
    fn window<R>(runtime: &mut Runtime<Root>, f: impl FnOnce(&mut Runtime<Root>) -> R) -> R {
        test::window(runtime, KEY, f)
    }

    fn run(runtime: &mut Runtime<Root>, seconds: f64) {
        test::run(runtime, KEY, seconds);
    }

    fn presented(runtime: &mut Runtime<Root>, key: &str) -> Option<([f32; 4], f32)> {
        test::presented(runtime, KEY, key)
    }

    #[track_caller]
    fn rect(runtime: &mut Runtime<Root>, key: &str) -> [f32; 4] {
        test::rect(runtime, KEY, key)
    }

    #[track_caller]
    fn click(runtime: &mut Runtime<Root>, key: &str) {
        test::click(runtime, KEY, key);
    }

    fn press(runtime: &mut Runtime<Root>, key: Key, mods: Mods) {
        test::press(runtime, KEY, key, mods);
    }

    fn mods(cmd: bool, shift: bool, alt: bool, ctrl: bool) -> Mods {
        Mods {
            cmd,
            shift,
            alt,
            ctrl,
            ..Mods::default()
        }
    }

    fn character(text: &str) -> Key {
        Key::Text(text.into())
    }

    /// What assistive technology calls `key`: for a shortcut field, its
    /// title and what it shows.
    #[track_caller]
    fn name(runtime: &mut Runtime<Root>, key: &str) -> String {
        test::name(runtime, KEY, key)
    }

    fn state(runtime: &Runtime<Root>) -> &State {
        &runtime.state.windows.settings
    }

    /// What is in `settings.json`.
    fn saved(runtime: &Runtime<Root>) -> Settings {
        settings::read(&runtime.state.paths.settings_file).settings
    }

    fn is_saved(runtime: &Runtime<Root>) -> bool {
        runtime.state.paths.settings_file.exists()
    }

    /// Wheels the body to its end.
    fn scroll_to_bottom(runtime: &mut Runtime<Root>) {
        window(runtime, |window| {
            window.wheel_xy(280.0, 400.0, 0.0, -4000.0);
            window.frame(DT);
        });
        run(runtime, 1.0);
    }

    #[test]
    fn choosing_after_capture_persists_it() {
        let mut runtime = open(Fixture::new());
        click(&mut runtime, "after-capture/segment-2");
        assert_eq!(saved(&runtime).after_capture, AfterCapture::Nothing);
    }

    #[test]
    fn command_w_closes_the_window() {
        let mut runtime = open(Fixture::new());
        press(
            &mut runtime,
            Key::Command('w'),
            mods(true, false, false, false),
        );
        assert!(runtime.shared_window_keys().is_empty());
        assert!(!windows::is_open(&runtime.state, KEY));
    }

    #[test]
    fn escape_cancels_recording() {
        let mut runtime = open(Fixture::new());
        click(&mut runtime, "shortcut-1");
        assert_eq!(state(&runtime).recording, Some(ShortcutAction::CaptureArea));
        assert_eq!(
            name(&mut runtime, "shortcut-1"),
            "Capture area or window, Press keys…"
        );
        press(&mut runtime, Key::Escape, Mods::default());
        assert_eq!(state(&runtime).recording, None);
        assert!(!is_saved(&runtime), "cancelling must not save");
    }

    #[test]
    fn backspace_clears_the_shortcut() {
        let mut runtime = open(Fixture::new());
        click(&mut runtime, "shortcut-6");
        press(&mut runtime, Key::Backspace, Mods::default());
        assert_eq!(state(&runtime).recording, None);
        assert_eq!(saved(&runtime).shortcuts.open_last, "");
        assert_eq!(
            name(&mut runtime, "shortcut-6"),
            "Edit last capture, Not set"
        );
    }

    #[test]
    fn option_only_combos_are_rejected_and_keep_recording() {
        let mut runtime = open(Fixture::new());
        assert!(presented(&mut runtime, "recorder-hint").is_none());
        click(&mut runtime, "shortcut-1");
        press(&mut runtime, character("4"), mods(false, true, true, false));
        assert_eq!(state(&runtime).recording, Some(ShortcutAction::CaptureArea));
        assert_eq!(state(&runtime).hint, Some(OPTION_ONLY_HINT));
        assert!(presented(&mut runtime, "recorder-hint").is_some());
        assert!(!is_saved(&runtime));
    }

    #[test]
    fn usable_combos_are_saved_even_if_they_are_window_shortcuts() {
        let mut runtime = open(Fixture::new());
        click(&mut runtime, "shortcut-2");
        // ⌘W would close the window if the recorder did not take it first.
        press(
            &mut runtime,
            Key::Command('w'),
            mods(true, false, false, false),
        );
        assert_eq!(runtime.shared_window_keys(), [KEY]);
        assert_eq!(state(&runtime).recording, None);
        assert_eq!(saved(&runtime).shortcuts.capture_screen, "Command+W");
        assert_eq!(name(&mut runtime, "shortcut-2"), "Capture screen, ⌘W");

        click(&mut runtime, "shortcut-1");
        press(
            &mut runtime,
            Key::Command('k'),
            mods(true, true, false, false),
        );
        assert_eq!(saved(&runtime).shortcuts.capture_area, "Shift+Command+K");
        assert_eq!(state(&runtime).hint, None);
    }

    #[test]
    fn hud_comes_first_and_window_follows_capture_screen() {
        let mut runtime = open(Fixture::new());
        click(&mut runtime, "shortcut-0");
        assert_eq!(state(&runtime).recording, Some(ShortcutAction::CaptureHud));
        press(
            &mut runtime,
            Key::Command('h'),
            mods(true, true, false, false),
        );
        assert_eq!(saved(&runtime).shortcuts.capture_hud, "Shift+Command+H");

        click(&mut runtime, "shortcut-3");
        assert_eq!(
            state(&runtime).recording,
            Some(ShortcutAction::CaptureWindow)
        );
        press(&mut runtime, character("w"), mods(false, true, false, true));
        assert_eq!(saved(&runtime).shortcuts.capture_window, "Control+Shift+W");
    }

    #[test]
    fn the_body_scrolls_to_the_updates_section() {
        let mut runtime = open(Fixture::new());
        let [_, top, _, _] = rect(&mut runtime, "settings-updates");
        assert!(top > HEIGHT, "the body already fits: {top}");
        scroll_to_bottom(&mut runtime);
        let [_, top, _, height] = rect(&mut runtime, "settings-updates");
        // The body's padding stays under the last card.
        assert!(
            (top + height - (HEIGHT - CONTENT_PADDING)).abs() < 0.51,
            "the last card ends at {}",
            top + height
        );
    }

    #[test]
    fn the_updates_row_offers_a_check() {
        let mut runtime = open(Fixture::new());
        scroll_to_bottom(&mut runtime);
        assert_eq!(name(&mut runtime, "update-button"), "Check Now");
        // A fixed updater has no method yet, so Check Now changes nothing.
        click(&mut runtime, "update-button");
        assert_eq!(runtime.state.updater.status(), &Status::Idle);
    }

    #[test]
    fn recorder_input_matches_settings_tsx() {
        // What `windows::keys` makes of a press: Escape has no keystroke.
        let input = |key: Key, name: &str, mods: Mods| {
            let keystroke = Keystroke {
                key: name.into(),
                modifiers: Modifiers {
                    command: mods.cmd,
                    control: mods.ctrl,
                    option: mods.alt,
                    shift: mods.shift,
                },
            };
            recorder_input(&key, Some(&keystroke))
        };
        let none = Mods::default();
        assert_eq!(recorder_input(&Key::Escape, None), RecorderInput::Cancel);
        assert_eq!(
            recorder_input(&Key::PageUp, None),
            RecorderInput::Ignore,
            "a key no shortcut can hold"
        );
        assert_eq!(
            input(Key::Backspace, "backspace", none),
            RecorderInput::Clear
        );
        assert_eq!(
            input(Key::Backspace, "backspace", mods(false, true, false, false)),
            RecorderInput::Clear
        );
        assert_eq!(
            input(Key::Backspace, "backspace", mods(true, false, false, false)),
            RecorderInput::Accept("Command+Backspace".into())
        );
        assert_eq!(input(character("a"), "a", none), RecorderInput::Ignore);
        assert_eq!(
            input(character("a"), "a", mods(false, false, true, false)),
            RecorderInput::Rejected
        );
        assert_eq!(
            input(Key::Function(6), "f6", none),
            RecorderInput::Accept("F6".into())
        );
    }

    #[test]
    fn the_body_rises_in_when_the_first_probe_returns() {
        let mut runtime = Fixture::new().runtime();
        runtime.update(open_or_focus);
        run(&mut runtime, DT);
        assert!(rect(&mut runtime, "titlebar")[3] > 0.0);
        assert!(
            presented(&mut runtime, CONTENT).is_none(),
            "blank until the probe returns"
        );

        settle(&mut runtime);
        run(&mut runtime, 0.05);
        let (entering, opacity) = presented(&mut runtime, CONTENT).expect("the body is mounted");
        assert!(opacity > 0.0 && opacity < 1.0, "entering at {opacity}");
        run(&mut runtime, RISE_IN.as_secs_f64());
        let (rested, opacity) = presented(&mut runtime, CONTENT).expect("the body is shown");
        assert!((opacity - 1.0).abs() < 0.01, "at rest at {opacity}");
        assert!(
            entering[1] > rested[1],
            "it rises: {} to {}",
            entering[1],
            rested[1]
        );
        assert_eq!(rested, [0.0, 48.0, 560.0, HEIGHT - 48.0]);
    }

    #[test]
    fn global_shortcuts_are_paused_only_while_a_row_records() {
        let mut runtime = open(Fixture::new());
        let paused = |runtime: &Runtime<Root>| runtime.state.hotkeys_paused();
        assert!(!paused(&runtime));

        // The same row again stops.
        click(&mut runtime, "shortcut-1");
        assert!(paused(&runtime));
        click(&mut runtime, "shortcut-1");
        assert_eq!(state(&runtime).recording, None);
        assert!(!paused(&runtime));

        // Another row takes over; the first shows its shortcut again.
        click(&mut runtime, "shortcut-1");
        click(&mut runtime, "shortcut-4");
        assert_eq!(state(&runtime).recording, Some(ShortcutAction::RecordArea));
        assert!(paused(&runtime));
        assert_ne!(
            name(&mut runtime, "shortcut-1"),
            "Capture area or window, Press keys…"
        );

        // Esc, ⌫ and a shortcut each end it.
        press(&mut runtime, Key::Escape, Mods::default());
        assert!(!paused(&runtime));
        click(&mut runtime, "shortcut-4");
        assert!(paused(&runtime));
        press(&mut runtime, Key::Backspace, Mods::default());
        assert!(!paused(&runtime));
        click(&mut runtime, "shortcut-4");
        press(&mut runtime, Key::Function(6), Mods::default());
        assert_eq!(saved(&runtime).shortcuts.record_area, "F6");
        assert!(!paused(&runtime));

        // A rejected or ignored key keeps recording, and so the pause.
        click(&mut runtime, "shortcut-4");
        press(
            &mut runtime,
            character("a"),
            mods(false, false, true, false),
        );
        press(&mut runtime, character("a"), Mods::default());
        assert_eq!(state(&runtime).recording, Some(ShortcutAction::RecordArea));
        assert!(paused(&runtime));
        assert_eq!(saved(&runtime).shortcuts.record_area, "F6");

        // Closing the window ends it too.
        assert!(runtime.request_close_window(KEY));
        settle(&mut runtime);
        assert!(runtime.shared_window_keys().is_empty());
        assert!(!windows::is_open(&runtime.state, KEY));
        assert_eq!(state(&runtime).recording, None);
        assert!(!paused(&runtime));
    }

    #[test]
    fn the_recorder_takes_keys_before_the_focused_control() {
        let mut runtime = open(Fixture::new());
        // The click leaves the field focused: Space would press it again.
        click(&mut runtime, "shortcut-5");
        press(&mut runtime, character(" "), Mods::default());
        assert_eq!(
            state(&runtime).recording,
            Some(ShortcutAction::RecordScreen)
        );
        press(
            &mut runtime,
            character(" "),
            mods(false, false, false, true),
        );
        assert_eq!(state(&runtime).recording, None);
        assert_eq!(saved(&runtime).shortcuts.record_screen, "Control+Space");
        assert_eq!(
            name(&mut runtime, "shortcut-5"),
            "Record screen · stop, ⌃Space"
        );
    }

    #[test]
    fn a_reopened_window_forgets_the_last_recording() {
        let mut runtime = open(Fixture::new());
        click(&mut runtime, "shortcut-1");
        press(&mut runtime, character("4"), mods(false, true, true, false));
        assert!(runtime.request_close_window(KEY));
        settle(&mut runtime);

        runtime.update(open_or_focus);
        settle(&mut runtime);
        run(&mut runtime, 0.5);
        assert_eq!(state(&runtime).recording, None);
        assert_eq!(state(&runtime).hint, None);
        assert!(presented(&mut runtime, "recorder-hint").is_none());
    }

    #[test]
    fn a_failed_save_keeps_the_choice_on_screen() {
        let fixture = Fixture::new();
        // Nothing can be renamed over a folder.
        std::fs::create_dir(fixture.data().join("settings.json")).unwrap();
        let mut runtime = open(fixture);
        click(&mut runtime, "after-capture/segment-1");
        assert_eq!(runtime.state.settings().after_capture, AfterCapture::Editor);
        assert!(runtime.state.paths.settings_file.is_dir());

        click(&mut runtime, "shortcut-2");
        press(&mut runtime, Key::Function(7), Mods::default());
        assert_eq!(state(&runtime).recording, None);
        assert!(!runtime.state.hotkeys_paused());
        assert_eq!(name(&mut runtime, "shortcut-2"), "Capture screen, F7");
    }

    #[test]
    fn the_macos_shortcuts_row_applies_a_preset_and_reports_what_failed() {
        let mut fixture = Fixture::new();
        let mut setup = FakeSetup::new(ScreenAccess::Denied);
        setup.failed = vec![ShortcutAction::CaptureScreen];
        fixture.setup = Arc::new(setup);
        let mut runtime = open(fixture);
        assert!(presented(&mut runtime, "give-back").is_none());

        click(&mut runtime, "use-for-ss");
        // The preset's job and the probe after it.
        settle(&mut runtime);
        run(&mut runtime, DT);
        assert_eq!(
            saved(&runtime).shortcuts.capture_area,
            ShortcutPreset::System.shortcuts().capture_area
        );
        assert_eq!(state(&runtime).failed, [ShortcutAction::CaptureScreen]);
        assert!(presented(&mut runtime, "use-for-ss").is_none());

        click(&mut runtime, "give-back");
        settle(&mut runtime);
        run(&mut runtime, DT);
        assert_eq!(
            saved(&runtime).shortcuts.capture_area,
            ShortcutPreset::Alongside.shortcuts().capture_area
        );
        assert!(presented(&mut runtime, "use-for-ss").is_some());

        // Recording a shortcut asks the hotkeys what failed; tests have none.
        click(&mut runtime, "shortcut-2");
        press(&mut runtime, Key::Function(8), Mods::default());
        assert!(state(&runtime).failed.is_empty());
    }

    #[test]
    fn the_system_rows_follow_the_probe_when_the_window_becomes_active() {
        let mut fixture = Fixture::new();
        let setup = Arc::new(FakeSetup::new(ScreenAccess::Denied));
        fixture.setup = setup.clone();
        let mut runtime = open(fixture);
        assert!(presented(&mut runtime, "grant-access").is_some());
        // Unbundled, the switch is off and cannot be pressed.
        click(&mut runtime, "launch-at-login");
        assert!(!state(&runtime).setup.get().unwrap().launch_at_login.enabled);

        // Granted in System Settings, with ss in the background.
        setup.set(|state| {
            state.screen_access = ScreenAccess::Granted;
            state.launch_at_login.available = true;
        });
        window(&mut runtime, |window| {
            window.window_focus(false);
            window.frame(DT);
            window.window_focus(true);
            window.frame(DT);
        });
        settle(&mut runtime);
        run(&mut runtime, DT);
        assert!(presented(&mut runtime, "grant-access").is_none());

        click(&mut runtime, "launch-at-login");
        assert!(state(&runtime).setup.get().unwrap().launch_at_login.enabled);
        click(&mut runtime, "launch-at-login");
        assert!(!state(&runtime).setup.get().unwrap().launch_at_login.enabled);
    }

    #[test]
    fn asking_for_screen_recording_probes_again() {
        let mut fixture = Fixture::new();
        let setup = Arc::new(FakeSetup::new(ScreenAccess::Denied));
        fixture.setup = setup.clone();
        let mut runtime = open(fixture);
        // The fake's prompt answers what its state says.
        setup.set(|state| state.screen_access = ScreenAccess::Granted);
        click(&mut runtime, "grant-access");
        settle(&mut runtime);
        run(&mut runtime, DT);
        assert!(presented(&mut runtime, "grant-access").is_none());
    }

    #[test]
    fn changing_a_folder_saves_the_one_chosen() {
        let mut runtime = open(Fixture::new());
        scroll_to_bottom(&mut runtime);

        click(&mut runtime, "change-images");
        let label = window(&mut runtime, |window| {
            let (_, options) = window.file_dialog().expect("the folder dialog is open");
            options.confirm_label.clone()
        });
        assert_eq!(label.as_deref(), Some("Choose"));
        // Cancelled, nothing changes.
        window(&mut runtime, |window| {
            window.resolve_file_dialog(None).unwrap();
            window.frame(DT);
        });
        assert!(!is_saved(&runtime));

        click(&mut runtime, "change-images");
        window(&mut runtime, |window| {
            window
                .resolve_file_dialog(Some("/Volumes/Shots".into()))
                .unwrap();
            window.frame(DT);
        });
        click(&mut runtime, "change-recordings");
        window(&mut runtime, |window| {
            window
                .resolve_file_dialog(Some("/Volumes/Films".into()))
                .unwrap();
            window.frame(DT);
        });
        let saved = saved(&runtime);
        assert_eq!(saved.images_directory.as_deref(), Some("/Volumes/Shots"));
        assert_eq!(
            saved.recordings_directory.as_deref(),
            Some("/Volumes/Films")
        );
    }

    #[test]
    fn the_updates_row_offers_what_the_updater_has() {
        let open_with = |status: Status| {
            let mut fixture = Fixture::new();
            fixture.updater = Updater::fixed(status);
            let shell = fixture.shell.clone();
            let mut runtime = open(fixture);
            scroll_to_bottom(&mut runtime);
            (runtime, shell)
        };

        // A build that never checks offers nothing.
        let (mut runtime, _) = open_with(Status::Off("Updates are off in development builds."));
        assert!(presented(&mut runtime, "update-button").is_none());

        for status in [
            Status::Checking,
            Status::UpToDate {
                checked: "14:05".into(),
            },
            Status::Failed {
                error: "offline".into(),
            },
        ] {
            let (mut runtime, _) = open_with(status);
            assert_eq!(name(&mut runtime, "update-button"), "Check Now");
        }

        let (mut runtime, _) = open_with(Status::Ready {
            version: "9.9.9".into(),
        });
        assert_eq!(name(&mut runtime, "update-button"), "Restart to Update");

        let (mut runtime, shell) = open_with(Status::Download {
            version: "9.9.9".into(),
            url: "https://example.com/ss.dmg".into(),
        });
        assert_eq!(name(&mut runtime, "update-button"), "Download…");
        click(&mut runtime, "update-button");
        assert_eq!(
            shell.calls(),
            [ShellCall::OpenUrl("https://example.com/ss.dmg".into())]
        );
    }

    #[test]
    fn the_preview_fixture_shows_what_its_flags_ask_for() {
        let mut runtime = Fixture::new().runtime();
        let options = Options {
            failed: true,
            recording: true,
            scroll: Scroll::Bottom,
            ..Options::none()
        };
        runtime.update(move |root, tx| {
            let spec = preview(root, &options).unwrap();
            tx.open_shared_window(spec);
        });
        // The fake backend has answered: the first frame is the whole window.
        run(&mut runtime, DT);
        assert_eq!(
            name(&mut runtime, "shortcut-1"),
            "Capture area or window, Press keys…"
        );
        assert!(presented(&mut runtime, "recorder-hint").is_some());
        assert_eq!(
            state(&runtime).failed,
            [ShortcutAction::CaptureScreen, ShortcutAction::RecordScreen]
        );
        // `--scroll bottom`: the body opens at its end.
        let [_, top, _, height] = rect(&mut runtime, "settings-updates");
        assert!(
            (top + height - (HEIGHT - CONTENT_PADDING)).abs() < 0.51,
            "the last card ends at {}",
            top + height
        );
    }
}

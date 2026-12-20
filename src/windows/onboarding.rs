//! The setup guide (port of `renderer/src/windows/Onboarding.tsx`):
//! Welcome → Permissions → Shortcuts → Done.
//!
//! A standard window (see `windows::settings`). Everything it does to the
//! system goes through `setup`. What its background work brings and the
//! window shows with motion (the first probe, the step after a preset) waits
//! in [`State`] for [`land`].

use std::sync::OnceLock;
use std::time::Duration;

use rune::{
    Color, Cx, El, Key, KeyEvent, Pixels, SharedWindowSpec, Spring, Transition, Tx, col, el, row,
};

use crate::accelerator::accelerator_parts;
use crate::app::Root;
use crate::desktop_ui::{
    ButtonVariant, EMERALD_500, EMERALD_600, INK, INK_SOFT, KeyCapSize, MEDIUM, MUTED, RADIUS_FULL,
    REGULAR, SEMIBOLD, SPACE_2, SPACE_3, SPACE_4, Symbol, SymbolWeight, TEXT_BASE, TEXT_BODY,
    TEXT_CONTROL, TEXT_EMPHASIS, TEXT_HINT, TEXT_SM, alpha, badge, button, card, card_copy,
    centered_copy, divided_card, ease_out_soft, font, key_caps, label, onboarding_window_size,
    option_card, pop_in, quiet_button, rgb, rise_in_by, shortcut_row, status_pill, step_button,
    step_title, switch_toggle, symbol_tile, titlebar, tween, window_frame,
};
use crate::preview::{Options, PreviewStep};
use crate::settings::{Settings, SettingsPatch, ShortcutAction, ShortcutPreset};
use crate::setup::{self, PresetOutcome};
use crate::system::{ScreenAccess, SetupState};
use crate::thumbnail::{self, Rgba};
use crate::windows;

pub const KEY: &str = "onboarding";
const TITLE: &str = "Welcome to ss";
/// The step's body: one element per step, so each step makes an entrance.
const STEP: &str = "onboarding-step";

const ICON: &[u8] = include_bytes!("../../resources/onboarding-icon.png");
/// The icon is drawn 104 pt wide: three pixels a point.
const ICON_WIDTH: u32 = 312;
const POLL_INTERVAL: Duration = Duration::from_millis(1500);
const DOT_TRANSITION: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Step {
    #[default]
    Welcome,
    Permissions,
    Shortcuts,
    Done,
}

impl Step {
    const ALL: [Self; 4] = [
        Self::Welcome,
        Self::Permissions,
        Self::Shortcuts,
        Self::Done,
    ];

    fn index(self) -> usize {
        Self::ALL.iter().position(|step| *step == self).unwrap_or(0)
    }

    fn next(self) -> Self {
        Self::ALL
            .get(self.index() + 1)
            .copied()
            .unwrap_or(Self::Done)
    }

    fn previous(self) -> Self {
        Self::ALL[self.index().saturating_sub(1)]
    }
}

const ACTION_LABELS: [(ShortcutAction, &str); 6] = [
    (ShortcutAction::CaptureHud, "Capture HUD"),
    (ShortcutAction::CaptureArea, "Capture area or window"),
    (ShortcutAction::CaptureScreen, "Capture screen"),
    (ShortcutAction::RecordArea, "Record area"),
    (ShortcutAction::RecordScreen, "Record screen"),
    (ShortcutAction::OpenLast, "Edit last capture"),
];

const FEATURES: [(&str, &str); 3] = [
    (
        "Clipboard first",
        "Every capture is ready to paste. Nothing lands on your Desktop.",
    ),
    (
        "Nice backgrounds",
        "Turn a raw screenshot into something worth sharing in a second.",
    ),
    (
        "Selectable text",
        "Copy words straight out of any screenshot, on-device.",
    ),
];

const PRESETS: [(ShortcutPreset, &str, &str, Option<&str>); 2] = [
    (
        ShortcutPreset::System,
        "Replace macOS shortcuts",
        "ss takes over the keys you already know. The macOS screenshot shortcuts are switched off — you can bring them back in Settings.",
        Some("Recommended"),
    ),
    (
        ShortcutPreset::Alongside,
        "Keep macOS shortcuts",
        "ss uses its own keys, and the built-in screenshot tool keeps working as before.",
        None,
    ),
];

/// What the window remembers while it is open.
pub struct State {
    /// Blank until the first probe returns, like Electron's.
    setup: setup::Shown,
    /// The app icon on the Welcome step; decoded off the UI thread.
    icon: Option<Pixels>,
    step: Step,
    preset: ShortcutPreset,
    /// Use These Shortcuts is applying the preset.
    busy: bool,
    /// What the preset could not register, until [`land`] shows it and moves
    /// on when that is nothing.
    applied: Option<Vec<ShortcutAction>>,
    failed: Vec<ShortcutAction>,
    /// Grant Access was pressed: the note says where to switch ss on.
    requested: bool,
    /// The poll for the switch in System Settings that is running, by id.
    poll: Option<u64>,
    /// This opening of the window: what a closed one started is ignored.
    session: u64,
    /// The last id given to a session or a poll.
    serial: u64,
}

impl Default for State {
    fn default() -> Self {
        Self {
            setup: setup::Shown::default(),
            icon: None,
            step: Step::Welcome,
            preset: ShortcutPreset::System,
            busy: false,
            applied: None,
            failed: Vec::new(),
            requested: false,
            poll: None,
            session: 0,
            serial: 0,
        }
    }
}

impl State {
    /// The state of a window that has just opened, after `previous`.
    fn opened(previous: &State, settings: &Settings) -> Self {
        let session = previous.serial + 1;
        Self {
            preset: initial_preset(settings),
            session,
            serial: session,
            ..Self::default()
        }
    }

    fn granted(&self) -> bool {
        self.setup
            .get()
            .is_some_and(|setup| setup.screen_access == ScreenAccess::Granted)
    }
}

/// Someone who has been through the guide and kept the macOS shortcuts gets
/// that choice back; everyone else starts on the recommended one.
fn initial_preset(settings: &Settings) -> ShortcutPreset {
    let alongside = ShortcutPreset::Alongside.shortcuts();
    if settings.onboarded && settings.shortcuts.capture_area == alongside.capture_area {
        ShortcutPreset::Alongside
    } else {
        ShortcutPreset::System
    }
}

/// Opens the setup guide, or brings it forward. Also where a capture that
/// fails for lack of Screen Recording permission sends the user.
pub fn open_or_focus(root: &mut Root, tx: &mut Tx) {
    if windows::open_or_focus(root, tx, KEY, spec) {
        root.windows.onboarding = State::opened(&root.windows.onboarding, root.settings());
        refresh_setup(root);
        root.spawn("onboarding-icon", icon, |root, icon, _| {
            root.windows.onboarding.icon = Some(pixels(&icon));
        });
    }
}

/// `ss preview onboarding`: puts the fixture state in `root` and returns the
/// window. Flags: `--step`, `--failed`; `--granted` is already in
/// `root.setup`.
pub fn preview(root: &mut Root, options: &Options) -> color_eyre::Result<SharedWindowSpec<Root>> {
    root.windows.onboarding = State {
        // The preview's backend is a fake that answers at once, so a
        // headless picture never races the probe or the decode.
        setup: setup::Shown::now(root.setup.state()),
        icon: Some(pixels(&icon())),
        step: match options.step {
            PreviewStep::Welcome => Step::Welcome,
            PreviewStep::Permissions => Step::Permissions,
            PreviewStep::Shortcuts => Step::Shortcuts,
            PreviewStep::Done => Step::Done,
        },
        failed: options.failed_shortcuts(),
        ..State::opened(&root.windows.onboarding, root.settings())
    };
    Ok(spec())
}

fn spec() -> SharedWindowSpec<Root> {
    windows::standard(KEY, TITLE, onboarding_window_size(), view)
        .poll(land)
        .on_key(on_key)
        .on_close(closed)
}

/// The app icon's pixels, decoded once. The first call blocks.
fn icon() -> Rgba {
    static DECODED: OnceLock<Rgba> = OnceLock::new();
    DECODED
        .get_or_init(|| match thumbnail::from_png(ICON, ICON_WIDTH) {
            Ok(image) => image.into(),
            Err(error) => {
                tracing::error!(%error, "could not decode the setup guide's icon");
                thumbnail::empty().into()
            }
        })
        .clone()
}

fn pixels(image: &Rgba) -> Pixels {
    Pixels::from_shared(image.width, image.height, image.pixels.clone())
}

fn view(root: &Root, _: &mut Cx<Root>) -> El {
    let state = &root.windows.onboarding;
    let Some(setup) = state.setup.get() else {
        return window_frame().child(titlebar(None));
    };
    let step = state.step;
    let content = match step {
        Step::Welcome => welcome(state),
        Step::Permissions => permissions(state, setup),
        Step::Shortcuts => shortcuts(state),
        Step::Done => done(root, setup),
    };
    // GPUI rose by a top margin that shrank. A step that fits is centred
    // under it and so moved half the 8 pt; Shortcuts is taller than its
    // place, hangs from the top and moved all of it.
    let rise = if step == Step::Shortcuts { 8.0 } else { 4.0 };
    let body = col()
        .key(format!("{STEP}-{}", step.index()))
        .grow(1.0)
        .min_h(0.0)
        .items_center()
        .px(56.0)
        // Inside a step nothing moves but what asks to, as in GPUI.
        .child(content.instant_changes());
    window_frame()
        .child(titlebar(None).child(dots(step)))
        .child(rise_in_by(body, rise))
        .child(footer(state))
}

/// A progress dot's width and colour: wide ink for the current step,
/// faded for done (40%) and upcoming (12%) steps.
fn dot(index: usize, current: usize) -> (f32, Color) {
    let (width, opacity) = match index.cmp(&current) {
        std::cmp::Ordering::Equal => (20.0, 1.0),
        std::cmp::Ordering::Less => (6.0, 0.4),
        std::cmp::Ordering::Greater => (6.0, 0.12),
    };
    (width, alpha(INK, opacity))
}

/// The progress dots, in the titlebar. A step change moves them over
/// [`DOT_TRANSITION`].
fn dots(step: Step) -> El {
    let seconds = DOT_TRANSITION.as_secs_f32();
    row()
        .key("dots")
        .role("progressbar")
        .label(format!("Step {} of {}", step.index() + 1, Step::ALL.len()))
        .items_center()
        .gap(6.0)
        .children((0..Step::ALL.len()).map(|index| {
            let (width, color) = dot(index, step.index());
            el().key(format!("dot-{index}"))
                .h(6.0)
                .w(width)
                .radius(RADIUS_FULL)
                .fill(color)
                .animated_changes()
                // They are there with the window, not faded in after it.
                .transition(Transition::none())
                .frame_motion(tween(DOT_TRANSITION, ease_out_soft()))
                .motion(Spring::new(seconds, 0.0))
                .a11y_hidden()
        }))
}

fn welcome(state: &State) -> El {
    let icon = el().key("icon").size(104.0, 104.0).mb(20.0);
    let icon = match &state.icon {
        Some(pixels) => icon.pixels(pixels),
        None => icon,
    };
    let features = FEATURES.iter().map(|&(title, copy)| {
        card()
            .grow(1.0)
            .min_w(0.0)
            .padding(SPACE_4)
            .child(label(title, TEXT_BASE, SEMIBOLD, rgb(INK)))
            .child(card_copy(copy).mt(4.0))
    });
    col()
        .grow(1.0)
        .w_full()
        .items_center()
        .justify_center()
        .pb(24.0)
        .child(icon.a11y_hidden())
        .child(step_title(
            "Welcome to ss",
            "Screenshots and recordings that go straight to your clipboard. Let's set things up — it takes less than a minute.",
        ))
        .child(
            row()
                .key("features")
                .w_full()
                .max_w(600.0)
                .gap(SPACE_3)
                .children(features),
        )
}

/// What the Permissions step says under its card, with `**bold**` marks.
fn permission_note(setup: &SetupState, requested: bool) -> Option<String> {
    let app_name = setup.permission_host.as_deref().unwrap_or("ss");
    if setup.screen_access == ScreenAccess::Granted {
        Some("You're good to go.".into())
    } else if requested {
        Some(format!(
            "In System Settings, switch on **{app_name}** under Screen & System Audio Recording. This page updates by itself."
        ))
    } else {
        setup.permission_host.as_ref().map(|host| {
            format!(
                "Running in development: macOS asks **{host}** (the app that started ss) for this permission."
            )
        })
    }
}

fn permissions(state: &State, setup: &SetupState) -> El {
    let control = if setup.screen_access == ScreenAccess::Granted {
        status_pill(true, "Granted")
    } else {
        button(
            "grant-access",
            if state.requested {
                "Open Settings"
            } else {
                "Grant Access"
            },
            ButtonVariant::Primary,
            None,
            request_screen_access,
        )
    };
    let permission = row()
        .items_center()
        .gap(SPACE_4)
        .padding(SPACE_4)
        .child(symbol_tile("display"))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(label("Screen Recording", TEXT_EMPHASIS, SEMIBOLD, rgb(INK)))
                .child(label(
                    "Required for screenshots and recordings.",
                    TEXT_CONTROL,
                    REGULAR,
                    rgb(INK_SOFT),
                )),
        )
        .child(control);
    let note = permission_note(setup, state.requested).map(|note| {
        centered_copy(&note, font(TEXT_CONTROL, REGULAR).lh(20.0), rgb(INK_SOFT))
            .key("permission-note")
    });
    col()
        .grow(1.0)
        .w_full()
        .max_w(560.0)
        .justify_center()
        .pb(32.0)
        .child(step_title(
            "One permission",
            "ss needs to see your screen to capture it. Everything stays on your Mac.",
        ))
        .child(card().key("permission").child(permission))
        .child(col().mt(SPACE_4).min_h(60.0).children(note))
}

fn shortcuts(state: &State) -> El {
    let keys = state.preset.shortcuts();
    let cards = PRESETS
        .iter()
        .enumerate()
        .map(|(index, &(preset, title, copy, recommended))| {
            let sample = preset.shortcuts();
            let header = row()
                .items_center()
                .justify_between()
                .child(label(title, TEXT_BODY, SEMIBOLD, rgb(INK)))
                .children(recommended.map(badge));
            let samples = [
                &sample.capture_screen,
                &sample.capture_area,
                &sample.record_area,
            ]
            .map(|accelerator| key_caps(&accelerator_parts(accelerator), KeyCapSize::Medium));
            option_card(
                format!("preset-{index}"),
                title,
                preset == state.preset,
                move |root: &mut Root, _: &mut Tx| root.windows.onboarding.preset = preset,
            )
            .grow(1.0)
            .min_w(0.0)
            .padding(SPACE_4)
            .child(header)
            .child(row().mt(SPACE_3).gap(SPACE_2).children(samples))
            .child(card_copy(copy).mt(SPACE_3))
        });
    let rows = ACTION_LABELS
        .iter()
        .enumerate()
        .map(|(index, &(action, title))| {
            let problem = state
                .failed
                .contains(&action)
                .then_some("taken by another app");
            shortcut_row(title, problem, &accelerator_parts(keys.get(action)))
                .key(format!("preset-row-{index}"))
        });
    col()
        .grow(1.0)
        .w_full()
        .max_w(620.0)
        .justify_center()
        .pb(16.0)
        .child(step_title(
            "Your shortcuts",
            "Pick the keys you'll press every day.",
        ))
        .child(row().key("presets").gap(SPACE_3).children(cards))
        .child(divided_card(rows).key("preset-rows").mt(SPACE_4))
}

fn done(root: &Root, setup: &SetupState) -> El {
    let login = setup.launch_at_login;
    let check = el()
        .key("done-check")
        .size(64.0, 64.0)
        .mb(20.0)
        .center()
        .radius(RADIUS_FULL)
        .fill(alpha(EMERALD_500, 0.12))
        .child(
            Symbol::new("checkmark")
                .size(28.0)
                .color(rgb(EMERALD_600))
                .weight(SymbolWeight::Semibold)
                .el(),
        );
    let shortcut = col()
        .mb(28.0)
        .items_center()
        .gap(SPACE_2)
        .child(key_caps(
            &accelerator_parts(&root.settings().shortcuts.capture_area),
            KeyCapSize::Large,
        ))
        .child(label(
            "Capture an area · press Space for a window",
            TEXT_SM,
            REGULAR,
            rgb(MUTED),
        ));
    let launch_at_login = row()
        .items_center()
        .justify_between()
        .gap(SPACE_4)
        .px(SPACE_4)
        .py(SPACE_3)
        .child(
            col()
                .child(label("Launch ss at login", TEXT_BASE, MEDIUM, rgb(INK)))
                .child(label(
                    if login.available {
                        "So your shortcuts always work."
                    } else {
                        "Available in the installed app."
                    },
                    TEXT_HINT,
                    REGULAR,
                    rgb(MUTED),
                )),
        )
        .child(switch_toggle(
            "launch-at-login",
            "Launch ss at login",
            login.enabled,
            !login.available,
            move |root: &mut Root, _: &mut Tx| {
                setup::set_launch_at_login(root, !login.enabled, set_setup);
            },
        ));
    let rest = col()
        .key("done-rest")
        .w_full()
        .items_center()
        .child(step_title(
            "You're all set",
            "ss lives in your menu bar. Try it now — press the shortcut below.",
        ))
        .child(shortcut)
        .child(card().key("done-login").child(launch_at_login));
    // GPUI popped the check in by a top margin that sprang from 8 pt to
    // nothing, which moved everything centred with it by half of that; only
    // the check faded.
    col()
        .grow(1.0)
        .w_full()
        .max_w(520.0)
        .items_center()
        .justify_center()
        .pb(24.0)
        .child(pop_in(check.a11y_hidden(), 4.0, true))
        .child(pop_in(rest, 4.0, false))
}

/// Back is hidden on the first step and once setup is done.
fn shows_back(step: Step) -> bool {
    step != Step::Welcome && step != Step::Done
}

fn primary_label(state: &State) -> &'static str {
    match state.step {
        Step::Welcome => "Get Started",
        Step::Permissions if !state.granted() => "Skip for Now",
        Step::Permissions => "Continue",
        Step::Shortcuts => "Use These Shortcuts",
        Step::Done => "Start Using ss",
    }
}

fn footer(state: &State) -> El {
    let back_button = shows_back(state.step).then(|| quiet_button("onboarding-back", "Back", back));
    row()
        .key("onboarding-footer")
        .h(72.0)
        .px(32.0)
        .items_center()
        .justify_between()
        .child(row().children(back_button))
        .child(step_button(
            "onboarding-primary",
            primary_label(state),
            state.busy,
            advance,
        ))
}

/// The primary button, and Return.
fn advance(root: &mut Root, tx: &mut Tx) {
    let state = &mut root.windows.onboarding;
    if state.busy {
        return;
    }
    match state.step {
        Step::Shortcuts => {
            state.busy = true;
            let (session, preset) = (state.session, state.preset);
            setup::apply_preset(root, preset, move |root, result, _| {
                preset_applied(root, session, result);
            });
        }
        Step::Done => {
            let saved = root.update_settings(SettingsPatch {
                onboarded: Some(true),
                ..SettingsPatch::default()
            });
            if let Err(error) = saved {
                tracing::error!(%error, "could not save onboarding");
            }
            tx.close_window();
        }
        step => state.step = step.next(),
    }
}

fn back(root: &mut Root, _: &mut Tx) {
    let state = &mut root.windows.onboarding;
    state.step = state.step.previous();
}

fn preset_applied(root: &mut Root, session: u64, result: Result<PresetOutcome, String>) {
    let state = &mut root.windows.onboarding;
    if state.session != session {
        return;
    }
    match result {
        // [`land`] moves on from here, so the next step makes its entrance.
        Ok(outcome) => state.applied = Some(outcome.failed),
        Err(error) => {
            tracing::error!(%error, "could not apply shortcuts");
            state.busy = false;
        }
    }
    refresh_setup(root);
}

/// Asks the system side for its state.
fn refresh_setup(root: &Root) {
    setup::state(root, set_setup);
}

fn set_setup(root: &mut Root, setup: SetupState, _: &mut Tx) {
    let state = &mut root.windows.onboarding;
    if setup.screen_access == ScreenAccess::Granted {
        state.poll = None;
    }
    state.setup.set(setup);
}

/// Grant Access: asks once, then polls every 1.5 s for the switch in System
/// Settings.
fn request_screen_access(root: &mut Root, _: &mut Tx) {
    let state = &mut root.windows.onboarding;
    state.requested = true;
    let started = if state.poll.is_none() {
        state.serial += 1;
        state.poll = Some(state.serial);
        state.poll
    } else {
        None
    };
    setup::request_screen_access(root, set_setup);
    if let Some(poll) = started {
        schedule_poll(root, poll);
    }
}

fn schedule_poll(root: &Root, poll: u64) {
    root.after("onboarding-poll", POLL_INTERVAL, move |root, _| {
        poll_screen_access(root, poll);
    });
}

/// One turn of the poll `poll`, unless it has ended: access was granted, or
/// the window closed.
fn poll_screen_access(root: &mut Root, poll: u64) {
    if root.windows.onboarding.poll != Some(poll) {
        return;
    }
    refresh_setup(root);
    schedule_poll(root, poll);
}

/// The window's `poll`: shows what background work brought with the motion
/// it is owed. A background job's `Tx` is the app's and cannot ask for any.
fn land(root: &mut Root, _: f64, tx: &mut Tx) -> bool {
    let state = &mut root.windows.onboarding;
    // The first probe's answer, once the icon is in too.
    let mut landed = state.icon.is_some() && state.setup.land();
    if let Some(failed) = state.applied.take() {
        // Stay on Shortcuts until every shortcut is registered.
        if failed.is_empty() {
            state.step = Step::Done;
        }
        state.failed = failed;
        state.busy = false;
        landed = true;
    }
    if landed {
        tx.animated();
    }
    landed
}

/// The window's `on_key`: Return is the primary button, wherever focus is.
fn on_key(root: &mut Root, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Enter {
        advance(root, tx);
        return true;
    }
    crate::app::on_key(root, event, tx)
}

/// The window's `on_close`: ends the poll, and what the window started is
/// not this session's any more.
fn closed(root: &mut Root, tx: &mut Tx) {
    let state = &mut root.windows.onboarding;
    state.poll = None;
    state.serial += 1;
    state.session = state.serial;
    windows::closed(root, tx);
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::sync::{Arc, Mutex};

    use rune::{Mods, Runtime};

    use super::*;
    use crate::app::test::{Fixture, settle};
    use crate::desktop_ui::{POP_IN, RISE_IN};
    use crate::settings;
    use crate::setup::{FakeSetup, SetupBackend};
    use crate::windows::test::{self, DT};

    /// The window is 760 × 600 pt.
    const HEIGHT: f32 = 600.0;
    const PRIMARY: &str = "onboarding-primary";
    const BACK: &str = "onboarding-back";

    /// The guide, open, with its first probe in and Welcome landed.
    fn open(fixture: Fixture) -> Runtime<Root> {
        let mut runtime = fixture.runtime();
        reopen(&mut runtime);
        runtime
    }

    fn reopen(runtime: &mut Runtime<Root>) {
        runtime.update(open_or_focus);
        settle(runtime);
        run(runtime, 1.0);
    }

    /// A fixture over `setup`, and `setup` to change what it reports.
    fn with_setup(setup: FakeSetup) -> (Fixture, Arc<FakeSetup>) {
        let setup = Arc::new(setup);
        let mut fixture = Fixture::new();
        fixture.setup = setup.clone();
        (fixture, setup)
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

    fn press_return(runtime: &mut Runtime<Root>) {
        test::press(runtime, KEY, Key::Enter, Mods::default());
    }

    #[track_caller]
    fn name(runtime: &mut Runtime<Root>, key: &str) -> String {
        test::name(runtime, KEY, key)
    }

    #[track_caller]
    fn says(runtime: &mut Runtime<Root>, key: &str) -> Vec<String> {
        test::says(runtime, KEY, key)
    }

    fn state(runtime: &Runtime<Root>) -> &State {
        &runtime.state.windows.onboarding
    }

    fn step(runtime: &Runtime<Root>) -> Step {
        state(runtime).step
    }

    /// What is in `settings.json`.
    fn saved(runtime: &Runtime<Root>) -> Settings {
        settings::read(&runtime.state.paths.settings_file).settings
    }

    fn is_open(runtime: &Runtime<Root>) -> bool {
        runtime.shared_window_keys().contains(&KEY)
    }

    /// The key of the step's body.
    fn body(step: Step) -> String {
        format!("{STEP}-{}", step.index())
    }

    /// A backend whose preset waits until the test lets it through.
    struct Held {
        fake: FakeSetup,
        gate: Mutex<Receiver<()>>,
    }

    fn held() -> (Fixture, Sender<()>) {
        let (release, gate) = channel();
        let mut fixture = Fixture::new();
        fixture.setup = Arc::new(Held {
            fake: FakeSetup::new(ScreenAccess::Denied),
            gate: Mutex::new(gate),
        });
        (fixture, release)
    }

    impl SetupBackend for Held {
        fn state(&self) -> SetupState {
            self.fake.state()
        }

        fn request_screen_access(&self) -> ScreenAccess {
            self.fake.request_screen_access()
        }

        fn open_screen_recording_settings(&self) {}

        fn set_screenshot_shortcuts(&self, enabled: bool) -> Result<(), String> {
            let gate = self.gate.lock().unwrap();
            gate.recv().map_err(|error| error.to_string())?;
            self.fake.set_screenshot_shortcuts(enabled)
        }

        fn set_launch_at_login(&self, enabled: bool) {
            self.fake.set_launch_at_login(enabled);
        }

        fn open_login_items(&self) {}
    }

    /// A press on `key` without waiting for what it starts.
    #[track_caller]
    fn press_down(runtime: &mut Runtime<Root>, key: &str) {
        let [x, y, width, height] = rect(runtime, key);
        let (x, y) = (x + width / 2.0, y + height / 2.0);
        test::window(runtime, KEY, |window| {
            window.pointer_move(x, y);
            window.pointer_down(x, y);
            window.pointer_up(x, y);
            window.frame(DT);
        });
    }

    #[test]
    fn walks_through_every_step_and_finishes() {
        let mut runtime = open(Fixture::new());
        assert_eq!(step(&runtime), Step::Welcome);
        click(&mut runtime, PRIMARY);
        assert_eq!(step(&runtime), Step::Permissions);
        click(&mut runtime, BACK);
        assert_eq!(step(&runtime), Step::Welcome);
        // Return is the primary button.
        press_return(&mut runtime);
        assert_eq!(step(&runtime), Step::Permissions);
        click(&mut runtime, PRIMARY);
        assert_eq!(step(&runtime), Step::Shortcuts);

        click(&mut runtime, PRIMARY);
        assert_eq!(step(&runtime), Step::Done);
        let settings = saved(&runtime);
        assert_eq!(settings.shortcuts, ShortcutPreset::System.shortcuts());
        assert!(!settings.onboarded);

        click(&mut runtime, PRIMARY);
        assert!(saved(&runtime).onboarded);
        assert!(!is_open(&runtime));
        assert!(!windows::is_open(&runtime.state, KEY));
    }

    #[test]
    fn stays_on_shortcuts_when_a_shortcut_fails() {
        let mut setup = FakeSetup::new(ScreenAccess::Denied);
        setup.failed = vec![ShortcutAction::RecordScreen];
        let (fixture, _) = with_setup(setup);
        let mut runtime = open(fixture);
        click(&mut runtime, PRIMARY);
        click(&mut runtime, PRIMARY);
        assert_eq!(step(&runtime), Step::Shortcuts);
        click(&mut runtime, "preset-1");
        click(&mut runtime, PRIMARY);
        assert_eq!(step(&runtime), Step::Shortcuts);
        assert_eq!(state(&runtime).failed, [ShortcutAction::RecordScreen]);
        assert!(!state(&runtime).busy);
        assert_eq!(
            saved(&runtime).shortcuts,
            ShortcutPreset::Alongside.shortcuts()
        );
        assert_eq!(
            says(&mut runtime, "preset-row-4"),
            ["Record screen — taken by another app", "⌃ ⌥ ⇧ 5"]
        );
        assert_eq!(says(&mut runtime, "preset-row-3"), ["Record area", "⌃ ⇧ 5"]);
        // The button is back, to try again.
        assert_eq!(name(&mut runtime, PRIMARY), "Use These Shortcuts");
        assert!(!test::is(&mut runtime, KEY, PRIMARY, "disabled"));
    }

    #[test]
    fn shortcut_rows_fit_above_the_footer() {
        let mut runtime = open(Fixture::new());
        click(&mut runtime, PRIMARY);
        click(&mut runtime, PRIMARY);
        assert_eq!(step(&runtime), Step::Shortcuts);
        run(&mut runtime, 1.0);
        assert_eq!(ACTION_LABELS.len(), 6);
        let cards = rect(&mut runtime, "preset-1");
        let first = rect(&mut runtime, "preset-row-0");
        let last = rect(&mut runtime, "preset-row-5");
        let primary = rect(&mut runtime, PRIMARY);
        assert!(
            first[1] >= cards[1] + cards[3],
            "{first:?} overlaps {cards:?}"
        );
        assert_eq!(first[3], 36.0);
        // The step is taller than its place and hangs from the top, under
        // the footer's band but clear of its button, as in the Paper design.
        let bottom = last[1] + last[3];
        assert!(bottom > HEIGHT - 72.0, "the rows end at {bottom}");
        assert!(
            bottom <= primary[1] - 6.0,
            "{last:?} runs into the button {primary:?}"
        );
        let [_, top, _, _] = rect(&mut runtime, &body(Step::Shortcuts));
        assert_eq!(top, 48.0);
    }

    #[test]
    fn initial_preset_follows_onboarding_ts() {
        let runtime = open(Fixture::new());
        assert_eq!(state(&runtime).preset, ShortcutPreset::System);

        // Someone who kept the macOS shortcuts gets that choice back.
        let mut settings = Settings::default();
        settings.apply(SettingsPatch {
            shortcuts: Some(ShortcutPreset::Alongside.shortcuts()),
            ..SettingsPatch::default()
        });
        assert_eq!(initial_preset(&settings), ShortcutPreset::System);
        settings.apply(SettingsPatch {
            onboarded: Some(true),
            ..SettingsPatch::default()
        });
        assert_eq!(initial_preset(&settings), ShortcutPreset::Alongside);
        settings.apply(SettingsPatch {
            shortcuts: Some(ShortcutPreset::System.shortcuts()),
            ..SettingsPatch::default()
        });
        assert_eq!(initial_preset(&settings), ShortcutPreset::System);
    }

    #[test]
    fn progress_dots_widen_the_current_step() {
        assert_eq!(dot(1, 1), (20.0, alpha(INK, 1.0)));
        assert_eq!(dot(0, 1), (6.0, alpha(INK, 0.4)));
        assert_eq!(dot(3, 1), (6.0, alpha(INK, 0.12)));
    }

    #[test]
    fn back_is_hidden_on_the_first_and_last_steps() {
        let visible: Vec<_> = Step::ALL.into_iter().map(shows_back).collect();
        assert_eq!(visible, [false, true, true, false]);

        let mut runtime = open(Fixture::new());
        let mut shown = Vec::new();
        for _ in Step::ALL {
            shown.push(presented(&mut runtime, BACK).is_some());
            click(&mut runtime, PRIMARY);
        }
        assert_eq!(shown, visible);
    }

    #[test]
    fn the_primary_button_says_what_it_does_on_each_step() {
        let (fixture, setup) = with_setup(FakeSetup::new(ScreenAccess::Denied));
        let mut runtime = open(fixture);
        assert_eq!(name(&mut runtime, PRIMARY), "Get Started");
        click(&mut runtime, PRIMARY);
        assert_eq!(name(&mut runtime, PRIMARY), "Skip for Now");
        click(&mut runtime, PRIMARY);
        assert_eq!(name(&mut runtime, PRIMARY), "Use These Shortcuts");
        click(&mut runtime, PRIMARY);
        assert_eq!(name(&mut runtime, PRIMARY), "Start Using ss");

        // With access granted there is nothing to skip.
        setup.set(|state| state.screen_access = ScreenAccess::Granted);
        assert!(runtime.request_close_window(KEY));
        settle(&mut runtime);
        reopen(&mut runtime);
        click(&mut runtime, PRIMARY);
        assert_eq!(name(&mut runtime, PRIMARY), "Continue");
        assert!(presented(&mut runtime, "grant-access").is_none());
        assert_eq!(
            says(&mut runtime, "permission-note"),
            ["You're good to go."]
        );
    }

    #[test]
    fn the_window_is_blank_until_the_first_probe_and_then_welcome_rises_in() {
        let mut runtime = Fixture::new().runtime();
        runtime.update(open_or_focus);
        run(&mut runtime, DT);
        assert!(rect(&mut runtime, "titlebar")[3] > 0.0);
        let welcome = body(Step::Welcome);
        assert!(presented(&mut runtime, &welcome).is_none());
        assert!(presented(&mut runtime, "dots").is_none());
        assert!(presented(&mut runtime, PRIMARY).is_none());

        settle(&mut runtime);
        run(&mut runtime, DT);
        let (entering, opacity) = presented(&mut runtime, &welcome).expect("Welcome is mounted");
        assert!(opacity > 0.0 && opacity < 1.0, "entering at {opacity}");
        // The dots and the footer are there with it, whole.
        assert_eq!(presented(&mut runtime, "dot-0").map(|dot| dot.1), Some(1.0));
        assert_eq!(presented(&mut runtime, PRIMARY).map(|it| it.1), Some(1.0));
        assert_eq!(rect(&mut runtime, "dot-0")[2], 20.0);

        run(&mut runtime, RISE_IN.as_secs_f64());
        let (rested, opacity) = presented(&mut runtime, &welcome).expect("Welcome is shown");
        assert!((opacity - 1.0).abs() < 0.01, "at rest at {opacity}");
        // Centred under GPUI's 8 pt margin, the step rose 4 pt: one frame in,
        // most of that is still to go.
        let rise = entering[1] - rested[1];
        assert!(rise > 3.0 && rise < 4.0, "it rose {rise}");
        assert_eq!(rested, [0.0, 48.0, 760.0, HEIGHT - 48.0 - 72.0]);
        assert_eq!(rect(&mut runtime, "icon")[2..], [104.0, 104.0]);
    }

    #[test]
    fn a_step_change_moves_the_dots_and_brings_the_next_step_in() {
        let mut runtime = open(Fixture::new());
        let width = |runtime: &mut Runtime<Root>, dot: &str| rect(runtime, dot)[2];
        assert_eq!(width(&mut runtime, "dot-0"), 20.0);
        assert_eq!(width(&mut runtime, "dot-1"), 6.0);

        press_down(&mut runtime, PRIMARY);
        let (growing, shrinking) = (width(&mut runtime, "dot-1"), width(&mut runtime, "dot-0"));
        assert!(growing > 6.0 && growing < 20.0, "dot 1 is {growing} wide");
        assert!(
            shrinking > 6.0 && shrinking < 20.0,
            "dot 0 is {shrinking} wide"
        );
        // The four stay centred: what one gives the other takes.
        assert!((growing + shrinking - 26.0).abs() < 0.01);
        // Welcome is gone at once and Permissions is on its way in.
        assert!(presented(&mut runtime, &body(Step::Welcome)).is_none());
        let permissions = body(Step::Permissions);
        let (entering, opacity) = presented(&mut runtime, &permissions).unwrap();
        assert!(opacity > 0.0 && opacity < 1.0, "entering at {opacity}");

        run(&mut runtime, DOT_TRANSITION.as_secs_f64());
        assert_eq!(width(&mut runtime, "dot-1"), 20.0);
        assert_eq!(width(&mut runtime, "dot-0"), 6.0);
        let (rested, opacity) = presented(&mut runtime, &permissions).unwrap();
        assert_eq!(opacity, 1.0);
        let rise = entering[1] - rested[1];
        assert!(rise > 3.0 && rise < 4.0, "it rose {rise}");

        // Shortcuts hangs from the top, and rises all 8 pt.
        press_down(&mut runtime, PRIMARY);
        let shortcuts = body(Step::Shortcuts);
        let (entering, _) = presented(&mut runtime, &shortcuts).unwrap();
        run(&mut runtime, 1.0);
        let rise = entering[1] - rect(&mut runtime, &shortcuts)[1];
        assert!(rise > 6.0 && rise < 8.0, "it rose {rise}");

        // Back plays the same in reverse.
        press_down(&mut runtime, BACK);
        let shrinking = width(&mut runtime, "dot-2");
        assert!(
            shrinking > 6.0 && shrinking < 20.0,
            "dot 2 is {shrinking} wide"
        );
        let (_, opacity) = presented(&mut runtime, &permissions).unwrap();
        assert!(opacity < 1.0, "Permissions enters again, at {opacity}");
    }

    #[test]
    fn granting_access_asks_once_and_polls_until_it_is_granted() {
        let (fixture, setup) = with_setup(FakeSetup::new(ScreenAccess::Denied));
        let mut runtime = open(fixture);
        click(&mut runtime, PRIMARY);
        assert_eq!(name(&mut runtime, "grant-access"), "Grant Access");
        // Unbundled, the note names the app macOS asks.
        assert_eq!(
            says(&mut runtime, "permission-note"),
            [
                "Running in development: macOS asks T3 Code (the app that started ss) for this permission."
            ]
        );
        assert_eq!(state(&runtime).poll, None);

        click(&mut runtime, "grant-access");
        assert!(state(&runtime).requested);
        assert_eq!(name(&mut runtime, "grant-access"), "Open Settings");
        assert_eq!(
            says(&mut runtime, "permission-note"),
            [
                "In System Settings, switch on T3 Code under Screen & System Audio Recording. This page updates by itself."
            ]
        );
        let poll = state(&runtime).poll.expect("the poll is running");

        // Pressed again, it asks again but does not start a second poll.
        click(&mut runtime, "grant-access");
        assert_eq!(state(&runtime).poll, Some(poll));

        // Still denied: the poll goes on.
        runtime.update(move |root, _| poll_screen_access(root, poll));
        settle(&mut runtime);
        assert_eq!(state(&runtime).poll, Some(poll));
        assert!(presented(&mut runtime, "grant-access").is_some());

        // Switched on in System Settings: the next turn sees it and is the last.
        setup.set(|state| state.screen_access = ScreenAccess::Granted);
        runtime.update(move |root, _| poll_screen_access(root, poll));
        settle(&mut runtime);
        run(&mut runtime, DT);
        assert_eq!(state(&runtime).poll, None);
        assert!(presented(&mut runtime, "grant-access").is_none());
        assert_eq!(name(&mut runtime, PRIMARY), "Continue");
        assert_eq!(
            says(&mut runtime, "permission-note"),
            ["You're good to go."]
        );

        // A turn of a poll that has ended does nothing.
        runtime.update(move |root, _| poll_screen_access(root, poll));
        assert_eq!(runtime.state.jobs(), 0);
    }

    #[test]
    fn inside_a_step_changes_land_at_once() {
        // The installed app has no note until it has asked.
        let (fixture, setup) = with_setup(FakeSetup::new(ScreenAccess::Denied));
        setup.set(|state| state.permission_host = None);
        let mut runtime = open(fixture);
        click(&mut runtime, PRIMARY);
        run(&mut runtime, 1.0);
        assert!(presented(&mut runtime, "permission-note").is_none());
        press_down(&mut runtime, "grant-access");
        assert_eq!(
            presented(&mut runtime, "permission-note").map(|note| note.1),
            Some(1.0)
        );
        assert_eq!(
            says(&mut runtime, "permission-note"),
            [
                "In System Settings, switch on ss under Screen & System Audio Recording. This page updates by itself."
            ]
        );
        assert!(runtime.request_close_window(KEY));
        settle(&mut runtime);

        setup.set(|state| state.permission_host = Some("T3 Code".into()));
        reopen(&mut runtime);
        click(&mut runtime, PRIMARY);
        run(&mut runtime, 1.0);
        // "Grant Access" becomes the narrower "Open Settings" and the note
        // changes under the card: in place by the next frame.
        let before = rect(&mut runtime, "grant-access");
        press_down(&mut runtime, "grant-access");
        let pressed = rect(&mut runtime, "grant-access");
        let note = rect(&mut runtime, "permission-note");
        let skip = rect(&mut runtime, PRIMARY);
        assert_ne!(pressed, before);
        settle(&mut runtime);
        run(&mut runtime, 1.0);
        assert_eq!(rect(&mut runtime, "grant-access"), pressed);
        assert_eq!(rect(&mut runtime, "permission-note"), note);
        assert_eq!(rect(&mut runtime, PRIMARY), skip);

        // So do the keys of the other preset.
        click(&mut runtime, PRIMARY);
        run(&mut runtime, 1.0);
        press_down(&mut runtime, "preset-1");
        let keys = rect(&mut runtime, "preset-row-5");
        assert_eq!(says(&mut runtime, "preset-row-0"), ["Capture HUD", "⌃ ⇧ 2"]);
        run(&mut runtime, 1.0);
        assert_eq!(rect(&mut runtime, "preset-row-5"), keys);
    }

    #[test]
    fn a_request_that_is_granted_at_once_ends_the_poll() {
        let (fixture, setup) = with_setup(FakeSetup::new(ScreenAccess::Denied));
        let mut runtime = open(fixture);
        click(&mut runtime, PRIMARY);
        // The fake's prompt answers what its state says.
        setup.set(|state| state.screen_access = ScreenAccess::Granted);
        click(&mut runtime, "grant-access");
        assert_eq!(state(&runtime).poll, None);
        assert!(presented(&mut runtime, "grant-access").is_none());
    }

    #[test]
    fn the_note_names_the_app_macos_asks() {
        let state = |screen_access, host: Option<&str>| SetupState {
            screen_access,
            permission_host: host.map(str::to_owned),
            ..FakeSetup::new(screen_access).state()
        };
        let denied = ScreenAccess::Denied;
        // The installed app is asked for itself and has nothing to explain.
        assert_eq!(permission_note(&state(denied, None), false), None);
        assert_eq!(
            permission_note(&state(denied, None), true).unwrap(),
            "In System Settings, switch on **ss** under Screen & System Audio Recording. This page updates by itself."
        );
        assert_eq!(
            permission_note(&state(denied, Some("Ghostty")), false).unwrap(),
            "Running in development: macOS asks **Ghostty** (the app that started ss) for this permission."
        );
        assert_eq!(
            permission_note(&state(denied, Some("Ghostty")), true).unwrap(),
            "In System Settings, switch on **Ghostty** under Screen & System Audio Recording. This page updates by itself."
        );
        for requested in [false, true] {
            assert_eq!(
                permission_note(&state(ScreenAccess::Granted, Some("Ghostty")), requested).unwrap(),
                "You're good to go."
            );
        }
    }

    #[test]
    fn choosing_a_preset_shows_its_keys_and_applies_it() {
        let (fixture, setup) = with_setup(FakeSetup::new(ScreenAccess::Denied));
        let mut runtime = open(fixture);
        click(&mut runtime, PRIMARY);
        click(&mut runtime, PRIMARY);
        assert!(test::is(&mut runtime, KEY, "preset-0", "checked"));
        assert!(!test::is(&mut runtime, KEY, "preset-1", "checked"));
        assert_eq!(
            says(&mut runtime, "preset-row-1"),
            ["Capture area or window", "⇧ ⌘ 4"]
        );

        click(&mut runtime, "preset-1");
        assert_eq!(state(&runtime).preset, ShortcutPreset::Alongside);
        assert!(test::is(&mut runtime, KEY, "preset-1", "checked"));
        assert!(!test::is(&mut runtime, KEY, "preset-0", "checked"));
        assert_eq!(
            says(&mut runtime, "preset-row-1"),
            ["Capture area or window", "⌃ ⇧ 4"]
        );
        // Choosing saves nothing.
        assert!(!runtime.state.paths.settings_file.exists());

        // Return applies it even with the card focused.
        press_return(&mut runtime);
        run(&mut runtime, DT);
        assert_eq!(step(&runtime), Step::Done);
        assert_eq!(
            saved(&runtime).shortcuts,
            ShortcutPreset::Alongside.shortcuts()
        );
        // "Keep macOS shortcuts" leaves ⇧⌘3/4/5 with macOS.
        assert!(setup.state().system_screenshot_shortcuts);
        // Done shows the key to try.
        assert!(says(&mut runtime, &body(Step::Done)).contains(&"⌃ ⇧ 4".to_owned()));
    }

    #[test]
    fn the_recommended_preset_takes_the_macos_shortcuts() {
        let (fixture, setup) = with_setup(FakeSetup::new(ScreenAccess::Denied));
        let mut runtime = open(fixture);
        for _ in 0..3 {
            click(&mut runtime, PRIMARY);
        }
        assert_eq!(step(&runtime), Step::Done);
        assert!(!setup.state().system_screenshot_shortcuts);
        assert!(says(&mut runtime, &body(Step::Done)).contains(&"⇧ ⌘ 4".to_owned()));
    }

    #[test]
    fn the_button_is_dimmed_and_dead_while_the_preset_is_applied() {
        let (fixture, release) = held();
        let mut runtime = open(fixture);
        click(&mut runtime, PRIMARY);
        click(&mut runtime, PRIMARY);
        let rested = rect(&mut runtime, PRIMARY);

        press_down(&mut runtime, PRIMARY);
        run(&mut runtime, DT);
        assert!(state(&runtime).busy);
        assert_eq!(runtime.state.jobs(), 1);
        assert!(test::is(&mut runtime, KEY, PRIMARY, "disabled"));
        assert_eq!(
            rect(&mut runtime, PRIMARY),
            rested,
            "dimmed, it keeps its place"
        );
        // Neither the button nor Return starts it twice.
        press_down(&mut runtime, PRIMARY);
        test::window(&mut runtime, KEY, |window| {
            window.key(KeyEvent {
                key: Key::Enter,
                mods: Mods::default(),
            });
            window.frame(DT);
        });
        assert_eq!(runtime.state.jobs(), 1);
        assert_eq!(step(&runtime), Step::Shortcuts);

        release.send(()).unwrap();
        settle(&mut runtime);
        run(&mut runtime, DT);
        assert_eq!(step(&runtime), Step::Done);
        assert!(!state(&runtime).busy);
        assert!(!test::is(&mut runtime, KEY, PRIMARY, "disabled"));
    }

    #[test]
    fn done_arrives_with_its_entrance_after_the_preset() {
        let mut runtime = open(Fixture::new());
        click(&mut runtime, PRIMARY);
        click(&mut runtime, PRIMARY);
        // The step changes when the preset's job is back: still an entrance.
        press_down(&mut runtime, PRIMARY);
        settle(&mut runtime);
        run(&mut runtime, DT);
        assert_eq!(step(&runtime), Step::Done);
        let done = body(Step::Done);
        let (entering, opacity) = presented(&mut runtime, &done).unwrap();
        assert!(opacity > 0.0 && opacity < 1.0, "entering at {opacity}");
        // The check fades in by itself, slower than the step around it; the
        // rest of the step only rides the step's fade.
        let (check, fading) = presented(&mut runtime, "done-check").unwrap();
        assert!(
            fading < opacity / 2.0,
            "the check is at {fading} of {opacity}"
        );
        let (rest, riding) = presented(&mut runtime, "done-rest").unwrap();
        assert_eq!(riding, opacity);
        let growing = rect(&mut runtime, "dot-3")[2];
        assert!(growing > 6.0 && growing < 20.0, "dot 3 is {growing} wide");

        // The check springs past its place and back.
        let mut highest = check[1];
        for _ in 0..(POP_IN.as_secs_f64() / DT) as usize {
            run(&mut runtime, DT);
            highest = highest.min(rect(&mut runtime, "done-check")[1]);
        }
        run(&mut runtime, 0.5);
        let (rested, opacity) = presented(&mut runtime, "done-check").unwrap();
        assert_eq!(opacity, 1.0);
        // 4 pt of its own on the step's 4.
        let rise = check[1] - rested[1];
        assert!(rise > 6.0 && rise < 8.0, "it rose {rise}");
        // What is under it moves with it, as GPUI's margin moved the column.
        let below = rest[1] - rect(&mut runtime, "done-rest")[1];
        assert!((below - rise).abs() < 0.01, "{below} beside {rise}");
        assert!(
            highest < rested[1] - 0.1,
            "it overshoots: {highest} past {}",
            rested[1]
        );
        assert_eq!(rested[2..], [64.0, 64.0]);
        let (body, opacity) = presented(&mut runtime, &done).unwrap();
        assert_eq!(opacity, 1.0);
        assert!(entering[1] > body[1]);
        assert_eq!(rect(&mut runtime, "dot-3")[2], 20.0);
    }

    #[test]
    fn launch_at_login_follows_the_installed_app() {
        let (fixture, setup) = with_setup(FakeSetup::new(ScreenAccess::Granted));
        let mut runtime = open(fixture);
        for _ in 0..3 {
            click(&mut runtime, PRIMARY);
        }
        let enabled = |runtime: &Runtime<Root>| {
            let setup = state(runtime).setup.get().unwrap();
            setup.launch_at_login.enabled
        };
        // Unbundled, the switch is off and cannot be pressed.
        assert!(
            says(&mut runtime, "done-login").contains(&"Available in the installed app.".into())
        );
        assert!(test::is(&mut runtime, KEY, "launch-at-login", "disabled"));
        click(&mut runtime, "launch-at-login");
        assert!(!enabled(&runtime));

        // Installed: the probe after the next step back and forth says so.
        setup.set(|state| state.launch_at_login.available = true);
        assert!(runtime.request_close_window(KEY));
        settle(&mut runtime);
        reopen(&mut runtime);
        for _ in 0..3 {
            click(&mut runtime, PRIMARY);
        }
        assert!(
            says(&mut runtime, "done-login").contains(&"So your shortcuts always work.".into())
        );
        click(&mut runtime, "launch-at-login");
        assert!(enabled(&runtime));
        assert!(setup.state().launch_at_login.enabled);
        assert!(test::is(&mut runtime, KEY, "launch-at-login", "checked"));
        click(&mut runtime, "launch-at-login");
        assert!(!enabled(&runtime));
        assert!(!setup.state().launch_at_login.enabled);
    }

    #[test]
    fn closing_midway_saves_nothing_and_the_guide_starts_over() {
        let mut setup = FakeSetup::new(ScreenAccess::Denied);
        setup.failed = vec![ShortcutAction::CaptureScreen];
        let (fixture, _) = with_setup(setup);
        let mut runtime = open(fixture);
        click(&mut runtime, PRIMARY);
        click(&mut runtime, "grant-access");
        assert!(state(&runtime).poll.is_some());
        click(&mut runtime, PRIMARY);
        click(&mut runtime, "preset-1");
        click(&mut runtime, PRIMARY);
        assert_eq!(state(&runtime).failed, [ShortcutAction::CaptureScreen]);

        // The close button.
        assert!(runtime.request_close_window(KEY));
        settle(&mut runtime);
        assert!(!is_open(&runtime));
        assert!(!windows::is_open(&runtime.state, KEY));
        assert_eq!(state(&runtime).poll, None, "closing ends the poll");
        assert!(!saved(&runtime).onboarded);

        reopen(&mut runtime);
        assert_eq!(step(&runtime), Step::Welcome);
        // Not onboarded, so the recommended preset again.
        assert_eq!(state(&runtime).preset, ShortcutPreset::System);
        assert!(state(&runtime).failed.is_empty());
        assert!(!state(&runtime).requested);
        click(&mut runtime, PRIMARY);
        assert_eq!(name(&mut runtime, "grant-access"), "Grant Access");
    }

    #[test]
    fn command_w_closes_without_finishing() {
        let mut runtime = open(Fixture::new());
        click(&mut runtime, PRIMARY);
        test::press(
            &mut runtime,
            KEY,
            Key::Command('w'),
            Mods {
                cmd: true,
                ..Mods::default()
            },
        );
        assert!(!is_open(&runtime));
        assert!(!windows::is_open(&runtime.state, KEY));
        assert!(!runtime.state.paths.settings_file.exists());
    }

    #[test]
    fn a_preset_that_lands_after_the_window_closed_is_not_the_next_ones() {
        let (fixture, release) = held();
        let mut runtime = open(fixture);
        click(&mut runtime, PRIMARY);
        click(&mut runtime, PRIMARY);
        press_down(&mut runtime, PRIMARY);
        assert!(state(&runtime).busy);
        assert!(runtime.request_close_window(KEY));
        runtime.frame(DT);
        assert!(!is_open(&runtime));

        runtime.update(open_or_focus);
        release.send(()).unwrap();
        settle(&mut runtime);
        run(&mut runtime, 1.0);
        // The shortcuts were saved all the same, as they were being applied.
        assert_eq!(
            saved(&runtime).shortcuts,
            ShortcutPreset::System.shortcuts()
        );
        assert_eq!(step(&runtime), Step::Welcome);
        assert!(!state(&runtime).busy);
        assert_eq!(state(&runtime).applied, None);
    }

    #[test]
    fn opening_it_again_brings_the_same_window_forward() {
        let mut runtime = open(Fixture::new());
        click(&mut runtime, PRIMARY);
        click(&mut runtime, PRIMARY);
        click(&mut runtime, "preset-1");
        runtime.update(open_or_focus);
        settle(&mut runtime);
        run(&mut runtime, DT);
        assert_eq!(runtime.shared_window_keys(), [KEY]);
        assert_eq!(step(&runtime), Step::Shortcuts);
        assert_eq!(state(&runtime).preset, ShortcutPreset::Alongside);
    }

    #[test]
    fn someone_who_kept_the_macos_shortcuts_finds_that_preset_chosen() {
        let mut runtime = open(Fixture::new());
        click(&mut runtime, PRIMARY);
        click(&mut runtime, PRIMARY);
        click(&mut runtime, "preset-1");
        click(&mut runtime, PRIMARY);
        click(&mut runtime, PRIMARY);
        assert!(saved(&runtime).onboarded);

        reopen(&mut runtime);
        assert_eq!(step(&runtime), Step::Welcome);
        assert_eq!(state(&runtime).preset, ShortcutPreset::Alongside);
    }

    #[test]
    fn the_preview_fixture_shows_what_its_flags_ask_for() {
        let mut runtime = Fixture::new().runtime();
        let options = Options {
            step: PreviewStep::Shortcuts,
            failed: true,
            ..Options::none()
        };
        runtime.update(move |root, tx| {
            let spec = preview(root, &options).unwrap();
            tx.open_shared_window(spec);
        });
        // The fake backend has answered: the first frame is the whole window.
        run(&mut runtime, DT);
        assert_eq!(step(&runtime), Step::Shortcuts);
        assert_eq!(rect(&mut runtime, "dot-2")[2], 20.0);
        assert_eq!(
            presented(&mut runtime, &body(Step::Shortcuts)).map(|body| body.1),
            Some(1.0)
        );
        assert_eq!(
            state(&runtime).failed,
            [ShortcutAction::CaptureScreen, ShortcutAction::RecordScreen]
        );
        assert_eq!(
            says(&mut runtime, "preset-row-2"),
            ["Capture screen — taken by another app", "⇧ ⌘ 3"]
        );
        assert!(state(&runtime).icon.is_some());
    }
}

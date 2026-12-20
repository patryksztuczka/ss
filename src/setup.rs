//! What Settings and the setup guide do to the system (the old `setup:*`
//! IPC channels). Windows call the functions here; the blocking parts run
//! off the UI thread on `Root`'s [`SetupBackend`], which tests and previews
//! replace with one that never touches macOS.

use std::sync::{Arc, Mutex, MutexGuard};

use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSString, NSURL};
use rune::Tx;

use crate::app::Root;
use crate::settings::{Settings, SettingsPatch, ShortcutAction, ShortcutPreset, Shortcuts};
use crate::system::{self, ScreenAccess, SetupState};

#[derive(Clone, Debug, PartialEq)]
pub struct PresetOutcome {
    pub settings: Settings,
    pub failed: Vec<ShortcutAction>,
}

/// The system side. Every method but `open_screen_recording_settings` may
/// block (child processes, plists) and is called off the UI thread.
pub trait SetupBackend: Send + Sync {
    fn state(&self) -> SetupState;
    /// Prompts for Screen Recording (first time only).
    fn request_screen_access(&self) -> ScreenAccess;
    /// System Settings at Screen Recording, after a denied request. UI thread.
    fn open_screen_recording_settings(&self);
    /// Hands ⇧⌘3/4/5 back to macOS (`true`) or takes them from it.
    fn set_screenshot_shortcuts(&self, enabled: bool) -> Result<(), String>;
    fn set_launch_at_login(&self, enabled: bool);
    fn open_login_items(&self);
    /// The shortcuts a preset reports as failed, given those that did not
    /// register.
    fn preset_failures(&self, unregistered: Vec<ShortcutAction>) -> Vec<ShortcutAction> {
        unregistered
    }
}

/// The setup state as a window shows it. Blank until the first probe
/// answers; that answer waits for the window's `poll` to [`Shown::land`] it,
/// so the window's body can make an entrance. Later answers show at once.
#[derive(Default)]
pub struct Shown {
    state: Option<SetupState>,
    arrived: Option<SetupState>,
}

impl Shown {
    /// What a preview shows from its first frame.
    pub fn now(state: SetupState) -> Self {
        Self {
            state: Some(state),
            arrived: None,
        }
    }

    /// `None` until the first answer has landed.
    pub fn get(&self) -> Option<&SetupState> {
        self.state.as_ref()
    }

    /// Takes a probe's answer: what [`state`] and the others hand `then`.
    pub fn set(&mut self, state: SetupState) {
        if self.state.is_none() {
            self.arrived = Some(state);
        } else {
            self.state = Some(state);
        }
    }

    /// Shows the first answer. `true` when it did: the window's `poll` then
    /// calls `tx.animated()`.
    pub fn land(&mut self) -> bool {
        match self.arrived.take() {
            Some(state) => {
                self.state = Some(state);
                true
            }
            None => false,
        }
    }
}

/// The current setup state.
pub fn state(root: &Root, then: impl FnOnce(&mut Root, SetupState, &mut Tx) + Send + 'static) {
    let backend = root.setup.clone();
    root.spawn("setup-state", move || backend.state(), then);
}

/// Prompts for Screen Recording (first time only), opens System Settings if
/// still denied, then reports the new state.
pub fn request_screen_access(
    root: &Root,
    then: impl FnOnce(&mut Root, SetupState, &mut Tx) + Send + 'static,
) {
    let backend = root.setup.clone();
    root.spawn(
        "screen-access",
        move || backend.request_screen_access(),
        move |root, access, _| {
            if access == ScreenAccess::Denied {
                root.setup.open_screen_recording_settings();
            }
            state(root, then);
        },
    );
}

/// Hands ⇧⌘3/4/5 to ss ("system") or back to macOS ("alongside"), saves the
/// preset's shortcuts and registers them.
pub fn apply_preset(
    root: &Root,
    preset: ShortcutPreset,
    then: impl FnOnce(&mut Root, Result<PresetOutcome, String>, &mut Tx) + Send + 'static,
) {
    // macOS must release ⇧⌘3/4/5 before ss can claim them, and get them back otherwise.
    let enabled = preset == ShortcutPreset::Alongside;
    let backend = root.setup.clone();
    root.spawn(
        "shortcut-preset",
        move || backend.set_screenshot_shortcuts(enabled),
        move |root, toggled, tx| {
            let outcome = toggled.map(|()| save_preset(root, preset));
            then(root, outcome, tx);
        },
    );
}

pub fn set_launch_at_login(
    root: &Root,
    enabled: bool,
    then: impl FnOnce(&mut Root, SetupState, &mut Tx) + Send + 'static,
) {
    let backend = root.setup.clone();
    root.spawn(
        "launch-at-login",
        move || {
            backend.set_launch_at_login(enabled);
            backend.state()
        },
        then,
    );
}

pub fn open_login_items(root: &Root) {
    let backend = root.setup.clone();
    root.spawn(
        "login-items",
        move || backend.open_login_items(),
        |_, (), _| {},
    );
}

/// Saves `shortcuts` and registers them. Returns the actions that failed.
/// Saving the shortcuts already in use registers them again, so it is also
/// how a shortcut that failed is tried once more.
pub fn save_shortcuts(root: &mut Root, shortcuts: Shortcuts) -> Vec<ShortcutAction> {
    let unchanged = root.settings().shortcuts == shortcuts;
    let result = root.update_settings(SettingsPatch {
        shortcuts: Some(shortcuts),
        ..SettingsPatch::default()
    });
    if let Err(error) = result {
        tracing::error!(%error, "could not save shortcuts");
    }
    if unchanged {
        // `update_settings` only registers what changed.
        return root.register_shortcuts();
    }
    root.failed_shortcuts()
}

/// Presets have no window-capture key, so one the user recorded is kept.
fn preset_shortcuts(preset: ShortcutPreset, current: &Shortcuts) -> Shortcuts {
    Shortcuts {
        capture_window: current.capture_window.clone(),
        ..preset.shortcuts()
    }
}

fn save_preset(root: &mut Root, preset: ShortcutPreset) -> PresetOutcome {
    let shortcuts = preset_shortcuts(preset, &root.settings().shortcuts);
    let unregistered = save_shortcuts(root, shortcuts);
    PresetOutcome {
        settings: root.settings().clone(),
        failed: root.setup.preset_failures(unregistered),
    }
}

/// Releases global shortcuts while Settings records a new one.
pub fn pause_hotkeys(root: &mut Root, paused: bool) {
    root.pause_hotkeys(paused);
}

/// The real backend.
pub struct SystemSetup;

impl SetupBackend for SystemSetup {
    fn state(&self) -> SetupState {
        system::setup_state()
    }

    fn request_screen_access(&self) -> ScreenAccess {
        system::request_screen_access()
    }

    fn open_screen_recording_settings(&self) {
        if let Some(url) =
            NSURL::URLWithString(&NSString::from_str(system::SCREEN_RECORDING_SETTINGS))
        {
            NSWorkspace::sharedWorkspace().openURL(&url);
        }
    }

    fn set_screenshot_shortcuts(&self, enabled: bool) -> Result<(), String> {
        system::set_screenshot_shortcuts(enabled)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    fn set_launch_at_login(&self, enabled: bool) {
        if system::is_bundled()
            && let Err(error) = crate::login_item::set_enabled(enabled)
        {
            tracing::warn!(%error, enabled, "could not change launch at login");
        }
    }

    fn open_login_items(&self) {
        crate::login_item::open_settings();
    }
}

/// A backend for tests and `ss preview`: fixed state, no system changes.
/// Presets are saved to settings and report `failed`.
pub struct FakeSetup {
    state: Mutex<SetupState>,
    pub failed: Vec<ShortcutAction>,
}

impl FakeSetup {
    pub fn new(screen_access: ScreenAccess) -> Self {
        Self {
            state: Mutex::new(SetupState {
                screen_access,
                system_screenshot_shortcuts: true,
                launch_at_login: system::LaunchAtLogin::default(),
                permission_host: Some("T3 Code".into()),
            }),
            failed: Vec::new(),
        }
    }

    /// Changes what the fake reports from now on.
    #[cfg(test)]
    pub fn set(&self, change: impl FnOnce(&mut SetupState)) {
        change(&mut self.lock());
    }

    fn lock(&self) -> MutexGuard<'_, SetupState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl SetupBackend for FakeSetup {
    fn state(&self) -> SetupState {
        self.lock().clone()
    }

    fn request_screen_access(&self) -> ScreenAccess {
        self.lock().screen_access
    }

    fn open_screen_recording_settings(&self) {}

    fn set_screenshot_shortcuts(&self, enabled: bool) -> Result<(), String> {
        self.lock().system_screenshot_shortcuts = enabled;
        Ok(())
    }

    fn set_launch_at_login(&self, enabled: bool) {
        let mut state = self.lock();
        if state.launch_at_login.available {
            state.launch_at_login.enabled = enabled;
        }
    }

    fn open_login_items(&self) {}

    fn preset_failures(&self, _: Vec<ShortcutAction>) -> Vec<ShortcutAction> {
        self.failed.clone()
    }
}

/// What `Root` holds.
pub type Setup = Arc<dyn SetupBackend>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test::{self, settle};

    #[test]
    fn presets_keep_a_recorded_window_shortcut() {
        let mut current = ShortcutPreset::Alongside.shortcuts();
        current.set(ShortcutAction::CaptureWindow, "Control+Shift+W");
        current.set(ShortcutAction::CaptureArea, "F6");
        let shortcuts = preset_shortcuts(ShortcutPreset::System, &current);
        assert_eq!(
            shortcuts,
            Shortcuts {
                capture_window: "Control+Shift+W".into(),
                ..ShortcutPreset::System.shortcuts()
            }
        );
    }

    #[test]
    fn a_preset_is_saved_and_reports_the_fake_failures() {
        let mut fake = FakeSetup::new(ScreenAccess::Granted);
        fake.failed = vec![ShortcutAction::CaptureScreen];
        let fake = Arc::new(fake);
        let mut fixture = test::Fixture::new();
        fixture.setup = fake.clone();
        let mut runtime = fixture.runtime();

        runtime.update(|root, _| {
            apply_preset(root, ShortcutPreset::System, |root, outcome, _| {
                root.test_notes
                    .push(format!("{:?}", outcome.unwrap().failed));
            });
        });
        settle(&mut runtime);

        assert_eq!(runtime.state.test_notes, ["[CaptureScreen]"]);
        assert_eq!(
            runtime.state.settings().shortcuts,
            ShortcutPreset::System.shortcuts()
        );
        // "system" takes ⇧⌘3/4/5 from macOS.
        assert!(!fake.state().system_screenshot_shortcuts);
        assert_eq!(
            crate::settings::read(&runtime.state.paths.settings_file)
                .settings
                .shortcuts,
            ShortcutPreset::System.shortcuts()
        );
    }

    #[test]
    fn a_denied_request_reports_the_state_afterwards() {
        let mut runtime = test::Fixture::new().runtime();
        runtime.update(|root, _| {
            request_screen_access(root, |root, state, _| {
                root.test_notes.push(state.screen_access.as_str().into());
            });
        });
        settle(&mut runtime);
        assert_eq!(runtime.state.test_notes, ["denied"]);
    }
}

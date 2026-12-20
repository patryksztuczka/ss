//! The Rune app. One `App<Root>` runs for the whole process: no primary
//! window, accessory (no Dock icon) and alive with no window open. Every
//! window is a `SharedWindowSpec<Root>` over [`Root`], the one shared state,
//! which Rune hands to views (`&Root`) and handlers (`&mut Root`) on the UI
//! thread. Anything off that thread comes back through `AppHandle::update`:
//! blocking work with [`Root::spawn`], native callbacks with
//! [`ActionSender`].

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use color_eyre::eyre::{Result, WrapErr};
use rune::{App, AppHandle, AppSpec, Cx, El, Key, KeyEvent, Tx, el};

use crate::actions::{Action, ActionSender, Captures};
use crate::capture_store::CaptureStore;
use crate::hotkeys::Hotkeys;
use crate::paths::Paths;
use crate::settings::model::SettingsModel;
use crate::settings::{Settings, SettingsPatch, ShortcutAction};
use crate::setup::{Setup, SystemSetup};
use crate::shell::{Shell, SystemShell};
use crate::updater::model::Updater;
use crate::windows::Windows;

/// What a `Root` is built from: the real system for the app, fakes for tests
/// and `ss preview`.
pub struct Parts {
    pub paths: Paths,
    pub setup: Setup,
    pub shell: Rc<dyn Shell>,
    pub updater: Updater,
}

impl Parts {
    pub fn system(paths: Paths) -> Self {
        Self {
            updater: Updater::new(paths.updates.clone()),
            paths,
            setup: Arc::new(SystemSetup),
            shell: Rc::new(SystemShell),
        }
    }
}

/// The app's state. UI thread only.
pub struct Root {
    /// Queues work for the UI thread from anywhere.
    pub app: AppHandle<Root>,
    pub paths: Paths,
    settings: SettingsModel,
    pub updater: Updater,
    pub captures: Captures,
    /// The system side of Settings and the setup guide; see `setup`.
    pub setup: Setup,
    /// The clipboard, Finder, links and notifications.
    pub shell: Rc<dyn Shell>,
    /// `None` until [`Root::start`], and in tests and previews.
    hotkeys: Option<Hotkeys>,
    pub windows: Windows,
    jobs: Arc<AtomicUsize>,
    shut_down: bool,
    /// What [`Root::pause_hotkeys`] was last told: tests have no hotkeys.
    #[cfg(test)]
    hotkeys_paused: bool,
    /// Where test callbacks leave what they saw.
    #[cfg(test)]
    pub test_notes: Vec<String>,
    #[cfg(test)]
    test_data: Option<tempfile::TempDir>,
}

/// One piece of work off the UI thread, counted until its result is in.
pub struct Job(Arc<AtomicUsize>);

impl Drop for Job {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Root {
    pub fn new(app: AppHandle<Root>, parts: Parts) -> Result<Self> {
        let store = CaptureStore::open(parts.paths.captures.clone())
            .wrap_err_with(|| format!("could not open {}", parts.paths.captures.display()))?;
        Ok(Self {
            app,
            settings: SettingsModel::load(parts.paths.settings_file.clone()),
            paths: parts.paths,
            updater: parts.updater,
            captures: Captures::new(store),
            setup: parts.setup,
            shell: parts.shell,
            hotkeys: None,
            windows: Windows::default(),
            jobs: Arc::default(),
            shut_down: false,
            #[cfg(test)]
            hotkeys_paused: false,
            #[cfg(test)]
            test_notes: Vec::new(),
            #[cfg(test)]
            test_data: None,
        })
    }

    pub fn settings(&self) -> &Settings {
        self.settings.settings()
    }

    /// The one way settings change: applies and saves the patch, then
    /// registers changed shortcuts and rebuilds the tray menu. The new value
    /// stays even if the write fails.
    pub fn update_settings(&mut self, patch: SettingsPatch) -> Result<()> {
        let saved = self.settings.update(patch);
        let shortcuts = &self.settings.settings().shortcuts;
        let changed = self
            .hotkeys
            .as_ref()
            .is_none_or(|hotkeys| hotkeys.shortcuts() != shortcuts);
        if changed {
            if let Some(hotkeys) = &mut self.hotkeys {
                hotkeys.apply(shortcuts);
            }
            crate::tray::update_menu(shortcuts);
        }
        saved
    }

    /// Registers the current shortcuts again and returns the actions that
    /// failed: one that was in use elsewhere may be free by now.
    pub fn register_shortcuts(&mut self) -> Vec<ShortcutAction> {
        let shortcuts = &self.settings.settings().shortcuts;
        match &mut self.hotkeys {
            Some(hotkeys) => hotkeys.apply(shortcuts),
            None => Vec::new(),
        }
    }

    /// The shortcuts that could not be registered (in use elsewhere).
    pub fn failed_shortcuts(&self) -> Vec<ShortcutAction> {
        self.hotkeys
            .as_ref()
            .map(|hotkeys| hotkeys.failed().to_vec())
            .unwrap_or_default()
    }

    /// Releases global shortcuts while Settings records a new one.
    pub fn pause_hotkeys(&mut self, paused: bool) {
        if let Some(hotkeys) = &mut self.hotkeys {
            hotkeys.pause(paused);
        }
        #[cfg(test)]
        {
            self.hotkeys_paused = paused;
        }
    }

    #[cfg(test)]
    pub fn hotkeys_paused(&self) -> bool {
        self.hotkeys_paused
    }

    /// Runs blocking `work` off the UI thread, then `then` with its result
    /// back on it. Everything that blocks (child processes, OCR, image work,
    /// plists) goes through here.
    pub fn spawn<T: Send + 'static>(
        &self,
        name: &'static str,
        work: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut Root, T, &mut Tx) + Send + 'static,
    ) {
        let app = self.app.clone();
        let job = self.job();
        let spawned = rune::task::spawn(name, move || {
            let value = work();
            app.update(move |root, tx| {
                then(root, value, tx);
                drop(job);
            });
        });
        if let Err(error) = spawned {
            tracing::error!(%error, name, "could not start background work");
        }
    }

    /// [`Root::spawn`] for work whose result nobody waits for.
    pub fn background(&self, name: &'static str, work: impl FnOnce() + Send + 'static) {
        let job = self.job();
        let spawned = rune::task::spawn(name, move || {
            work();
            drop(job);
        });
        if let Err(error) = spawned {
            tracing::error!(%error, name, "could not start background work");
        }
    }

    /// Runs `then` on the UI thread after `delay`.
    pub fn after(
        &self,
        name: &'static str,
        delay: Duration,
        then: impl FnOnce(&mut Root, &mut Tx) + Send + 'static,
    ) {
        let app = self.app.clone();
        if let Err(error) = rune::task::spawn_after(name, delay, move || app.update(then)) {
            tracing::error!(%error, name, "could not start a timer");
        }
    }

    /// Counts work in flight; drop the [`Job`] when its result has landed.
    pub fn job(&self) -> Job {
        self.jobs.fetch_add(1, Ordering::AcqRel);
        Job(self.jobs.clone())
    }

    /// Work started with [`Root::spawn`] whose result has not landed yet.
    #[cfg(test)]
    pub fn jobs(&self) -> usize {
        self.jobs.load(Ordering::Acquire)
    }

    /// The native side of the running app: global shortcuts, the menu bar
    /// item, update polling and, the first time, the setup guide. Tests and
    /// previews never call it.
    fn start(&mut self, tx: &mut Tx) {
        let actions = ActionSender::new(self.app.clone());
        let shortcuts = self.settings().shortcuts.clone();
        let hotkey_actions = actions.clone();
        match Hotkeys::install(move |action, edge| {
            if let Some(action) = Action::for_shortcut(action, edge) {
                hotkey_actions.send(action);
            }
        }) {
            Ok(mut hotkeys) => {
                hotkeys.apply(&shortcuts);
                self.hotkeys = Some(hotkeys);
            }
            Err(error) => tracing::error!(%error, "could not install global shortcuts"),
        }
        match crate::tray::install(actions, &shortcuts) {
            Ok(()) => tracing::info!("menu bar item installed"),
            Err(error) => tracing::error!(%error, "could not install the menu bar item"),
        }
        crate::updater::model::start(self);
        tracing::info!(data = %self.paths.data.display(), "ss started");
        if !self.settings().onboarded {
            crate::windows::onboarding::open_or_focus(self, tx);
        }
    }

    /// Everything a quit owes, once: finishes a recording (synchronously, at
    /// most 5 s + 2 s), releases global shortcuts, removes the menu bar item
    /// and installs a waiting update. Rune's `on_quit` calls it for quits ss
    /// did not start (logout, an Apple Event).
    pub fn shut_down(&mut self) {
        if std::mem::replace(&mut self.shut_down, true) {
            return;
        }
        self.captures.stop_recording_blocking();
        if let Some(hotkeys) = &mut self.hotkeys {
            hotkeys.unregister_all();
        }
        crate::tray::remove();
        self.updater.install_on_quit();
        tracing::info!("ss quit");
    }

    #[cfg(test)]
    pub fn is_shut_down(&self) -> bool {
        self.shut_down
    }
}

/// Runs the menu bar app until it quits. A live `App::run` ends inside
/// AppKit's terminate, so nothing after it is reached: all shutdown work is
/// in [`Root::shut_down`].
pub fn run(paths: Paths) -> Result<()> {
    let (app, ()) = build(Parts::system(paths), |_| Ok(()))?;
    app.handle().update(|root, tx| root.start(tx));
    // Rune reads no process arguments: ss's CLI is clap's.
    app.args(Vec::new()).run();
    Ok(())
}

/// The app around a new `Root`. `prepare` sees the state before the app
/// runs: `ss preview` sets fixtures and makes its window there.
pub fn build<T>(
    parts: Parts,
    prepare: impl FnOnce(&mut Root) -> Result<T>,
) -> Result<(App<Root>, T)> {
    let spec = AppSpec {
        // One set of fonts for every window.
        families: crate::desktop_ui::FONT_FAMILIES,
        ..AppSpec::without_init("ss", (1.0, 1.0), no_view)
    };
    let app = App::new(spec)
        .windowless()
        .accessory()
        .keep_running()
        .on_quit(|root, _| root.shut_down());
    let mut root = Root::new(app.handle(), parts)?;
    let prepared = prepare(&mut root)?;
    Ok((app.with_state(root), prepared))
}

/// The primary window is never opened.
fn no_view(_: &Root, _: &mut Cx<Root>) -> El {
    el()
}

/// ⌘W closes the window, ⌘Q quits and ⌘H hides ss: an accessory app has no
/// menu bar to do it. Every window's `on_key` ends here (`windows::spec`).
pub fn on_key(root: &mut Root, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = event.mods;
    if mods.shift || mods.alt || mods.ctrl {
        return false;
    }
    match event.key {
        Key::Command('w') => tx.close_window(),
        Key::Command('q') => quit(root, tx),
        Key::Command('h') => tx.hide_app(),
        _ => return false,
    }
    true
}

/// Quits: [`Root::shut_down`], then the process.
pub fn quit(root: &mut Root, tx: &mut Tx) {
    root.shut_down();
    tx.quit();
}

#[cfg(test)]
pub mod test {
    //! `Root` under `App::headless_runtime`: a temp data folder, a fake setup
    //! backend and a shell that only records. No tray, no hotkeys.

    use std::path::Path;
    use std::time::{Duration, Instant};

    use rune::{Env, Runtime};

    use super::*;
    use crate::setup::FakeSetup;
    use crate::shell::FakeShell;
    use crate::system::ScreenAccess;
    use crate::updater::model::Status;

    pub struct Fixture {
        data: tempfile::TempDir,
        pub setup: Setup,
        pub shell: Rc<FakeShell>,
        pub updater: Updater,
    }

    impl Fixture {
        pub fn new() -> Self {
            Self {
                data: tempfile::tempdir().unwrap(),
                setup: Arc::new(FakeSetup::new(ScreenAccess::Denied)),
                shell: Rc::new(FakeShell::default()),
                updater: Updater::fixed(Status::Idle),
            }
        }

        /// The data folder, to write `settings.json` or captures before
        /// [`Fixture::runtime`] loads them.
        pub fn data(&self) -> &Path {
            self.data.path()
        }

        /// The app, headless. The data folder lives as long as it does.
        pub fn runtime(self) -> Runtime<Root> {
            let paths = Paths::new(
                self.data.path().to_owned(),
                &self.data.path().join("Pictures"),
                &self.data.path().join("Movies"),
            );
            let parts = Parts {
                paths,
                setup: self.setup,
                shell: self.shell,
                updater: self.updater,
            };
            let (app, ()) = build(parts, |root| {
                root.test_data = Some(self.data);
                Ok(())
            })
            .unwrap();
            // ss is light only, at Retina scale.
            let mut runtime = app.headless_runtime((320.0, 200.0), Env::new(false, 2.0));
            runtime.frame(0.0);
            runtime
        }
    }

    /// Runs frames until every [`Root::spawn`] has delivered its result.
    pub fn settle(runtime: &mut Runtime<Root>) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            runtime.frame(1.0 / 60.0);
            if runtime.state.jobs() == 0 {
                runtime.frame(1.0 / 60.0);
                return;
            }
            assert!(Instant::now() < deadline, "background work did not finish");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

#[cfg(test)]
mod tests {
    use rune::Shell as ShellRequest;

    use super::test::{Fixture, settle};
    use super::*;
    use crate::settings::{AfterCapture, ShortcutPreset};

    #[test]
    fn work_runs_off_the_ui_thread_and_comes_back_to_it() {
        let mut runtime = Fixture::new().runtime();
        let ui_thread = std::thread::current().id();
        runtime.update(move |root, _| {
            root.spawn(
                "test",
                move || std::thread::current().id() != ui_thread,
                move |root, off_thread, _| {
                    let back = std::thread::current().id() == ui_thread;
                    root.test_notes.push(format!("{off_thread} {back}"));
                },
            );
            assert_eq!(root.jobs(), 1);
        });
        settle(&mut runtime);
        assert_eq!(runtime.state.test_notes, ["true true"]);
        assert_eq!(runtime.state.jobs(), 0);
    }

    #[test]
    fn settings_load_from_the_data_folder_and_save_back() {
        let fixture = Fixture::new();
        let file = fixture.data().join("settings.json");
        let mut stored = Settings::default();
        stored.apply(SettingsPatch {
            shortcuts: Some(ShortcutPreset::System.shortcuts()),
            ..SettingsPatch::default()
        });
        std::fs::write(&file, stored.to_json()).unwrap();

        let mut runtime = fixture.runtime();
        assert_eq!(
            runtime.state.settings().shortcuts,
            ShortcutPreset::System.shortcuts()
        );
        runtime.update(|root, _| {
            root.update_settings(SettingsPatch {
                after_capture: Some(AfterCapture::Nothing),
                ..SettingsPatch::default()
            })
            .unwrap();
        });
        assert_eq!(
            crate::settings::read(&file).settings.after_capture,
            AfterCapture::Nothing
        );
        // No hotkeys in tests, so none failed.
        assert!(runtime.state.failed_shortcuts().is_empty());
    }

    #[test]
    fn quitting_shuts_down_once_and_asks_rune_to_quit() {
        let mut runtime = Fixture::new().runtime();
        runtime.update(|root, tx| crate::actions::perform(Action::Quit, root, tx));
        assert!(runtime.state.is_shut_down());
        assert_eq!(runtime.take_shell_request(), Some(ShellRequest::Quit));
    }

    #[test]
    fn actions_sent_from_another_thread_run_on_the_ui_thread() {
        let mut runtime = Fixture::new().runtime();
        let actions = ActionSender::new(runtime.state.app.clone());
        std::thread::spawn(move || actions.send(Action::Quit))
            .join()
            .unwrap();
        assert!(!runtime.state.is_shut_down());
        runtime.frame(1.0 / 60.0);
        assert!(runtime.state.is_shut_down());
    }
}

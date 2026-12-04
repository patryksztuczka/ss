//! The GPUI side of the updater: one shared entity that the tray and the
//! Settings window observe. It owns the polling task and the staged update;
//! every check runs on the background executor through [`super::check`].

use std::path::PathBuf;

use gpui::{App, AppContext, AsyncApp, Context, Entity, Global, Task, WeakEntity};

use super::install::{self, Staged};
use super::{CHECK_INTERVAL, Method, Outcome, RELEASES_URL, STARTUP_DELAY};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Status {
    /// This build never checks; the reason is for Settings.
    Off(&'static str),
    /// Waiting for the first check.
    Idle,
    Checking,
    /// `checked` is the local time of day, e.g. "14:05".
    UpToDate {
        checked: String,
    },
    Ready {
        version: String,
    },
    Download {
        version: String,
        url: String,
    },
    Failed {
        error: String,
    },
}

/// What the Settings row's button does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Offer {
    Check,
    Restart,
    Download,
}

/// What the tray menu offers above its captures.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MenuOffer {
    Restart,
    Download,
}

impl Status {
    /// `None` when this build never checks.
    pub fn offer(&self) -> Option<Offer> {
        match self {
            Self::Off(_) => None,
            Self::Ready { .. } => Some(Offer::Restart),
            Self::Download { .. } => Some(Offer::Download),
            Self::Idle | Self::Checking | Self::UpToDate { .. } | Self::Failed { .. } => {
                Some(Offer::Check)
            }
        }
    }

    pub fn menu_offer(&self) -> Option<MenuOffer> {
        match self.offer()? {
            Offer::Restart => Some(MenuOffer::Restart),
            Offer::Download => Some(MenuOffer::Download),
            Offer::Check => None,
        }
    }

    /// The Settings row's second line.
    pub fn description(&self) -> String {
        match self {
            Self::Off(reason) => (*reason).to_owned(),
            Self::Idle => "Checks for updates every hour.".to_owned(),
            Self::Checking => "Checking for updates…".to_owned(),
            Self::UpToDate { checked } => format!("Up to date. Checked at {checked}."),
            Self::Ready { version } => format!("ss {version} is ready. Restart to update."),
            Self::Download { version, .. } => {
                format!("ss {version} is available. Download it to update.")
            }
            Self::Failed { error } => format!("Couldn't check for updates: {error}"),
        }
    }
}

pub struct Updater {
    status: Status,
    method: Option<Method>,
    staged: Option<Staged>,
    checking: bool,
    updates_dir: PathBuf,
    _poll: Option<Task<()>>,
}

struct GlobalUpdater(Entity<Updater>);

impl Global for GlobalUpdater {}

impl Updater {
    /// Installs the global entity and starts polling: works out the install
    /// method, sweeps what an earlier update left beside `ss.app`, then
    /// checks after [`STARTUP_DELAY`] and every [`CHECK_INTERVAL`].
    pub fn init(updates_dir: PathBuf, cx: &mut App) -> Entity<Self> {
        let entity = cx.new(|cx| {
            let poll = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                let method = cx
                    .background_spawn(async {
                        let method = super::method();
                        if let Some(bundle) = method.bundle() {
                            install::remove_beside(bundle, None);
                        }
                        method
                    })
                    .await;
                tracing::info!(?method, "updater");
                let on = !matches!(method, Method::Off(_));
                let applied = this.update(cx, |this, cx| {
                    if let Method::Off(reason) = method {
                        this.status = Status::Off(reason);
                    }
                    this.method = Some(method);
                    cx.notify();
                });
                if applied.is_err() || !on {
                    return;
                }
                cx.background_executor().timer(STARTUP_DELAY).await;
                loop {
                    if this.update(cx, |this, cx| this.check_now(cx)).is_err() {
                        return;
                    }
                    cx.background_executor().timer(CHECK_INTERVAL).await;
                }
            });
            Self::new(Status::Idle, updates_dir, Some(poll))
        });
        cx.set_global(GlobalUpdater(entity.clone()));
        entity
    }

    /// For previews and tests: a fixed status, no polling or checks.
    pub fn install_fixed(status: Status, cx: &mut App) -> Entity<Self> {
        let entity = cx.new(|_| Self::new(status, PathBuf::new(), None));
        cx.set_global(GlobalUpdater(entity.clone()));
        entity
    }

    fn new(status: Status, updates_dir: PathBuf, poll: Option<Task<()>>) -> Self {
        Self {
            status,
            method: None,
            staged: None,
            checking: false,
            updates_dir,
            _poll: poll,
        }
    }

    pub fn try_global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<GlobalUpdater>()
            .map(|global| global.0.clone())
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    /// Starts a check unless one is running or this build never checks.
    pub fn check_now(&mut self, cx: &mut Context<Self>) {
        let Some(method) = self.method.clone() else {
            return;
        };
        if self.checking || matches!(method, Method::Off(_)) {
            return;
        }
        self.checking = true;
        // An offer stays visible while a later check runs.
        if self.status.menu_offer().is_none() {
            self.status = Status::Checking;
        }
        cx.notify();
        let updates_dir = self.updates_dir.clone();
        let staged = self.staged.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let result = cx
                .background_spawn(
                    async move { super::check(&method, &updates_dir, staged.as_ref()) },
                )
                .await;
            let _ = this.update(cx, |this, cx| this.finish_check(result, cx));
        })
        .detach();
    }

    fn finish_check(&mut self, result: color_eyre::Result<Outcome>, cx: &mut Context<Self>) {
        self.checking = false;
        match result {
            Ok(Outcome::UpToDate) => {
                // The channel went back to the running version.
                if let Some(staged) = self.staged.take() {
                    cx.background_spawn(async move { install::discard(&staged) })
                        .detach();
                }
                self.status = Status::UpToDate {
                    checked: jiff::Zoned::now().strftime("%H:%M").to_string(),
                };
            }
            Ok(Outcome::Ready(staged)) => {
                if self.staged.as_ref() != Some(&staged) {
                    // A newer release replaces the one that was waiting.
                    let keep = staged.update.parent().map(PathBuf::from);
                    let installed = staged.installed.clone();
                    cx.background_spawn(async move {
                        install::remove_beside(&installed, keep.as_deref())
                    })
                    .detach();
                }
                self.status = Status::Ready {
                    version: staged.version.clone(),
                };
                self.staged = Some(staged);
            }
            Ok(Outcome::Download { version, url }) => {
                self.status = Status::Download { version, url };
            }
            Err(error) => {
                tracing::warn!(error = %format!("{error:#}"), "update check failed");
                if self.status.menu_offer().is_none() {
                    self.status = Status::Failed {
                        error: short_error(&format!("{error:#}")),
                    };
                }
            }
        }
        cx.notify();
    }

    /// Swaps in the waiting update and quits; a helper opens the new
    /// `ss.app` once this process has exited. If macOS refuses the swap, the
    /// release page is offered instead.
    pub fn restart_to_update(cx: &mut App) {
        let Some(entity) = Self::try_global(cx) else {
            return;
        };
        let Some(staged) = entity.update(cx, |this, _| this.staged.take()) else {
            return;
        };
        match install::restart_into(&staged) {
            Ok(()) => {
                tracing::info!(version = %staged.version, "restarting into the update");
                crate::app::quit(cx);
            }
            Err(error) => {
                tracing::error!(error = %format!("{error:#}"), "could not install the update");
                install::discard(&staged);
                entity.update(cx, |this, cx| {
                    this.status = Status::Download {
                        version: staged.version,
                        url: RELEASES_URL.to_owned(),
                    };
                    cx.notify();
                });
            }
        }
    }

    /// Opens the DMG (or release page) of a [`Status::Download`].
    pub fn download_url(cx: &App) -> Option<String> {
        match Self::try_global(cx)?.read(cx).status() {
            Status::Download { url, .. } => Some(url.clone()),
            _ => None,
        }
    }

    /// Quitting with an update waiting installs it for the next launch.
    pub fn install_on_quit(cx: &mut App) {
        let Some(entity) = Self::try_global(cx) else {
            return;
        };
        if let Some(staged) = entity.update(cx, |this, _| this.staged.take()) {
            match install::swap(&staged) {
                Ok(()) => tracing::info!(version = %staged.version, "installed the update at quit"),
                Err(error) => {
                    tracing::warn!(error = %format!("{error:#}"), "could not install the update at quit");
                }
            }
        }
    }
}

/// The first line, short enough for a Settings row.
fn short_error(error: &str) -> String {
    let line = error.lines().next().unwrap_or_default().trim();
    let mut text: String = line.chars().take(120).collect();
    if line.chars().count() > 120 {
        text.push('…');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_waiting_or_downloadable_update_is_offered_in_the_menu() {
        assert_eq!(
            Status::Ready {
                version: "0.2.0".into()
            }
            .menu_offer(),
            Some(MenuOffer::Restart)
        );
        assert_eq!(
            Status::Download {
                version: "0.2.0".into(),
                url: "https://example.com".into()
            }
            .menu_offer(),
            Some(MenuOffer::Download)
        );
        assert_eq!(Status::Off(super::super::OFF_UNSIGNED).offer(), None);
        for status in [
            Status::Off(super::super::OFF_UNSIGNED),
            Status::Idle,
            Status::Checking,
            Status::UpToDate {
                checked: "14:05".into(),
            },
            Status::Failed {
                error: "offline".into(),
            },
        ] {
            assert_eq!(status.menu_offer(), None, "{status:?}");
            if !matches!(status, Status::Off(_)) {
                assert_eq!(status.offer(), Some(Offer::Check), "{status:?}");
            }
        }
    }

    #[test]
    fn descriptions_read_as_one_line_of_copy() {
        assert_eq!(
            Status::UpToDate {
                checked: "14:05".into()
            }
            .description(),
            "Up to date. Checked at 14:05."
        );
        assert_eq!(
            Status::Ready {
                version: "0.2.0".into()
            }
            .description(),
            "ss 0.2.0 is ready. Restart to update."
        );
        assert_eq!(
            Status::Off(super::super::OFF_UNSIGNED).description(),
            "Off in development builds."
        );
    }

    #[test]
    fn errors_are_shortened_to_their_first_line() {
        assert_eq!(short_error("offline\n\nLocation: x"), "offline");
        let long = "x".repeat(200);
        assert_eq!(short_error(&long).chars().count(), 121);
    }
}

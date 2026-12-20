//! The updater's state in `Root`, which the tray and the Settings window
//! show. Every check runs off the UI thread through [`super::check`]; the
//! functions here start them and take their results.

use std::path::PathBuf;
use std::time::Duration;

use rune::Tx;

use super::install::{self, Staged};
use super::{CHECK_INTERVAL, Method, Outcome, RELEASES_URL, STARTUP_DELAY};
use crate::app::Root;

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
}

impl Updater {
    /// Idle until [`start`].
    pub fn new(updates_dir: PathBuf) -> Self {
        Self {
            status: Status::Idle,
            method: None,
            staged: None,
            checking: false,
            updates_dir,
        }
    }

    /// For previews and tests: a fixed status, no polling or checks.
    pub fn fixed(status: Status) -> Self {
        Self {
            status,
            ..Self::new(PathBuf::new())
        }
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    /// The DMG (or release page) of a [`Status::Download`].
    pub fn download_url(&self) -> Option<String> {
        match &self.status {
            Status::Download { url, .. } => Some(url.clone()),
            _ => None,
        }
    }

    /// Quitting with an update waiting installs it for the next launch.
    pub fn install_on_quit(&mut self) {
        if let Some(staged) = self.staged.take() {
            match install::swap(&staged) {
                Ok(()) => tracing::info!(version = %staged.version, "installed the update at quit"),
                Err(error) => {
                    tracing::warn!(error = %format!("{error:#}"), "could not install the update at quit");
                }
            }
        }
    }

    fn set_status(&mut self, status: Status) {
        self.status = status;
        crate::tray::set_update_offer(self.status.menu_offer());
    }
}

/// Starts polling: works out the install method, sweeps what an earlier
/// update left beside `ss.app`, then checks after [`STARTUP_DELAY`] and every
/// [`CHECK_INTERVAL`].
pub fn start(root: &Root) {
    root.spawn(
        "updater-method",
        || {
            let method = super::method();
            if let Some(bundle) = method.bundle() {
                install::remove_beside(bundle, None);
            }
            method
        },
        |root, method, _| {
            tracing::info!(?method, "updater");
            let on = !matches!(method, Method::Off(_));
            if let Method::Off(reason) = method {
                root.updater.set_status(Status::Off(reason));
            }
            root.updater.method = Some(method);
            if on {
                check_after(root, STARTUP_DELAY);
            }
        },
    );
}

fn check_after(root: &Root, delay: Duration) {
    root.after("updater-poll", delay, |root, _| {
        check_now(root);
        check_after(root, CHECK_INTERVAL);
    });
}

/// Starts a check unless one is running or this build never checks.
pub fn check_now(root: &mut Root) {
    let updater = &mut root.updater;
    let Some(method) = updater.method.clone() else {
        return;
    };
    if updater.checking || matches!(method, Method::Off(_)) {
        return;
    }
    updater.checking = true;
    // An offer stays visible while a later check runs.
    if updater.status.menu_offer().is_none() {
        updater.set_status(Status::Checking);
    }
    let updates_dir = updater.updates_dir.clone();
    let staged = updater.staged.clone();
    root.spawn(
        "update-check",
        move || super::check(&method, &updates_dir, staged.as_ref()),
        |root, result, _| finish_check(root, result),
    );
}

fn finish_check(root: &mut Root, result: color_eyre::Result<Outcome>) {
    root.updater.checking = false;
    match result {
        Ok(Outcome::UpToDate) => {
            // The channel went back to the running version.
            if let Some(staged) = root.updater.staged.take() {
                root.background("update-discard", move || install::discard(&staged));
            }
            root.updater.set_status(Status::UpToDate {
                checked: jiff::Zoned::now().strftime("%H:%M").to_string(),
            });
        }
        Ok(Outcome::Ready(staged)) => {
            if root.updater.staged.as_ref() != Some(&staged) {
                // A newer release replaces the one that was waiting.
                let keep = staged.update.parent().map(PathBuf::from);
                let installed = staged.installed.clone();
                root.background("update-sweep", move || {
                    install::remove_beside(&installed, keep.as_deref())
                });
            }
            root.updater.set_status(Status::Ready {
                version: staged.version.clone(),
            });
            root.updater.staged = Some(staged);
        }
        Ok(Outcome::Download { version, url }) => {
            root.updater.set_status(Status::Download { version, url });
        }
        Err(error) => {
            tracing::warn!(error = %format!("{error:#}"), "update check failed");
            if root.updater.status.menu_offer().is_none() {
                root.updater.set_status(Status::Failed {
                    error: short_error(&format!("{error:#}")),
                });
            }
        }
    }
}

/// Swaps in the waiting update and quits; a helper opens the new `ss.app`
/// once this process has exited. If macOS refuses the swap, the release
/// page is offered instead.
pub fn restart_to_update(root: &mut Root, tx: &mut Tx) {
    let Some(staged) = root.updater.staged.take() else {
        return;
    };
    match install::restart_into(&staged) {
        Ok(()) => {
            tracing::info!(version = %staged.version, "restarting into the update");
            crate::app::quit(root, tx);
        }
        Err(error) => {
            tracing::error!(error = %format!("{error:#}"), "could not install the update");
            install::discard(&staged);
            root.updater.set_status(Status::Download {
                version: staged.version,
                url: RELEASES_URL.to_owned(),
            });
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

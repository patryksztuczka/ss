//! ss's in-app updater, after HEX's (`anomalyco/hex`, `src/updater.rs`). One
//! worker polls the stable manifest on GitHub Releases 10 seconds after
//! launch, then hourly or on Check for Updates, decides with
//! [`manifest::decide`], and for an install that can replace itself
//! downloads the ZIP, checks its size and SHA-256, unpacks it beside
//! `ss.app` and checks its code signature against [`REQUIREMENT`] (ss's own
//! signing certificate), then holds it until Restart to Update or quit.
//! Checks continue while an update waits, so a newer release replaces it.
//! Versions are display text and never compared. Manifests are not signed:
//! HTTPS, the SHA-256 and the code signature are the integrity checks.
//!
//! Only release builds check: a bundle signed with the release certificate.
//! `cargo run` and ad-hoc `scripts/bundle.sh` builds never do.
//!
//! [`manifest`], [`install`] and this file are blocking and Rune-free;
//! [`model`] is the updater's state in `Root`, which the tray and Settings
//! show.

pub mod install;
pub mod manifest;
pub mod model;
mod transport;

use std::path::{Path, PathBuf};
use std::time::Duration;

use color_eyre::eyre::{Result, bail};

use self::install::Staged;
use self::manifest::Decision;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// `codesign -R` for an update (and for this build to check at all): the
/// bundle id and the SHA-1 of the certificate made by
/// `scripts/signing-cert.sh`.
pub const REQUIREMENT: &str = include_str!("../resources/update-requirement.txt");
/// The Latest GitHub release's `stable.json` (`scripts/manifest.sh`).
pub const MANIFEST_URL: &str =
    "https://github.com/patryksztuczka/ss/releases/latest/download/stable.json";
/// Where ss sends the user when it cannot replace itself after all.
pub const RELEASES_URL: &str = "https://github.com/patryksztuczka/ss/releases/latest";
/// An HTTPS manifest URL to test against instead of [`MANIFEST_URL`].
pub const MANIFEST_URL_ENV: &str = "SS_UPDATE_MANIFEST_URL";
pub const STARTUP_DELAY: Duration = Duration::from_secs(10);
pub const CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// How this copy of ss updates.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Method {
    /// A release `ss.app` this user can replace.
    InPlace { bundle: PathBuf },
    /// A release `ss.app` in a read-only or translocated location: it links
    /// to the DMG instead of escalating.
    DownloadOnly { bundle: PathBuf },
    /// Never checks; the reason is shown in Settings.
    Off(&'static str),
}

impl Method {
    pub fn bundle(&self) -> Option<&Path> {
        match self {
            Self::InPlace { bundle } | Self::DownloadOnly { bundle } => Some(bundle),
            Self::Off(_) => None,
        }
    }
}

pub const OFF_OUTSIDE_BUNDLE: &str = "Off when ss runs outside ss.app.";
pub const OFF_UNSIGNED: &str = "Off in development builds.";

/// Decides from the running executable. Runs `codesign`: blocking.
pub fn method() -> Method {
    let Some(bundle) = install::installed_bundle() else {
        return Method::Off(OFF_OUTSIDE_BUNDLE);
    };
    if let Err(error) = install::satisfies(&bundle, REQUIREMENT) {
        tracing::info!(%error, "updates are off");
        return Method::Off(OFF_UNSIGNED);
    }
    if install::replaceable(&bundle) {
        Method::InPlace { bundle }
    } else {
        Method::DownloadOnly { bundle }
    }
}

/// What one check found.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Outcome {
    UpToDate,
    /// Verified and waiting beside `ss.app`.
    Ready(Staged),
    Download {
        version: String,
        url: String,
    },
}

/// One check: the manifest, and for an install in place the download and
/// staging of a release other than the running one. `staged` is the update
/// already waiting, which is reused when it is still the release. Blocking.
pub fn check(method: &Method, updates_dir: &Path, staged: Option<&Staged>) -> Result<Outcome> {
    let (bundle, in_place) = match method {
        Method::InPlace { bundle } => (bundle, true),
        Method::DownloadOnly { bundle } => (bundle, false),
        Method::Off(reason) => bail!("updates are off: {reason}"),
    };
    let user_agent = transport::user_agent(VERSION);
    let text = transport::fetch_manifest(&manifest_url(), &user_agent)?;
    match manifest::decide(&text, VERSION, in_place) {
        Decision::Reject(reason) => bail!("the update manifest was rejected ({reason})"),
        Decision::UpToDate => Ok(Outcome::UpToDate),
        Decision::Download { version, url } => Ok(Outcome::Download { version, url }),
        Decision::Install { version, target } => {
            if let Some(staged) = staged.filter(|staged| staged.version == version) {
                return Ok(Outcome::Ready(staged.clone()));
            }
            tracing::info!(%version, "downloading an update");
            let archive = transport::download(&target, updates_dir, "ss.zip", &user_agent)?;
            let staged = install::stage(&archive, bundle, &version, REQUIREMENT);
            // The unpacked bundle is what waits; the ZIP is not needed again.
            if let Some(folder) = archive.parent() {
                let _ = std::fs::remove_dir_all(folder);
            }
            let staged = staged?;
            tracing::info!(%version, path = %staged.update.display(), "update ready");
            Ok(Outcome::Ready(staged))
        }
    }
}

fn manifest_url() -> String {
    match std::env::var(MANIFEST_URL_ENV) {
        Ok(url) if url.starts_with("https://") => url,
        _ => MANIFEST_URL.to_owned(),
    }
}

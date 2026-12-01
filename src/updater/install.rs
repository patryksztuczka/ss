//! Replacing `ss.app` in place (port of HEX's `updater/macos.rs`). The update
//! ZIP is unpacked beside the installed bundle (same volume) into
//! `.ss-update-<version>/`, its identity and version are checked and its code
//! signature must satisfy [`super::REQUIREMENT`] (ss's own signing
//! certificate). On Restart to Update, or at quit, the two bundles swap
//! atomically (`renamex_np` with `RENAME_SWAP`); the replaced bundle stays in
//! the staging folder until the new version launches and removes it. A
//! read-only, translocated or root-owned location gets the DMG instead.
//! Blocking; background executor only, except the swap at quit.

use std::ffi::CString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use color_eyre::eyre::{Result, WrapErr, bail, eyre};

/// Only folders with exactly this prefix beside the bundle are ever removed.
pub const STAGING_PREFIX: &str = ".ss-update-";
const BUNDLE_ID: &str = "dev.sztuczka.ss";
const BUNDLE_NAME: &str = "ss.app";

/// An unpacked, verified bundle and the installed bundle it replaces.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Staged {
    pub version: String,
    pub update: PathBuf,
    pub installed: PathBuf,
}

/// The `.app` that contains `executable` (`ss.app/Contents/MacOS/ss`).
pub fn bundle_of(executable: &Path) -> Option<PathBuf> {
    let bundle = executable.parent()?.parent()?.parent()?;
    (bundle
        .extension()
        .is_some_and(|extension| extension == "app")
        && bundle.join("Contents/Info.plist").is_file())
    .then(|| bundle.to_path_buf())
}

/// The running `ss.app`, when this executable is inside one.
pub fn installed_bundle() -> Option<PathBuf> {
    bundle_of(&std::env::current_exe().ok()?.canonicalize().ok()?)
}

/// Whether ss can swap `bundle` by renaming inside its parent folder: both
/// writable by this user, and not a Gatekeeper App Translocation copy.
pub fn replaceable(bundle: &Path) -> bool {
    let writable = |path: &Path| {
        CString::new(path.as_os_str().as_bytes())
            // access has no side effects; the string is NUL-terminated.
            .is_ok_and(|path| unsafe { libc::access(path.as_ptr(), libc::W_OK) } == 0)
    };
    !bundle
        .components()
        .any(|component| component.as_os_str() == "AppTranslocation")
        && bundle.parent().is_some_and(writable)
        && writable(bundle)
}

/// Whether `bundle`'s signature satisfies `requirement`: a release build
/// (ad-hoc local builds and `cargo run` never update).
pub fn satisfies(bundle: &Path, requirement: &str) -> Result<()> {
    let output = Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(format!("-R={}", requirement.trim()))
        .arg(bundle)
        .stdin(Stdio::null())
        .output()
        .wrap_err("could not run codesign")?;
    if !output.status.success() {
        bail!(
            "{} is not signed with ss's release certificate: {}",
            bundle.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

/// Unpacks `archive` beside `installed` and verifies it as `version`.
pub fn stage(archive: &Path, installed: &Path, version: &str, requirement: &str) -> Result<Staged> {
    let parent = installed
        .parent()
        .ok_or_else(|| eyre!("ss.app has no parent folder"))?;
    let staging = parent.join(format!("{STAGING_PREFIX}{version}"));
    unpack(archive, &staging)?;
    let update = staging.join(BUNDLE_NAME);
    if let Err(error) = verify_bundle(&staging, &update, version, requirement) {
        let _ = fs::remove_dir_all(&staging);
        return Err(error);
    }
    Ok(Staged {
        version: version.to_owned(),
        update,
        installed: installed.to_path_buf(),
    })
}

fn unpack(archive: &Path, staging: &Path) -> Result<()> {
    if staging.exists() {
        fs::remove_dir_all(staging)?;
    }
    fs::create_dir(staging)?;
    let status = Command::new("/usr/bin/ditto")
        .args(["-x", "-k"])
        .arg(archive)
        .arg(staging)
        .stdin(Stdio::null())
        .status()
        .wrap_err("could not run ditto")?;
    if !status.success() {
        let _ = fs::remove_dir_all(staging);
        bail!("could not unpack the update ({status})");
    }
    Ok(())
}

/// The archive holds exactly `ss.app`, which is `dev.sztuczka.ss` at
/// `version` and satisfies `requirement`, before anything runs from it.
fn verify_bundle(staging: &Path, bundle: &Path, version: &str, requirement: &str) -> Result<()> {
    let entries: Vec<_> = fs::read_dir(staging)?
        .filter_map(|entry| entry.ok().map(|entry| entry.file_name()))
        .collect();
    if entries.len() != 1 || entries[0] != BUNDLE_NAME || !bundle.is_dir() {
        bail!("the update must hold exactly {BUNDLE_NAME}");
    }
    let plist = bundle.join("Contents/Info.plist");
    let value = |key: &str| -> Result<String> {
        let output = Command::new("/usr/libexec/PlistBuddy")
            .arg("-c")
            .arg(format!("Print :{key}"))
            .arg(&plist)
            .stdin(Stdio::null())
            .output()?;
        if !output.status.success() {
            bail!("the update's Info.plist has no {key}");
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    if value("CFBundleIdentifier")? != BUNDLE_ID {
        bail!("the update is not {BUNDLE_ID}");
    }
    if value("CFBundleShortVersionString")? != version {
        bail!("the update is not version {version}");
    }
    satisfies(bundle, requirement)
}

/// Swaps the two bundles in one step: afterwards the installed path holds
/// the update and the staging folder the previous version.
pub fn swap(staged: &Staged) -> Result<()> {
    let from = CString::new(staged.update.as_os_str().as_bytes())?;
    let to = CString::new(staged.installed.as_os_str().as_bytes())?;
    // Both paths are NUL-terminated and outlive the call.
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_SWAP) } != 0 {
        return Err(io::Error::last_os_error()).wrap_err("could not swap in the updated ss.app");
    }
    Ok(())
}

/// Swaps in the update and opens it once this process has exited (the new
/// one would otherwise find `ss.lock` held and exit).
pub fn restart_into(staged: &Staged) -> Result<()> {
    swap(staged)?;
    Command::new("/bin/sh")
        .args([
            "-c",
            "while kill -0 \"$SS_PID\" 2>/dev/null; do sleep 0.2; done; exec /usr/bin/open \"$SS_BUNDLE\"",
        ])
        .env("SS_PID", std::process::id().to_string())
        .env("SS_BUNDLE", &staged.installed)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .wrap_err("could not schedule the updated ss")?;
    Ok(())
}

/// Removes staging folders beside `bundle`: the bundle an update replaced
/// (once the new version runs), an update never applied, or with `keep`, every
/// one except that folder (a newer staged release replaces an older one).
pub fn remove_beside(bundle: &Path, keep: Option<&Path>) {
    let Some(parent) = bundle.parent() else {
        return;
    };
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.filter_map(|entry| entry.ok()) {
        let path = entry.path();
        let is_staging = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(STAGING_PREFIX));
        let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
        if !is_staging || !is_folder || keep == Some(path.as_path()) {
            continue;
        }
        if let Err(error) = fs::remove_dir_all(&path) {
            tracing::warn!(%error, path = %path.display(), "could not remove an earlier ss update");
        }
    }
}

/// Removes an unpacked update ss will not use.
pub fn discard(staged: &Staged) {
    if let Some(folder) = staged.update.parent()
        && let Err(error) = fs::remove_dir_all(folder)
    {
        tracing::warn!(%error, path = %folder.display(), "could not remove an unused ss update");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADHOC_REQUIREMENT: &str = "identifier \"dev.sztuczka.ss\"";

    /// A minimal ad-hoc signed `ss.app`.
    fn bundle(root: &Path, identifier: &str, version: &str) -> PathBuf {
        let bundle = root.join(BUNDLE_NAME);
        fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
        fs::copy("/usr/bin/true", bundle.join("Contents/MacOS/ss")).unwrap();
        fs::write(
            bundle.join("Contents/Info.plist"),
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\
                 <key>CFBundleIdentifier</key><string>{identifier}</string>\
                 <key>CFBundleExecutable</key><string>ss</string>\
                 <key>CFBundleShortVersionString</key><string>{version}</string>\
                 </dict></plist>\n"
            ),
        )
        .unwrap();
        let status = Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-", "--timestamp=none"])
            .arg(&bundle)
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        bundle
    }

    fn zip(bundle: &Path, out: &Path) {
        let status = Command::new("/usr/bin/ditto")
            .args(["-c", "-k", "--keepParent"])
            .arg(bundle)
            .arg(out)
            .status()
            .unwrap();
        assert!(status.success());
    }

    struct Fixture {
        _root: tempfile::TempDir,
        applications: PathBuf,
        installed: PathBuf,
        archive: PathBuf,
    }

    fn fixture(identifier: &str, version: &str) -> Fixture {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        let applications = base.join("Applications");
        fs::create_dir_all(&applications).unwrap();
        let installed = bundle(&applications, BUNDLE_ID, "0.1.0");
        let build = base.join("build");
        fs::create_dir_all(&build).unwrap();
        let archive = base.join("ss.zip");
        zip(&bundle(&build, identifier, version), &archive);
        Fixture {
            _root: root,
            applications,
            installed,
            archive,
        }
    }

    fn version_of(bundle: &Path) -> String {
        let output = Command::new("/usr/libexec/PlistBuddy")
            .args(["-c", "Print :CFBundleShortVersionString"])
            .arg(bundle.join("Contents/Info.plist"))
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    #[test]
    fn the_release_requirement_compiles() {
        let status = Command::new("/usr/bin/csreq")
            .arg(format!("-r={}", super::super::REQUIREMENT.trim()))
            .arg("-t")
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn finds_the_bundle_around_its_executable() {
        let root = tempfile::tempdir().unwrap();
        let installed = bundle(root.path(), BUNDLE_ID, "0.1.0");
        assert_eq!(
            bundle_of(&installed.join("Contents/MacOS/ss")),
            Some(installed.clone())
        );
        assert_eq!(bundle_of(Path::new("/usr/local/bin/ss")), None);
        assert!(replaceable(&installed));
        assert!(!replaceable(Path::new(
            "/private/var/folders/x/AppTranslocation/ABC/d/ss.app"
        )));
    }

    #[test]
    fn stages_verifies_and_swaps_an_update() {
        let fixture = fixture(BUNDLE_ID, "0.2.0");
        let staged = stage(
            &fixture.archive,
            &fixture.installed,
            "0.2.0",
            ADHOC_REQUIREMENT,
        )
        .unwrap();
        assert_eq!(
            staged.update,
            fixture.applications.join(".ss-update-0.2.0/ss.app")
        );
        swap(&staged).unwrap();
        assert_eq!(version_of(&fixture.installed), "0.2.0");
        // The replaced bundle waits in the staging folder…
        assert_eq!(version_of(&staged.update), "0.1.0");
        // …until the new version launches and sweeps it.
        remove_beside(&fixture.installed, None);
        assert!(!staged.update.exists());
        assert!(fixture.installed.exists());
    }

    #[test]
    fn rejects_the_wrong_signature_identity_or_version() {
        let fixture = fixture(BUNDLE_ID, "0.2.0");
        // Ad-hoc is not the release certificate.
        let error = stage(
            &fixture.archive,
            &fixture.installed,
            "0.2.0",
            super::super::REQUIREMENT,
        )
        .unwrap_err();
        assert!(
            format!("{error:#}").contains("release certificate"),
            "{error:#}"
        );
        let error = stage(
            &fixture.archive,
            &fixture.installed,
            "0.3.0",
            ADHOC_REQUIREMENT,
        )
        .unwrap_err();
        assert!(
            format!("{error:#}").contains("not version 0.3.0"),
            "{error:#}"
        );
        // Nothing is left behind after a rejection.
        assert!(!fixture.applications.join(".ss-update-0.2.0").exists());

        let other = super::tests::fixture("com.example.other", "0.2.0");
        let error =
            stage(&other.archive, &other.installed, "0.2.0", ADHOC_REQUIREMENT).unwrap_err();
        assert!(
            format!("{error:#}").contains("is not dev.sztuczka.ss"),
            "{error:#}"
        );
    }

    #[test]
    fn a_newer_staged_update_replaces_the_older_folder_only() {
        let fixture = fixture(BUNDLE_ID, "0.2.0");
        let older = stage(
            &fixture.archive,
            &fixture.installed,
            "0.2.0",
            ADHOC_REQUIREMENT,
        )
        .unwrap();
        let newer_folder = fixture.applications.join(".ss-update-0.3.0");
        fs::create_dir_all(&newer_folder).unwrap();
        let unrelated = fixture.applications.join(".ss-updater-notes");
        fs::create_dir_all(&unrelated).unwrap();
        remove_beside(&fixture.installed, Some(&newer_folder));
        assert!(!older.update.exists());
        assert!(newer_folder.exists());
        assert!(unrelated.exists(), "only the exact prefix is removed");
    }
}

//! HTTPS through `/usr/bin/curl` (the system's trust store and proxy
//! settings, no TLS stack in ss): the manifest, and resumable downloads
//! checked against the manifest's size and SHA-256 before any byte is used.
//! Requests say nothing about the install beyond `User-Agent: ss/<version>`.
//! Blocking; background executor only.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use color_eyre::eyre::{Result, WrapErr, bail, eyre};
use sha2::{Digest, Sha256};

use super::manifest::Target;

const CURL: &str = "/usr/bin/curl";
pub const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
const MANIFEST_TIMEOUT: Duration = Duration::from_secs(60);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30 * 60);

fn curl(user_agent: &str, max_time: Duration) -> Command {
    let mut command = Command::new(CURL);
    command
        .args(["--fail", "--silent", "--show-error", "--location"])
        // Redirects (GitHub's release downloads) stay on HTTPS.
        .args([
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-redirs",
            "10",
        ])
        .args(["--connect-timeout", "20"])
        .arg("--max-time")
        .arg(max_time.as_secs().to_string())
        .arg("--user-agent")
        .arg(user_agent)
        .stdin(Stdio::null());
    command
}

pub fn user_agent(version: &str) -> String {
    format!("ss/{version}")
}

/// The manifest at `url`, as text.
pub fn fetch_manifest(url: &str, user_agent: &str) -> Result<String> {
    let output = curl(user_agent, MANIFEST_TIMEOUT)
        .args(["--max-filesize", &MAX_MANIFEST_BYTES.to_string()])
        .arg(url)
        .output()
        .wrap_err("could not run curl")?;
    if !output.status.success() {
        bail!(
            "could not fetch the update manifest: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    String::from_utf8(output.stdout).map_err(|_| eyre!("the update manifest is not UTF-8"))
}

/// Downloads `target` into `<dir>/<sha256>/<name>`, resuming a partial file,
/// and returns it only once its size and SHA-256 match.
pub fn download(target: &Target, dir: &Path, name: &str, user_agent: &str) -> Result<PathBuf> {
    let folder = dir.join(&target.sha256);
    fs::create_dir_all(&folder)
        .wrap_err_with(|| format!("could not create {}", folder.display()))?;
    let file = folder.join(name);
    if verify(&file, target).is_ok() {
        return Ok(file);
    }
    // A partial file larger than the target can only be wrong.
    if fs::metadata(&file).is_ok_and(|metadata| metadata.len() >= target.size) {
        let _ = fs::remove_file(&file);
    }
    let output = curl(user_agent, DOWNLOAD_TIMEOUT)
        .args(["--continue-at", "-"])
        .args(["--max-filesize", &target.size.to_string()])
        .arg("--output")
        .arg(&file)
        .arg(&target.url)
        .output()
        .wrap_err("could not run curl")?;
    if !output.status.success() {
        bail!(
            "could not download the update: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    if let Err(error) = verify(&file, target) {
        let _ = fs::remove_dir_all(&folder);
        return Err(error);
    }
    Ok(file)
}

/// Checks `file` against the manifest's size and SHA-256.
pub fn verify(file: &Path, target: &Target) -> Result<()> {
    let size = fs::metadata(file)?.len();
    if size != target.size {
        bail!("the update is {size} bytes, not {}", target.size);
    }
    let digest = sha256(file)?;
    if digest != target.sha256 {
        bail!("the update's SHA-256 is {digest}, not {}", target.sha256);
    }
    Ok(())
}

pub fn sha256(file: &Path) -> io::Result<String> {
    let mut hasher = Sha256::new();
    let mut reader = File::open(file)?;
    let mut buffer = vec![0; 1 << 16];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_checks_size_and_hash() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("update.zip");
        fs::write(&file, b"abc").unwrap();
        let sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(sha256(&file).unwrap(), sha);
        let target = |size, sha256: &str| Target {
            url: "https://example.com/ss.zip".into(),
            size,
            sha256: sha256.into(),
        };
        assert!(verify(&file, &target(3, sha)).is_ok());
        assert!(verify(&file, &target(4, sha)).is_err());
        assert!(verify(&file, &target(3, &"0".repeat(64))).is_err());
    }

    #[test]
    fn downloads_already_on_disk_are_not_fetched_again() {
        let directory = tempfile::tempdir().unwrap();
        let sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let folder = directory.path().join(sha);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("ss.zip"), b"abc").unwrap();
        let target = Target {
            // Unreachable: the verified file is returned without a request.
            url: "https://invalid.invalid/ss.zip".into(),
            size: 3,
            sha256: sha.into(),
        };
        let file = download(&target, directory.path(), "ss.zip", "ss/test").unwrap();
        assert_eq!(file, folder.join("ss.zip"));
    }
}

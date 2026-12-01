//! The update manifest (`stable.json`, after HEX's release protocol) and the
//! client rule, both pure. The manifest names the channel's one current
//! release; versions are display text and never ordered, so ss takes that
//! release whenever it is not the running version, and a rollback is
//! publishing (or marking Latest) an earlier one.
//!
//! ```json
//! {
//!   "schema": 1,
//!   "app": "ss",
//!   "channel": "stable",
//!   "release": {
//!     "version": "0.2.0",
//!     "notes_url": "https://github.com/patryksztuczka/ss/releases/tag/v0.2.0",
//!     "targets": {
//!       "macos-arm64": { "url": "https://…/ss-0.2.0-arm64.zip", "size": 1234, "sha256": "…" },
//!       "macos-arm64-dmg": { "url": "https://…/ss-0.2.0-arm64.dmg", "size": 5678, "sha256": "…" }
//!     }
//!   }
//! }
//! ```
//!
//! Parsing is lenient like settings: unknown fields are ignored and an
//! invalid target is dropped, but a manifest for another app or channel, or
//! without a usable version, is rejected whole.

use serde_json::Value;

pub const APP: &str = "ss";
pub const CHANNEL: &str = "stable";
/// `ditto -c -k --keepParent ss.app`: what the updater installs.
pub const UPDATE_TARGET: &str = "macos-arm64";
/// The drag-to-Applications DMG, for installs that cannot replace themselves.
pub const DOWNLOAD_TARGET: &str = "macos-arm64-dmg";
/// No ss build is near this; anything larger is not ours.
pub const MAX_TARGET_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Target {
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Release {
    pub version: String,
    pub notes_url: Option<String>,
    pub update: Option<Target>,
    pub download: Option<Target>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Decision {
    /// Not a manifest this build may act on.
    Reject(&'static str),
    UpToDate,
    /// Download `target`, check it and stage it for a restart.
    Install {
        version: String,
        target: Target,
    },
    /// This install cannot replace itself: send the user to `url`.
    Download {
        version: String,
        url: String,
    },
}

/// The client rule. `in_place` is whether this install can replace its own
/// bundle (see `install::replaceable`).
pub fn decide(text: &str, running: &str, in_place: bool) -> Decision {
    let manifest = match parse(text) {
        Ok(release) => release,
        Err(reason) => return Decision::Reject(reason),
    };
    if manifest.version == running {
        return Decision::UpToDate;
    }
    let version = manifest.version;
    match (
        in_place,
        manifest.update,
        manifest.download,
        manifest.notes_url,
    ) {
        (true, Some(target), _, _) => Decision::Install { version, target },
        (_, _, Some(download), _) => Decision::Download {
            version,
            url: download.url,
        },
        (_, _, None, Some(notes)) => Decision::Download {
            version,
            url: notes,
        },
        _ => Decision::Reject("no_target"),
    }
}

/// The release a manifest names, or why it was rejected.
pub fn parse(text: &str) -> Result<Release, &'static str> {
    let value: Value = serde_json::from_str(text).map_err(|_| "malformed")?;
    if value.get("app").and_then(Value::as_str) != Some(APP) {
        return Err("wrong_app");
    }
    if value.get("channel").and_then(Value::as_str) != Some(CHANNEL) {
        return Err("wrong_channel");
    }
    let release = value.get("release").ok_or("malformed")?;
    let version = release
        .get("version")
        .and_then(Value::as_str)
        .filter(|version| is_version_name(version))
        .ok_or("malformed")?
        .to_owned();
    let notes_url = release.get("notes_url").and_then(https_url);
    let targets = release.get("targets");
    let target = |name: &str| {
        targets
            .and_then(|targets| targets.get(name))
            .and_then(target)
    };
    Ok(Release {
        version,
        notes_url,
        update: target(UPDATE_TARGET),
        download: target(DOWNLOAD_TARGET),
    })
}

/// A version is display text, but it also names the folder an update is
/// unpacked into, so it must be a safe file name: 1–64 ASCII letters,
/// digits, `.`, `-`, `+` or `_`, not starting with a dot.
pub fn is_version_name(text: &str) -> bool {
    (1..=64).contains(&text.len())
        && !text.starts_with('.')
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'+' | b'_'))
}

fn target(value: &Value) -> Option<Target> {
    let url = https_url(value.get("url")?)?;
    let size = value
        .get("size")?
        .as_u64()
        .filter(|size| (1..=MAX_TARGET_BYTES).contains(size))?;
    let sha256 = value
        .get("sha256")?
        .as_str()
        .filter(|hash| {
            hash.len() == 64 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })?
        .to_owned();
    Some(Target { url, size, sha256 })
}

fn https_url(value: &Value) -> Option<String> {
    let url = value.as_str()?;
    let rest = url.strip_prefix("https://")?;
    (url.len() <= 2048
        && !rest.is_empty()
        && !url.chars().any(|c| c.is_whitespace() || c.is_control()))
    .then(|| url.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZIP_SHA: &str = "aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111";
    const DMG_SHA: &str = "2222222222222222222222222222222222222222222222222222222222222222";

    fn manifest(version: &str) -> String {
        format!(
            r#"{{
              "schema": 1,
              "app": "ss",
              "channel": "stable",
              "future": true,
              "release": {{
                "version": "{version}",
                "notes_url": "https://github.com/patryksztuczka/ss/releases/tag/v{version}",
                "targets": {{
                  "macos-arm64": {{ "url": "https://example.com/ss.zip", "size": 10, "sha256": "{ZIP_SHA}" }},
                  "macos-arm64-dmg": {{ "url": "https://example.com/ss.dmg", "size": 20, "sha256": "{DMG_SHA}" }}
                }}
              }}
            }}"#
        )
    }

    #[test]
    fn the_running_version_is_up_to_date() {
        assert_eq!(
            decide(&manifest("0.2.0"), "0.2.0", true),
            Decision::UpToDate
        );
    }

    #[test]
    fn any_other_version_is_taken_even_an_older_one() {
        let install = |running| decide(&manifest("0.2.0"), running, true);
        let expected = Decision::Install {
            version: "0.2.0".into(),
            target: Target {
                url: "https://example.com/ss.zip".into(),
                size: 10,
                sha256: ZIP_SHA.into(),
            },
        };
        assert_eq!(install("0.1.2"), expected);
        // A rollback: the channel's release is the build to run.
        assert_eq!(install("0.3.0"), expected);
    }

    #[test]
    fn an_install_that_cannot_replace_itself_gets_the_dmg() {
        assert_eq!(
            decide(&manifest("0.2.0"), "0.1.2", false),
            Decision::Download {
                version: "0.2.0".into(),
                url: "https://example.com/ss.dmg".into(),
            }
        );
    }

    #[test]
    fn without_targets_the_release_notes_are_the_download() {
        let text = r#"{"app":"ss","channel":"stable","release":{"version":"0.2.0",
            "notes_url":"https://example.com/notes"}}"#;
        assert_eq!(
            decide(text, "0.1.2", true),
            Decision::Download {
                version: "0.2.0".into(),
                url: "https://example.com/notes".into(),
            }
        );
        let bare = r#"{"app":"ss","channel":"stable","release":{"version":"0.2.0"}}"#;
        assert_eq!(decide(bare, "0.1.2", true), Decision::Reject("no_target"));
    }

    #[test]
    fn other_apps_channels_and_garbage_are_rejected() {
        let other_app = manifest("0.2.0").replace(r#""app": "ss""#, r#""app": "hex""#);
        assert_eq!(
            decide(&other_app, "0.1.2", true),
            Decision::Reject("wrong_app")
        );
        let dev = manifest("0.2.0").replace(r#""channel": "stable""#, r#""channel": "dev""#);
        assert_eq!(
            decide(&dev, "0.1.2", true),
            Decision::Reject("wrong_channel")
        );
        assert_eq!(
            decide("<html>", "0.1.2", true),
            Decision::Reject("malformed")
        );
        let no_release = r#"{"app":"ss","channel":"stable"}"#;
        assert_eq!(
            decide(no_release, "0.1.2", true),
            Decision::Reject("malformed")
        );
    }

    #[test]
    fn unsafe_versions_are_rejected() {
        for version in ["", "../x", ".hidden", "1 2", "a/b"] {
            assert_eq!(
                decide(&manifest(version), "0.1.2", true),
                Decision::Reject("malformed"),
                "{version:?}"
            );
        }
        assert!(is_version_name("0.0.0-dev-171"));
        assert!(is_version_name("2.5.0+build_1"));
    }

    #[test]
    fn invalid_targets_are_dropped_not_fatal() {
        let insecure =
            manifest("0.2.0").replace("https://example.com/ss.zip", "http://example.com/ss.zip");
        assert_eq!(
            decide(&insecure, "0.1.2", true),
            Decision::Download {
                version: "0.2.0".into(),
                url: "https://example.com/ss.dmg".into(),
            }
        );
        let bad_hash = manifest("0.2.0").replace(ZIP_SHA, &ZIP_SHA.to_uppercase());
        assert_eq!(parse(&bad_hash).unwrap().update, None);
        let empty = manifest("0.2.0").replace(r#""size": 10"#, r#""size": 0"#);
        assert_eq!(parse(&empty).unwrap().update, None);
        let huge = manifest("0.2.0").replace(r#""size": 10"#, r#""size": 9999999999"#);
        assert_eq!(parse(&huge).unwrap().update, None);
    }
}

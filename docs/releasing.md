# Releasing

A release is a `vX.Y.Z` tag on `main`. Its GitHub release carries `ss-X.Y.Z-arm64.dmg` (for new
installs), `ss-X.Y.Z-arm64.zip` (what installed copies update to) and `stable.json` (the update
manifest). The version lives in `Cargo.toml` only; the app shows it in Settings and `ss --version`.

## Cut a release

From a clean `main` that matches `origin/main`:

```sh
scripts/release.sh 0.2.0
```

The script sets the version in `Cargo.toml` and `Cargo.lock` (committing "Release vX.Y.Z" if it
changed), creates the annotated tag and pushes `main` and the tag together. The tag starts
[`.github/workflows/release.yml`](../.github/workflows/release.yml), which:

1. fails if the tag doesn't match the `Cargo.toml` version,
2. runs `scripts/bundle.sh` on a `macos-15` (Apple silicon) runner, signing `ss.app` with the
   release certificate and checking it against `resources/update-requirement.txt`,
3. writes `stable.json` with `scripts/manifest.sh`,
4. creates the GitHub release, marked Latest, with generated notes, the DMG, the ZIP and
   `stable.json`.

Run `cargo fmt --check`, `cargo clippy --all-targets --all-features -- -D warnings` and
`cargo test` before releasing; the workflow only builds.

If the workflow fails, fix it on `main`, then delete the tag and run the script again with the
same version:

```sh
git push --delete origin v0.2.0 && git tag -d v0.2.0
scripts/release.sh 0.2.0
```

## How installed copies update

The updater (`src/updater.rs`, modelled on HEX's) polls
`https://github.com/patryksztuczka/ss/releases/latest/download/stable.json` 10 seconds after
launch and then hourly; the menu bar's **Check for Updates…** and Settings → Updates check now.

```
stable.json (Latest release)
└─ release.version ≠ running version?
   ├─ ss.app is writable          download the ZIP → size + SHA-256 → unpack beside ss.app as
   │                              .ss-update-<version>/ → bundle id, version, codesign -R
   │                              → "Restart to Update" in the menu and Settings; quitting also
   │                              installs it (an atomic swap of the two bundles)
   └─ read-only or translocated   "Download Update…" opens the DMG
```

Versions are never compared: whatever release GitHub marks **Latest** is the one every install
runs. That makes these the controls:

- **Roll back:** on GitHub, edit an earlier release and tick *Set as the latest release*.
  Installs take it on their next check (they skip only the exact running version).
- **Pull a bad release:** the same, or delete the bad release's `stable.json` asset so checks
  fail and nobody downloads it.

Only builds whose own signature satisfies the requirement check for updates; `cargo run` and
ad-hoc `scripts/bundle.sh` builds never do. To try a manifest elsewhere, set
`SS_UPDATE_MANIFEST_URL` to an HTTPS URL.

## The signing certificate

ss is signed with its own self-signed certificate, not a Developer ID. It gives every build the
same designated requirement (`identifier "dev.sztuczka.ss" and certificate leaf = H"…"`), so:

- macOS keeps the Screen Recording permission across updates,
- the updater accepts only builds signed with that key (`resources/update-requirement.txt`).

It does not satisfy Gatekeeper: the first install of a downloaded DMG still needs **Open Anyway**
(below). Updates are downloaded by ss itself, carry no quarantine flag and open without asking.

The certificate was created with `scripts/signing-cert.sh` and lives outside the repo. CI reads
it from two repository secrets:

```sh
base64 -i ~/Documents/ss-signing/ss-signing.p12 | gh secret set SS_SIGNING_CERTIFICATE
gh secret set SS_SIGNING_CERTIFICATE_PASSWORD < ~/Documents/ss-signing/ss-signing.p12.password
```

**Keep a backup of the `.p12` and its password** (a password manager). Installed copies accept
updates only from this key. A new key means a new requirement: every user would have to
download the DMG by hand once and grant Screen Recording again. The certificate expires in
November 2036: replace it well before then, the same way as a move to a Developer ID.

Changing certificates takes two releases. The first is still signed with the old key, so
installs accept it, and its `update-requirement.txt` accepts both keys, e.g.
`identifier "dev.sztuczka.ss" and (certificate leaf = H"<old>" or (anchor apple generic and
certificate leaf[subject.OU] = "<team>"))`. The next ones are signed with the new key. The
designated requirement changes with the key, so macOS asks for Screen Recording once more.

## Build locally

```sh
scripts/bundle.sh
```

This writes `target/release/ss.app`, `ss-<version>-arm64.dmg` and `ss-<version>-arm64.zip`. The
bundle is `dev.sztuczka.ss`, `LSUIElement`, macOS 15+, arm64, with the icon from
`resources/icon.png`. It is ad-hoc signed and never updates itself. To sign it like a release:

```sh
SS_SIGNING_P12=~/Documents/ss-signing/ss-signing.p12 \
  SS_SIGNING_P12_PASSWORD="$(cat ~/Documents/ss-signing/ss-signing.p12.password)" \
  scripts/bundle.sh
```

The script imports the identity into a throwaway keychain and puts your keychain search list
back afterwards.

## Installing from the DMG

The app is not notarized. On first launch of a downloaded copy macOS refuses to open it. Either:

- open System Settings → Privacy & Security and click **Open Anyway** next to the ss message, or
- run `xattr -dr com.apple.quarantine /Applications/ss.app`.

Builds up to 0.1.2 were ad-hoc signed and have no updater: moving from them to a release signed
with the certificate is a manual DMG install, and macOS asks for Screen Recording once more (the
setup guide's Grant button removes the stale entry). From then on, updates keep the permission.

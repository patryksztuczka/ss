#!/bin/sh
# Prints stable.json, the update manifest installed copies of ss poll
# (src/updater/manifest.rs): the version, its release notes and the size and
# SHA-256 of the ZIP (what the updater installs) and the DMG, at their
# GitHub release download URLs.
#
#   scripts/manifest.sh 0.2.0 target/release/ss-0.2.0-arm64.zip \
#     target/release/ss-0.2.0-arm64.dmg > stable.json
set -eu

if [ "$#" -ne 3 ]; then
  echo "usage: $0 VERSION ZIP DMG" >&2
  exit 2
fi
version=$1
zip=$2
dmg=$3
repository=${SS_REPOSITORY:-patryksztuczka/ss}
base="https://github.com/$repository/releases/download/v$version"

target() { # <file>
  printf '{ "url": "%s/%s", "size": %s, "sha256": "%s" }' \
    "$base" "$(basename "$1")" "$(stat -f %z "$1")" "$(shasum -a 256 "$1" | cut -d' ' -f1)"
}

cat <<EOF
{
  "schema": 1,
  "app": "ss",
  "channel": "stable",
  "release": {
    "version": "$version",
    "notes_url": "https://github.com/$repository/releases/tag/v$version",
    "targets": {
      "macos-arm64": $(target "$zip"),
      "macos-arm64-dmg": $(target "$dmg")
    }
  }
}
EOF

#!/bin/sh
# Builds the release binary and packages it as ss.app, a drag-to-Applications
# DMG and the ZIP the in-app updater installs. The version comes from
# Cargo.toml.
#
#   scripts/bundle.sh      # target/release/ss.app, ss-<version>-arm64.{dmg,zip}
#
# With SS_SIGNING_P12 (a .p12 from scripts/signing-cert.sh) and
# SS_SIGNING_P12_PASSWORD, ss.app is signed with the release certificate and
# checked against resources/update-requirement.txt, so installed copies accept
# it as an update and keep their Screen Recording permission. Without them it
# is ad-hoc signed and never updates itself; SS_REQUIRE_SIGNING=1 (CI) makes
# that an error.
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"
export PATH="$HOME/.cargo/bin:$PATH"

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
if [ -z "$version" ]; then
  echo "could not read the version from Cargo.toml" >&2
  exit 1
fi

cargo build --release --locked

out="$root/target/release"
app="$out/ss.app"
dmg="$out/ss-$version-arm64.dmg"
zip="$out/ss-$version-arm64.zip"
work=$(mktemp -d)
keychains=""
cleanup() {
  if [ -n "$keychains" ]; then
    # shellcheck disable=SC2086 # one path per word, as listed
    security list-keychains -d user -s $keychains
    security delete-keychain "$work/signing.keychain-db" 2>/dev/null || true
  fi
  rm -rf "$work"
}
trap cleanup EXIT

rm -rf "$app" "$dmg" "$zip"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$out/ss" "$app/Contents/MacOS/ss"

iconset="$work/icon.iconset"
mkdir "$iconset"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" resources/icon.png --out "$iconset/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z "$double" "$double" resources/icon.png --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/icon.icns"

cat >"$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleDisplayName</key>
  <string>ss</string>
  <key>CFBundleExecutable</key>
  <string>ss</string>
  <key>CFBundleIconFile</key>
  <string>icon.icns</string>
  <key>CFBundleIdentifier</key>
  <string>dev.sztuczka.ss</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>ss</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>$version</string>
  <key>CFBundleVersion</key>
  <string>$version</string>
  <key>LSApplicationCategoryType</key>
  <string>public.app-category.productivity</string>
  <key>LSMinimumSystemVersion</key>
  <string>15.0</string>
  <key>LSUIElement</key>
  <true/>
  <key>NSHighResolutionCapable</key>
  <true/>
</dict>
</plist>
EOF
plutil -lint "$app/Contents/Info.plist" >/dev/null

if [ -n "${SS_SIGNING_P12:-}" ]; then
  # A throwaway keychain on the search list (codesign looks nowhere else),
  # restored on exit.
  keychain="$work/signing.keychain-db"
  password=$(openssl rand -hex 16)
  keychains=$(security list-keychains -d user | tr -d '"' | xargs)
  security create-keychain -p "$password" "$keychain"
  security set-keychain-settings "$keychain"
  security unlock-keychain -p "$password" "$keychain"
  security import "$SS_SIGNING_P12" -k "$keychain" -P "${SS_SIGNING_P12_PASSWORD:-}" \
    -T /usr/bin/codesign >/dev/null
  security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$password" \
    "$keychain" >/dev/null
  # shellcheck disable=SC2086
  security list-keychains -d user -s $keychains "$keychain"
  # The certificate is self-signed, so macOS lists it as untrusted; codesign
  # signs with it all the same.
  identity=$(security find-identity -p codesigning "$keychain" |
    sed -n 's/^ *1) \([0-9A-F]\{40\}\) .*/\1/p' | head -n 1)
  if [ -z "$identity" ]; then
    echo "no code signing identity in $SS_SIGNING_P12" >&2
    exit 1
  fi
  codesign --force --sign "$identity" --keychain "$keychain" --timestamp=none "$app"
  codesign --verify --deep --strict -R resources/update-requirement.txt "$app"
  echo "signed with the release certificate ($identity)" >&2
elif [ "${SS_REQUIRE_SIGNING:-}" = 1 ]; then
  echo "SS_REQUIRE_SIGNING=1 but SS_SIGNING_P12 is not set" >&2
  exit 1
else
  # Ad-hoc: a local build. It runs, but never updates itself.
  codesign --force --sign - --timestamp=none "$app"
  codesign --verify --strict "$app"
fi

stage="$work/dmg"
mkdir "$stage"
cp -R "$app" "$stage/ss.app"
ln -s /Applications "$stage/Applications"
hdiutil create -volname ss -srcfolder "$stage" -fs HFS+ -format UDZO -ov "$dmg" >/dev/null
ditto -c -k --sequesterRsrc --keepParent "$app" "$zip"

echo "$app"
echo "$dmg"
echo "$zip"

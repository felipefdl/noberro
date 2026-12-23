#!/bin/sh
# Builds the release binary and wraps it as "target/release/bundle/Noberro.app": the menu bar app with no Dock
# icon (LSUIElement), the microphone prompt text, and the icon drawn by icon.swift. Needs Xcode's command line tools
# (swift, iconutil, codesign), Rust and jq.
#
# Three variables change it:
#   NOBERRO_BINARY            a prebuilt noberro-app binary to wrap instead of building one (release.sh sets it)
#   NOBERRO_LICENSES          the third-party license notices (licenses.sh) to ship as
#                             Contents/Resources/THIRD-PARTY-LICENSES.txt; release.sh sets it, local bundles go without
#   NOBERRO_SIGNING_IDENTITY  the identity to sign with instead of ad hoc: an "Apple Development: ..." identity
#                             locally, the "Developer ID Application: ..." identity for a release
set -eu
cd "$(dirname "$0")/../../.."

binary="${NOBERRO_BINARY:-}"
if [ -z "$binary" ]; then
  cargo build --release -p noberro-app
  binary="target/release/noberro-app"
fi
# A separate Cargo graph keeps Tailcat's second rustls provider out of the app.
MACOSX_DEPLOYMENT_TARGET=13.0 cargo build --manifest-path tailcat/Cargo.toml --release --locked
tailcat="$(cargo metadata --manifest-path tailcat/Cargo.toml --locked --format-version 1 \
  --filter-platform "$(rustc --print host-tuple)" | jq -er '.packages[] | select(.name == "tailcat-rust") | .manifest_path | rtrimstr("/Cargo.toml")')"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"

app="target/release/bundle/Noberro.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$binary" "$app/Contents/MacOS/noberro-app"
cp tailcat/target/release/noberro-tailcat "$app/Contents/MacOS/"
mkdir "$app/Contents/Resources/Tailcat"
cp "$tailcat/LICENSE" "$tailcat/THIRD_PARTY_NOTICES.md" "$tailcat/DEPENDENCY_LICENSES.txt" "$app/Contents/Resources/Tailcat/"
cp crates/noberro-app/bundle/Info.plist "$app/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $version" -c "Set :CFBundleVersion $version" \
  "$app/Contents/Info.plist"

iconset="$(mktemp -d)/AppIcon.iconset"
swift crates/noberro-app/bundle/icon.swift "$iconset"
iconutil -c icns "$iconset" -o "$app/Contents/Resources/AppIcon.icns"
rm -rf "$(dirname "$iconset")"

licenses="${NOBERRO_LICENSES:-}"
[ -z "$licenses" ] || cp "$licenses" "$app/Contents/Resources/THIRD-PARTY-LICENSES.txt"

# Every build runs under the hardened runtime with Noberro.entitlements, so a local bundle meets the same limits as
# a release. Signed ad hoc by default so macOS can attach the microphone permission to the bundle; an ad-hoc
# signature changes with every build, so macOS asks again after a rebuild. NOBERRO_SIGNING_IDENTITY (from
# `security find-identity -v -p codesigning`) keeps the permission across builds, and a real identity gets a secure
# timestamp, which notarization requires.
identity="${NOBERRO_SIGNING_IDENTITY:--}"
timestamp="--timestamp=none"
[ "$identity" = "-" ] || timestamp="--timestamp"
codesign --force --options runtime "$timestamp" --sign "$identity" \
  --identifier git.felipefdl.noberro.tailcat "$app/Contents/MacOS/noberro-tailcat"
codesign --force --options runtime "$timestamp" --entitlements crates/noberro-app/bundle/Noberro.entitlements \
  --sign "$identity" --identifier git.felipefdl.noberro "$app"
codesign --verify --strict "$app"
echo "$app"

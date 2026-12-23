#!/usr/bin/env bash
# Builds the signed, notarized macOS release (Apple Silicon) into target/dist. Run by .github/workflows/publish.yml.
#
# Needs: NOBERRO_SIGNING_IDENTITY (Developer ID Application identity in the keychain), APPLE_API_KEY,
# APPLE_API_ISSUER, APPLE_API_KEY_PATH (App Store Connect key for notarytool), and
# CARGO_PACKAGER_SIGN_PRIVATE_KEY / CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD (minisign key for the updater).
#
# Output, for version X:
#   Noberro_X_aarch64.dmg                     signed, notarized, stapled; what people install
#   Noberro_X_aarch64.app.tar.gz(.sig)        the bundle the in-app updater downloads, with its minisign signature
#   noberro_X_aarch64-apple-darwin.tar.gz     the noberro command, signed and notarized
# The app bundle (so the dmg and the update tarball) and the command's tarball carry THIRD-PARTY-LICENSES.txt, written
# by licenses.sh with cargo-about.
set -euo pipefail
cd "$(dirname "$0")/../../.."

: "${NOBERRO_SIGNING_IDENTITY:?}" "${APPLE_API_KEY:?}" "${APPLE_API_ISSUER:?}" "${APPLE_API_KEY_PATH:?}"
: "${CARGO_PACKAGER_SIGN_PRIVATE_KEY:?}" "${CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD:?}"

target="aarch64-apple-darwin"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
dist="target/dist"
entitlements="crates/noberro-app/bundle/Noberro.entitlements"
rm -rf "$dist"
mkdir -p "$dist"

# Submits a file and waits; anything but Accepted stops the release with Apple's log. The status is read rather than
# trusted to the exit code, since the command's ticket cannot be stapled to catch a rejection later.
notarize() {
  local result status id
  result="$(xcrun notarytool submit "$1" --key "$APPLE_API_KEY_PATH" --key-id "$APPLE_API_KEY" \
    --issuer "$APPLE_API_ISSUER" --wait --timeout 30m --output-format json)"
  status="$(plutil -extract status raw -o - - <<<"$result")"
  if [[ "$status" != "Accepted" ]]; then
    echo "notarization of $1 ended $status" >&2
    id="$(plutil -extract id raw -o - - <<<"$result")"
    xcrun notarytool log "$id" --key "$APPLE_API_KEY_PATH" --key-id "$APPLE_API_KEY" --issuer "$APPLE_API_ISSUER" >&2
    return 1
  fi
  echo "notarized $1"
}

# First, so a missing cargo-about stops the release before anything is built.
licenses="target/THIRD-PARTY-LICENSES.txt"
./crates/noberro-app/bundle/licenses.sh "$licenses"

# NOBERRO_UPDATES turns the self-updater on; only these builds have it.
NOBERRO_UPDATES=1 MACOSX_DEPLOYMENT_TARGET=13.0 \
  cargo build --release --locked --target "$target" -p noberro-app -p noberro-cli

NOBERRO_BINARY="target/$target/release/noberro-app" NOBERRO_LICENSES="$licenses" ./crates/noberro-app/bundle/bundle.sh
app="target/release/bundle/Noberro.app"

# One notarization: Apple's ticket for the dmg also covers the signed app inside it, so the app staples from the
# same submission.
dmg="$dist/Noberro_${version}_aarch64.dmg"
stage="$(mktemp -d)"
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"
hdiutil create -volname Noberro -srcfolder "$stage" -fs HFS+ -format UDZO -ov "$dmg"
rm -rf "$stage"
codesign --force --timestamp --sign "$NOBERRO_SIGNING_IDENTITY" "$dmg"
notarize "$dmg"
xcrun stapler staple "$dmg"
xcrun stapler staple "$app"

tarball="$dist/Noberro_${version}_aarch64.app.tar.gz"
# No AppleDouble (._*) entries: the updater drops the first path component, and a ._Noberro.app entry fails to unpack.
COPYFILE_DISABLE=1 tar --no-mac-metadata --no-xattrs -C "$(dirname "$app")" -czf "$tarball" Noberro.app
entries="$(tar -tzf "$tarball")"
if grep -qE '(^|/)\._' <<<"$entries" || [[ "$(head -1 <<<"$entries")" != "Noberro.app/" ]]; then
  echo "$tarball must hold only Noberro.app, with no ._ entries" >&2
  exit 1
fi
cargo packager signer sign "$tarball"

# The command ships outside the dmg, so it is notarized on its own, as a zip (notarytool takes no bare binary). A
# bare binary cannot be stapled: Gatekeeper fetches its ticket online the first time it runs.
cli="$(mktemp -d)"
cp "target/$target/release/noberro" "$cli/noberro"
codesign --force --options runtime --timestamp --entitlements "$entitlements" \
  --sign "$NOBERRO_SIGNING_IDENTITY" --identifier git.felipefdl.noberro.cli "$cli/noberro"
codesign --verify --strict --verbose=2 "$cli/noberro"
cp "$app/Contents/MacOS/noberro-tailcat" "$cli/"
cp -R "$app/Contents/Resources/Tailcat" "$cli/"
ditto -c -k "$cli" "$dist/cli.zip"
notarize "$dist/cli.zip"
rm "$dist/cli.zip"
cp "$licenses" "$cli/THIRD-PARTY-LICENSES.txt"
tar -C "$cli" -czf "$dist/noberro_${version}_${target}.tar.gz" noberro noberro-tailcat Tailcat THIRD-PARTY-LICENSES.txt
rm -rf "$cli"

ls -l "$dist"

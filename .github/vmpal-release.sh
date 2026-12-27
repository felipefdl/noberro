#!/usr/bin/env bash
# The macOS build of workflows/publish.yml, for a disposable macOS VM. Decrypts the workflow's signing values, runs the
# crates/noberro-app/bundle/release.sh of the source in ~/build with them and checks the four files it leaves in
# target/dist. That source may be an older tag without this script, so nothing here depends on where the script is.
#
# Needs: a RAM disk at /Volumes/VMPalKeys with the age key the values are encrypted to (age.key), and the workflow's
# artifact at ~/Desktop/signing.zip, which holds signing.age.
#
# Every secret, the keychain included, stays on the RAM disk and is erased on exit. The caller may forward this
# script's output, so it carries only the fixed messages below. The tools' own output goes to build.log on the RAM disk,
# which outlives the script, and ~/release-stage names the current step, or the one that failed.
set -euo pipefail
exec 3>&1 >/dev/null 2>&1
export TZ=UTC CARGO_TERM_COLOR=never RUSTUP_TOOLCHAIN=1.100.1

ram="/Volumes/VMPalKeys"
archive="$HOME/Desktop/signing.zip"
work=""
check=""
step=""

stage() {
  step="$1"
  echo "$step" >"$HOME/release-stage"
}

cleanup() {
  local code=$?
  trap - EXIT
  set +e
  [[ -z "$work" ]] || security delete-keychain "$work/signing.keychain-db"
  rm -rf "$ram/age.key" "$archive" ${work:+"$work"} ${check:+"$check"}
  [[ "$code" -eq 0 ]] || echo "release failed: $step" >&3
  exit "$code"
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

stage "opening the source"
cd "$HOME/build"

stage "preparing the RAM disk"
mount | grep -F " on $ram (" >/dev/null
exec >"$ram/build.log" 2>&1
work="$(mktemp -d "$ram/release.XXXXXX")"

stage "decrypting the signing values"
unzip -p "$archive" signing.age | age --decrypt -i "$ram/age.key" -o "$work/signing.json"
rm -f "$ram/age.key" "$archive"

stage "checking the signing values"
jq -e '
  ["APPLE_CERTIFICATE", "APPLE_CERTIFICATE_PASSWORD", "APPLE_SIGNING_IDENTITY", "APPLE_API_KEY", "APPLE_API_ISSUER",
   "APPLE_API_KEY_CONTENT", "PACKAGER_SIGN_PRIVATE_KEY", "PACKAGER_SIGN_PRIVATE_KEY_PASSWORD"] as $names
  | keys == ($names | sort) and all(.[]; type == "string" and test("[^[:space:]]"))
' "$work/signing.json"

secret() {
  jq -er --arg name "$1" '.[$name]' "$work/signing.json"
}
secret APPLE_CERTIFICATE | tr -d '[:space:]' | base64 -d >"$work/certificate.p12"
secret APPLE_API_KEY_CONTENT >"$work/api-key.p8"
certificate_password="$(secret APPLE_CERTIFICATE_PASSWORD)"
identity="$(secret APPLE_SIGNING_IDENTITY)"
api_key="$(secret APPLE_API_KEY)"
api_issuer="$(secret APPLE_API_ISSUER)"
packager_key="$(secret PACKAGER_SIGN_PRIVATE_KEY)"
packager_password="$(secret PACKAGER_SIGN_PRIVATE_KEY_PASSWORD)"
rm "$work/signing.json"

stage "importing the certificate"
keychain="$work/signing.keychain-db"
keychain_password="$(openssl rand -hex 32)"
security create-keychain -p "$keychain_password" "$keychain"
# Without options, it doesn't lock on sleep or after a while.
security set-keychain-settings "$keychain"
security unlock-keychain -p "$keychain_password" "$keychain"
security import "$work/certificate.p12" -k "$keychain" -f pkcs12 -P "$certificate_password" -T /usr/bin/codesign
rm "$work/certificate.p12"
# Lets codesign use the key without a dialog.
security set-key-partition-list -S apple-tool:,apple: -s -k "$keychain_password" "$keychain"
security list-keychains -d user -s "$keychain" /Library/Keychains/System.keychain \
  /System/Library/Keychains/SystemRootCertificates.keychain

# A new Mac lacks Apple's intermediate certificates, and codesign needs the one that issued the identity.
if ! security find-certificate -c "Developer ID Certification Authority" "$keychain"; then
  stage "getting Apple's intermediate certificates"
  for name in DeveloperIDCA DeveloperIDG2CA; do
    curl -fsS --retry 3 --max-time 60 -o "$work/$name.cer" "https://www.apple.com/certificateauthority/$name.cer"
  done
  security add-certificates -k "$keychain" "$work/DeveloperIDCA.cer" "$work/DeveloperIDG2CA.cer"
fi

stage "finding the signing identity"
security find-identity -p codesigning -v "$keychain" | grep -F -- "$identity"

version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
dist="target/dist"
dmg="$dist/Noberro_${version}_aarch64.dmg"
update="$dist/Noberro_${version}_aarch64.app.tar.gz"
cli="$dist/noberro_${version}_aarch64-apple-darwin.tar.gz"

stage "building the app"
echo "building" >&3
if ! NOBERRO_SIGNING_IDENTITY="$identity" APPLE_API_KEY="$api_key" APPLE_API_ISSUER="$api_issuer" \
  APPLE_API_KEY_PATH="$work/api-key.p8" CARGO_PACKAGER_SIGN_PRIVATE_KEY="$packager_key" \
  CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD="$packager_password" \
  ./crates/noberro-app/bundle/release.sh 3>&-; then
  # release.sh's own errors stay in the VM, so the files it got to tell where it stopped.
  if [[ -e "$update.sig" ]]; then
    stage "signing or notarizing the command"
  elif [[ -e "$update" ]]; then
    stage "signing the update"
  elif [[ -e "$dmg" ]]; then
    stage "signing or notarizing the dmg"
  elif [[ -e target/aarch64-apple-darwin/release/noberro-app ]]; then
    stage "bundling and signing the app"
  fi
  exit 1
fi

stage "checking the files in target/dist"
files=("$dist"/*)
# [ ] rather than [[ ]]: a failing [[ ]] doesn't trip set -e in macOS's bash 3.2.
[ "${#files[@]}" -eq 4 ]
for file in "$dmg" "$update" "$update.sig" "$cli"; do
  [ -s "$file" ]
done

# Any Developer ID Application certificate: an ad hoc or development signature passes a plain --verify.
developer_id='=anchor apple generic and certificate leaf[field.1.2.840.113635.100.6.1.13] exists'
check="$(mktemp -d)"

stage "checking the dmg"
codesign --verify --strict -R "$developer_id" "$dmg"
xcrun stapler validate "$dmg"

stage "checking the update"
tar -xzf "$update" -C "$check"
codesign --verify --deep --strict -R "$developer_id" "$check/Noberro.app"
xcrun stapler validate "$check/Noberro.app"

stage "checking the command"
tar -xzf "$cli" -C "$check"
for binary in noberro noberro-tailcat; do
  [ -x "$check/$binary" ]
  codesign --verify --strict -R "$developer_id" "$check/$binary"
done

stage "done"
echo "built, signed and notarized $version" >&3

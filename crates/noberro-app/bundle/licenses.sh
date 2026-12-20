#!/usr/bin/env bash
# Writes the third-party license notices of the release binaries (noberro-app and noberro) to one plain-text file:
# every crate the workspace links for aarch64-apple-darwin, rendered by cargo-about from about.toml and about.hbs at
# the repository root. Run by release.sh; nothing generated is committed, so the notices follow Cargo.lock.
#
#   crates/noberro-app/bundle/licenses.sh target/THIRD-PARTY-LICENSES.txt
set -euo pipefail
out=${1:?usage: licenses.sh <output file>}
cd "$(dirname "$0")/../../.."

if ! command -v cargo-about >/dev/null; then
  echo "cargo-about is missing (cargo install cargo-about --locked --features cli); no release ships without notices" >&2
  exit 1
fi
cargo about generate --workspace --locked --fail --output-file "$out" about.hbs

# aws-lc-sys bundles AWS-LC, whose LICENSE carries its, BoringSSL's, and OpenSSL's copyright notices; cargo-about
# cannot classify that file and renders bare SPDX texts instead, so the file is appended as the crate ships it.
dirs="$(cargo metadata --format-version 1 --locked --filter-platform aarch64-apple-darwin |
  jq -r '.packages[] | select(.name == "aws-lc-sys") | .manifest_path | rtrimstr("/Cargo.toml")')"
if [[ -z "$dirs" ]]; then
  echo "aws-lc-sys is no longer a dependency: drop its notice from licenses.sh" >&2
  exit 1
fi
while IFS= read -r dir; do
  {
    printf '\n================================================================================\n'
    printf 'AWS-LC, bundled by %s\n\n' "$(basename "$dir")"
    cat "$dir/LICENSE"
  } >>"$out"
done <<<"$dirs"

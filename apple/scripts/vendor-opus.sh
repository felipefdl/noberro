#!/usr/bin/env bash
# Vendors a libopus release into NoberroKit's COpus target: the release tarball, checked against Xiph's published
# SHA-256, reduced to the floating-point C sources its build lists use and their headers. No DNN features (deep PLC,
# DRED, OSCE), no SIMD sources. The build settings that configure would write to config.h are in Package.swift.
#
#   apple/scripts/vendor-opus.sh 1.6.1
set -euo pipefail

version=${1:?usage: vendor-opus.sh <version>}
apple=$(cd "$(dirname "$0")/.." && pwd)
target="$apple/NoberroKit/Sources/COpus"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

cd "$work"
curl -fsSLO "https://downloads.xiph.org/releases/opus/opus-$version.tar.gz"
expected=$(curl -fsSL https://downloads.xiph.org/releases/opus/SHA256SUMS.txt | awk -v f="opus-$version.tar.gz" '$2 == f { print $1 }')
actual=$(shasum -a 256 "opus-$version.tar.gz" | awk '{ print $1 }')
[ -n "$expected" ] && [ "$expected" = "$actual" ] || { echo "checksum mismatch for opus-$version.tar.gz" >&2; exit 1; }
tar xzf "opus-$version.tar.gz"
cd "opus-$version"

# The packet format and channel limits bound the byte fields. Keep the scaled rate wide until after division.
# Apply before replacing COpus so a changed upstream calculation stops the import for review.
patch -f -F 0 -p1 < "$apple/scripts/opus-narrowing.patch"

# The source lists of the floating-point build, read from the release's own make fragments.
sources() {
  awk -v name="$1" '
    $1 == name && $2 == "=" { listing = 1; next }
    listing {
      continued = /\\$/
      gsub(/\\/, "")
      for (i = 1; i <= NF; i++) print $i
      if (!continued) listing = 0
    }
  ' "$2"
}

rm -rf "$target"
mkdir -p "$target"
{
  sources CELT_SOURCES celt_sources.mk
  sources SILK_SOURCES silk_sources.mk
  sources SILK_SOURCES_FLOAT silk_sources.mk
  sources OPUS_SOURCES opus_sources.mk
  sources OPUS_SOURCES_FLOAT opus_sources.mk
} | sort -u | while read -r file; do
  mkdir -p "$target/$(dirname "$file")"
  cp "$file" "$target/$file"
done
for directory in celt silk silk/float src; do
  cp "$directory"/*.h "$target/$directory/"
done
mkdir -p "$target/include"
cp include/*.h "$target/include/"
cp COPYING "$target/COPYING"
echo "$version" > "$target/VERSION"
echo "vendored libopus $version ($(find "$target" -name '*.c' | wc -l | tr -d ' ') C files) into $target"

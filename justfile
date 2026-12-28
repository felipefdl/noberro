# Noberro recipes. The gate is `just check`; CI runs the same recipe.

set shell := ["bash", "-euo", "pipefail", "-c"]

default:
  @just --list

# Format the workspace.
fmt:
  cargo fmt --all
  cargo fmt --manifest-path tailcat/Cargo.toml --all

# Check formatting without writing.
fmt-check:
  cargo fmt --all --check

# Every member crate must inherit the workspace lints.
lints-inherit:
  #!/usr/bin/env bash
  set -euo pipefail
  fail=0
  while IFS= read -r -d '' f; do
    if ! grep -qF '[lints]' "$f" || ! grep -qF 'workspace = true' "$f"; then
      echo "missing [lints] workspace = true: $f" >&2
      fail=1
    fi
  done < <(find crates tailcat/helper -name Cargo.toml -print0)
  exit "$fail"

# RUSTSEC-2026-0724: zbus backported the fix. Remove with the exception in deny.toml.
_zbus-backport:
  test "$(date -u +%Y%m%d)" -lt 20270111
  test "$(awk -F '"' '/^name = "zbus"/ { getline; print $2 }' Cargo.lock)" = $'5.19.1\n6.9.0'

# Advisories, licenses, bans, and sources.
deny: _zbus-backport
  cargo deny --locked check

# Known vulnerabilities in the lockfile.
audit: _zbus-backport
  cargo audit --ignore RUSTSEC-2026-0724

# Unused dependencies.
machete:
  cargo machete

# Clippy over every target and feature, warnings as errors.
clippy:
  cargo clippy --workspace --all-targets --all-features -- -D warnings

# The whole test suite.
test:
  TZ=UTC cargo nextest run --workspace --no-tests=pass

# Clippy and tests for one package, for use while a change is in progress.
task pkg:
  cargo clippy -p {{pkg}} --all-targets --all-features -- -D warnings
  TZ=UTC cargo nextest run -p {{pkg}} --no-tests=pass

# A filtered subset of one package's tests: `just t noberro-agents 'test(restart)'`.
t pkg filter:
  TZ=UTC cargo nextest run -p {{pkg}} -E '{{filter}}'

# Build the menu bar app as "target/release/bundle/Noberro.app" (macOS).
app:
  crates/noberro-app/bundle/bundle.sh

# Build the isolated debug helper beside the command, menu bar app and loopback example.
tailcat:
  cargo build --locked --manifest-path tailcat/Cargo.toml --target-dir target
  mkdir -p target/debug/examples
  # Replace the executable instead of overwriting a signed image macOS may still have mapped.
  install -m 755 target/debug/noberro-tailcat{{if os() == "windows" { ".exe" } else { "" }}} target/debug/examples/

# Offline checks for the helper, isolated from the app's TLS dependencies.
[working-directory: 'tailcat']
tailcat-check:
  cargo fmt --all --check
  # RUSTSEC-2026-0620: see deny.toml. The helper enforces stable Rust at compile time.
  test "$(cargo tree --workspace --locked -i curve25519-dalek --depth 0 --prefix none)" = "curve25519-dalek v4.1.3"
  cargo deny --workspace --locked check
  cargo audit --ignore RUSTSEC-2026-0620
  cargo clippy --workspace --locked --all-targets --all-features -- -D warnings
  TZ=UTC cargo nextest run --workspace --locked --config-file ../.config/nextest.toml

# Live Tailcat interop: public relays, disposable pairings, scripted voice and chat (macOS).
tailcat-test: tailcat
  cargo build -q -p noberro-remote --example loopback
  cd apple/NoberroKit && TZ=UTC NOBERRO_TEST_TAILCAT=1 swift test --force-resolved-versions --filter TailcatLoopbackTests

# Build the menu bar app and open it.
run-app: app
  open "target/release/bundle/Noberro.app"

# Bump the version, commit, tag, and push. The tag runs .github/workflows/publish.yml: build, sign, and notarize for
# Apple Silicon, write the notes from CHANGELOG.md and the commits, publish the release, and update the Homebrew
# cask. A version with a "-" (0.2.0-rc1) becomes a draft prerelease instead, with no cask update. Releasing the
# version Cargo.toml already holds skips the commit and tags HEAD. See docs/release.md.
release version:
  #!/usr/bin/env bash
  set -euo pipefail
  version="{{version}}"
  if [[ ! "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]]; then
    echo "version must be X.Y.Z or X.Y.Z-pre" >&2
    exit 1
  fi
  # A stable release needs its section in CHANGELOG.md, which opens the release notes.
  if [[ "$version" != *-* ]] && ! awk -v heading="## $version - " 'index($0, heading) == 1 { found = 1 } END { exit !found }' CHANGELOG.md; then
    echo "CHANGELOG.md has no '## $version - <YYYY-MM-DD>' section: write it first" >&2
    exit 1
  fi
  if [[ "$(git branch --show-current)" != main ]]; then
    echo "release from main" >&2
    exit 1
  fi
  if ! git diff --quiet || ! git diff --cached --quiet; then
    echo "commit or stash changes first" >&2
    exit 1
  fi
  if git rev-parse -q --verify "refs/tags/v$version" >/dev/null || git ls-remote --exit-code --tags origin "refs/tags/v$version" >/dev/null; then
    echo "tag v$version already exists" >&2
    exit 1
  fi
  # Only [workspace.package] has a top-level version line: the crates inherit it and the workspace's own path
  # dependencies carry no version. -i with a suffix reads the same to BSD and GNU sed.
  sed -i.bak "s/^version = \"[^\"]*\"/version = \"$version\"/" Cargo.toml
  rm Cargo.toml.bak
  cargo update -w
  if ! git diff --quiet Cargo.toml Cargo.lock; then
    git add Cargo.toml Cargo.lock
    git commit -m "chore(release): v$version"
  fi
  git tag "v$version"
  # Atomic: a rejected main (behind origin) pushes no tag either.
  git push --atomic origin HEAD "v$version"

# The quality gate, cheapest step first.
check: fmt-check lints-inherit deny audit machete clippy test tailcat-check
  @echo "quality gate passed"

[working-directory: 'site']
_site-art:
  bun ./illustrations.js

# Serve the site with Bun's HTML dev server.
site: _site-art
  cd site && bun ./dev.js

# Bundle the site for GitHub Pages.
[working-directory: 'site']
site-build: _site-art
  rm -rf dist
  # Keep the preloaded font out of the CSS bundle.
  bun build ./index.html --minify --public-path=./ --external=./dm-sans.woff2 --outdir=dist
  cp dm-sans.woff2 share.jpg OFL.txt llms.txt sitemap.xml dist/

[working-directory: 'site']
_site-lint:
  bun fmt --check
  bun check
  bun lint --type-aware --max-warnings=0

# Check the site and test the files that Pages will serve.
site-check: _site-lint site-build
  cd site && TZ=UTC bun test

# Apple apps (macOS with Xcode only; not part of `check`). See apple/AGENTS.md.

apple_sources := "apple/NoberroKit/Package.swift apple/NoberroKit/Sources apple/NoberroKit/Tests apple/App apple/AppTests apple/AppUITests apple/Activity apple/CallerIdentity apple/CallerProvider apple/SharedIntents apple/Watch apple/LoopbackTests"

# Generate apple/Noberro.xcodeproj from apple/project.yml.
apple-gen:
  cd apple && xcodegen generate --quiet

# NoberroKit's tests on this Mac, with the integration tests against noberro-remote's loopback listener.
apple-test:
  cargo build -q -p noberro-remote --example loopback
  cd apple/NoberroKit && TZ=UTC swift test --force-resolved-versions

# Build every scheme for the simulators, warnings as errors.
apple-build: apple-gen
  #!/usr/bin/env bash
  set -euo pipefail
  cd apple
  for target in "Noberro:iOS Simulator" "NoberroActivity:iOS Simulator" "NoberroWatch:watchOS Simulator"; do
    xcodebuild -project Noberro.xcodeproj -scheme "${target%%:*}" -destination "generic/platform=${target#*:}" \
      -derivedDataPath .derived -onlyUsePackageVersionsFromResolvedFile -quiet build
  done

# Format lint, tests, and simulator builds of the Apple side.
apple-check:
  swift format lint --strict --recursive {{apple_sources}}
  just apple-test
  just apple-build
  @echo "apple gate passed"

# Pair and talk with noberro-remote's loopback listener from the app in an iOS simulator.
apple-loopback simulator="iPhone 17": apple-gen
  #!/usr/bin/env bash
  set -euo pipefail
  dir=$(mktemp -d)
  mkfifo "$dir/in"
  cargo build -q -p noberro-remote --example loopback
  sleep 600 > "$dir/in" < /dev/null 2> /dev/null &
  holder=$!
  target/debug/examples/loopback < "$dir/in" > "$dir/out" &
  server=$!
  disown $holder $server
  trap 'kill $server $holder 2>/dev/null; rm -rf "$dir"' EXIT
  until [ -s "$dir/out" ]; do
    kill -0 $server 2>/dev/null || { echo "the loopback listener did not start" >&2; exit 1; }
    sleep 0.2
  done
  uri=$(head -1 "$dir/out" | jq -r .uri)
  cd apple
  TEST_RUNNER_NOBERRO_LOOPBACK_URI="$uri" xcodebuild test -project Noberro.xcodeproj -scheme Noberro \
    -destination "platform=iOS Simulator,name={{simulator}}" -derivedDataPath .derived -quiet

# Releasing Noberro

How a release is built, signed, and published, and how the menu bar app updates itself. Releases on GitHub are for macOS on Apple Silicon only. The iPhone and Apple Watch apps ship through TestFlight instead; see [Apple apps](#apple-apps). The rules every release follows are in [AGENTS.md](../AGENTS.md#release).

## Cutting a release

- `just release <version>` is the whole release. It checks the version (`X.Y.Z` or `X.Y.Z-pre`), a clean `main`, and that the tag `v<version>` does not exist yet, here or on `origin`.
- A stable version needs its `## <version> - <YYYY-MM-DD>` section in `CHANGELOG.md` first, or `just release` refuses.
- It bumps `[workspace.package].version` in `Cargo.toml`, runs `cargo update -w`, commits `chore(release): v<version>`, tags `v<version>`, and pushes the commit and the tag together. The tag starts the publish workflow.
- Releasing the version `Cargo.toml` already holds makes no commit and tags `HEAD`.
- A version with a `-` (`0.2.0-rc1`) makes a draft prerelease to test by hand, with no Homebrew update.
- The push is atomic: when `origin/main` has moved on, neither the commit nor the tag is pushed. Delete the local tag (`git tag -d v<version>`), rebase, and run `just release` again.

## The publish workflow

`.github/workflows/publish.yml` runs on every `v*` tag. From **Actions > Publish Release > Run workflow**, the owner can also run it on `main`:

- Enter an existing unpublished tag to build that tag with the workflow from `main`. Use this to retry a release after fixing the workflow without moving the tag.
- Leave the tag blank to check signing and notarization without creating a release or updating Homebrew.
- Select `require_vmpal` to stop if the local Mac is unavailable instead of using a GitHub Mac.

- One run per tag at a time; a second run waits instead of cancelling the first.
- A failed run is re-run from the Actions page. A release that is still a draft gets its notes and files again. A published release is never modified: the run fails instead.

### The prepare job

Runs on Linux and refuses the release before anything is built:

- The tag must match the `Cargo.toml` version.
- The tag's release must not be published already.
- It writes the release notes with `scripts/release_notes.py`. A stable tag without its `CHANGELOG.md` section fails here.

The notes are the version's `CHANGELOG.md` section, then the conventional commits since the latest published release, grouped as Breaking changes, Security, Features, Fixes, Performance, and Other. `chore(release)` commits are left out, and so is the commit list when nothing else is left. A prerelease uses its own section, else the section of the version it leads to, else only the commits.

Preview the notes before a release with `scripts/release_notes.py v<version>`: for a tag that does not exist yet, the commits run up to `HEAD`.

### Building and signing

For the owner's runs, the workflow waits up to two minutes for a disposable Apple Silicon Mac in VMPal. Other contributors' runs use GitHub's `macos-26`. GitHub also supplies the Mac if the local worker is busy or offline. A failed build stops the release rather than trying the same build again on GitHub.

The guest generates a one-time key. GitHub encrypts the signing credentials for that guest, which imports them into a temporary keychain on a RAM disk. The worker copies the signed files to the unpublished GitHub draft and removes the guest from VMPal. GitHub credentials stay outside the guest.

Both paths use the workspace's pinned Rust, cargo-packager 0.11.8 and cargo-about 0.9.3. After importing the Developer ID certificate and checking the signing identity, the Mac runs `crates/noberro-app/bundle/release.sh`:

- Writes the third-party license notices first with `crates/noberro-app/bundle/licenses.sh` (see [Third-party notices](#third-party-notices)). Without cargo-about the release stops there.
- Builds `noberro-app` and `noberro-cli` for `aarch64-apple-darwin` with `NOBERRO_UPDATES=1` and `MACOSX_DEPLOYMENT_TARGET=13.0`.
- Wraps the app with `bundle.sh`, which copies the notices to `Noberro.app/Contents/Resources/THIRD-PARTY-LICENSES.txt` and signs it with the Developer ID identity, the hardened runtime, a secure timestamp, and `crates/noberro-app/bundle/Noberro.entitlements`.
- Puts the app in a dmg, signs the dmg, and notarizes it once. The ticket covers the app inside, so both the dmg and the app are stapled.
- Tars the stapled app with no AppleDouble (`._*`) entries or extended attributes, checks that `Noberro.app/` is the archive's first entry, and signs the tarball with minisign (`cargo packager signer sign`).
- Signs `noberro` and notarizes it in a zip with the signed `noberro-tailcat` helper. Bare binaries cannot be stapled, so Gatekeeper fetches their tickets online the first time they run. The command archive keeps the two executables together and includes `THIRD-PARTY-LICENSES.txt` and the `Tailcat/` notices.

### The publish job

Runs on Linux after the package job. It:

1. Writes `latest.json`. A missing asset or a missing or empty `.sig` fails the run.
2. Creates or updates the draft `Noberro v<version>` with the notes and every asset, so it is never public without its files.
3. Publishes a stable tag as the latest release. A tag with a `-` stays a draft prerelease.

### Assets

| Asset | What it is |
|---|---|
| `Noberro_<v>_aarch64.dmg` | the menu bar app, signed, notarized, and stapled, with its notices inside; what people install |
| `Noberro_<v>_aarch64.app.tar.gz` | `Noberro.app` at the archive root; what the updater downloads |
| `Noberro_<v>_aarch64.app.tar.gz.sig` | its minisign signature |
| `noberro_<v>_aarch64-apple-darwin.tar.gz` | the signed and notarized `noberro` command and adjacent `noberro-tailcat` helper, with third-party notices |
| `latest.json` | the update manifest |

`latest.json` follows cargo-packager-updater's format: `version`, empty `notes`, `pub_date`, and one platform, `macos-aarch64`, with the tarball's `signature`, `url`, and `format: "app"`.

### Third-party notices

The binaries redistribute third-party code, and its licenses (BSD-3-Clause for libopus and nnnoiseless with the RNNoise model, MIT, Apache-2.0, and others) require their notices to travel with them.

- `licenses.sh` runs `cargo about generate --workspace --locked --fail` with `about.toml` and the plain-text template `about.hbs` at the repository root. It covers every crate the workspace links for `aarch64-apple-darwin`, which is everything `noberro-app` and `noberro` link, leaving out dev-dependencies and Noberro's own crates.
- `about.toml` accepts the same licenses as `deny.toml`'s allow-list. `cargo deny` is the license gate; cargo-about only renders the texts, and `--fail` stops on any crate it cannot resolve.
- libopus reaches the app through `opusic-sys`, whose license file is Xiph's `COPYING` with its royalty-free patent notice, so the output carries it in full.
- AWS-LC, bundled by `aws-lc-sys`, keeps its BoringSSL and OpenSSL copyright notices in a combined `LICENSE` that cargo-about cannot classify. `licenses.sh` appends that file from the crate Cargo.lock resolves, and stops if `aws-lc-sys` is no longer a dependency.
- The file is generated for each release into `target/THIRD-PARTY-LICENSES.txt` and never committed, so it follows `Cargo.lock`. Local bundles from `just app` ship without it; set `NOBERRO_LICENSES` to a file `licenses.sh` wrote to include it.
- The iPhone and Apple Watch apps link libopus vendored in `apple/NoberroKit/Sources/COpus`. `apple/project.yml` copies its `COPYING` into both app bundles as a resource; `apple/scripts/vendor-opus.sh` replaces that file with each new libopus release.
- Swift Package Manager bundles the Tailcat client's notices with the iPhone app. The Mac bundle and command archive include the separately signed `noberro-tailcat` helper beside the executable and the locked crate's notices in `Tailcat/`. Review export compliance before an iPhone upload: the app includes encryption outside the system TLS stack.

### Entitlements

`Noberro.entitlements` holds only `com.apple.security.device.audio-input`: under the hardened runtime the microphone stays closed without it. Screen capture and the media key go through the Screen Recording and Accessibility permissions, which need no entitlement. Nothing sends Apple Events, uses the camera, or compiles code at run time. Local bundles (`just app`) use the same entitlements, signed ad hoc or with `NOBERRO_SIGNING_IDENTITY`.

## Homebrew

- Stable releases then run `.github/workflows/homebrew.yml`, called from `publish.yml` in the same run.
- It writes only `Casks/noberro.rb` in the shared `felipefdl/homebrew-tap`, with the deploy key `HOMEBREW_TAP_DEPLOY_KEY`. People install with `brew install --cask felipefdl/tap/noberro`.
- It is called, not triggered by the release event, because a release published with the workflow token triggers no other workflow.
- For a release that is already published, run it by hand (`workflow_dispatch`) with the tag. It refuses a prerelease tag and a release that is not published.
- The cask installs `Noberro.app` from the dmg on Apple Silicon and macOS 13 or later, with `auto_updates true` since the app updates itself. Its `zap` removes `~/Library/Application Support/noberro` (config, MCP token, paired devices, agent state), `~/Library/Caches/noberro`, and `~/Library/Logs/noberro`. The API keys stay in the keychain.
- The `noberro` command is not in the dmg, so the cask does not put it on `PATH`; it ships as its own tarball.

## Secrets

| Secret | Used for |
|---|---|
| `APPLE_CERTIFICATE` | Developer ID certificate (base64 p12) |
| `APPLE_CERTIFICATE_PASSWORD` | the certificate's password |
| `APPLE_SIGNING_IDENTITY` | the signing identity name |
| `APPLE_API_KEY` | App Store Connect API key ID, for notarization |
| `APPLE_API_ISSUER` | App Store Connect issuer ID |
| `APPLE_API_KEY_CONTENT` | App Store Connect API key file |
| `PACKAGER_SIGN_PRIVATE_KEY` | minisign key that signs the update tarball (`.sig`) |
| `PACKAGER_SIGN_PRIVATE_KEY_PASSWORD` | that key's password |
| `HOMEBREW_TAP_DEPLOY_KEY` | private half of a deploy key with write access on `felipefdl/homebrew-tap` |

The minisign public key in `crates/noberro-app/src/updater/` must match `PACKAGER_SIGN_PRIVATE_KEY`, or no update verifies.

## Self-update

The updater lives in `crates/noberro-app/src/updater/`.

- There is no setting. Only builds made with `NOBERRO_UPDATES=1` check for updates, so local builds never update.
- It reads `https://github.com/felipefdl/noberro/releases/latest/download/latest.json`, downloads the tarball for a newer version, and checks its minisign signature. Drafts and prereleases are never the latest release, so only a published stable release reaches it.
- It checks 15 seconds after launch and every four hours. **Check for updates** in Settings > About wakes the same loop, and the page shows how the last check ended.
- When an update is ready, the tray menu shows `Restart to update to <version>`. By then the new bundle is installed over the running one; choosing the item quits Noberro and opens the new version.
- A bundle that cannot be replaced without a password is not updated: a dmg run in place or a translocated copy, a folder or bundle the user cannot write, or a volume other than the temporary folder's. It downloads nothing and logs `update skipped: <reason>` once per run, in `~/Library/Logs/noberro/app.log`.

## Apple apps

- The iPhone and Apple Watch apps ship through TestFlight. Xcode Cloud archives every push to `main` with the workflow `TestFlight` of the product `Noberro`, after `apple/ci_scripts/ci_post_clone.sh` generates the Xcode project with XcodeGen.
- Commit `apple/NoberroKit/Package.resolved` with Swift dependency updates. `just apple-check` uses the checked-in versions with automatic resolution disabled, as in Xcode Cloud.
- Their version is `MARKETING_VERSION` in `apple/project.yml`, apart from the Rust workspace's version. The build number comes from Xcode Cloud.
- Details: [apple/AGENTS.md](../apple/AGENTS.md).

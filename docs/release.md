# Releasing Noberro

How a release is built, signed, and published, and how the menu bar app updates itself. Releases are for macOS on Apple Silicon only. The iPhone and Apple Watch apps ship separately through TestFlight and keep their own version in `apple/project.yml`.

## Cutting a release

1. On a clean `main`, run `just release <version>`. It checks the version (`X.Y.Z` or `X.Y.Z-pre`), bumps `[workspace.package].version` in `Cargo.toml`, runs `cargo update -w`, commits `chore(release): v<version>`, and tags `v<version>`. It does not push.
2. Push the commit and the tag: `git push origin HEAD v<version>`. The tag starts the publish workflow.
3. When the workflow finishes, open the draft release on GitHub, write its notes, and publish it.

Nothing reaches users until the draft is published: the updater reads `latest.json` from the latest published release.

## The publish workflow

`.github/workflows/publish.yml` runs on every `v*` tag, or by hand (`workflow_dispatch`), which releases the version in `Cargo.toml`.

- One run per ref at a time; a second run waits instead of cancelling the first.
- The `package` job runs on `macos-26` with the workspace's pinned Rust, cargo-packager 0.11.8, and cargo-about 0.9.3 (both cached).
- It imports the Developer ID certificate, checks that the signing identity is in the keychain, writes the App Store Connect key, then runs `crates/noberro-app/bundle/release.sh`.
- The `release` job runs on Linux. It checks that the tag matches the `Cargo.toml` version, writes `latest.json`, and creates the draft release `Noberro v<version>` with empty notes and every asset.
- A missing asset or a missing or empty `.sig` fails the run.
- Running again for a tag whose release is still a draft replaces its assets. A published release is never touched: the run fails instead.

### release.sh

- Writes the third-party license notices first with `crates/noberro-app/bundle/licenses.sh` (see [Third-party notices](#third-party-notices)). Without cargo-about the release stops there.
- Builds `noberro-app` and `noberro-cli` for `aarch64-apple-darwin` with `NOBERRO_UPDATES=1` and `MACOSX_DEPLOYMENT_TARGET=13.0`.
- Wraps the app with `bundle.sh`, which copies the notices to `Noberro.app/Contents/Resources/THIRD-PARTY-LICENSES.txt` and signs it with the Developer ID identity, the hardened runtime, a secure timestamp, and `crates/noberro-app/bundle/Noberro.entitlements`.
- Puts the app in a dmg, signs the dmg, and notarizes it once. The ticket covers the app inside, so both the dmg and the app are stapled.
- Tars the stapled app and signs the tarball with minisign (`cargo packager signer sign`).
- Signs the `noberro` binary the same way and notarizes it on its own, as a zip, since it ships outside the dmg. A bare binary cannot be stapled, so Gatekeeper fetches its ticket online the first time it runs. Its tarball holds `noberro` and `THIRD-PARTY-LICENSES.txt`.

### Assets

| Asset | What it is |
|---|---|
| `Noberro_<v>_aarch64.dmg` | the menu bar app, signed, notarized, and stapled, with its notices inside; what people install |
| `Noberro_<v>_aarch64.app.tar.gz` | `Noberro.app` at the archive root; what the updater downloads |
| `Noberro_<v>_aarch64.app.tar.gz.sig` | its minisign signature |
| `noberro_<v>_aarch64-apple-darwin.tar.gz` | the `noberro` command, signed and notarized, next to `THIRD-PARTY-LICENSES.txt` |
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

### Entitlements

`Noberro.entitlements` holds only `com.apple.security.device.audio-input`: under the hardened runtime the microphone stays closed without it. Screen capture and the media key go through the Screen Recording and Accessibility permissions, which need no entitlement. Nothing sends Apple Events, uses the camera, or compiles code at run time. Local bundles (`just app`) use the same entitlements, signed ad hoc or with `NOBERRO_SIGNING_IDENTITY`.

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

The minisign public key in `crates/noberro-app/src/updater/` must match `PACKAGER_SIGN_PRIVATE_KEY`, or no update verifies.

## Self-update

The updater lives in `crates/noberro-app/src/updater/`.

- There is no setting. Only builds made with `NOBERRO_UPDATES=1` check for updates, so local builds never update.
- It reads `https://github.com/felipefdl/noberro/releases/latest/download/latest.json`, downloads the tarball for a newer version, and checks its minisign signature.
- When an update is ready, the tray menu shows `Restart to update to <version>`. By then the new bundle is installed over the running one; choosing the item quits Noberro and opens the new version.

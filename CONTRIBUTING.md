# Contributing

Noberro is personal MIT open source maintained by Felipe Lima. Useful patches are welcome on [felipefdl/noberro](https://github.com/felipefdl/noberro).

## Language

American English in code, commits, docs, comments, and PR text.

## Toolchain

Rust 1.100.1 or later (`rust-version` in [Cargo.toml](Cargo.toml)), CMake with a C compiler for libopus, and [just](https://github.com/casey/just). The gate also runs `cargo deny`, `cargo audit`, `cargo machete`, and `cargo nextest`; install them with `cargo install`. Format and Clippy settings are in [rustfmt.toml](rustfmt.toml) and [clippy.toml](clippy.toml).

The Apple apps need macOS with Xcode and [XcodeGen](https://github.com/yonaskolb/XcodeGen). Install `jq` for `just apple-loopback`.

## Quality gate

From the repository root:

```bash
just check
```

That runs the format check, lint inheritance, `cargo deny`, `cargo audit`, `cargo machete`, Clippy with warnings as errors, and the tests. CI runs the same recipe on pushes to `main` and on pull requests. Do not land work that fails it.

Mid-change, `just task <crate>` runs Clippy and tests for one crate, and `just t <crate> '<nextest filter>'` runs a subset of its tests. Completion still needs `just check`.

Changes under `apple/` also need:

```bash
just apple-check
```

That runs `swift format lint`, NoberroKit's tests against the loopback listener, and simulator builds of every scheme. Every push to `main` also goes to TestFlight through Xcode Cloud.

A change to the menu bar app's UI is checked in the running app (`just run-app`), not only by builds and tests.

## Conventions

- The `AGENTS.md` files are the source of conventions: [AGENTS.md](AGENTS.md) at the root, and one in each crate and in [apple/](apple/AGENTS.md). Read the nearest one before changing code.
- [docs/remote-protocol.md](docs/remote-protocol.md) is the contract between `noberro-remote` and the Apple apps. Change it, the Rust side, and the Swift side in the same pull request.
- Tool names, arguments, and output formats change by clean cutover: update the tests and the README tool table in the same change, with no aliases.
- Testing against a live hc: never send to, interrupt, or stop terminals you did not start. Name your own test terminals `noberro-test-...`, run something harmless in them, and remove them when done.
- Conventional commits: `type(scope): subject` (lowercase subject, no trailing period). Release notes are written from them.
- Branches: `type/description` in kebab-case.
- Architecture forks with more than one valid option: open an issue before implementing.

## Releases

The maintainer cuts releases with `just release <version>`; see [docs/release.md](docs/release.md).

## Security

Report vulnerabilities privately, as [SECURITY.md](SECURITY.md) describes, not in a public issue.

## Git hygiene

- Never commit API keys, the MCP token, pairing files, or conversation transcripts
- Do not add `Co-Authored-By` trailers (including AI tooling attribution)
- Do not amend published history

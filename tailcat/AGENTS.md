# Tailcat transport

- Keep the Mac helper's `tailcat-rust` version identical to the Swift package pin in `apple/NoberroKit/Package.swift`. Tailcat brings in `ring` as well as AWS-LC. Install AWS-LC before starting Tailcat. Never link that dependency graph into the main Rust workspace.
- `crates/noberro-remote/src/tailcat.rs` owns the other end of the pipes. Change both ends together. Never print an address, key, command, or parser error to a log. Stop on EOF or a failed admission change.
- Admit only the paired phones the listener names. Forward only to the local listener, without terminating its TLS.
- The Swift client comes from the same upstream release as the crate. Ship the Swift package's resource bundle with the iPhone app and the crate's notices with the Mac helper.
- Run `just tailcat-check` for this workspace. `just check` includes it. Tests stay offline unless you opt into a live relay check with `just tailcat-test` on a Mac.

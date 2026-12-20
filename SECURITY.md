# Security

## Reporting a vulnerability

Report vulnerabilities privately through GitHub's private vulnerability reporting: open this repository's Security tab and choose "Report a vulnerability", or go to <https://github.com/felipefdl/noberro/security/advisories/new>. Do not open a public issue for a vulnerability.

Include what is affected, how to reproduce it, and what an attacker gains.

## Scope

These parts of Noberro guard access to the computer and are the most useful to report on:

- The MCP server (`crates/noberro-mcp-server`): Streamable HTTP guarded by a bearer token, sent as an `Authorization` header or as the last path segment, and the token file that holds it. A client with the token can start programs, type into terminals, and read their screens, as the [README](README.md#security) describes.
- Paired devices (`crates/noberro-remote`, [docs/remote-protocol.md](docs/remote-protocol.md)): the one-time pairing code, the certificate authority private to the computer, and the mutual TLS listener that paired phones and watches connect to.
- Self-update (`crates/noberro-app/src/updater/`, [docs/release.md](docs/release.md)): the update manifest and the minisign signature check on the downloaded app.
- Stored secrets (`crates/noberro-session`): voice provider API keys and MCP header values kept in the system keychain, out of the config file.

## Supported versions

Only the latest release receives security fixes.

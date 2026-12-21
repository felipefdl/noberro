# Noberro website

Use Bun 1.5's built-in HTML dev server, bundler, type checker, linter, formatter, and tests. No package install. From the repository root, `just site` serves the site and `just site-check` checks the published files under the GitHub Pages project path.

- Keep the page usable under `/noberro/`. Reference local resources relatively. Social metadata needs absolute URLs.
- Draw the product in SVG, not screenshots. The voice demo is a scripted example, never a microphone or provider connection. Keep the transcript, waveform and exchange timing in sync with `demo.mp3`.
- Keep install commands, platform requirements and provider details aligned with the root README.

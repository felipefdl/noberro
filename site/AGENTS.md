# Noberro website

Use Bun 1.5 built-ins, without a package install. From the repository root, `just site` runs the development server. Run `just site-check` before shipping: it checks formatting, types and lint, builds `site/dist/`, then tests what GitHub Pages will serve. Edit the sources, not `dist/` or `.art/`.

## Publishing and discovery

- GitHub Pages hosts the site under `/noberro/`. Use relative links for local files. Use the absolute production URL with a trailing slash for the canonical page, Open Graph URL, JSON-LD and sitemap. List pages, not section anchors, in `sitemap.xml`.
- Keep `llms.txt` a short public index of setup and reference links. Check install commands, requirements, provider details and documentation anchors against the [root README](../README.md). Keep repository instructions here, out of the published files.
- Bun hashes bundled assets. Serve fixed discovery paths in `dev.js` and copy them unchanged in `site-build`. Check that `llms.txt` and `sitemap.xml` return Markdown and XML, not the HTML fallback.

## Artwork and audio

- Draw the product in SVG, not screenshots. Edit the shared artwork in `forest.svg`, `mac.svg` and `phone.svg`. Restart `just site` after editing them: `illustrations.js` generates both palettes at startup. Let `<picture>` choose the theme because Safari can give an external SVG a different color scheme than the page.
- Keep the demo local and prerecorded. When replacing `demo.mp3`, update the transcript, per-turn `data-levels` and duration together. Check both speaker colors, seeking and the timer at desktop and phone widths. The waveform stays put as the digits change.

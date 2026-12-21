// Let the page choose the color scheme, even when Safari gives an external SVG a different one.
const DARK_QUERY = "@media (prefers-color-scheme: dark)";

for (const name of ["forest", "mac", "phone"]) {
  const svg = await Bun.file(`${name}.svg`).text();
  if (!svg.includes(DARK_QUERY)) {
    throw new Error(`${name}.svg: expected ${DARK_QUERY}`);
  }

  await Bun.write(`.art/${name}-light.svg`, svg.replaceAll(DARK_QUERY, "@media not all"));
  await Bun.write(`.art/${name}-dark.svg`, svg.replaceAll(DARK_QUERY, "@media all"));
}

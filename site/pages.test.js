import { expect, test } from "bun:test";

const PAGE = new URL("https://felipefdl.github.io/noberro/");
const DIST = new URL("./dist/", import.meta.url);

test("links and assets resolve under the GitHub Pages project path", async () => {
  const ids = new Set();
  const urls = new Set();
  const html = await Bun.file(new URL("index.html", DIST)).text();
  new HTMLRewriter()
    .on("*", {
      element(element) {
        const id = element.getAttribute("id");
        if (id) ids.add(id);

        const reference = element.getAttribute("src") ?? element.getAttribute("srcset") ?? element.getAttribute("href");
        if (reference) {
          const url = new URL(reference, PAGE);
          if (element.tagName !== "a" || url.origin === PAGE.origin) urls.add(url.href);
        }
      },
    })
    .on('meta[property="og:image"]', {
      element(element) {
        urls.add(new URL(element.getAttribute("content")).href);
      },
    })
    .transform(html);

  expect(urls).toContain(new URL("share.jpg", PAGE).href);
  for (const href of urls) {
    const url = new URL(href);
    if (url.protocol === "data:") continue;
    expect(href).toStartWith(PAGE.href);
    if (url.pathname === PAGE.pathname) {
      if (url.hash) expect(ids).toContain(decodeURIComponent(url.hash.slice(1)));
      continue;
    }

    const file = Bun.file(new URL(url.pathname.slice(PAGE.pathname.length), DIST));
    expect(await file.exists(), href).toBe(true);
    if (url.pathname.endsWith(".css")) {
      const css = await file.text();
      for (const [, asset] of css.matchAll(/url\(\s*["']?([^"')\s]+)["']?\s*\)/gi)) {
        if (!asset.startsWith("#")) urls.add(new URL(asset, url).href);
      }
    }
  }
});

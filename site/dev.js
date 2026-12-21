import home from "./index.html";

const server = Bun.serve({
  hostname: "127.0.0.1",
  development: true,
  routes: {
    "/": home,
    "/llms.txt": () => new Response(Bun.file("llms.txt")),
    "/sitemap.xml": () => new Response(Bun.file("sitemap.xml")),
  },
});

console.log(server.url.href);

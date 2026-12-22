// Minimal Bun server for the hako runtime smoke test: serves /health and
// exits 0 on SIGTERM so hako can propagate a graceful shutdown.
const server = Bun.serve({
  hostname: "0.0.0.0",
  port: 8080,
  fetch(req) {
    const { pathname } = new URL(req.url);
    if (pathname === "/health") {
      return new Response("ok\n");
    }
    return new Response("not found\n", { status: 404 });
  },
});

console.log(`bun_runtime_smoke listening on ${server.port}`);

process.on("SIGTERM", () => {
  server.stop(true);
  process.exit(0);
});

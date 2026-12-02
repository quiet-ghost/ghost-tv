import { Hono } from "hono";
import { serveStatic } from "hono/bun";

/** Serves only the dedicated compiled source tree, with no dashboard or development SPA fallback. */
export function createHuntOverlayAssets(root: string) {
  const app = new Hono();
  app.use("*", async (context, next) => {
    context.header("Referrer-Policy", "no-referrer");
    context.header("X-Content-Type-Options", "nosniff");
    context.header(
      "Content-Security-Policy",
      "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src https://assets.rbgcdn.com https://usercontent.cc; connect-src 'self'; font-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'",
    );
    await next();
  });
  app.get(
    "/hunt",
    serveStatic({
      root,
      path: "index.html",
      onFound(_path, context) {
        context.header("Cache-Control", "no-store");
      },
    }),
  );
  app.get("/assets/:name", async (context, next) => {
    if (!/^[\w-]+-[\w-]{8,}\.(?:js|css)$/.test(context.req.param("name")))
      return context.notFound();
    return serveStatic({
      root,
      precompressed: true,
      onFound(_path, response) {
        response.header("Vary", "Accept-Encoding");
        response.header("Cache-Control", "public, max-age=31536000, immutable");
      },
    })(context, next);
  });
  return app;
}

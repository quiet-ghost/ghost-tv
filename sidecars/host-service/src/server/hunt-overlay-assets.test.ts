import { expect, it } from "bun:test";
import { mkdtemp, mkdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { gzipSync, gunzipSync } from "node:zlib";
import { createHuntOverlayAssets } from "./hunt-overlay-assets";

it("serves only source HTML and hashed overlay assets, rejecting private paths and SPA fallbacks", async () => {
  const root = await mkdtemp(join(tmpdir(), "rainbet-overlay-assets-"));
  try {
    await mkdir(join(root, "assets"));
    const script = "console.log('source fixture');";
    await Promise.all([
      Bun.write(join(root, "index.html"), "<main>Overlay fixture</main>"),
      Bun.write(join(root, "assets/app-12345678.js"), script),
      Bun.write(join(root, "assets/app-12345678.js.gz"), gzipSync(script)),
      Bun.write(join(root, "assets/private.sqlite"), "PRIVATE"),
    ]);
    const app = createHuntOverlayAssets(root);
    const html = await app.request("/hunt");
    expect(html.status).toBe(200);
    expect(html.headers.get("Cache-Control")).toBe("no-store");
    expect(html.headers.get("Referrer-Policy")).toBe("no-referrer");
    expect(html.headers.get("Content-Security-Policy")).toContain("default-src 'none'");
    const asset = await app.request("/assets/app-12345678.js", {
      headers: { "Accept-Encoding": "gzip" },
    });
    expect(asset.headers.get("Content-Encoding")).toBe("gzip");
    expect(asset.headers.get("Cache-Control")).toContain("immutable");
    expect(gunzipSync(new Uint8Array(await asset.arrayBuffer())).toString()).toBe(script);
    for (const path of [
      "/",
      "/index.html",
      "/api/hunts",
      "/api/report",
      "/src/client/main.tsx",
      "/.env",
      "/data/ledger.sqlite",
      "/assets/private.sqlite",
      "/assets/../index.html",
      "/assets/%2e%2e%2findex.html",
      "/assets/app-12345678.js.map",
    ])
      expect((await app.request(path)).status).toBe(404);
    expect((await app.request("/hunt", { method: "POST" })).status).toBe(404);
  } finally {
    await rm(root, { recursive: true });
  }
});

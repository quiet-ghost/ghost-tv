import { afterAll, describe, expect, it } from "@effect/vitest";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

// fileURLToPath, not `.pathname`: on Windows that is `/D:/...`.
const worker = fileURLToPath(new URL("..", import.meta.url));
// Beside the packages, so the bundle finds @sentry/node as dist/ does.
const cache = join(worker, "..", "..", "node_modules", ".cache");
mkdirSync(cache, { recursive: true });
const outdir = mkdtempSync(join(cache, "ghost-tv-worker-bundle-"));
afterAll(() => rmSync(outdir, { recursive: true, force: true }));

// A network that fails at once (and a proxy that refuses, should anything get past it):
// nothing leaves the machine.
const offline = join(outdir, "offline.mjs");
const env = { ...process.env, GHOST_TV_SENTRY: "off", SENTRY_DSN_WORKER: "", NODE_USE_ENV_PROXY: "1",
  HTTPS_PROXY: "http://127.0.0.1:9", HTTP_PROXY: "http://127.0.0.1:9" };

describe("the built worker (build.ts)", () => {
  it("names the source file in its failure diagnostics, with and without Node's source maps", () => {
    const built = spawnSync(process.execPath, [join(worker, "build.ts"), outdir], { encoding: "utf8" });
    expect(built.status, built.stderr).toBe(0);
    writeFileSync(offline, 'globalThis.fetch = async () => { throw new TypeError("fetch failed"); };\n');
    const source = readFileSync(join(worker, "src", "youtube-fetch.ts"), "utf8").split("\n");
    const line = source.findIndex((text) => text.includes("fetch: (input, init) => fetch(input, init)")) + 1;
    expect(line).toBeGreaterThan(0);

    for (const flags of [[], ["--enable-source-maps"]]) {
      const run = spawnSync(process.execPath, [...flags, "--import", pathToFileURL(offline).href, join(outdir, "main.js")],
        { input: '{"id":"1","method":"search","query":"x"}\n', encoding: "utf8", env });
      expect(run.stdout, run.stderr).toContain(`Diagnostic: network/youtube-fetch:${line}.`);
    }
  }, 60_000);
});

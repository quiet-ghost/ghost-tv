import { afterAll, beforeAll, describe, expect, it } from "@effect/vitest";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { gunzipSync } from "node:zlib";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

// fileURLToPath, not `.pathname`: on Windows that is `/D:/...`.
const worker = fileURLToPath(new URL("..", import.meta.url));
// Beside the packages, so the bundle finds @sentry/node as dist/ does.
const cache = join(worker, "..", "..", "node_modules", ".cache");
mkdirSync(cache, { recursive: true });
const outdir = mkdtempSync(join(cache, "ghost-tv-worker-bundle-"));
afterAll(() => rmSync(outdir, { recursive: true, force: true }));

beforeAll(() => {
  const built = spawnSync(process.execPath, [join(worker, "build.ts"), outdir], { encoding: "utf8" });
  expect(built.status, built.stderr).toBe(0);
}, 60_000);

// A network that fails at once (and a proxy that refuses, should anything get past it):
// nothing leaves the machine.
const offline = join(outdir, "offline.mjs");
const env = { ...process.env, GHOST_TV_SENTRY: "off", SENTRY_DSN_WORKER: "", NODE_USE_ENV_PROXY: "1",
  HTTPS_PROXY: "http://127.0.0.1:9", HTTP_PROXY: "http://127.0.0.1:9" };

describe("the built worker (build.ts)", () => {
  it("names the source file in its failure diagnostics, with and without Node's source maps", () => {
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

/** An error event as Sentry posts it, as far as these tests read one. */
const PostedEvent = Schema.Struct({
  release: Schema.String,
  environment: Schema.String,
  exception: Schema.Struct({ values: Schema.Array(Schema.Struct({ type: Schema.String, value: Schema.String,
    mechanism: Schema.Struct({ type: Schema.String, handled: Schema.Boolean }) })) }),
  sdk: Schema.Struct({ integrations: Schema.Array(Schema.String) }),
});
type PostedEvent = typeof PostedEvent.Type;
// An envelope is a JSON value per line; its other lines (headers, sessions) aren't events.
const decodePostedEvent = Schema.decodeUnknownOption(Schema.fromJsonString(PostedEvent));
const decodePort = Schema.decodeUnknownSync(Schema.Struct({ port: Schema.Number }));

describe("the built worker's crash reports (instrument.js)", () => {
  const events: PostedEvent[] = [];
  // Sentry's stand-in, on this machine: the DSN names it, so no report leaves.
  const sentry = createServer((request, response) => {
    const chunks: Buffer[] = [];
    request.on("data", (chunk: Buffer) => chunks.push(chunk));
    request.on("end", () => {
      const body = Buffer.concat(chunks);
      const envelope = (request.headers["content-encoding"] === "gzip" ? gunzipSync(body) : body).toString("utf8");
      events.push(...envelope.split("\n").flatMap((line) => Option.toArray(decodePostedEvent(line))));
      response.end("{}");
      // Sessions and client reports are posted too, some before the event.
      if (events.length > 0) sentry.emit("reported");
    });
  });
  const crash = join(outdir, "crash.mjs");

  beforeAll(async () => {
    sentry.listen(0, "127.0.0.1");
    await once(sentry, "listening");
    writeFileSync(crash, [
      'if (process.argv[2] === "rejection") Promise.reject(new TypeError("synthetic rejection"));',
      'else setTimeout(() => { throw new RangeError("synthetic crash"); }, 0);',
      // Stays up for its report to go, and ends by itself if this test doesn't end it.
      "setTimeout(() => {}, 20_000);",
      "",
    ].join("\n"));
  });
  afterAll(() => { sentry.close(); });

  /** The event the preloaded instrument.js reports for crash.mjs failing as `kind`, and how the process ended. */
  async function report(kind: "exception" | "rejection"): Promise<{ event: PostedEvent | undefined; status: unknown }> {
    events.length = 0;
    const reporting = { ...process.env, GHOST_TV_SENTRY: "on", SENTRY_DSN_WORKER: `http://public@127.0.0.1:${decodePort(sentry.address()).port}/1`,
      GHOST_TV_SENTRY_RELEASE: "ghost-tv@0.0.0-test", GHOST_TV_SENTRY_ENVIRONMENT: "dev",
      // Straight to the stand-in, whatever proxy this machine has.
      no_proxy: "127.0.0.1", http_proxy: "", https_proxy: "" };
    const child = spawn(process.execPath, ["--import", pathToFileURL(join(outdir, "instrument.js")).href, crash, kind],
      { env: reporting, stdio: "ignore" });
    const exited = once(child, "exit");
    await Promise.race([once(sentry, "reported"), exited]);
    // An uncaught error ends the process once it is reported; a rejection leaves it running.
    if (kind === "rejection") child.kill();
    const [status] = await exited;
    return { status, event: events[0] };
  }

  const reported = { release: "ghost-tv@0.0.0-test", environment: "dev" };

  it("reports an uncaught error, then ends the process", async () => {
    const { event, status } = await report("exception");
    expect(event).toMatchObject({ ...reported, exception: { values: [{ type: "RangeError", value: "synthetic crash",
      mechanism: { type: "auto.node.onuncaughtexception", handled: false } }] } });
    expect(status).toBe(1);
  }, 30_000);

  it("reports an unhandled rejection", async () => {
    const { event } = await report("rejection");
    expect(event).toMatchObject({ ...reported, exception: { values: [{ type: "TypeError", value: "synthetic rejection",
      mechanism: { type: "auto.node.onunhandledrejection", handled: false } }] } });
  }, 30_000);

  // Sentry's defaults hook dozens of server frameworks and databases; a list that grows here
  // (an SDK upgrade, a default let back in) costs the worker's start.
  it("sets up only the integrations the worker uses", async () => {
    const { event } = await report("rejection");
    expect(event?.sdk.integrations).toEqual(["EventFilters", "FunctionToString", "LinkedErrors", "Dedupe", "NodeSystemError", "Console",
      "Http", "NodeFetch", "OnUncaughtException", "OnUnhandledRejection", "ContextLines", "ChildProcess", "ProcessSession", "Context",
      "SpanStreaming"]);
  }, 30_000);
});

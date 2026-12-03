import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { gunzipSync } from "node:zlib";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

/**
 * Smoke test of the compiled worker (build-exe.ts), with no network: Sentry is a stand-in on
 * 127.0.0.1 and the only request is one the worker refuses before any network.
 *
 * 1. Reports off: `{}` gets its refusal, the worker ends cleanly when stdin closes, and nothing is
 *    posted, though a DSN is set.
 * 2. Reports on: the same, and the preload ran: its session reaches the stand-in with the release
 *    and environment the app passes.
 * 3. A crash under the same runtime (src/crash-fixture.ts, compiled here for this machine): the
 *    report has the worker's integrations, and frames that name the source file.
 *
 * Usage: node exe-smoke.ts <compiled worker>   (step 3 needs `bun` on PATH)
 */

function fail(message: string): never {
  console.error(`exe-smoke: ${message}`);
  process.exit(1);
}

const exe = process.argv[2] ?? fail("usage: node exe-smoke.ts <compiled worker>");
const here = fileURLToPath(new URL(".", import.meta.url));
const RELEASE = "ghost-tv@0.0.0-test";

const Reply = Schema.Struct({ id: Schema.Null, ok: Schema.Literal(false), error: Schema.Struct({ code: Schema.String }) });
const Session = Schema.Struct({ sid: Schema.String, attrs: Schema.Struct({ release: Schema.String, environment: Schema.String }) });
const Frame = Schema.Struct({ filename: Schema.optional(Schema.String) });
const ErrorEvent = Schema.Struct({
  release: Schema.String,
  exception: Schema.Struct({ values: Schema.Array(Schema.Struct({
    type: Schema.String,
    mechanism: Schema.Struct({ type: Schema.String, handled: Schema.Boolean }),
    stacktrace: Schema.optional(Schema.Struct({ frames: Schema.Array(Frame) })),
  })) }),
  sdk: Schema.Struct({ integrations: Schema.Array(Schema.String) }),
});
type Session = typeof Session.Type;
type ErrorEvent = typeof ErrorEvent.Type;
const decodeReply = Schema.decodeUnknownOption(Schema.fromJsonString(Reply));
const decodeSession = Schema.decodeUnknownOption(Schema.fromJsonString(Session));
const decodeEvent = Schema.decodeUnknownOption(Schema.fromJsonString(ErrorEvent));
const decodePort = Schema.decodeUnknownSync(Schema.Struct({ port: Schema.Number }));

// Keep in step with worker-bundle.test.ts: the same setup as under Node.
const INTEGRATIONS = ["EventFilters", "FunctionToString", "LinkedErrors", "Dedupe", "NodeSystemError", "Console",
  "Http", "NodeFetch", "OnUncaughtException", "OnUnhandledRejection", "ContextLines", "ChildProcess", "ProcessSession", "Context",
  "SpanStreaming"];

// Sentry's stand-in: every envelope line it receives.
const lines: string[] = [];
const sentry = createServer((request, response) => {
  const chunks: Buffer[] = [];
  request.on("data", (chunk: Buffer) => chunks.push(chunk));
  request.on("end", () => {
    const body = Buffer.concat(chunks);
    lines.push(...(request.headers["content-encoding"] === "gzip" ? gunzipSync(body) : body).toString("utf8").split("\n"));
    response.end("{}");
    sentry.emit("posted");
  });
});
sentry.listen(0, "127.0.0.1");
await once(sentry, "listening");
const dsn = `http://public@127.0.0.1:${decodePort(sentry.address()).port}/1`;

// On Windows the worker gets only the system folder on its PATH: it must need no Node or Bun.
// (Windows' variable names ignore case: drop every spelling before setting it.)
const inherited = Object.fromEntries(Object.entries(process.env).filter(([name]) => process.platform !== "win32" || name.toUpperCase() !== "PATH"));
const path = process.platform === "win32" ? { PATH: join(process.env["SystemRoot"] ?? "C:\\Windows", "System32") } : {};

function env(reports: "on" | "off"): NodeJS.ProcessEnv {
  return { ...inherited, ...path, GHOST_TV_SENTRY: reports, SENTRY_DSN_WORKER: dsn, GHOST_TV_SENTRY_RELEASE: RELEASE,
    GHOST_TV_SENTRY_ENVIRONMENT: "dev", no_proxy: "127.0.0.1", NO_PROXY: "127.0.0.1", http_proxy: "", https_proxy: "",
    HTTP_PROXY: "", HTTPS_PROXY: "" };
}

/** Resolves with `found()`'s value once it has one, or fails after `ms`. */
async function until<A>(found: () => A | undefined, ms: number, what: string): Promise<A> {
  const deadline = Date.now() + ms;
  for (;;) {
    const value = found();
    if (value !== undefined) return value;
    if (Date.now() > deadline) fail(`${what} within ${ms / 1000} s.`);
    await new Promise((resolve) => { setTimeout(resolve, 50); });
  }
}

/** Sends `{}`, closes stdin, and checks the refusal and a clean exit. */
async function refusesAndExits(reports: "on" | "off"): Promise<number> {
  const started = Date.now();
  const child = spawn(exe, [], { env: env(reports), stdio: ["pipe", "pipe", "inherit"] });
  let stdout = "";
  child.stdout.on("data", (chunk: Buffer) => { stdout += chunk.toString("utf8"); });
  const exited = once(child, "exit");
  child.stdin.end("{}\n");
  const timer = setTimeout(() => { child.kill(); }, 30_000);
  const [code] = await exited;
  clearTimeout(timer);
  const replies = stdout.split("\n").filter((line) => line !== "");
  const reply = replies.length === 1 ? decodeReply(replies[0]) : Option.none();
  if (Option.isNone(reply) || reply.value.error.code !== "invalid_request") {
    fail(`reports ${reports}: expected one invalid_request reply on stdout, got ${JSON.stringify(stdout.slice(0, 400))}.`);
  }
  if (code !== 0) fail(`reports ${reports}: the worker exited with ${String(code)}, not 0, after stdin closed.`);
  return Date.now() - started;
}

function sessions(): Session[] {
  return lines.flatMap((line) => Option.toArray(decodeSession(line)));
}

try {
  const off = await refusesAndExits("off");
  // Anything the worker would post has had time to arrive.
  await new Promise((resolve) => { setTimeout(resolve, 1000); });
  if (lines.length > 0) fail(`reports off, yet the worker posted to Sentry: ${lines.join("\n").slice(0, 400)}`);
  console.log(`exe-smoke: reports off: refused {} and exited cleanly in ${off} ms; nothing posted`);

  const on = await refusesAndExits("on");
  const session = await until(() => sessions()[0], 10_000, "reports on, but no session reached the stand-in: the preload didn't run");
  if (session.attrs.release !== RELEASE || session.attrs.environment !== "dev") {
    fail(`reports on: the session has release ${session.attrs.release} and environment ${session.attrs.environment}, not ${RELEASE} and dev.`);
  }
  console.log(`exe-smoke: reports on: refused {} and exited cleanly in ${on} ms; Sentry set up (session for ${RELEASE})`);

  const scratch = mkdtempSync(join(tmpdir(), "ghost-tv-exe-smoke-"));
  try {
    const crash = join(scratch, process.platform === "win32" ? "crash.exe" : "crash");
    const built = spawnSync("bun", ["build", "--compile", "--sourcemap", "--no-compile-autoload-dotenv", "--no-compile-autoload-bunfig",
      join("src", "crash-fixture.ts"), "--outfile", crash], { cwd: here, encoding: "utf8" });
    if (built.error !== undefined || built.status !== 0) fail(`couldn't compile src/crash-fixture.ts (${built.error?.message ?? built.stderr}).`);
    lines.length = 0;
    const child = spawn(crash, [], { env: env("on"), stdio: "ignore" });
    const [code] = await once(child, "exit");
    const event = await until(() => lines.flatMap((line) => Option.toArray(decodeEvent(line)))[0], 10_000, "the crash wasn't reported");
    const error = event.exception.values[0];
    if (error?.type !== "RangeError" || error.mechanism.type !== "auto.node.onuncaughtexception" || error.mechanism.handled) {
      fail(`the crash's report isn't an unhandled RangeError: ${JSON.stringify(event.exception).slice(0, 400)}`);
    }
    if (code !== 1) fail(`the crash ended its process with ${String(code)}, not 1.`);
    if (JSON.stringify(event.sdk.integrations) !== JSON.stringify(INTEGRATIONS)) {
      fail(`the compiled worker sets up other integrations than under Node: ${event.sdk.integrations.join(", ")}`);
    }
    const files = (error.stacktrace?.frames ?? []).flatMap((frame) => frame.filename ?? []);
    if (!files.some((file) => /(?:^|[/\\])src[/\\]crash-fixture\.ts$/u.test(file))) {
      fail(`the crash's frames don't name src/crash-fixture.ts: ${files.join(", ")}`);
    }
    console.log(`exe-smoke: a crash is reported with the worker's integrations; frames: ${files.join(", ")}`);
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
} finally {
  sentry.close();
}

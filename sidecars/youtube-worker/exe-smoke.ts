import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { gunzipSync } from "node:zlib";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

/**
 * Smoke test of the compiled worker (build-exe.ts), with no network: Sentry is a stand-in on
 * 127.0.0.1, and the requests are answered without any (a refused `{}`, a browser import from a
 * synthetic Firefox profile).
 *
 * 1. Reports off: `{}` gets its refusal, the worker ends cleanly when stdin closes, and nothing is
 *    posted, though a DSN is set.
 * 2. Reports on: the same, and the preload ran: its session reaches the stand-in with the release
 *    and environment the app passes.
 * 3. A reply of a few MiB (the imported cookies) reaches a reader that is slow to take it, whole,
 *    and the worker still ends cleanly: stdout's back-pressure, and its flush at exit.
 * 4. A crash, reported. The shipped worker can't be made to crash on purpose, so this one is
 *    src/crash-fixture.ts (instrument.ts, then an uncaught error) built by build-exe.ts with the
 *    same Bun, target and flags: the same runtime and Sentry setup, another entry. Its report has
 *    the worker's integrations registered (names only: under Bun NodeFetch records no
 *    breadcrumbs or spans), the `runtime: bun` tag, and its frame marked in-app.
 *
 * Usage: node exe-smoke.ts <compiled worker> [--target <the worker's build-exe.ts target>]
 * (step 4 needs `bun` on PATH; the target defaults to the shipped Windows one on Windows and
 * bun-linux-x64-baseline elsewhere).
 */

class SmokeFailure extends Error {}

function fail(message: string): never {
  throw new SmokeFailure(message);
}

const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: { target: { type: "string", default: process.platform === "win32" ? "bun-windows-x64-baseline" : "bun-linux-x64-baseline" } },
});
const exe: string = positionals[0] ?? (() => {
  console.error("exe-smoke: usage: node exe-smoke.ts <compiled worker> [--target <target>]");
  return process.exit(1);
})();
const here = fileURLToPath(new URL(".", import.meta.url));
const RELEASE = "ghost-tv@0.0.0-test";

const Refusal = Schema.Struct({ id: Schema.Null, ok: Schema.Literal(false), error: Schema.Struct({ code: Schema.String }) });
const Imported = Schema.Struct({ id: Schema.Literal("7"), ok: Schema.Literal(true),
  result: Schema.Struct({ kind: Schema.Literal("browser_session"), cookie: Schema.String }) });
const Session = Schema.Struct({ sid: Schema.String, attrs: Schema.Struct({ release: Schema.String, environment: Schema.String }) });
const Frame = Schema.Struct({ filename: Schema.optional(Schema.String), in_app: Schema.optional(Schema.Boolean) });
const ErrorEvent = Schema.Struct({
  release: Schema.String,
  tags: Schema.optional(Schema.Record(Schema.String, Schema.String)),
  exception: Schema.Struct({ values: Schema.Array(Schema.Struct({
    type: Schema.String,
    mechanism: Schema.Struct({ type: Schema.String, handled: Schema.Boolean }),
    stacktrace: Schema.optional(Schema.Struct({ frames: Schema.Array(Frame) })),
  })) }),
  sdk: Schema.Struct({ integrations: Schema.Array(Schema.String) }),
});
type Session = typeof Session.Type;
const decodeRefusal = Schema.decodeUnknownOption(Schema.fromJsonString(Refusal));
const decodeImported = Schema.decodeUnknownOption(Schema.fromJsonString(Imported));
const decodeSession = Schema.decodeUnknownOption(Schema.fromJsonString(Session));
const decodeEvent = Schema.decodeUnknownOption(Schema.fromJsonString(ErrorEvent));
const decodePort = Schema.decodeUnknownSync(Schema.Struct({ port: Schema.Number }));

// Keep in step with worker-bundle.test.ts: the same setup as under Node.
const INTEGRATIONS = ["EventFilters", "FunctionToString", "LinkedErrors", "Dedupe", "NodeSystemError", "Console",
  "Http", "NodeFetch", "OnUncaughtException", "OnUnhandledRejection", "ContextLines", "ChildProcess", "ProcessSession", "Context",
  "SpanStreaming"];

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

/** The exit code of `child`, which must end within `ms`. */
async function exitOf(child: ReturnType<typeof spawn>, ms: number, what: string): Promise<number | null> {
  let late = false;
  const timer = setTimeout(() => { late = true; child.kill(); }, ms);
  await once(child, "exit");
  clearTimeout(timer);
  if (late) fail(`${what}: the process didn't end within ${ms / 1000} s, so it was stopped.`);
  return child.exitCode;
}

// Sentry's stand-in: every envelope line it receives.
const lines: string[] = [];
const sentry = createServer((request, response) => {
  const chunks: Buffer[] = [];
  request.on("data", (chunk: Buffer) => chunks.push(chunk));
  request.on("end", () => {
    const body = Buffer.concat(chunks);
    lines.push(...(request.headers["content-encoding"] === "gzip" ? gunzipSync(body) : body).toString("utf8").split("\n"));
    response.end("{}");
  });
});
const scratch = mkdtempSync(join(tmpdir(), "ghost-tv-exe-smoke-"));

// On Windows the worker gets only the system folder on its PATH: it must need no Node or Bun.
// (Windows' variable names ignore case: drop every spelling before setting it.)
const inherited = Object.fromEntries(Object.entries(process.env).filter(([name]) => process.platform !== "win32" || name.toUpperCase() !== "PATH"));
const path = process.platform === "win32" ? { PATH: join(process.env["SystemRoot"] ?? "C:\\Windows", "System32") } : {};

function env(reports: "on" | "off", dsn: string): NodeJS.ProcessEnv {
  return { ...inherited, ...path, GHOST_TV_SENTRY: reports, SENTRY_DSN_WORKER: dsn, GHOST_TV_SENTRY_RELEASE: RELEASE,
    GHOST_TV_SENTRY_ENVIRONMENT: "dev", XDG_RUNTIME_DIR: scratch, no_proxy: "127.0.0.1", NO_PROXY: "127.0.0.1",
    http_proxy: "", https_proxy: "", HTTP_PROXY: "", HTTPS_PROXY: "" };
}

/** Sends `{}`, closes stdin, and checks the refusal and a clean exit. */
async function refusesAndExits(reports: "on" | "off", dsn: string): Promise<number> {
  const started = Date.now();
  const child = spawn(exe, [], { env: env(reports, dsn), stdio: ["pipe", "pipe", "inherit"] });
  let stdout = "";
  child.stdout.on("data", (chunk: Buffer) => { stdout += chunk.toString("utf8"); });
  child.stdin.end("{}\n");
  const code = await exitOf(child, 30_000, `reports ${reports}`);
  const replies = stdout.split("\n").filter((line) => line !== "");
  const reply = replies.length === 1 ? decodeRefusal(replies[0]) : Option.none();
  if (Option.isNone(reply) || reply.value.error.code !== "invalid_request") {
    fail(`reports ${reports}: expected one invalid_request reply on stdout, got ${JSON.stringify(stdout.slice(0, 400))}.`);
  }
  if (code !== 0) fail(`reports ${reports}: the worker exited with ${String(code)}, not 0, after stdin closed.`);
  return Date.now() - started;
}

/** A Firefox profile whose youtube.com cookies (synthetic) make a reply of about `mib` MiB; and that reply's cookie. */
function bigProfile(mib: number) {
  const dir = join(scratch, "firefox-profile");
  mkdirSync(dir);
  const db = new DatabaseSync(join(dir, "cookies.sqlite"));
  db.exec("CREATE TABLE moz_cookies (host TEXT, name TEXT, value TEXT, originAttributes TEXT, creationTime INTEGER)");
  const insert = db.prepare("INSERT INTO moz_cookies VALUES ('.youtube.com', ?, ?, '', ?)");
  const cookies: Array<[string, string]> = [["SAPISID", "synthetic-sapisid"], ["LOGIN_INFO", "synthetic-login-info"]];
  for (let i = 0; i < mib; i++) cookies.push([`SYNTHETIC_${i}`, `${i}abcdefghijklmnopqrstuvwxyz0123456789`.repeat(2 ** 20 / 37 + 1).slice(0, 2 ** 20)]);
  cookies.forEach(([name, value], at) => insert.run(name, value, at));
  db.close();
  return { dir, cookie: cookies.map(([name, value]) => `${name}=${value}`).join("; ") };
}

/** Imports the big profile and reads the reply slowly: from a second late, then a chunk per 10 ms. */
async function bigReplyUnderBackPressure(dsn: string): Promise<string> {
  const { dir, cookie } = bigProfile(4);
  const child = spawn(exe, [], { env: env("off", dsn), stdio: ["pipe", "pipe", "inherit"] });
  const chunks: Buffer[] = [];
  const ended = once(child.stdout, "end");
  child.stdout.pause();
  setTimeout(() => { child.stdout.resume(); }, 1000);
  child.stdout.on("data", (chunk: Buffer) => {
    chunks.push(chunk);
    child.stdout.pause();
    setTimeout(() => { child.stdout.resume(); }, 10);
  });
  child.stdin.end(`${JSON.stringify({ id: "7", method: "browser_import", engine: "firefox", profile_dir: dir, keyring: [], site: "youtube" })}\n`);
  const code = await exitOf(child, 60_000, "the big reply");
  await ended;
  const stdout = Buffer.concat(chunks).toString("utf8");
  const replies = stdout.split("\n").filter((line) => line !== "");
  const reply = replies.length === 1 ? decodeImported(replies[0]) : Option.none();
  if (Option.isNone(reply)) fail(`the big reply didn't arrive as one browser_session reply: ${replies.length} lines, ${stdout.length} characters, starting ${JSON.stringify(stdout.slice(0, 200))}.`);
  if (reply.value.result.cookie !== cookie) fail(`the big reply arrived damaged: ${reply.value.result.cookie.length} of ${cookie.length} characters of the cookie, not equal.`);
  if (code !== 0) fail(`after the big reply the worker exited with ${String(code)}, not 0.`);
  return `${(stdout.length / 2 ** 20).toFixed(1)} MiB`;
}

function sessions(): Session[] {
  return lines.flatMap((line) => Option.toArray(decodeSession(line)));
}

async function smoke(): Promise<void> {
  sentry.listen(0, "127.0.0.1");
  await once(sentry, "listening");
  const dsn = `http://public@127.0.0.1:${decodePort(sentry.address()).port}/1`;

  const off = await refusesAndExits("off", dsn);
  // Anything the worker would post has had time to arrive.
  await new Promise((resolve) => { setTimeout(resolve, 1000); });
  if (lines.length > 0) fail(`reports off, yet the worker posted to Sentry: ${lines.join("\n").slice(0, 400)}`);
  console.log(`exe-smoke: reports off: refused {} and exited cleanly in ${off} ms; nothing posted`);

  const on = await refusesAndExits("on", dsn);
  const session = await until(() => sessions()[0], 10_000, "reports on, but no session reached the stand-in: the preload didn't run");
  if (session.attrs.release !== RELEASE || session.attrs.environment !== "dev") {
    fail(`reports on: the session has release ${session.attrs.release} and environment ${session.attrs.environment}, not ${RELEASE} and dev.`);
  }
  console.log(`exe-smoke: reports on: refused {} and exited cleanly in ${on} ms; Sentry set up (session for ${RELEASE})`);

  console.log(`exe-smoke: a ${await bigReplyUnderBackPressure(dsn)} reply reached a slow reader whole, and the worker exited cleanly`);

  const crash = join(scratch, process.platform === "win32" ? "crash.exe" : "crash");
  const built = spawnSync(process.execPath, [join(here, "build-exe.ts"), "--entry", join("src", "crash-fixture.ts"), "--target", values.target,
    "--outfile", crash], { encoding: "utf8" });
  if (built.error !== undefined || built.status !== 0) fail(`couldn't build src/crash-fixture.ts (${built.error?.message ?? built.stderr}).`);
  lines.length = 0;
  const code = await exitOf(spawn(crash, [], { env: env("on", dsn), stdio: "ignore" }), 30_000, "the crash");
  const event = await until(() => lines.flatMap((line) => Option.toArray(decodeEvent(line)))[0], 10_000, "the crash wasn't reported");
  const error = event.exception.values[0];
  if (error?.type !== "RangeError" || error.mechanism.type !== "auto.node.onuncaughtexception" || error.mechanism.handled) {
    fail(`the crash's report isn't an unhandled RangeError: ${JSON.stringify(event.exception).slice(0, 400)}`);
  }
  if (code !== 1) fail(`the crash ended its process with ${String(code)}, not 1.`);
  if (JSON.stringify(event.sdk.integrations) !== JSON.stringify(INTEGRATIONS)) {
    fail(`the compiled worker registers other integrations than under Node: ${event.sdk.integrations.join(", ")}`);
  }
  if (event.tags?.["runtime"] !== "bun") fail(`the crash's report isn't tagged runtime: bun (tags ${JSON.stringify(event.tags)}).`);
  const frames = error.stacktrace?.frames ?? [];
  // As Bun names them on this system, for the record (which slash Windows gets).
  console.log(`exe-smoke: crash frames: ${JSON.stringify(frames.map((frame) => [frame.filename, frame.in_app]))}`);
  const own = frames.find((frame) => /^src[/\\]crash-fixture\.ts$/u.test(frame.filename ?? ""));
  if (own === undefined) fail(`the crash's frames don't name src/crash-fixture.ts: ${frames.map((frame) => frame.filename).join(", ")}`);
  if (own.in_app !== true) fail(`the crash's own frame ${own.filename ?? ""} isn't marked in-app.`);
  console.log("exe-smoke: a crash is reported, tagged runtime: bun, its frame in-app, with the worker's integrations registered");
}

// Every failure is caught here, so the stand-in and the scratch folder always go before the exit.
const failure = await (async () => {
  try {
    await smoke();
    return null;
  } catch (error) {
    return error instanceof SmokeFailure ? error.message : String(error);
  }
})();
sentry.close();
// On Windows a program that has only just exited can still hold a file here for a moment.
try {
  rmSync(scratch, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
} catch (error) {
  console.warn(`exe-smoke: couldn't delete ${scratch} (${String(error)}); the result below stands.`);
}
if (failure !== null) {
  console.error(`exe-smoke: ${failure}`);
  process.exitCode = 1;
}

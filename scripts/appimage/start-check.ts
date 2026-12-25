/**
 * Whether the AppImage that ships opens its window on Linux (build.yml, dev builds): the window
 * appears, the page is drawn, the app keeps running, and closing the window ends it cleanly. The
 * in-app update has its own check (update-smoke.ts).
 *
 * As there, everything runs in a session of its own under a temporary folder: its own HOME and XDG
 * folders, an environment made from nothing, a headless sway, no session bus (so no keyring), and
 * stand-ins for the YouTube worker and the streamer tools, so it can run on a desktop in use. It
 * signals only processes it started.
 *
 * Usage: node scripts/appimage/start-check.ts --image <AppImage> --out <folder for logs and a screenshot>
 * Needs sway and grim.
 */
import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { appendFileSync, chmodSync, existsSync, mkdirSync, mkdtempSync, openSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";

// A bare or splash surface has a handful of colours; a page of anti-aliased text and icons, hundreds.
const DRAWN_COLOURS = 200;

const sleep = (ms: number): Promise<void> => new Promise<void>((done) => setTimeout(() => done(), ms));
const sha = (file: string): string => createHash("sha256").update(readFileSync(file)).digest("hex");

/** Waits until `done`, for `seconds` at most; whether it was in time. */
async function within(seconds: number, done: () => boolean): Promise<boolean> {
  const deadline = Date.now() + seconds * 1000;
  while (!done()) {
    if (Date.now() >= deadline) return false;
    await sleep(500);
  }
  return true;
}

const { values: args } = parseArgs({ options: { image: { type: "string" }, out: { type: "string" } } });
if (args.image === undefined || args.out === undefined) {
  console.error("usage: node scripts/appimage/start-check.ts --image <AppImage> --out <dir>");
  process.exit(2);
}
const image = resolve(args.image);
const out = resolve(args.out);
mkdirSync(out, { recursive: true });

// ── The session ────────────────────────────────────────────────────────────────────────────
// Short: a Wayland socket's path must fit in about 108 bytes.
const box = realpathSync(mkdtempSync(join(tmpdir().length <= 40 ? tmpdir() : "/tmp", "gts-")));
const home = join(box, "home");
const xdg = { config: join(box, "config"), state: join(box, "state"), cache: join(box, "cache"), data: join(box, "data"), run: join(box, "run") };
const temp = join(box, "tmp");
for (const dir of [home, ...Object.values(xdg), temp, join(xdg.config, "ghost-tv")]) mkdirSync(dir, { recursive: true });
chmodSync(xdg.run, 0o700);
// No update check: a dev build would fetch the newest published one over the file being checked.
writeFileSync(join(xdg.config, "ghost-tv", "settings.json"), JSON.stringify({ check_updates: false, update_tools: false }));

// Stand-ins, so nothing reaches YouTube or Twitch: a worker that never answers, tools that fail.
const worker = join(box, "worker.cjs");
writeFileSync(worker, 'process.stdin.resume();\nprocess.stdin.on("end", () => process.exit(0));\n');
const noTool = join(box, "no-tool");
writeFileSync(noTool, "#!/bin/sh\nexit 1\n", { mode: 0o755 });

/** The environment of everything in the session: nothing of the caller's. */
const env: NodeJS.ProcessEnv = {
  PATH: process.env["PATH"] ?? "/usr/local/bin:/usr/bin:/bin",
  LANG: "C.UTF-8",
  HOME: home,
  XDG_CONFIG_HOME: xdg.config,
  XDG_STATE_HOME: xdg.state,
  XDG_CACHE_HOME: xdg.cache,
  XDG_DATA_HOME: xdg.data,
  XDG_RUNTIME_DIR: xdg.run,
  XDG_SESSION_TYPE: "wayland",
  TMPDIR: temp,
  // Nothing listens there: no session bus, and none gets started.
  DBUS_SESSION_BUS_ADDRESS: `unix:path=${join(xdg.run, "no-bus")}`,
  // Software rendering: there may be no GPU, and the check needs none.
  LIBGL_ALWAYS_SOFTWARE: "1",
  GHOST_TV_KEYRING: "memory",
  GHOST_TV_WORKER: worker,
  GHOST_TV_YTDLP: noTool,
  GHOST_TV_STREAMLINK: noTool,
};
const icds = "/usr/share/vulkan/icd.d";
const lavapipe = existsSync(icds) ? readdirSync(icds).find((n) => n.startsWith("lvp_icd") && n.endsWith(".json")) : undefined;
if (lavapipe !== undefined) {
  env["VK_DRIVER_FILES"] = join(icds, lavapipe);
  env["VK_ICD_FILENAMES"] = join(icds, lavapipe);
}

let compositor: number | undefined;
/** The processes the session started, told apart by its HOME; not the compositor. */
function sessionProcesses(): number[] {
  return readdirSync("/proc").flatMap((name) => {
    if (!/^\d+$/.test(name) || Number(name) === compositor) return [];
    try {
      return readFileSync(`/proc/${name}/environ`, "utf8").split("\0").includes(`HOME=${home}`) ? [Number(name)] : [];
    } catch {
      // Gone meanwhile, or another user's.
      return [];
    }
  });
}

/** Ends what is left and removes the session's folder. */
function removeSession(): void {
  for (const pid of [...sessionProcesses(), ...(compositor === undefined ? [] : [compositor])]) {
    try {
      process.kill(pid, "SIGKILL");
    } catch {
      // Gone already.
    }
  }
  // A mount left by an AppImage that was killed.
  for (const line of readFileSync("/proc/self/mounts", "utf8").split("\n")) {
    const point = line.split(" ")[1];
    if (point?.startsWith(`${box}/`)) spawnSync("fusermount3", ["-u", "-z", point]);
  }
  rmSync(box, { recursive: true, force: true });
}
for (const interrupt of ["SIGINT", "SIGTERM"] as const) {
  process.on(interrupt, () => {
    removeSession();
    process.exit(1);
  });
}

// ── The compositor ─────────────────────────────────────────────────────────────────────────
/** Starts sway and points the session's environment at it; why not, when it didn't come up. */
async function startSway(): Promise<string | undefined> {
  const config = join(box, "sway.conf");
  writeFileSync(config, "xwayland disable\noutput HEADLESS-1 resolution 1440x900\ndefault_border none\n");
  const logFile = join(out, "sway.log");
  const log = openSync(logFile, "w");
  // --unsupported-gpu: sway otherwise refuses to start beside NVIDIA's driver, which it won't use.
  const child = spawn("sway", ["--unsupported-gpu", "-c", config], {
    env: { ...env, WLR_BACKENDS: "headless", WLR_LIBINPUT_NO_DEVICES: "1", WLR_RENDERER: "pixman" },
    stdio: ["ignore", log, log],
  });
  compositor = child.pid;
  let failed = "";
  child.once("error", (e) => (failed = e.message));
  let display: string | undefined;
  let ipc: string | undefined;
  await within(10, () => {
    const sockets = readdirSync(xdg.run);
    display = sockets.find((n) => /^wayland-\d+$/.test(n));
    ipc = sockets.find((n) => n.startsWith("sway-ipc.") && n.endsWith(".sock"));
    return failed !== "" || child.exitCode !== null || (display !== undefined && ipc !== undefined);
  });
  if (display === undefined || ipc === undefined) return `no headless sway (is sway installed?) ${failed}\n${readFileSync(logFile, "utf8")}`;
  env["WAYLAND_DISPLAY"] = display;
  env["SWAYSOCK"] = join(xdg.run, ipc);
  return undefined;
}

interface Rect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

/** A node of sway's tree; a window is one with a process. */
interface Node {
  readonly id: number;
  readonly pid?: number;
  readonly app_id?: string | null;
  readonly rect: Rect;
  readonly nodes?: readonly Node[];
  readonly floating_nodes?: readonly Node[];
}

/** The app's window: one of the session's processes', or one with the app's id. */
function appWindow(): Node | undefined {
  const r = spawnSync("swaymsg", ["-t", "get_tree"], { env, encoding: "utf8", timeout: 10_000 });
  if (r.status !== 0) return undefined;
  const root: Node = JSON.parse(r.stdout);
  const ours = new Set(sessionProcesses());
  const search = (node: Node): Node | undefined => {
    if (node.pid !== undefined && (ours.has(node.pid) || node.app_id === "ghost-tv")) return node;
    for (const child of [...(node.nodes ?? []), ...(node.floating_nodes ?? [])]) {
      const found = search(child);
      if (found !== undefined) return found;
    }
    return undefined;
  };
  return search(root);
}

let pictureError = "";
/** How many colours the screen shows where the window is. */
function coloursIn(area: Rect): number {
  const r = spawnSync("grim", ["-t", "ppm", "-"], { env, timeout: 30_000, maxBuffer: 64 * 1024 * 1024 });
  const header = /^P6\n(\d+) (\d+)\n255\n/.exec(r.stdout?.subarray(0, 32).toString("latin1") ?? "");
  if (header === null) {
    pictureError = `; grim took no picture: ${r.error?.message ?? String(r.stderr)}`;
    return 0;
  }
  const [offset, width, height] = [header[0].length, Number(header[1]), Number(header[2])];
  const colours = new Set<number>();
  for (let y = Math.max(0, area.y); y < Math.min(height, area.y + area.height); y++) {
    for (let x = Math.max(0, area.x); x < Math.min(width, area.x + area.width); x++) colours.add(r.stdout.readUIntBE(offset + (y * width + x) * 3, 3));
  }
  return colours.size;
}

/** A picture for whoever reads the logs; without one the check's own result stands. */
function screenshot(name: string): void {
  spawnSync("grim", [join(out, name)], { env, timeout: 30_000 });
}

// ── The check ──────────────────────────────────────────────────────────────────────────────
/** The started app: what it has printed, and how it ended once it has. */
interface App {
  output: string;
  ended: string | undefined;
}
const app: App = { output: "", ended: undefined };

function start(): void {
  // As smoke.sh: without FUSE the AppImage unpacks itself to run.
  const probe = spawnSync(image, ["--version"], { env, timeout: 60_000 });
  const extract: NodeJS.ProcessEnv = probe.status === 0 ? {} : { APPIMAGE_EXTRACT_AND_RUN: "1" };
  const child = spawn(image, [], { env: { ...env, ...extract }, cwd: home, stdio: ["ignore", "pipe", "pipe"] });
  const heard = (chunk: Buffer): void => {
    app.output += chunk.toString();
    appendFileSync(join(out, "app.log"), chunk);
  };
  child.stdout?.on("data", heard);
  child.stderr?.on("data", heard);
  child.once("exit", (code, by) => (app.ended = by === null ? `status ${code}` : `signal ${by}`));
  child.once("error", (e) => {
    heard(Buffer.from(`couldn't start: ${e.message}\n`));
    app.ended = "it couldn't be started";
  });
}

/** What's wrong with the app's start and quit, or `undefined` when nothing is. */
async function check(): Promise<string | undefined> {
  start();
  await within(60, () => app.ended !== undefined || appWindow() !== undefined);
  if (app.ended !== undefined) return `the app ended (${app.ended}) before its window appeared`;
  const window = appWindow();
  if (window === undefined) return "no window within 60 s";
  console.log("the window is up");

  let colours = 0;
  const drawn = await within(60, () => {
    colours = coloursIn(appWindow()?.rect ?? window.rect);
    return app.ended !== undefined || colours >= DRAWN_COLOURS;
  });
  if (app.ended !== undefined) return `the app ended (${app.ended}) before it drew its page`;
  if (!drawn) return `the window shows no page after 60 s (${colours} colours, a drawn page has ${DRAWN_COLOURS} or more)${pictureError}`;
  console.log(`the page is drawn: ${colours} colours in the window`);

  // A new version has to survive 10 s to be kept.
  await within(12, () => app.ended !== undefined);
  if (app.ended !== undefined) return `the app ended (${app.ended}) within 12 s of drawing its page`;
  screenshot("window.png");

  const closed = spawnSync("swaymsg", [`[con_id=${window.id}] kill`], { env, encoding: "utf8", timeout: 10_000 });
  if (closed.status !== 0) return `sway couldn't close the window: ${closed.error?.message ?? closed.stdout}`;
  await within(20, () => app.ended !== undefined && sessionProcesses().length === 0);
  if (app.ended === undefined) return "the app didn't quit within 20 s of its window being closed";
  if (app.ended !== "status 0") return `closing the window ended the app with ${app.ended}, not status 0`;
  const left = sessionProcesses();
  if (left.length > 0) return `processes are left 20 s after the window was closed: ${left.join(", ")}`;
  return undefined;
}

let failure: string | undefined;
try {
  const before = sha(image);
  writeFileSync(join(out, "app.log"), "");
  failure = (await startSway()) ?? (await check());
  // The last of its output may still be on the way.
  await sleep(500);
  if (app.output.includes("panicked")) failure ??= "the app's output says it panicked";
  if (sha(image) !== before) failure ??= "the AppImage's bytes changed while it ran";
} catch (error) {
  failure = String(error instanceof Error ? (error.stack ?? error.message) : error);
} finally {
  if (failure !== undefined && env["WAYLAND_DISPLAY"] !== undefined) screenshot("failure.png");
  removeSession();
}

const summary = process.env["GITHUB_STEP_SUMMARY"];
const line =
  failure === undefined
    ? "The AppImage opened its window, drew its page, kept running and quit cleanly when the window was closed."
    : `**The AppImage failed the start check**: ${failure.split("\n")[0]}`;
if (summary !== undefined && summary !== "") appendFileSync(summary, `${line}\n`);
if (failure === undefined) console.log("start check: passed");
else {
  console.error(`::error::start-check: ${failure}`);
  console.error(`the app said:\n${app.output.replace(/^/gm, "    ")}\nlogs are in ${out}; nothing is published from a build that fails this.`);
}
// Exits rather than returns: a killed app's output pipes can hold the loop open.
process.exit(failure === undefined ? 0 : 1);

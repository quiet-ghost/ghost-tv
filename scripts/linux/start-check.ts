/**
 * The interface answers clicks and keys while the app starts, proved in a real window on a private headless
 * Sway: with no fault, with a graphics driver made slow (slow-driver.c) and with every core kept busy.
 *
 * Usage: node scripts/linux/start-check.ts --app <ghost-tv binary> --out <folder> [--runs N] [--software]
 *
 * Needs sway, grim, wtype, cc and the Vulkan headers. With --software the compositor and the app draw
 * without a GPU (llvmpipe). Each run's app and Sway logs go into <folder>.
 */
import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { accessSync, closeSync, constants, existsSync, mkdirSync, mkdtempSync, openSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createConnection } from "node:net";
import { availableParallelism, tmpdir } from "node:os";
import { delimiter, join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { parseArgs } from "node:util";
import { fail, run, runCheck, step, summary } from "../windows/run.ts";

const CHECK = "start-up";

interface Case {
  readonly name: string;
  /** `SLOW_EGL_MS`: mpv's thread holds the driver at least this long; 0 for no fault. */
  readonly eglMs: number;
  /** `SLOW_VULKAN_MS`: making the Vulkan device takes at least this long; 0 for no fault. */
  readonly vulkanMs: number;
  /** Twice as many busy processes as cores. */
  readonly load: boolean;
}

const CASES: readonly Case[] = [
  { name: "plain", eglMs: 0, vulkanMs: 0, load: false },
  { name: "driver-busy", eglMs: 4_000, vulkanMs: 0, load: false },
  { name: "vulkan-slow", eglMs: 0, vulkanMs: 4_000, load: false },
  { name: "load", eglMs: 0, vulkanMs: 0, load: true },
];

const [ANSWER_MS, SOFTWARE_ANSWER_MS, GIVE_UP_MS] = [1_000, 2_500, 10_000] as const;
const [SHOW_MS, EXIT_MS, LETTER_EVERY_MS] = [20_000, 10_000, 400] as const;
/** From the app's start, for the window to move to the GPU and answer there. */
const [HAND_OVER_MS, SOFTWARE_HAND_OVER_MS] = [30_000, 60_000] as const;
const LETTERS_AFTER_HAND_OVER = 5;
/**
 * A held driver is released once this many letters were answered. Fewer pass when the hold's cap ends it
 * first, as on a slow machine whose window shows late.
 */
const [LETTERS_TO_RELEASE, LEAST_WHILE_HELD] = [5, 3] as const;
/** The field is cleared after this many, while what's typed still fits in `TEXT`. */
const LETTERS_IN_FIELD = 20;
/** The blinking caret alone changes no more columns than this; a typed letter, which moves it too, changes more. */
const CARET_COLUMNS = 4;

const HOLDING = "slow-driver: mpv-render holds the driver";
const DEVICE_HELD = "slow-driver: vkCreateDevice is held";
const SWAPCHAIN = "slow-driver: swapchain made";
const RELEASED = "slow-driver: released";
const AT_CAP = "slow-driver: released at the cap";

interface Region {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

/** The search field of the signed-out page in a 1600x1000 window, and where the typed text grows. */
const FIELD: Region = { x: 424, y: 8, width: 640, height: 40 };
const TEXT: Region = { x: 470, y: 12, width: 200, height: 32 };

interface Options {
  readonly app: string;
  readonly out: string;
  readonly runs: number;
  readonly software: boolean;
  readonly cores: number;
  /** The caller's environment without its session: nothing here may reach the desktop it runs on. */
  readonly env: NodeJS.ProcessEnv;
}

/** A process started here, leading a group of its own, so ending it ends what it started too. */
class Owned {
  static readonly live = new Set<Owned>();
  readonly #child: ChildProcess;
  readonly #exited: Promise<void>;
  #ended: string | null = null;

  constructor(command: string, args: readonly string[], env: NodeJS.ProcessEnv, output: number | "ignore") {
    this.#child = spawn(command, args, { env, detached: true, stdio: ["ignore", output, output] });
    this.#exited = new Promise((done) => {
      this.#child.once("exit", (code, signal) => {
        this.#ended = signal ?? `code ${code}`;
        done();
      });
      this.#child.once("error", (error) => {
        this.#ended = error.message;
        done();
      });
    });
    Owned.live.add(this);
  }

  /** How it ended; null while it runs. */
  get ended(): string | null {
    return this.#ended;
  }

  async exitsWithin(ms: number): Promise<boolean> {
    const timer = new AbortController();
    const exited = await Promise.race([this.#exited.then(() => true), delay(ms, false, { signal: timer.signal })]);
    timer.abort();
    return exited;
  }

  signal(signal: NodeJS.Signals): void {
    const pid = this.#child.pid;
    if (pid === undefined) return;
    try {
      process.kill(-pid, signal);
    } catch {
      // The whole group has gone.
    }
  }

  async end(): Promise<void> {
    this.signal("SIGTERM");
    await this.exitsWithin(3_000);
    this.signal("SIGKILL");
    await this.#exited;
    Owned.live.delete(this);
  }
}

function uint(value: number): Buffer {
  const bytes = Buffer.alloc(4);
  bytes.writeUInt32LE(value);
  return bytes;
}

/** A Wayland string: its length with the NUL, then the bytes, padded to four. */
function text(value: string): Buffer {
  const bytes = Buffer.alloc(Math.ceil((value.length + 1) / 4) * 4);
  bytes.write(value);
  return Buffer.concat([uint(value.length + 1), bytes]);
}

/**
 * A headless seat has no pointer, so the app binds no `wl_pointer` and `swaymsg`'s clicks reach nobody. This
 * plugs in a virtual one, speaking Wayland itself, which stays until the returned function is called.
 */
async function plugPointer(socket: string): Promise<() => void> {
  const manager = "zwlr_virtual_pointer_manager_v1";
  const wire = createConnection(socket);
  const send = (object: number, opcode: number, ...args: readonly Buffer[]): void => {
    const body = Buffer.concat(args);
    wire.write(Buffer.concat([uint(object), uint((8 + body.length) * 0x10000 + opcode), body]));
  };
  const plugged = new Promise<void>((done, reject) => {
    let unread = Buffer.alloc(0);
    let found = false;
    wire.setTimeout(5_000, () => reject(new Error("Sway didn't answer about a virtual pointer")));
    wire.on("error", reject);
    wire.on("close", () => reject(new Error("Sway closed the connection before there was a pointer")));
    wire.on("data", (data: Buffer) => {
      unread = Buffer.concat([unread, data]);
      while (unread.length >= 8 && unread.length >= unread.readUInt16LE(6)) {
        const [object, opcode, size] = [unread.readUInt32LE(0), unread.readUInt16LE(4), unread.readUInt16LE(6)];
        const body = unread.subarray(8, size);
        unread = unread.subarray(size);
        if (object === 2 && opcode === 0 && body.toString("utf8", 8, 8 + body.readUInt32LE(4) - 1) === manager) {
          found = true;
          // wl_registry.bind, then create_virtual_pointer on whichever seat, then a sync to see it done.
          send(2, 0, uint(body.readUInt32LE(0)), text(manager), uint(1), uint(4));
          send(4, 0, uint(0), uint(5));
          send(1, 0, uint(6));
        } else if (object === 1 && opcode === 0) reject(new Error("Sway refused the virtual pointer"));
        else if (object === 6) done();
        else if (object === 3 && !found) reject(new Error(`this Sway has no ${manager}`));
      }
    });
  });
  // wl_display.get_registry and sync.
  send(1, 1, uint(2));
  send(1, 0, uint(3));
  await plugged;
  return () => wire.destroy();
}

function swaymsg(env: NodeJS.ProcessEnv, ...args: readonly string[]): void {
  const r = run("swaymsg", args, { env, timeoutMs: 10_000 });
  if (r.status !== 0) fail(CHECK, `swaymsg ${args.join(" ")} failed: ${r.stderr || r.stdout}`);
}

function press(env: NodeJS.ProcessEnv, ...keys: readonly string[]): void {
  const r = run("wtype", keys, { env, timeoutMs: 10_000 });
  if (r.status !== 0) fail(CHECK, `wtype couldn't type: ${r.stderr}`);
}

interface Picture {
  readonly width: number;
  readonly pixels: Buffer;
}

function picture(env: NodeJS.ProcessEnv, region: Region): Picture {
  const shot = spawnSync("grim", ["-t", "ppm", "-g", `${region.x},${region.y} ${region.width}x${region.height}`, "-"], { env, timeout: 10_000, maxBuffer: 16 * 1024 * 1024 });
  if (shot.status !== 0) fail(CHECK, `grim couldn't take a picture: ${shot.error?.message ?? shot.stderr.toString().trim()}`);
  const [header, width] = /^P6\n(\d+) \d+\n255\n/.exec(shot.stdout.toString("latin1", 0, 32)) ?? [];
  if (header === undefined || width === undefined) fail(CHECK, "grim's picture isn't the PPM it was asked for");
  return { width: Number(width), pixels: shot.stdout.subarray(header.length) };
}

/** How many columns lie from the first to the last that differ; 0 when the pictures are the same. */
function changedColumns(a: Picture, b: Picture): number {
  if (a.pixels.equals(b.pixels)) return 0;
  let [first, last] = [a.width, -1];
  for (let i = 0; i < b.pixels.length; i++) {
    if (a.pixels[i] === b.pixels[i]) continue;
    const x = Math.floor(i / 3) % a.width;
    [first, last] = [Math.min(first, x), Math.max(last, x)];
  }
  return last - first + 1;
}

/** Milliseconds from `send` until `shown` says so; null when it never does. */
async function timed(send: () => void, shown: () => boolean): Promise<number | null> {
  const sent = performance.now();
  send();
  for (;;) {
    const done = shown();
    const took = performance.now() - sent;
    if (done) return Math.round(took);
    if (took > GIVE_UP_MS) return null;
    await delay(20);
  }
}

/** Milliseconds from `send` until `region` changes in more than `beyond` columns; null when it never does. */
function answer(env: NodeJS.ProcessEnv, region: Region, beyond: number, send: () => void): Promise<number | null> {
  const before = picture(env, region);
  return timed(send, () => changedColumns(before, picture(env, region)) > beyond);
}

interface Driver {
  readonly library: string;
  /** The folder with the layer's manifest. */
  readonly layers: string;
}

const LAYER = "VK_LAYER_GHOST_TV_slow_driver";

function buildDriver(dir: string): Driver {
  const library = join(dir, "slow-driver.so");
  const r = run("cc", ["-shared", "-fPIC", "-O2", "-Wall", "-Wextra", "-o", library, join(import.meta.dirname, "slow-driver.c"), "-ldl", "-lpthread"]);
  if (r.status !== 0) fail(CHECK, `slow-driver.c didn't build (the Vulkan headers are in libvulkan-dev on Ubuntu, vulkan-headers on Arch): ${r.stderr}`);
  const layer = { name: LAYER, type: "GLOBAL", library_path: library, api_version: "1.3.0", implementation_version: "1", description: "A slow graphics driver for ghost-tv's start-up check" };
  writeFileSync(join(dir, "slow-driver.json"), JSON.stringify({ file_format_version: "1.2.0", layer }, null, 2));
  return { library, layers: dir };
}

/** Starts a headless Sway of this run's own, with a pointer and a keyboard, and returns the environment to reach it. */
async function startDesktop(root: string, options: Options, log: number, owned: Owned[], unplug: (() => void)[]): Promise<NodeJS.ProcessEnv> {
  const folder = (name: string): string => {
    const path = join(root, name);
    mkdirSync(path, { mode: 0o700 });
    return path;
  };
  const env: NodeJS.ProcessEnv = {
    ...options.env,
    XDG_RUNTIME_DIR: folder("run"),
    HOME: folder("home"),
    XDG_CONFIG_HOME: folder("config"),
    XDG_DATA_HOME: folder("data"),
    XDG_CACHE_HOME: folder("cache"),
    XDG_STATE_HOME: folder("state"),
    DBUS_SESSION_BUS_ADDRESS: `unix:path=${join(root, "no-bus")}`,
  };
  const [ready, script, config] = [join(root, "ready"), join(root, "ready.sh"), join(root, "sway.conf")];
  writeFileSync(script, `printf '%s\\n%s\\n' "$WAYLAND_DISPLAY" "$SWAYSOCK" > '${ready}.part' && mv '${ready}.part' '${ready}'\n`);
  writeFileSync(config, ["xwayland disable", "output * resolution 1600x1000 scale 1", "default_border none", "default_floating_border none", `exec sh "${script}"`, ""].join("\n"));
  const swayEnv: NodeJS.ProcessEnv = { ...env, WLR_BACKENDS: "headless", WLR_LIBINPUT_NO_DEVICES: "1" };
  if (options.software) swayEnv["WLR_RENDERER"] = "pixman";
  const sway = new Owned("sway", [...(options.software ? [] : ["--unsupported-gpu"]), "-c", config], swayEnv, log);
  owned.push(sway);
  const started = performance.now();
  while (!existsSync(ready)) {
    if (sway.ended !== null || performance.now() - started > 10_000) fail(CHECK, `the headless Sway didn't start (${sway.ended ?? "no answer in 10 s"}); its log is in ${options.out}`);
    await delay(50);
  }
  const [display, socket] = readFileSync(ready, "utf8").split("\n");
  if (display === undefined || display === "" || socket === undefined || socket === "") fail(CHECK, "the headless Sway didn't say where it listens");
  const inside: NodeJS.ProcessEnv = { ...env, WAYLAND_DISPLAY: display, SWAYSOCK: socket };
  unplug.push(await plugPointer(join(root, "run", display)));
  // Holds a keyboard on the seat: with only each letter's own, the app would still be binding it when the key is sent.
  owned.push(new Owned("wtype", ["-s", "600000", "-k", "F15"], inside, "ignore"));
  await delay(200);
  return inside;
}

/** What one run measured, and what was wrong with it. */
interface Outcome {
  click: number | null;
  slowestKey: number | null;
  letters: number;
  duringDelay: number;
  readonly problems: string[];
}

/**
 * Waits for the window, clicks the search field and types into it, timing each answer, until the window has
 * moved to the GPU and answered there. Makes the file `release` once enough was answered under a held driver.
 */
async function operate(test: Case, env: NodeJS.ProcessEnv, app: Owned, empty: Picture, started: number, software: boolean, release: string, log: () => string, outcome: Outcome): Promise<void> {
  const [limit, handOverMs] = software ? [SOFTWARE_ANSWER_MS, SOFTWARE_HAND_OVER_MS] : [ANSWER_MS, HAND_OVER_MS];
  while (changedColumns(empty, picture(env, FIELD)) === 0) {
    if (app.ended !== null || performance.now() - started > SHOW_MS) {
      outcome.problems.push(`the window didn't show within ${SHOW_MS / 1000} s`);
      return;
    }
    await delay(50);
  }
  if (test.vulkanMs > 0 && log().includes(RELEASED)) outcome.problems.push("the window showed only after vkCreateDevice was let go: the first frame waited for Vulkan");
  swaymsg(env, "seat", "-", "cursor", "set", "744", "28");
  // The pointer over the field may change how both look, before any click.
  await delay(300);
  outcome.click = await answer(env, FIELD, 0, () => {
    swaymsg(env, "seat", "-", "cursor", "press", "button1");
    swaymsg(env, "seat", "-", "cursor", "release", "button1");
  });
  if (outcome.click === null || outcome.click > limit) outcome.problems.push(`the click took ${outcome.click ?? `over ${GIVE_UP_MS}`} ms`);
  if (outcome.click === null) return;

  // The empty field with the caret in it, which clearing has to bring back.
  await delay(300);
  const blank = picture(env, TEXT);
  const delaying = (): boolean => {
    const said = log();
    return (said.includes(HOLDING) || said.includes(DEVICE_HELD)) && !said.includes(RELEASED);
  };
  let afterHandOver = 0;
  while (afterHandOver < LETTERS_AFTER_HAND_OVER) {
    const handedOver = log().includes(SWAPCHAIN);
    if (performance.now() - started > handOverMs) {
      const missing = handedOver ? `only ${afterHandOver} letters were answered after the window moved to the GPU` : "the window hadn't moved to the GPU through the layer";
      outcome.problems.push(`${missing} ${handOverMs / 1000} s after the start`);
      return;
    }
    const inField = outcome.letters % LETTERS_IN_FIELD;
    if (inField === 0 && outcome.letters > 0) {
      const cleared = await timed(() => press(env, "-M", "ctrl", "a", "-m", "ctrl", "-k", "BackSpace"), () => changedColumns(blank, picture(env, TEXT)) <= CARET_COLUMNS);
      if (cleared === null || cleared > limit) outcome.problems.push(`clearing the field took ${cleared ?? `over ${GIVE_UP_MS}`} ms`);
      if (cleared === null) return;
    }
    const sent = performance.now();
    const during = delaying();
    // Wide letters first: the second has to reach into `TEXT`.
    const took = await answer(env, TEXT, CARET_COLUMNS, () => press(env, inField < 2 ? "m" : "c"));
    outcome.letters++;
    if (took === null) {
      outcome.problems.push(`letter ${outcome.letters} never showed`);
      return;
    }
    if (handedOver) afterHandOver++;
    if (during && delaying()) {
      outcome.duringDelay++;
      if (outcome.duringDelay === LETTERS_TO_RELEASE) writeFileSync(release, "");
    }
    outcome.slowestKey = Math.max(outcome.slowestKey ?? 0, took);
    if (took > limit) outcome.problems.push(`letter ${outcome.letters} took ${took} ms`);
    await delay(Math.max(0, LETTER_EVERY_MS - (performance.now() - sent)));
  }
}

async function runCase(test: Case, name: string, options: Options, driver: Driver): Promise<Outcome> {
  const root = mkdtempSync(join(tmpdir(), "gtv-"));
  const appLog = join(options.out, `${name}.app.log`);
  const [swayOut, appOut] = [openSync(join(options.out, `${name}.sway.log`), "w"), openSync(appLog, "w")];
  const owned: Owned[] = [];
  const unplug: (() => void)[] = [];
  const outcome: Outcome = { click: null, slowestKey: null, letters: 0, duringDelay: 0, problems: [] };
  try {
    const env = await startDesktop(root, options, swayOut, owned, unplug);
    const settings = join(root, "config", "ghost-tv");
    mkdirSync(settings);
    writeFileSync(join(settings, "settings.json"), JSON.stringify({ muted: true, volume: 0, appearance: "dark", check_updates: false, update_tools: false }));
    const appEnv: NodeJS.ProcessEnv = { ...env, GHOST_TV_SENTRY: "off" };
    if (options.software) Object.assign(appEnv, { WGPU_ADAPTER_NAME: "llvmpipe", LIBGL_ALWAYS_SOFTWARE: "1" });
    // Loaded without a delay too: it says when the window has moved to the GPU.
    const release = join(root, "release");
    Object.assign(appEnv, { LD_PRELOAD: driver.library, VK_ADD_LAYER_PATH: driver.layers, VK_INSTANCE_LAYERS: LAYER, SLOW_EGL_MS: String(test.eglMs), SLOW_VULKAN_MS: String(test.vulkanMs), SLOW_RELEASE_FILE: release });
    if (test.load) {
      for (let i = 0; i < 2 * options.cores; i++) owned.push(new Owned(process.execPath, ["-e", "for (;;) {}"], env, "ignore"));
    }
    const empty = picture(env, FIELD);
    const started = performance.now();
    const app = new Owned(options.app, [], appEnv, appOut);
    owned.push(app);
    const log = (): string => readFileSync(appLog, "utf8");
    await operate(test, env, app, empty, started, options.software, release, log, outcome);

    if (app.ended !== null) outcome.problems.push(`the app ended by itself (${app.ended})`);
    else {
      // Not checked: with no window left to close, the wait below says so.
      run("swaymsg", ['[app_id=".*"] kill'], { env, timeoutMs: 10_000 });
      if (!(await app.exitsWithin(EXIT_MS))) outcome.problems.push(`the app didn't exit within ${EXIT_MS / 1000} s of its window closing`);
    }
    const said = log();
    for (const [wanted, line, otherwise] of [
      [test.eglMs > 0, HOLDING, "mpv's thread was never held in the driver"],
      [test.vulkanMs > 0, DEVICE_HELD, "Vulkan's device was never held"],
    ] as const) {
      if (wanted && !said.includes(line)) outcome.problems.push(otherwise);
    }
    if ((test.eglMs > 0 || test.vulkanMs > 0) && outcome.duringDelay < LEAST_WHILE_HELD) {
      const when = said.includes(AT_CAP) ? "before the hold ran to its cap" : "while the driver was held";
      outcome.problems.push(`only ${outcome.duringDelay} letters were answered ${when}, expected ${LEAST_WHILE_HELD}`);
    }
    if (outcome.problems.length > 0) console.log(said.split("\n").slice(-40).join("\n"));
    return outcome;
  } finally {
    // The app and the load before the Sway they talk to.
    for (const each of owned.toReversed()) await each.end();
    for (const each of unplug) each();
    closeSync(swayOut);
    closeSync(appOut);
    rmSync(root, { recursive: true, force: true, maxRetries: 3 });
  }
}

function readOptions(): Options {
  const { values } = parseArgs({ options: { app: { type: "string" }, out: { type: "string" }, runs: { type: "string", default: "1" }, software: { type: "boolean", default: false } } });
  const app = resolve(values.app ?? fail(CHECK, "--app <ghost-tv binary> is required"));
  const out = resolve(values.out ?? fail(CHECK, "--out <folder> is required"));
  const runs = Number(values.runs);
  if (!Number.isInteger(runs) || runs < 1) fail(CHECK, `--runs takes a whole number from 1, not ${values.runs}`);
  if (!existsSync(app)) fail(CHECK, `there is no app at ${app}; build it with cargo build`);
  const session = /^(XDG_|WAYLAND_|SWAY|I3SOCK|DISPLAY|DBUS_|HYPRLAND_|WLR_|PULSE_|PIPEWIRE_|GHOST_TV_|MPV_SURFACE_|SLOW_|LD_PRELOAD|VK_INSTANCE_LAYERS|VK_ADD_LAYER_PATH)/;
  const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !session.test(name)));
  return { app, out, runs, software: values.software, cores: availableParallelism(), env };
}

function requireTools(path: string): void {
  for (const [tool, from] of [["sway", "sway"], ["swaymsg", "sway"], ["grim", "grim"], ["wtype", "wtype"], ["cc", "gcc"]] as const) {
    const found = path.split(delimiter).some((dir) => {
      try {
        accessSync(join(dir, tool), constants.X_OK);
        return true;
      } catch {
        return false;
      }
    });
    if (!found) fail(CHECK, `${tool} isn't installed: sudo apt-get install ${from} (Ubuntu) or sudo pacman -S ${from} (Arch)`);
  }
}

await runCheck(async () => {
  if (process.platform !== "linux") fail(CHECK, "this checks start-up on Linux and runs there");
  const options = readOptions();
  requireTools(options.env["PATH"] ?? "");
  mkdirSync(options.out, { recursive: true });
  // The groups are detached, so an interrupt doesn't reach them by itself.
  for (const signal of ["SIGINT", "SIGTERM"] as const) {
    process.once(signal, () => {
      for (const each of Owned.live) each.signal("SIGKILL");
      process.exit(1);
    });
  }
  // Not in --out: LD_PRELOAD splits a path at spaces and colons.
  const build = mkdtempSync(join(tmpdir(), "gtv-driver-"));
  const rows: string[] = [];
  const failed: string[] = [];
  try {
    const driver = buildDriver(build);
    for (const test of CASES) {
      const outcomes: Outcome[] = [];
      for (let round = 1; round <= options.runs; round++) {
        step(`${test.name}: run ${round} of ${options.runs}`);
        const outcome = await runCase(test, `${test.name}-${round}`, options, driver);
        outcomes.push(outcome);
        console.log(`click ${outcome.click ?? "-"} ms, slowest of ${outcome.letters} letters ${outcome.slowestKey ?? "-"} ms${outcome.problems.length === 0 ? "" : `; ${outcome.problems.join("; ")}`}`);
      }
      const slowest = (of: (outcome: Outcome) => number | null): string => {
        const all = outcomes.map(of).filter((ms) => ms !== null);
        return all.length === 0 ? "-" : String(Math.max(...all));
      };
      const bad = outcomes.filter((o) => o.problems.length > 0);
      if (bad.length > 0) failed.push(test.name);
      const why = [...new Set(bad.flatMap((o) => o.problems))].join("; ").replaceAll("|", "\\|");
      const during = test.eglMs > 0 || test.vulkanMs > 0 ? String(Math.min(...outcomes.map((o) => o.duringDelay))) : "-";
      rows.push(`| ${test.name} | ${bad.length === 0 ? "passed" : "FAILED"} | ${outcomes.length - bad.length}/${outcomes.length} | ${slowest((o) => o.click)} | ${slowest((o) => o.slowestKey)} | ${during} | ${why} |`);
    }
  } finally {
    rmSync(build, { recursive: true, force: true });
  }
  const table = ["| Start-up case | Result | Runs passed | Slowest click (ms) | Slowest key (ms) | Letters while held | Why |", "| --- | --- | --- | --- | --- | --- | --- |", ...rows].join("\n");
  console.log(`\n${table}`);
  summary(table);
  if (failed.length > 0) fail(CHECK, `failed: ${failed.join(", ")}`);
});

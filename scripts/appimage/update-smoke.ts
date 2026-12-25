/**
 * The in-app update on Linux, end to end on a clean box (docs/releasing.md): the release AppImage,
 * with its binary swapped for update-builds.ts's two, is installed as a person would keep it, and
 * checks a loopback feed signed with a throwaway key. A downloads B, replaces itself and restarts
 * into it, the profile intact. Then the failures, A left as it was each time: another key, the
 * other channel's label, a pointer at an older build, a replayed older feed, a wrong hash, a
 * truncated download, no network (and the next start updates), a B that can't start, and a B that
 * panics during its trial (rolled back and refused). A development version (0.0.0-dev-N) must
 * download with the stable "Update ghost-tv automatically" off.
 *
 * Everything runs in a session of its own under a temporary folder: its own HOME and XDG folders,
 * a headless sway, no session bus, the keyring in memory, stand-ins for the YouTube worker and the
 * streamer tools (so nothing reaches YouTube or Twitch), and an environment made from nothing, so
 * it can run on a desktop in use. It signals only processes it started.
 *
 * Usage: node scripts/appimage/update-smoke.ts --image <release AppImage> --builds <update-builds.ts's folder>
 *          --tools <folder with fetch.sh's appimagetool and appimage-runtime> --out <folder> [--keep]
 * Needs sway; takes screenshots into --out when grim is there. --keep leaves the box behind.
 */
import { type ChildProcess, spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { appendFileSync, chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, openSync, readdirSync, readFileSync, readlinkSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { Schema } from "effect";
import { devVersion, parseDevVersion } from "../dev-channel/version.ts";
import { type Artifact, type Offer, type UpdateFeed, artifact, startFeed } from "../release/update-feed.ts";
import { profileChanges, seedProfile } from "../release/update-pair.ts";
import { TestKey, newKey } from "../windows/minisign.ts";

class CheckFailure extends Error {}

function fail(check: string, message: string): never {
  throw new CheckFailure(`${check}: ${message}`);
}

const sleep = (ms: number): Promise<void> => new Promise<void>((done) => setTimeout(() => done(), ms));
const lineSaying = (output: string, says: RegExp): string => output.split("\n").find((l) => says.test(l)) ?? "";
const step = (what: string): void => console.log(`\n== ${what}`);
const summary = (line: string): void => {
  const file = process.env["GITHUB_STEP_SUMMARY"];
  if (file !== undefined && file !== "") appendFileSync(file, `${line}\n`);
};
const sha = (file: string): string => createHash("sha256").update(readFileSync(file)).digest("hex");
const readIf = (file: string): string => (existsSync(file) ? readFileSync(file, "utf8") : "");

if (process.platform !== "linux") {
  console.error("update-smoke: this checks the Linux updater; on Windows, see scripts/windows/update-smoke.ts");
  process.exit(1);
}
const { values: args } = parseArgs({
  options: { image: { type: "string" }, builds: { type: "string" }, tools: { type: "string" }, out: { type: "string" }, keep: { type: "boolean", default: false } },
});
if (args.image === undefined || args.builds === undefined || args.tools === undefined || args.out === undefined) {
  console.error("usage: node scripts/appimage/update-smoke.ts --image <AppImage> --builds <dir> --tools <dir> --out <dir> [--keep]");
  process.exit(2);
}
const releaseImage = resolve(args.image);
const builds = resolve(args.builds);
const tools = resolve(args.tools);
const out = resolve(args.out);
mkdirSync(out, { recursive: true });
const versions = Schema.decodeUnknownSync(Schema.Struct({ a: Schema.String, b: Schema.String }))(JSON.parse(readFileSync(join(builds, "update-test-versions.json"), "utf8")));
const key = Schema.decodeUnknownSync(TestKey)(JSON.parse(readFileSync(join(builds, "update-test-key.json"), "utf8")));
const dev = parseDevVersion(versions.a);
const newer = parseDevVersion(versions.b);

// ── The box ────────────────────────────────────────────────────────────────────────────────
// Short: a Wayland socket's path must fit in about 108 bytes.
const box = realpathSync(mkdtempSync(join(tmpdir().length <= 40 ? tmpdir() : "/tmp", "gtu-")));
const home = join(box, "home");
const xdg = { config: join(box, "config"), state: join(box, "state"), cache: join(box, "cache"), data: join(box, "data"), run: join(box, "run") };
const temp = join(box, "tmp");
const work = join(box, "work");
const apps = join(home, "Applications");
for (const dir of [home, ...Object.values(xdg), temp, work, apps, join(xdg.data, "applications")]) mkdirSync(dir, { recursive: true });
chmodSync(xdg.run, 0o700);

const script = (name: string, text: string): string => {
  const file = join(work, name);
  writeFileSync(file, text);
  chmodSync(file, 0o755);
  return file;
};
// Stand-ins: a worker that reads and never answers, and streamer tools that fail.
const worker = script("worker.cjs", 'process.stdin.resume();\nprocess.stdin.on("end", () => process.exit(0));\n');
const noTool = script("no-tool", "#!/bin/sh\nexit 1\n");

/** The environment of everything in the box: nothing of the caller's session. */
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

function run(command: string, argv: readonly string[], cwd = work, extra: NodeJS.ProcessEnv = {}): string {
  const r = spawnSync(command, argv, { cwd, env: { ...env, ...extra }, encoding: "utf8", timeout: 600_000, maxBuffer: 64 * 1024 * 1024 });
  if (r.status !== 0) fail("setup", `${command} ${argv.join(" ")} ${r.error ? `didn't run (${r.error.message})` : `exited ${r.status}`}: ${r.stderr ?? ""}${r.stdout ?? ""}`);
  return r.stdout.trim();
}

/** Unpacks an AppImage into `into`/squashfs-root. */
const extract = (image: string, into: string): string => run(image, ["--appimage-extract"], into, { APPIMAGE_EXTRACT_AND_RUN: undefined });

/** `<image> --version`, as the app's own probe runs it. */
const versionOf = (image: string): string => run(image, ["--version"]);

// ── Processes: only the box's own, told apart by its HOME ──────────────────────────────────
interface Proc {
  readonly pid: number;
  readonly exe: string;
  readonly env: readonly string[];
}

function boxProcesses(): Proc[] {
  return readdirSync("/proc").flatMap((name) => {
    if (!/^\d+$/.test(name) || Number(name) === process.pid) return [];
    try {
      const vars = readFileSync(`/proc/${name}/environ`, "utf8").split("\0");
      return vars.includes(`HOME=${home}`) ? [{ pid: Number(name), exe: readlinkSync(`/proc/${name}/exe`), env: vars }] : [];
    } catch {
      // Gone meanwhile, or another user's.
      return [];
    }
  });
}

/** Ends what is left and removes the box. */
function removeBox(): void {
  for (const p of boxProcesses()) signal(p.pid, "SIGKILL");
  // A mount left by an AppImage that was killed.
  for (const line of readFileSync("/proc/self/mounts", "utf8").split("\n")) {
    const point = line.split(" ")[1];
    if (point?.startsWith(`${box}/`)) spawnSync("fusermount3", ["-u", "-z", point]);
  }
  if (args.keep) console.log(`the box is left at ${box}`);
  else rmSync(box, { recursive: true, force: true });
}
for (const interrupt of ["SIGINT", "SIGTERM"] as const) {
  process.on(interrupt, () => {
    removeBox();
    process.exit(1);
  });
}

const installed = join(apps, "ghost-tv.AppImage");
/** The app's processes, from the installed path (not the probe of a download, nor the FUSE mount). */
const appProcesses = (): Proc[] => boxProcesses().filter((p) => /\/usr\/bin\/ghost-tv( \(deleted\))?$/.test(p.exe) && p.env.includes(`APPIMAGE=${installed}`));
const running = (pid: number): boolean => appProcesses().some((p) => p.pid === pid);

function signal(pid: number, name: NodeJS.Signals): void {
  try {
    process.kill(pid, name);
  } catch {
    // Gone already.
  }
}

let sway: ChildProcess | undefined;
/** Ends everything the box started but the compositor. */
async function endApps(): Promise<void> {
  const others = (): Proc[] => boxProcesses().filter((p) => p.pid !== sway?.pid);
  for (const p of others()) signal(p.pid, "SIGTERM");
  for (let i = 0; i < 20 && others().length > 0; i++) await sleep(100);
  for (const p of others()) signal(p.pid, "SIGKILL");
}

// ── The compositor ─────────────────────────────────────────────────────────────────────────
let display = "";
let ipc = "";
async function startSway(): Promise<void> {
  const config = join(work, "sway.conf");
  writeFileSync(config, "xwayland disable\noutput HEADLESS-1 resolution 1440x900\ndefault_border none\n");
  const log = openSync(join(out, "sway.log"), "w");
  // --unsupported-gpu: sway otherwise refuses to start beside NVIDIA's driver, which it won't use.
  const child = spawn("sway", ["--unsupported-gpu", "-c", config], {
    env: { ...env, WLR_BACKENDS: "headless", WLR_LIBINPUT_NO_DEVICES: "1", WLR_RENDERER: "pixman" },
    stdio: ["ignore", log, log],
  });
  sway = child;
  let failed = "";
  child.once("error", (e) => (failed = e.message));
  for (let i = 0; i < 100 && (display === "" || ipc === ""); i++) {
    await sleep(100);
    if (failed !== "" || child.exitCode !== null) break;
    const sockets = readdirSync(xdg.run);
    display = sockets.find((n) => /^wayland-\d+$/.test(n)) ?? "";
    const found = sockets.find((n) => n.startsWith("sway-ipc.") && n.endsWith(".sock"));
    ipc = found === undefined ? "" : join(xdg.run, found);
  }
  if (display === "" || ipc === "") fail("setup", `no headless sway (is sway installed?) ${failed}\n${readIf(join(out, "sway.log"))}`);
}

function screenshot(name: string): void {
  const r = spawnSync("grim", [join(out, name)], { env: { ...env, WAYLAND_DISPLAY: display }, encoding: "utf8", timeout: 30_000 });
  console.log(r.status === 0 ? `screenshot: ${join(out, name)}` : `no screenshot ${name}: ${r.error?.message ?? r.stderr}`);
}

// ── The app ────────────────────────────────────────────────────────────────────────────────
let feed: UpdateFeed | undefined;
const theFeed = (): UpdateFeed => feed ?? fail("setup", "the feed isn't up");
const appLog = join(out, "app.log");
writeFileSync(appLog, "");

/** What one start printed, and whatever it restarts into (which inherits its output). */
interface App {
  output: string;
  exited: boolean;
}

function start(extra: NodeJS.ProcessEnv = {}): App {
  const app: App = { output: "", exited: false };
  appendFileSync(appLog, `\n--- start ${JSON.stringify(extra)}\n`);
  const child = spawn(installed, [], { env: { ...env, WAYLAND_DISPLAY: display, GHOST_TV_UPDATE_FEED: theFeed().address, ...extra }, cwd: home, stdio: ["ignore", "pipe", "pipe"] });
  const heard = (chunk: Buffer): void => {
    app.output += chunk.toString();
    appendFileSync(appLog, chunk);
  };
  child.stdout?.on("data", heard);
  child.stderr?.on("data", heard);
  child.once("exit", () => (app.exited = true));
  child.once("error", (e) => heard(Buffer.from(`couldn't start: ${e.message}\n`)));
  return app;
}

async function until(what: string, seconds: number, done: () => boolean, app?: App): Promise<void> {
  const deadline = Date.now() + seconds * 1000;
  while (Date.now() < deadline) {
    if (done()) return;
    await sleep(250);
  }
  if (done()) return;
  fail("update", `${what}: not within ${seconds} s${app === undefined ? "" : `\n  the app said:\n${app.output.replace(/^/gm, "    ")}`}`);
}

/** The running app's process id, once it's up. */
async function appStarted(app: App): Promise<number> {
  await until("the app runs from the installed AppImage, with APPIMAGE naming it", 60, () => appProcesses().length > 0, app);
  return appProcesses()[0]?.pid ?? fail("update", "the app is gone again");
}

/** Closes the app's window as its close button would, which quits the viewer. */
async function close(app: App): Promise<void> {
  for (const { pid } of appProcesses()) {
    let asked = 0;
    await until("the app quits after its window is closed", 60, () => {
      if (!running(pid)) return true;
      // Asked again now and then: the window may not be up yet.
      if (Date.now() - asked > 2000) {
        asked = Date.now();
        spawnSync("swaymsg", ["-s", ipc, `[pid=${pid}] kill`], { env, timeout: 10_000 });
      }
      return false;
    }, app);
  }
  await endApps();
}

// ── The install, and the files beside it ───────────────────────────────────────────────────
const previous = `${installed}.previous`;
const marker = join(apps, ".ghost-tv.AppImage.update.json");
const neighbour = join(apps, "notes.txt");
const launcher = join(xdg.data, "applications", "ghost-tv.desktop");
const launcherText = `[Desktop Entry]\nType=Application\nName=ghost-tv\nExec=${installed} %U\nTerminal=false\n`;
const profile = { config: join(xdg.config, "ghost-tv"), state: join(xdg.state, "ghost-tv") };
const updaterState = join(profile.state, "update.json");

const Saved = Schema.Struct({ last_check: Schema.optional(Schema.NullOr(Schema.Number)), refused: Schema.optional(Schema.NullOr(Schema.String)) });
/** What the updater remembers (update.json). */
const saved = (): typeof Saved.Type => {
  try {
    return Schema.decodeUnknownSync(Saved)(JSON.parse(readFileSync(updaterState, "utf8")));
  } catch {
    return {};
  }
};
const trialStage = (): string => {
  try {
    return Schema.decodeUnknownSync(Schema.Struct({ stage: Schema.String }))(JSON.parse(readFileSync(marker, "utf8"))).stage;
  } catch {
    return existsSync(marker) ? "unreadable" : "none";
  }
};

await (async () => {
  let failure: string | undefined;
  try {
    // ── The packages: the release AppImage with its binary swapped for a test build ─────────
    step("packages for A and B, from the release AppImage");
    const released = spawnSync(releaseImage, ["--version"], { env, encoding: "utf8", timeout: 120_000 });
    if (released.status !== 0) {
      // As smoke.sh: without FUSE the AppImage unpacks itself each run, and is left unpacked, for
      // a restart to find.
      env["APPIMAGE_EXTRACT_AND_RUN"] = "1";
      env["NO_CLEANUP"] = "1";
      console.log("no FUSE here: the AppImages run with APPIMAGE_EXTRACT_AND_RUN=1");
    }
    const said = versionOf(releaseImage);
    if (said !== `ghost-tv ${versions.a}` && !said.startsWith(`ghost-tv ${versions.a} `)) fail("setup", `the release AppImage says '${said}', but the test builds are of ${versions.a}`);
    const release = join(work, "release");
    mkdirSync(release);
    extract(releaseImage, release);
    const tree = join(release, "squashfs-root");

    const fetched = (prefix: string): string => {
      const name = readdirSync(tools).find((n) => n.startsWith(prefix)) ?? fail("setup", `${tools} has no ${prefix}*; run scripts/appimage/fetch.sh ${tools} appimagetool appimage-runtime`);
      return join(tools, name);
    };
    const toolFolder = join(work, "appimagetool");
    mkdirSync(toolFolder);
    const tool = join(toolFolder, "appimagetool.AppImage");
    copyFileSync(fetched("appimagetool-"), tool);
    chmodSync(tool, 0o755);
    extract(tool, toolFolder);
    const runtime = fetched("appimage-runtime-");

    const pack = (name: string, version: string, binary: string): string => {
      const at = join(tree, "usr", "bin", "ghost-tv");
      copyFileSync(binary, at);
      chmodSync(at, 0o755);
      const image = join(work, `${name}.AppImage`);
      // As build.sh, but compressed fast: the check doesn't care about the size.
      run(join(toolFolder, "squashfs-root", "AppRun"), ["--no-appstream", "--comp", "zstd", "--mksquashfs-opt", "-Xcompression-level", "--mksquashfs-opt", "1", "--runtime-file", runtime, tree, image], work, { ARCH: "x86_64", VERSION: version });
      return image;
    };
    const imageA = pack("a", versions.a, join(builds, "ghost-tv-test-a"));
    const imageB = pack("b", versions.b, join(builds, "ghost-tv-test-b"));
    // B that can't start: a valid AppImage, correctly signed, whose program fails at once.
    const imageBad = pack("bad", versions.b, script("broken", "#!/bin/sh\nexit 127\n"));
    for (const [image, version] of [[imageA, versions.a], [imageB, versions.b]] as const) {
      if (versionOf(image) !== `ghost-tv ${version} (dev)`) fail("setup", `a packed AppImage says '${versionOf(image)}', expected 'ghost-tv ${version} (dev)'`);
    }
    const shaA = sha(imageA);
    const good: Artifact = artifact(imageB);
    console.log(`A ${versions.a}, B ${versions.b}: ${good.size} bytes, sha256 ${good.sha256}`);

    await startSway();
    feed = await startFeed({ version: versions.b, key, target: "linux-x86_64", file: good });
    const { requests, filePath } = feed;
    const downloaded = (): boolean => requests.includes(filePath);
    const checked = (): boolean => requests.includes(theFeed().signaturePath());
    seedProfile(profile, versions.a);

    const installA = async (): Promise<void> => {
      await endApps();
      rmSync(apps, { recursive: true, force: true });
      mkdirSync(apps);
      copyFileSync(imageA, installed);
      chmodSync(installed, 0o755);
      writeFileSync(neighbour, "keep me\n");
      writeFileSync(launcher, launcherText);
      rmSync(updaterState, { force: true });
      requests.length = 0;
      theFeed().serve(good);
    };
    /** The folder holds the AppImage and the user's file, nothing of the updater's. */
    const tidy = (check: string): void => {
      const names = readdirSync(apps).toSorted().join(", ");
      if (names !== "ghost-tv.AppImage, notes.txt") fail(check, `the AppImage's folder holds ${names}`);
      if (readFileSync(neighbour, "utf8") !== "keep me\n" || readFileSync(launcher, "utf8") !== launcherText) fail(check, "the user's file or the launcher entry changed");
    };
    const unchanged = (check: string): void => {
      if (sha(installed) !== shaA) fail(check, "the AppImage isn't byte for byte A any more");
      tidy(check);
    };
    const replaced = (): boolean => existsSync(marker) && sha(installed) === good.sha256;
    const profileIntact = (): void => {
      const changed = profileChanges(profile, versions.a);
      if (changed.length > 0) fail("profile", changed.join("\n"));
    };

    // ── The update ──────────────────────────────────────────────────────────────────────────
    step("A finds B, downloads, verifies, probes it and replaces itself, then shows the notice");
    await installA();
    const noticing = start();
    const noticed = await appStarted(noticing);
    await until("A replaces the AppImage with B", 180, replaced, noticing);
    if (!checked() || !downloaded() || (dev !== null && !requests.includes("/latest"))) fail("update", `requests: ${requests.join(", ")}`);
    await sleep(3000);
    if (!running(noticed)) fail("update", `A didn't keep running:\n${noticing.output}`);
    screenshot("ready.png");
    if (sha(previous) !== shaA) fail("update", "A isn't kept as .previous");
    if (trialStage() !== "applied") fail("update", `the marker says ${trialStage()}`);
    await close(noticing);
    if (versionOf(installed) !== `ghost-tv ${versions.b} (dev)`) fail("update", `the installed AppImage says '${versionOf(installed)}'`);
    console.log(`requests: ${requests.join(", ")}; A kept as ${previous}; the installed AppImage is B`);
    summary(`- A found B${dev === null ? "" : " through the pointer"}, downloaded, verified, probed and put it in place by itself`);

    step("A restarts into B (GHOST_TV_UPDATE_TEST_RESTART), which confirms after 10 s");
    await installA();
    const restarting = start({ GHOST_TV_UPDATE_TEST_RESTART: "1" });
    const first = await appStarted(restarting);
    await until("B runs from the same path", 240, () => replaced() && appProcesses().some((p) => p.pid !== first) && !running(first), restarting);
    const second = appProcesses().find((p) => p.pid !== first)?.pid ?? fail("restart", "B is gone again");
    const up = Date.now();
    await until("B starts its trial", 30, () => trialStage() === "started", restarting);
    await sleep(Math.max(0, 5000 - (Date.now() - up)));
    if (!existsSync(previous) || !existsSync(marker)) fail("restart", "B confirmed within 5 s");
    await until("B confirms: .previous and the marker go", 60, () => !existsSync(previous) && !existsSync(marker), restarting);
    if (!running(second)) fail("restart", `B (pid ${second}) isn't running:\n${restarting.output}`);
    screenshot("updated.png");
    if (sha(installed) !== good.sha256 || versionOf(installed) !== `ghost-tv ${versions.b} (dev)`) fail("restart", "the installed AppImage isn't B");
    await close(restarting);
    tidy("restart");
    profileIntact();
    console.log(`A (pid ${first}) restarted into B (pid ${second}) at ${installed}; confirmed; the profile, launcher entry and neighbouring file are as they were`);
    summary("- A restarted into B from the same path; B confirmed; profile, launcher entry and neighbouring file unchanged; nothing left beside");

    // ── Refusals: A stays byte for byte, with nothing beside it ────────────────────────────
    /** A, offered a feed changed by `changes`, says `says`, and stays as it was. */
    const refused = async (what: string, check: string, changes: Partial<Offer>, says: RegExp, downloads = false): Promise<void> => {
      step(what);
      await installA();
      theFeed().serve(good, changes);
      const app = start();
      await until("A says why", 120, () => says.test(app.output), app);
      await sleep(2000);
      await close(app);
      if (downloaded() !== downloads) fail(check, `requests: ${requests.join(", ")}`);
      unchanged(check);
      console.log(lineSaying(app.output, says));
      summary(`- ${what}; A unchanged`);
    };
    await refused("A feed signed with another key: refused, nothing downloaded", "signature", { signer: newKey() }, /isn't signed with ghost-tv's release key/);
    const [ours, other] = dev === null ? (["stable", "dev"] as const) : (["dev", "stable"] as const);
    await refused(`A feed labelled ${other}, signed with the right key: refused, nothing downloaded`, "channel", { channel: other }, new RegExp(`it's the "${other}" channel, not ${ours}`));

    step("An older build on offer: nothing fetched for it");
    await installA();
    // A stable feed has no pointer: it names an older version itself.
    const older = dev === null ? 0 : Math.max(1, dev.number - 1);
    theFeed().serve(good, dev === null ? { version: "0.0.0" } : { pointer: older, version: devVersion(older, false) });
    const behind = start();
    await until("A finishes its check", 60, () => (saved().last_check ?? 0) > 0, behind);
    await sleep(2000);
    await close(behind);
    if (downloaded() || (dev !== null && requests.join() !== "/latest")) fail("downgrade", `requests: ${requests.join(", ")}`);
    unchanged("downgrade");
    console.log(`asked for ${requests.join(", ")} only`);
    summary(`- An older build on offer: asked for ${requests.join(", ")} only; A unchanged`);

    if (newer !== null) {
      const replayed = devVersion(newer.number - 1, false);
      await refused(`The pointer names dev-${newer.number}, the feed there is the signed one of ${replayed}: ignored`, "replay", { version: replayed }, /the signed feed there is for dev-\d+, so it was ignored/);
    }
    await refused("A download that doesn't match the signed SHA-256: discarded", "hash", { sha256: "0".repeat(64) }, /SHA-256/, true);
    await refused("A download cut off halfway: discarded", "truncated", { truncated: true }, /update to \S+ failed: /, true);

    step("Nothing listening (offline): A stays; once the feed is back, a later start updates");
    await installA();
    await theFeed().stop();
    const offline = start();
    await until("A reports the failed check", 60, () => /update check failed: /.test(offline.output), offline);
    await close(offline);
    unchanged("offline");
    console.log(lineSaying(offline.output, /update check failed: /));
    await theFeed().listen();
    const online = start();
    await until("A updates", 180, replaced, online);
    await close(online);
    console.log("the feed is back: the next start put B in place");
    summary("- Offline: A unchanged; with the feed back, the next start updated");

    step("A B that can't start (it exits 127): the probe refuses it, and it isn't fetched again");
    await installA();
    const bad = artifact(imageBad);
    theFeed().serve(bad);
    const probing = start();
    await until("A's probe refuses B", 180, () => /didn't start here/.test(probing.output) && saved().refused === versions.b, probing);
    await close(probing);
    if (!downloaded()) fail("probe", "A never downloaded it, so this proves nothing");
    unchanged("probe");
    console.log(lineSaying(probing.output, /didn't start here/));
    const checkedAt = saved().last_check ?? 0;
    requests.length = 0;
    const again = start();
    await until("A checks again", 60, () => (saved().last_check ?? 0) > checkedAt, again);
    await sleep(5000);
    await close(again);
    if (downloaded()) fail("probe", "A fetched the refused B again by itself");
    unchanged("probe");
    console.log(`the next start asked for ${requests.join(", ")} only`);
    summary("- A B that can't start: refused by the probe, recorded in update.json, not downloaded again");

    step("B panics during its trial: its next start puts A back, and A refuses B");
    await installA();
    const updating = start();
    await until("A replaces the AppImage with B", 180, replaced, updating);
    await close(updating);
    const panicking = start({ GHOST_TV_UPDATE_TEST_PANIC: "1" });
    await until("B panics and is gone", 90, () => panicking.exited && appProcesses().length === 0, panicking);
    if (!panicking.output.includes("GHOST_TV_UPDATE_TEST_PANIC") || !existsSync(marker) || !existsSync(previous)) fail("panic", `B's trial isn't open after it ended (${trialStage()}):\n${panicking.output}`);
    requests.length = 0;
    const back = start();
    await until("A is back, running, and refuses B", 90, () => appProcesses().length > 0 && sha(installed) === shaA && saved().refused === versions.b, back);
    await until("A checks the feed", 60, checked, back);
    await sleep(5000);
    await close(back);
    if (downloaded()) fail("panic", "A fetched the B it rolled back");
    unchanged("panic");
    console.log(lineSaying(back.output, /didn't start cleanly/));
    requests.length = 0;
    const later = start();
    await until("A checks the feed", 60, checked, later);
    await sleep(5000);
    await close(later);
    if (downloaded()) fail("panic", "a later start fetched the B that was rolled back");
    unchanged("panic");
    profileIntact();
    summary("- B panicked during its trial: its next start put A back, which refuses B from then on; profile intact");
    console.log("\nupdate: all checks passed");
  } catch (error) {
    failure = error instanceof CheckFailure ? error.message : String(error instanceof Error ? (error.stack ?? error.message) : error);
    console.error(`::error::update-smoke: ${failure}`);
    console.error(`in ${apps}: ${existsSync(apps) ? readdirSync(apps).join(", ") : "gone"}; the app's and sway's logs are in ${out}`);
    summary(`- **Failed**: ${failure.split("\n")[0] ?? ""}`);
    if (display !== "") screenshot("failure.png");
    if (existsSync(updaterState)) copyFileSync(updaterState, join(out, "update.json"));
  } finally {
    await endApps();
    sway?.kill("SIGTERM");
    await sleep(500);
    await feed?.stop();
    removeBox();
  }
  // Exits rather than returns: a killed app's output pipes can hold the loop open.
  process.exit(failure === undefined ? 0 : 1);
})();

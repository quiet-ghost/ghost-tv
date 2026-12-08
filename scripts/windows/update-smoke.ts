/**
 * The in-app update on Windows, end to end on a clean Windows (a CI runner; docs/releasing.md,
 * "Checking the Windows updater"): the real setup installs version A into a temporary
 * %LOCALAPPDATA%; A checks a loopback feed signed with a throwaway key, downloads B's zip,
 * verifies and stages it; closing A hands over to B's applier, which swaps the folders. Then the
 * failures: a zip with a wrong hash, files that aren't ghost-tv's in the install, a file held open,
 * and a new version that dies before confirming its start (rolled back to A).
 *
 * The builds come from update-builds.ts: A and B carry the throwaway key and read
 * GHOST_TV_UPDATE_FEED, which only a build with debug assertions does; a shipped build ignores it.
 *
 * Usage: node scripts/windows/update-smoke.ts --zip <release update zip> --pack <ghost-tv-pack.exe>
 *          --builds <update-builds.ts's folder> [--on-a-throwaway-machine]
 *
 * The setup writes this account's Start menu shortcut and uninstall entry (HKCU), so it runs only in
 * CI (CI=true) or with --on-a-throwaway-machine, and never where ghost-tv is already installed.
 */
import { spawn, type ChildProcess } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join, relative, resolve } from "node:path";
import { parseArgs } from "node:util";
import { Schema } from "effect";
import { TestKey, signFile } from "./minisign.ts";
import { THROWAWAY, fail, powershell, requireThrowawayMachine, run, runCheck, step, summary } from "./run.ts";

const sleep = (ms: number): Promise<void> => new Promise<void>((done) => setTimeout(() => done(), ms));
const env = (name: string): string => process.env[name] ?? fail("update", `%${name}% isn't set`);
const versionOf = (program: string): string => run(program, ["--version"]).stdout;

/** Every file and folder under `dir`. */
const walk = (dir: string): string[] => readdirSync(dir, { withFileTypes: true }).flatMap((e) => {
  const path = join(dir, e.name);
  return e.isDirectory() ? [path, ...walk(path)] : [path];
});

/** A version's zip and its setup. */
interface Package {
  readonly zip: string;
  readonly setup: string;
}

await runCheck(async () => {

if (process.platform !== "win32") fail("update", "this checks the Windows updater and runs on Windows");
requireThrowawayMachine("update");
const { values: args } = parseArgs({
  options: { zip: { type: "string" }, pack: { type: "string" }, builds: { type: "string" }, [THROWAWAY.slice(2)]: { type: "boolean", default: false } },
});
const releaseZip = resolve(args.zip ?? fail("update", "--zip <update zip> is required"));
const pack = resolve(args.pack ?? fail("update", "--pack <ghost-tv-pack.exe> is required"));
const builds = resolve(args.builds ?? fail("update", "--builds <folder> is required"));
const versions = Schema.decodeUnknownSync(Schema.Struct({ a: Schema.String, b: Schema.String }))(JSON.parse(readFileSync(join(builds, "update-test-versions.json"), "utf8")));
const key = Schema.decodeUnknownSync(TestKey)(JSON.parse(readFileSync(join(builds, "update-test-key.json"), "utf8")));
const tar = join(env("SystemRoot"), "System32", "tar.exe");
const KEY = String.raw`HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\dev.quietghost.ghost_tv`;

// A profile of its own: the install goes into its Local\Programs, and the app's data stays in it.
// Resolved: the runner's temp folder is named with a short (8.3) name, which the app and the setup
// would compare as another path.
const work = realpathSync.native(mkdtempSync(join(tmpdir(), "ghost-tv-update-")));
const box = { profile: join(work, "profile"), roaming: join(work, "Roaming"), local: join(work, "Local"), temp: join(work, "Temp") };
for (const dir of Object.values(box)) mkdirSync(dir, { recursive: true });
const programs = join(box.local, "Programs");
const root = join(programs, "ghost-tv");
const exe = join(root, "ghost-tv.exe");
const realData = [process.env["APPDATA"], process.env["LOCALAPPDATA"]].filter((d): d is string => d !== undefined).map((d) => join(d, "ghost-tv"));
const realBefore = realData.filter((d) => existsSync(d));

const entryValue = (name: string): string | undefined => {
  const r = run("reg.exe", ["query", KEY, "/v", name]);
  return r.status === 0 ? new RegExp(`${name}\\s+REG_\\w+\\s+(.*)`).exec(r.stdout)?.[1]?.trim() : undefined;
};
if (run("reg.exe", ["query", KEY]).status === 0) fail("clean", `ghost-tv is already installed for this account (${KEY}); nothing was changed`);

/** What sits beside the install: the updater's working entries. */
const beside = (): string[] => (existsSync(programs) ? readdirSync(programs).filter((n) => n.startsWith(".ghost-tv.")).toSorted() : []);
const besideNamed = (what: string): string[] => beside().filter((n) => n.startsWith(`.ghost-tv.${what}`));
const updates = join(programs, ".ghost-tv.updates");
const logFile = join(updates, "apply.log");
const applyLog = (): string => (existsSync(logFile) ? readFileSync(logFile, "utf8") : "");
const version = (): string => versionOf(exe);

// ── The packages: the release's zip with ghost-tv.exe swapped for a test build ─────────────────
step("packages for A and B, from the release zip");
function packageOf(name: string, build: string): Package {
  const dir = join(work, `package-${name}`);
  mkdirSync(dir);
  const unpacked = run(tar, ["-xf", releaseZip, "-C", dir]);
  if (unpacked.status !== 0) fail("package", unpacked.stderr);
  copyFileSync(join(builds, build), join(dir, "ghost-tv.exe"));
  const zip = join(work, `${name}.zip`);
  const setupExe = join(work, `${name}-setup.exe`);
  for (const [what, r] of [["zip", run(pack, ["zip", dir, zip])], ["setup", run(pack, ["setup", join(dir, "ghost-tv-uninstall.exe"), zip, setupExe])]] as const) {
    if (r.status !== 0) fail("package", `ghost-tv-pack ${what}: ${r.stderr}`);
  }
  return { zip, setup: setupExe };
}
const a = packageOf("a", "ghost-tv-test-a.exe");
const b = packageOf("b", "ghost-tv-test-b.exe");
const bZip = readFileSync(b.zip);
const bSha = createHash("sha256").update(bZip).digest("hex");
console.log(`A ${versions.a}, B ${versions.b}: ${bZip.length} bytes, sha256 ${bSha}`);

// ── The loopback feed ──────────────────────────────────────────────────────────────────────────
const requests: string[] = [];
let sha = bSha;
const server = createServer((req, res) => {
  requests.push(req.url ?? "");
  if (req.url === "/stable.json" || req.url === "/stable.json.minisig") {
    const feed = Buffer.from(JSON.stringify({
      schema: 1, app: "ghost-tv", channel: "stable", version: versions.b,
      targets: { "windows-x86_64": { url: `http://127.0.0.1:${port}/b.zip`, size: bZip.length, sha256: sha, rollout_percent: 100, required: false } },
    }));
    res.writeHead(200).end(req.url === "/stable.json" ? feed : signFile(key, feed));
  } else if (req.url === "/b.zip") {
    res.writeHead(200, { "content-length": bZip.length }).end(bZip);
  } else {
    res.writeHead(404).end();
  }
});
await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
const { port } = Schema.decodeUnknownSync(Schema.Struct({ port: Schema.Number }))(server.address());

// Checks on and updates automatic, so A fetches B by itself, as a person's "Update" would.
mkdirSync(join(box.roaming, "ghost-tv"), { recursive: true });
writeFileSync(join(box.roaming, "ghost-tv", "settings.json"), JSON.stringify({ check_updates: true, auto_update: true, update_tools: false }));

const appEnv = (): NodeJS.ProcessEnv => {
  const e: NodeJS.ProcessEnv = {};
  for (const [name, value] of Object.entries(process.env)) {
    if (/^(USERPROFILE|APPDATA|LOCALAPPDATA|TEMP|TMP|GHOST_TV_.*|SENTRY_.*)$/i.test(name)) continue;
    e[name] = value;
  }
  return { ...e, USERPROFILE: box.profile, APPDATA: box.roaming, LOCALAPPDATA: box.local, TEMP: box.temp, TMP: box.temp, GHOST_TV_UPDATE_FEED: `http://127.0.0.1:${port}/stable.json`, GHOST_TV_KEYRING: "memory" };
};

interface App { readonly child: ChildProcess; output: string; exited: number | null | undefined }
const started: App[] = [];
function start(program = exe): App {
  const child = spawn(program, [], { env: appEnv(), cwd: box.profile, stdio: ["ignore", "pipe", "pipe"], windowsHide: true });
  const app: App = { child, output: "", exited: undefined };
  child.stdout?.on("data", (chunk: Buffer) => (app.output += chunk.toString()));
  child.stderr?.on("data", (chunk: Buffer) => (app.output += chunk.toString()));
  child.once("exit", (code) => (app.exited = code));
  started.push(app);
  return app;
}
async function until(what: string, seconds: number, done: () => boolean, app?: App): Promise<void> {
  for (let i = 0; i < seconds * 4; i++) {
    if (done()) return;
    await sleep(250);
  }
  fail("update", `${what}: not within ${seconds} s${app === undefined ? "" : `\n  the app said:\n${app.output.replace(/^/gm, "    ")}`}\n  apply.log:\n${applyLog().replace(/^/gm, "    ")}`);
}
/** Closes the app's window, as its close button would (closing quits the viewer). */
async function close(app: App): Promise<void> {
  if (app.exited !== undefined) return;
  run("taskkill.exe", ["/PID", String(app.child.pid)]);
  await until("the app quits after its window is closed", 60, () => app.exited !== undefined, app);
}
function runSetup(program: string): void {
  const r = run(program, ["--silent", "--dir", root, "--log", join(work, "setup.log")], { timeoutMs: 600_000 });
  if (r.status !== 0) fail("setup", `${program} exited ${r.status}: ${existsSync(join(work, "setup.log")) ? readFileSync(join(work, "setup.log"), "utf8") : r.stderr}`);
}
/** A installed, nothing beside it, the log of earlier runs gone. */
function installA(): void {
  runSetup(a.setup);
  rmSync(updates, { recursive: true, force: true });
  if (version() !== `ghost-tv ${versions.a} (dev)`) fail("setup", `A's install says '${version()}'`);
  requests.length = 0;
}
/** Starts A and waits until it has staged B. */
async function staged(): Promise<App> {
  const app = start();
  await until("A downloads, checks and stages B", 240, () => existsSync(join(updates, "staged.json")), app);
  return app;
}

const writtenOutside = (): string[] =>
  walk(work).map((p) => relative(work, p).replaceAll("\\", "/")).filter((p) => !/^(profile|Roaming|Local|Temp|Local\/Programs|Local\/Programs\/ghost-tv|Local\/ghost-tv|Roaming\/ghost-tv|package-[ab]|[ab]\.zip|[ab]-setup\.exe|setup\.log)$/.test(p) && !/^(Local\/Programs\/ghost-tv|Local\/ghost-tv|Roaming\/ghost-tv|Temp|package-[ab])\//.test(p));

try {
  step(`the setup installs A (${versions.a}) into ${root}`);
  installA();
  console.log(version());

  step("A finds B on the feed, downloads, verifies and stages it beside the install");
  const first = await staged();
  console.log(`staged; beside the install: ${beside().join(", ")}`);
  if (version() !== `ghost-tv ${versions.a} (dev)`) fail("stage", "staging changed the install");
  if (!requests.includes("/stable.json.minisig") || !requests.includes("/b.zip")) fail("stage", `requests: ${requests.join(", ")}`);

  step("closing A hands over to B's applier, which swaps the folders");
  await close(first);
  await until("B's applier puts it in place", 120, () => /is in place|couldn't/.test(applyLog()));
  console.log(applyLog().trim());
  if (!/is in place/.test(applyLog())) fail("apply", "the applier didn't put B in place");
  const swappedBy = /is in place \(([^)]*)\)/.exec(applyLog())?.[1] ?? "";
  if (version() !== `ghost-tv ${versions.b} (dev)`) fail("apply", `the install says '${version()}'`);
  const marker = readFileSync(join(root, ".ghost-tv-install"), "utf8").split(/\r?\n/).filter((l) => l !== "");
  if (marker[0] !== "dev.quietghost.ghost_tv" || marker.slice(1).toSorted().join() !== readdirSync(root).toSorted().join()) fail("apply", `the marker doesn't list the folder: ${marker.join(", ")}`);
  if (entryValue("DisplayVersion") !== versions.b) fail("apply", `DisplayVersion is ${entryValue("DisplayVersion") ?? "missing"}`);
  const shortcut = join(powershell("[Environment]::GetFolderPath('Programs')"), "ghost-tv.lnk");
  const target = powershell(`(New-Object -ComObject WScript.Shell).CreateShortcut('${shortcut.replaceAll("'", "''")}').TargetPath`);
  if (target.toLowerCase() !== exe.toLowerCase() || versionOf(target) !== `ghost-tv ${versions.b} (dev)`) fail("apply", `the Start menu shortcut starts '${target}'`);
  if (besideNamed("old-").length !== 1) fail("apply", `the previous version isn't kept beside the install: ${beside().join(", ")}`);
  console.log(`${version()}; marker lists the folder; DisplayVersion ${versions.b}; the shortcut starts B; ${besideNamed("old-")[0] ?? ""} kept`);

  step("B's first start confirms after 10 s: the previous version and the working folders go");
  const second = start();
  await until("the previous version is removed", 60, () => besideNamed("old-").length === 0, second);
  await close(second);
  await until("nothing is left beside the install", 30, () => beside().length === 0);
  const outside = writtenOutside();
  if (outside.length > 0) fail("written", `written outside the install and the app's folders: ${outside.join(", ")}`);
  const realNew = realData.filter((d) => existsSync(d) && !realBefore.includes(d));
  if (realNew.length > 0) fail("written", `written to the real profile: ${realNew.join(", ")}`);
  console.log("nothing beside the install; nothing written outside it, %LOCALAPPDATA%\\ghost-tv and %APPDATA%\\ghost-tv");
  summary(`- Update A → B: staged, swapped (${swappedBy}), --version, marker, DisplayVersion and the Start menu shortcut say B; the old folder went after B's first start`);

  step("a zip whose SHA-256 doesn't match the signed feed: nothing is staged");
  installA();
  sha = "0".repeat(64);
  const hashed = start();
  await until("A downloads the zip", 120, () => requests.includes("/b.zip"), hashed);
  await until("A reports the mismatch", 60, () => /SHA-256/.test(hashed.output), hashed);
  await close(hashed);
  sha = bSha;
  if (existsSync(join(programs, ".ghost-tv.staged")) || existsSync(join(updates, "staged.json"))) fail("hash", `staged anyway: ${beside().join(", ")}`);
  if (existsSync(updates) && readdirSync(updates).some((n) => n.endsWith(".zip"))) fail("hash", "the download was kept");
  if (version() !== `ghost-tv ${versions.a} (dev)`) fail("hash", "the install changed");
  console.log(hashed.output.split(/\r?\n/).find((l) => l.includes("SHA-256")) ?? "");
  summary("- A zip whose SHA-256 doesn't match the signed feed: discarded, nothing staged, A unchanged");

  step("a file that isn't ghost-tv's in the install folder: no download, no swap, the file untouched");
  mkdirSync(join(root, "Photos"));
  writeFileSync(join(root, "Photos", "kid.jpg"), "keep me");
  const besideBefore = beside().join();
  requests.length = 0;
  const foreign = start();
  await until("A checks the feed", 60, () => requests.includes("/stable.json.minisig"), foreign);
  await sleep(10_000);
  await close(foreign);
  if (requests.includes("/b.zip")) fail("foreign", "A downloaded the update into an install with someone's files");
  if (beside().join() !== besideBefore || readFileSync(join(root, "Photos", "kid.jpg"), "utf8") !== "keep me") fail("foreign", `changed: ${beside().join(", ")}`);
  rmSync(join(root, "Photos"), { recursive: true });
  console.log("nothing downloaded; Photos\\kid.jpg untouched");

  step("a file of the user's added after staging: the applier doesn't swap");
  rmSync(logFile, { force: true });
  const late = await staged();
  writeFileSync(join(root, "notes.txt"), "keep me");
  await close(late);
  await until("the applier gives up", 120, () => /couldn't/.test(applyLog()));
  console.log(applyLog().trim());
  if (version() !== `ghost-tv ${versions.a} (dev)` || readFileSync(join(root, "notes.txt"), "utf8") !== "keep me") fail("foreign", "the install or the file changed");
  if (!/didn't install \(notes\.txt\)/.test(applyLog())) fail("foreign", "the log doesn't name the file");
  rmSync(join(root, "notes.txt"));
  summary("- A file that isn't ghost-tv's in the install (before or after staging): no download or no swap; the file untouched; A runs");

  step("a file held open in the install: the applier retries, then leaves A as it was");
  installA();
  const busy = await staged();
  const held = join(work, "held");
  const holder = spawn("powershell.exe", ["-NoProfile", "-Command", `$f = [IO.File]::Open('${join(root, "LICENSE").replaceAll("'", "''")}', 'Open', 'Read', 'Read'); New-Item -ItemType File '${held.replaceAll("'", "''")}' | Out-Null; Start-Sleep -Seconds 300`], { stdio: "ignore", windowsHide: true });
  await until("PowerShell holds LICENSE open", 60, () => existsSync(held));
  await close(busy);
  await until("the applier gives up", 180, () => /couldn't/.test(applyLog()));
  run("taskkill.exe", ["/PID", String(holder.pid), "/T", "/F"]);
  console.log(applyLog().trim());
  if (!/stayed in use/.test(applyLog())) fail("busy", "the log doesn't say a file was in use");
  if (version() !== `ghost-tv ${versions.a} (dev)` || entryValue("DisplayVersion") !== versions.a) fail("busy", "the install changed");
  const runsAfter = start();
  await sleep(8000);
  if (runsAfter.exited !== undefined) fail("busy", `A doesn't run after the failed update (exit ${runsAfter.exited}):\n${runsAfter.output}`);
  await close(runsAfter);
  console.log("A intact and runs");
  summary("- A file held open in the install: the applier retried about 30 s, then gave up; A intact and runs");

  step("a new version that dies before confirming its start is rolled back to A");
  installA();
  await close(await staged());
  await until("B is put in place", 120, () => /is in place|couldn't/.test(applyLog()));
  const doomed = start();
  await sleep(4000);
  run("taskkill.exe", ["/PID", String(doomed.child.pid), "/T", "/F"]);
  await until("B is gone", 30, () => doomed.exited !== undefined);
  if (version() !== `ghost-tv ${versions.b} (dev)`) fail("rollback", "B wasn't in place");
  const again = start();
  await until("A's applier puts A back", 120, () => /is back|couldn't go back|couldn't put/.test(applyLog()), again);
  console.log(applyLog().trim());
  if (!/is back/.test(applyLog())) fail("rollback", "A wasn't put back");
  if (version() !== `ghost-tv ${versions.a} (dev)` || entryValue("DisplayVersion") !== versions.a) fail("rollback", `the install says '${version()}', DisplayVersion ${entryValue("DisplayVersion") ?? "missing"}`);
  const relaunched = powershell(`Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -eq '${exe.replaceAll("'", "''")}' } | ForEach-Object { $_.ProcessId }`).split(/\r?\n/).filter((l) => l !== "");
  if (relaunched.length === 0) fail("rollback", "A wasn't started again");
  for (const pid of relaunched) run("taskkill.exe", ["/PID", pid]);
  await sleep(5000);
  for (const pid of relaunched) run("taskkill.exe", ["/PID", pid, "/T", "/F"]);
  console.log(`A is back and was started again (pid ${relaunched.join(", ")})`);
  summary("- A new version that died before confirming its start: its next start handed over to A's applier, which put A back (DisplayVersion too) and started it");

  step("the uninstaller removes the install");
  await sleep(2000);
  const removed = run(join(root, "ghost-tv-uninstall.exe"), ["--silent", "--log", join(work, "uninstall.log")], { timeoutMs: 300_000 });
  if (removed.status !== 0 || existsSync(root)) fail("uninstall", `exit ${removed.status}; ${existsSync(join(work, "uninstall.log")) ? readFileSync(join(work, "uninstall.log"), "utf8") : ""}`);
  console.log("\nupdate: all checks passed");
} finally {
  for (const app of started) if (app.exited === undefined && app.child.pid !== undefined) run("taskkill.exe", ["/PID", String(app.child.pid), "/T", "/F"]);
  server.close();
  if (existsSync(join(root, "ghost-tv-uninstall.exe"))) run(join(root, "ghost-tv-uninstall.exe"), ["--silent"], { timeoutMs: 300_000 });
}
});

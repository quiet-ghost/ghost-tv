/**
 * The in-app update on Windows, end to end on a clean Windows (a CI runner; docs/releasing.md,
 * "Checking the Windows updater"): the real setup installs version A into a temporary
 * %LOCALAPPDATA%; A checks a loopback feed signed with a throwaway key, downloads B's zip,
 * verifies and stages it; closing A hands over to B's applier, which swaps the folders, and the
 * profile seeded before A's first start is intact. Then A restarting itself into B, and the
 * failures: a zip with a wrong hash, files that aren't ghost-tv's in the install, a file held open,
 * a feed signed with another key, a junction planted beside the install, a new version that can't
 * start (rolled back by the applier), one that panics on its UI thread (rolled back), one ended
 * before its first frame was drawn (rolled back) and one ended after (kept), and an install
 * outside the user's profile (only linked to the setup). A development version (0.0.0-dev-N) also
 * downloads with the stable "Update ghost-tv automatically" off, and refuses a feed labelled
 * stable, a replayed older feed, a pointer at an older build and a truncated download.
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
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { parseArgs } from "node:util";
import { Schema } from "effect";
import { devVersion, parseDevVersion } from "../dev-channel/version.ts";
import { type Offer, artifact, startFeed } from "../release/update-feed.ts";
import { profileChanges, seedProfile } from "../release/update-pair.ts";
import { TestKey, newKey } from "./minisign.ts";
import { VC_RUNTIME, importsOf } from "./pe.ts";
import { THROWAWAY, adminWrites, fail, powershell, requireThrowawayMachine, run, runCheck, step, summary } from "./run.ts";

const sleep = (ms: number): Promise<void> => new Promise<void>((done) => setTimeout(() => done(), ms));
const lineSaying = (output: string, says: RegExp): string => output.split(/\r?\n/).find((l) => says.test(l)) ?? "";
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
const dev = parseDevVersion(versions.a);
const newer = parseDevVersion(versions.b);
if ((dev === null) !== (newer === null)) fail("update", `${versions.a} and ${versions.b} aren't on one channel`);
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
function packageOf(name: string, build: string, change: (dir: string) => void = () => {}): Package {
  const dir = join(work, `package-${name}`);
  mkdirSync(dir);
  const unpacked = run(tar, ["-xf", releaseZip, "-C", dir]);
  if (unpacked.status !== 0) fail("package", unpacked.stderr);
  copyFileSync(join(builds, build), join(dir, "ghost-tv.exe"));
  change(dir);
  const zip = join(work, `${name}.zip`);
  const setupExe = join(work, `${name}-setup.exe`);
  for (const [what, r] of [["zip", run(pack, ["zip", dir, zip])], ["setup", run(pack, ["setup", join(dir, "ghost-tv-uninstall.exe"), zip, setupExe])]] as const) {
    if (r.status !== 0) fail("package", `ghost-tv-pack ${what}: ${r.stderr}`);
  }
  return { zip, setup: setupExe };
}
const a = packageOf("a", "ghost-tv-test-a.exe");
const b = packageOf("b", "ghost-tv-test-b.exe");
// B that can't start: a DLL it imports, damaged, beside it. Windows looks beside the exe first for a
// DLL that isn't one of its KnownDLLs and isn't already loaded, so B's exe fails to load from the
// install, while its applier (a copy beside the Visual C++ runtime only) runs. ktmw32.dll (the
// transaction manager, which ghost-tv imports itself) is neither; Windows' own start-up loads others
// (bcryptprimitives.dll) before the exe's imports, which would make the damaged copy go unused.
const known = run("reg.exe", ["query", String.raw`HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\KnownDLLs`]).stdout.toLowerCase();
const preloaded = new Set(["ntdll.dll", "kernelbase.dll", "bcryptprimitives.dll", "ucrtbase.dll", "msvcrt.dll", "rpcrt4.dll", "sechost.dll", "combase.dll"]);
const candidates = importsOf(join(builds, "ghost-tv-test-b.exe")).map((d) => d.toLowerCase()).filter((d) => !VC_RUNTIME.test(d) && !d.startsWith("api-ms-") && !d.startsWith("ext-ms-") && !known.includes(d) && !preloaded.has(d));
const broken = candidates.includes("ktmw32.dll") ? "ktmw32.dll" : candidates[0];
if (broken === undefined) fail("package", "B imports no DLL outside KnownDLLs to damage");
const bad = packageOf("bad", "ghost-tv-test-b.exe", (dir) => {
  writeFileSync(join(dir, broken), "not a DLL");
  const marked = run(pack, ["mark", dir]);
  if (marked.status !== 0) fail("package", marked.stderr);
});
console.log(`B that can't start: a damaged ${broken} beside it`);
const good = artifact(b.zip);
console.log(`A ${versions.a}, B ${versions.b}: ${good.size} bytes, sha256 ${good.sha256}`);

// ── The loopback feed: what it serves and signs with changes per case ──────────────────────────
const feed = await startFeed({ version: versions.b, key, target: "windows-x86_64", file: good });
const { requests } = feed;
const downloaded = (): boolean => requests.includes(feed.filePath);
const serve = (p: Package): void => feed.serve(artifact(p.zip));

// Checks on, and whatever downloads B by itself for this channel, with choices of its own to keep.
const profile = { config: join(box.roaming, "ghost-tv"), state: join(box.local, "ghost-tv") };
seedProfile(profile, versions.a);
const profileIntact = (): void => {
  const changed = profileChanges(profile, versions.a);
  if (changed.length > 0) fail("profile", changed.join("\n"));
};

const appEnv = (): NodeJS.ProcessEnv => {
  const e: NodeJS.ProcessEnv = {};
  for (const [name, value] of Object.entries(process.env)) {
    if (/^(USERPROFILE|APPDATA|LOCALAPPDATA|TEMP|TMP|GHOST_TV_.*|SENTRY_.*)$/i.test(name)) continue;
    e[name] = value;
  }
  return { ...e, USERPROFILE: box.profile, APPDATA: box.roaming, LOCALAPPDATA: box.local, TEMP: box.temp, TMP: box.temp, GHOST_TV_UPDATE_FEED: feed.address, GHOST_TV_KEYRING: "memory" };
};

interface App { readonly child: ChildProcess; output: string; exited: number | null | undefined }
const started: App[] = [];
function start(program = exe, extra: NodeJS.ProcessEnv = {}): App {
  const child = spawn(program, [], { env: { ...appEnv(), ...extra }, cwd: box.profile, stdio: ["ignore", "pipe", "pipe"], windowsHide: true });
  const app: App = { child, output: "", exited: undefined };
  child.stdout?.on("data", (chunk: Buffer) => (app.output += chunk.toString()));
  child.stderr?.on("data", (chunk: Buffer) => (app.output += chunk.toString()));
  child.once("exit", (code) => (app.exited = code));
  started.push(app);
  return app;
}
async function until(what: string, seconds: number, done: () => boolean, app?: App, every = 250): Promise<void> {
  const deadline = Date.now() + seconds * 1000;
  while (Date.now() < deadline) {
    if (done()) return;
    await sleep(every);
  }
  if (done()) return;
  fail("update", `${what}: not within ${seconds} s${app === undefined ? "" : `\n  the app said:\n${app.output.replace(/^/gm, "    ")}`}\n  apply.log:\n${applyLog().replace(/^/gm, "    ")}`);
}
/** Closes the app's window, as its close button would (closing quits the viewer). */
async function close(app: App): Promise<void> {
  if (app.exited !== undefined) return;
  run("taskkill.exe", ["/PID", String(app.child.pid)]);
  await until("the app quits after its window is closed", 60, () => app.exited !== undefined, app);
}
/** Ends the app at once, as a crash or Task Manager would. */
async function kill(app: App): Promise<void> {
  run("taskkill.exe", ["/PID", String(app.child.pid), "/T", "/F"]);
  await until("the app is gone", 30, () => app.exited !== undefined, app, 50);
}
function runSetup(program: string, dir = root): void {
  const r = run(program, ["--silent", "--dir", dir, "--log", join(work, "setup.log")], { timeoutMs: 600_000 });
  if (r.status !== 0) fail("setup", `${program} exited ${r.status}: ${existsSync(join(work, "setup.log")) ? readFileSync(join(work, "setup.log"), "utf8") : r.stderr}`);
}
/** A installed, nothing beside it, the log of earlier runs gone, the feed as signed and served normally. */
function installA(): void {
  runSetup(a.setup);
  rmSync(updates, { recursive: true, force: true });
  // A version rolled back in an earlier case is refused there (offered, never fetched by itself).
  // Each case checks a start read its note; the setup removes one left anyway.
  rmSync(updaterState, { force: true });
  if (existsSync(noteFile)) fail("note", `the setup left the note for the next start: ${readFileSync(noteFile, "utf8")}`);
  if (version() !== `ghost-tv ${versions.a} (dev)`) fail("setup", `A's install says '${version()}'`);
  requests.length = 0;
  feed.serve(good);
}
/** Starts A and waits until it has staged B. */
async function staged(): Promise<App> {
  const app = start();
  await until("A downloads, checks and stages B", 240, () => existsSync(join(updates, "staged.json")), app);
  return app;
}
/** A installed, B staged by it and put in place by its applier when A closed. */
async function updated(): Promise<void> {
  installA();
  await close(await staged());
  await until("B is put in place", 120, () => /is in place|couldn't/.test(applyLog()));
  if (version() !== `ghost-tv ${versions.b} (dev)`) fail("update", `the install says '${version()}':\n${applyLog()}`);
}
const updaterState = join(box.local, "ghost-tv", "update.json");
const noteFile = join(programs, ".ghost-tv.update-note.json");
/** A start of the previous version read the note the applier left it (and so said what happened). */
async function noteRead(): Promise<void> {
  for (let i = 0; i < 240 && existsSync(noteFile); i++) await sleep(250);
  if (existsSync(noteFile)) fail("note", `no start read the note within 60 s: ${readFileSync(noteFile, "utf8")}`);
}
const refused = (): string => {
  try {
    return Schema.decodeUnknownSync(Schema.Struct({ refused: Schema.optional(Schema.NullOr(Schema.String)) }))(JSON.parse(readFileSync(updaterState, "utf8"))).refused ?? "";
  } catch {
    return "";
  }
};
const trialStage = (): string => {
  const file = join(programs, ".ghost-tv.update.json");
  try {
    return Schema.decodeUnknownSync(Schema.Struct({ stage: Schema.String }))(JSON.parse(readFileSync(file, "utf8"))).stage;
  } catch {
    return existsSync(file) ? "unreadable" : "none";
  }
};
/** The marker lists exactly the install folder's top level. */
function markerMatches(): boolean {
  const marker = readFileSync(join(root, ".ghost-tv-install"), "utf8").split(/\r?\n/).filter((l) => l !== "");
  return marker[0] === "dev.quietghost.ghost_tv" && marker.slice(1).toSorted().join() === readdirSync(root).toSorted().join();
}
const runningFromInstall = (): string[] =>
  powershell(`Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -eq '${exe.replaceAll("'", "''")}' } | ForEach-Object { $_.ProcessId }`).split(/\r?\n/).filter((l) => l !== "");
/** Ends what the applier started from the install: closes it, then ends what is left. */
async function endRelaunched(): Promise<void> {
  for (const pid of runningFromInstall()) run("taskkill.exe", ["/PID", pid]);
  await sleep(5000);
  for (const pid of runningFromInstall()) run("taskkill.exe", ["/PID", pid, "/T", "/F"]);
}
const stagedAnything = (): boolean => existsSync(join(programs, ".ghost-tv.staged")) || existsSync(join(updates, "staged.json"));
/** A, offered a feed changed by `changes`, says `says`, downloads nothing and stays as it was. */
async function refusedFeed(check: string, changes: Partial<Offer>, says: RegExp): Promise<void> {
  installA();
  feed.serve(good, changes);
  const app = start();
  await until("A refuses the feed", 60, () => says.test(app.output), app);
  await sleep(3000);
  await close(app);
  if (downloaded()) fail(check, "A downloaded the update the feed named");
  if (stagedAnything() || version() !== `ghost-tv ${versions.a} (dev)`) fail(check, `staged or changed anyway: ${beside().join(", ")}`);
  console.log(lineSaying(app.output, says));
}
const lastCheck = (): number => {
  try {
    return Schema.decodeUnknownSync(Schema.Struct({ last_check: Schema.optional(Schema.NullOr(Schema.Number)) }))(JSON.parse(readFileSync(updaterState, "utf8"))).last_check ?? 0;
  } catch {
    return 0;
  }
};

const writtenOutside = (): string[] =>
  walk(work).map((p) => relative(work, p).replaceAll("\\", "/")).filter((p) => !/^(profile|Roaming|Local|Temp|Local\/Programs|Local\/Programs\/ghost-tv|Local\/ghost-tv|Roaming\/ghost-tv|package-(a|b|bad)|(a|b|bad)\.zip|(a|b|bad)-setup\.exe|setup\.log)$/.test(p) && !/^(Local\/Programs\/ghost-tv|Local\/ghost-tv|Roaming\/ghost-tv|Temp|package-(a|b|bad))\//.test(p));

try {
  step("rights: a standard user's");
  const rights = adminWrites();
  if (rights.keyWritten || rights.dirWritten) fail("rights", `this must run with a standard user's rights, but it could write ${rights.keyWritten ? rights.probeKey : rights.probeDir}`);
  console.log(`writing ${rights.probeKey} and creating ${rights.probeDir}: refused`);

  step(`the setup installs A (${versions.a}) into ${root}`);
  installA();
  console.log(version());

  step("A finds B on the feed, downloads, verifies and stages it beside the install");
  const first = await staged();
  console.log(`staged; beside the install: ${beside().join(", ")}`);
  if (version() !== `ghost-tv ${versions.a} (dev)`) fail("stage", "staging changed the install");
  if (!requests.includes(feed.signaturePath()) || !downloaded()) fail("stage", `requests: ${requests.join(", ")}`);

  step("closing A hands over to B's applier, which swaps the folders and checks B answers");
  await close(first);
  await until("B's applier puts it in place", 120, () => /answers --version|couldn't|is back/.test(applyLog()));
  console.log(applyLog().trim());
  if (!/is in place \(one transaction\)/.test(applyLog()) || !/answers --version/.test(applyLog())) fail("apply", "the applier didn't put B in place in one transaction, or B didn't answer");
  if (version() !== `ghost-tv ${versions.b} (dev)`) fail("apply", `the install says '${version()}'`);
  if (!markerMatches()) fail("apply", "the marker doesn't list the folder");
  if (entryValue("DisplayVersion") !== versions.b) fail("apply", `DisplayVersion is ${entryValue("DisplayVersion") ?? "missing"}`);
  const shortcut = join(powershell("[Environment]::GetFolderPath('Programs')"), "ghost-tv.lnk");
  const target = powershell(`(New-Object -ComObject WScript.Shell).CreateShortcut('${shortcut.replaceAll("'", "''")}').TargetPath`);
  if (target.toLowerCase() !== exe.toLowerCase() || versionOf(target) !== `ghost-tv ${versions.b} (dev)`) fail("apply", `the Start menu shortcut starts '${target}'`);
  if (besideNamed("old-").length !== 1) fail("apply", `the previous version isn't kept beside the install: ${beside().join(", ")}`);
  console.log(`${version()}; marker lists the folder; DisplayVersion ${versions.b}; the shortcut starts B; ${besideNamed("old-")[0] ?? ""} kept`);

  step("B's first start confirms after 10 s: the previous version and the working folders go");
  const second = start();
  const opened = Date.now();
  await until("B draws its first frame", 60, () => trialStage() === "shown", second);
  await sleep(Math.max(0, 5000 - (Date.now() - opened)));
  if (besideNamed("old-").length !== 1) fail("confirm", `the previous version went before the confirmation, ${Date.now() - opened} ms in`);
  console.log(`${Date.now() - opened} ms in: trial ${trialStage()}, ${besideNamed("old-")[0] ?? ""} still there`);
  await until("the previous version is removed", 60, () => besideNamed("old-").length === 0, second);
  console.log(`${Date.now() - opened} ms in: confirmed, the previous version removed`);
  await close(second);
  await until("nothing is left beside the install", 30, () => beside().length === 0);
  profileIntact();
  console.log("the seeded settings, queue, searches and recent visits are as they were");
  const outside = writtenOutside();
  if (outside.length > 0) fail("written", `written outside the install and the app's folders: ${outside.join(", ")}`);
  const realNew = realData.filter((d) => existsSync(d) && !realBefore.includes(d));
  if (realNew.length > 0) fail("written", `written to the real profile: ${realNew.join(", ")}`);
  console.log("nothing beside the install; nothing written outside it, %LOCALAPPDATA%\\ghost-tv and %APPDATA%\\ghost-tv");
  summary("- Update A → B: staged, swapped in one transaction, B answered `--version`; `--version`, the marker, `DisplayVersion` and the Start menu shortcut say B; the old folder stayed 5 s in and went at the confirmation; the profile is intact");

  step("GHOST_TV_UPDATE_TEST_RESTART: A does what Restart does, and B runs from the same path");
  installA();
  const restarting = start(exe, { GHOST_TV_UPDATE_TEST_RESTART: "1" });
  await until("A stages B and quits to restart", 240, () => restarting.exited !== undefined, restarting);
  await until("B's applier puts it in place", 120, () => /answers --version|couldn't|is back/.test(applyLog()));
  console.log(applyLog().trim());
  if (!/answers --version/.test(applyLog())) fail("restart", "the applier didn't put B in place");
  await until("B is started from the install", 60, () => runningFromInstall().length > 0, restarting);
  await until("B confirms its start", 60, () => besideNamed("old-").length === 0, restarting);
  const restarted = runningFromInstall();
  if (restarted.length === 0 || version() !== `ghost-tv ${versions.b} (dev)`) fail("restart", `B isn't running from the install (${version()}):\n${restarting.output}`);
  console.log(`B runs from ${exe} (pid ${restarted.join(", ")})`);
  await endRelaunched();
  profileIntact();
  summary("- Restart: A quit, B was put in place, started from the same path and confirmed; the profile is intact");

  step("a zip whose SHA-256 doesn't match the signed feed: nothing is staged");
  installA();
  feed.serve(good, { sha256: "0".repeat(64) });
  const hashed = start();
  await until("A reports the mismatch", 120, () => /SHA-256/.test(hashed.output), hashed);
  await close(hashed);
  if (!downloaded()) fail("hash", "A never downloaded the zip, so this proves nothing");
  if (existsSync(join(programs, ".ghost-tv.staged")) || existsSync(join(updates, "staged.json"))) fail("hash", `staged anyway: ${beside().join(", ")}`);
  if (existsSync(updates) && readdirSync(updates).some((n) => n.endsWith(".zip"))) fail("hash", "the download was kept");
  if (version() !== `ghost-tv ${versions.a} (dev)`) fail("hash", "the install changed");
  console.log(hashed.output.split(/\r?\n/).find((l) => l.includes("SHA-256")) ?? "");
  summary("- A zip whose SHA-256 doesn't match the signed feed: discarded, nothing staged, A unchanged");

  step("a feed signed with another key: refused, nothing downloaded");
  await refusedFeed("signature", { signer: newKey() }, /isn't signed with ghost-tv's release key/);
  summary("- A feed signed with another key: refused, nothing downloaded");

  if (dev !== null && newer !== null) {
    step("a feed labelled stable, signed with the right key: refused, nothing downloaded");
    await refusedFeed("channel", { channel: "stable" }, /it's the "stable" channel, not dev/);
    summary("- A feed labelled `stable` signed with the right key: refused, nothing downloaded");

    const replayed = devVersion(newer.number - 1, false);
    step(`the pointer names dev-${newer.number} but the feed there is the signed one of ${replayed}: ignored`);
    await refusedFeed("replay", { version: replayed }, /the signed feed there is for dev-\d+, so it was ignored/);
    summary("- An older signed feed replayed behind a newer pointer: ignored, nothing downloaded");

    const older = Math.max(1, dev.number - 1);
    step(`the pointer names an older build, dev-${older}: nothing but the pointer is fetched`);
    installA();
    feed.serve(good, { pointer: older, version: devVersion(older, false) });
    const behind = start();
    await until("A checks the pointer", 60, () => lastCheck() > 0, behind);
    await sleep(3000);
    await close(behind);
    if (requests.join() !== "/latest") fail("downgrade", `requests: ${requests.join(", ")}`);
    if (stagedAnything() || version() !== `ghost-tv ${versions.a} (dev)`) fail("downgrade", "staged or changed anyway");
    console.log(`asked for ${requests.join(", ")} only`);
    summary("- A pointer at an older build: only the pointer was fetched");

    step("a download cut off halfway: nothing is staged");
    installA();
    feed.serve(good, { truncated: true });
    const cut = start();
    await until("A reports the failed download", 120, () => /update to \S+ failed: /.test(cut.output), cut);
    await close(cut);
    if (!downloaded()) fail("truncated", "A never asked for the zip, so this proves nothing");
    if (stagedAnything() || version() !== `ghost-tv ${versions.a} (dev)`) fail("truncated", `staged or changed anyway: ${beside().join(", ")}`);
    if (existsSync(updates) && readdirSync(updates).some((n) => n.endsWith(".zip"))) fail("truncated", "the partial download was kept");
    console.log(lineSaying(cut.output, /update to \S+ failed: /));
    summary("- A truncated download: discarded, nothing staged, A unchanged");
  }

  step("a file that isn't ghost-tv's in the install folder: A says why it can't update, downloads nothing");
  installA();
  mkdirSync(join(root, "Photos"));
  writeFileSync(join(root, "Photos", "kid.jpg"), "keep me");
  const besideBefore = beside().join();
  const foreign = start();
  await until("A says why", 30, () => /can't update itself \(its folder holds files ghost-tv didn't install \(Photos\)/.test(foreign.output), foreign);
  await until("A checks the feed", 60, () => requests.includes(feed.signaturePath()), foreign);
  await sleep(10_000);
  await close(foreign);
  if (downloaded()) fail("foreign", "A downloaded the update into an install with someone's files");
  if (beside().join() !== besideBefore || readFileSync(join(root, "Photos", "kid.jpg"), "utf8") !== "keep me") fail("foreign", `changed: ${beside().join(", ")}`);
  rmSync(join(root, "Photos"), { recursive: true });
  console.log(foreign.output.split(/\r?\n/).find((l) => l.includes("can't update itself")) ?? "");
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
  const toldForeign = start();
  await noteRead();
  await close(toldForeign);
  summary("- A file that isn't ghost-tv's in the install: before staging A says why and downloads nothing; after staging the applier doesn't swap; the file untouched");

  step("a file held open in the install: the applier retries about 30 s, then leaves A as it was");
  installA();
  const busy = await staged();
  const held = join(work, "held");
  const holder = spawn("powershell.exe", ["-NoProfile", "-Command", `$f = [IO.File]::Open('${join(root, "LICENSE").replaceAll("'", "''")}', 'Open', 'Read', 'Read'); New-Item -ItemType File '${held.replaceAll("'", "''")}' | Out-Null; Start-Sleep -Seconds 300`], { stdio: "ignore", windowsHide: true });
  await until("PowerShell holds LICENSE open", 60, () => existsSync(held));
  await close(busy);
  const closedAt = Date.now();
  await until("the applier gives up", 180, () => /couldn't/.test(applyLog()), undefined, 100);
  const retried = (Date.now() - closedAt) / 1000;
  run("taskkill.exe", ["/PID", String(holder.pid), "/T", "/F"]);
  console.log(applyLog().trim());
  if (!/stayed in use/.test(applyLog())) fail("busy", "the log doesn't say a file was in use");
  if (retried < 25) fail("busy", `it gave up ${retried.toFixed(1)} s after A closed, before the retries could have run`);
  if (version() !== `ghost-tv ${versions.a} (dev)` || entryValue("DisplayVersion") !== versions.a || !markerMatches()) fail("busy", "the install changed");
  const runsAfter = start();
  await noteRead();
  await sleep(8000);
  if (runsAfter.exited !== undefined) fail("busy", `A doesn't run after the failed update (exit ${runsAfter.exited}):\n${runsAfter.output}`);
  await close(runsAfter);
  console.log(`gave up ${retried.toFixed(1)} s after A closed; A intact (marker lists the folder) and runs`);
  summary(`- A file held open in the install: the applier retried, gave up ${retried.toFixed(0)} s after A closed; A intact and runs`);

  step("a junction planted at .ghost-tv.updates: never written through");
  installA();
  const planted = join(work, "planted");
  mkdirSync(planted);
  const junction = run("cmd.exe", ["/d", "/c", "mklink", "/J", updates, planted]);
  if (junction.status !== 0) fail("link", `mklink /J: ${junction.stdout} ${junction.stderr}`);
  const linked = start();
  await until("A refuses the link", 120, () => /is a link/.test(linked.output), linked);
  await close(linked);
  const leaked = readdirSync(planted);
  run("cmd.exe", ["/d", "/c", "rmdir", updates]);
  if (leaked.length > 0) fail("link", `written through the junction: ${leaked.join(", ")}`);
  if (existsSync(join(programs, ".ghost-tv.staged")) || version() !== `ghost-tv ${versions.a} (dev)`) fail("link", "staged or changed anyway");
  console.log(linked.output.split(/\r?\n/).find((l) => l.includes("is a link")) ?? "");
  summary("- A junction planted at `.ghost-tv.updates`: refused, nothing written through it");

  step(`a B that can't start (a damaged ${broken} beside it): the applier's --version check puts A back`);
  installA();
  serve(bad);
  await close(await staged());
  await until("the applier finishes", 180, () => /is back|couldn't put|answers --version/.test(applyLog()));
  console.log(applyLog().trim());
  if (!/can't start/.test(applyLog()) || !/is back/.test(applyLog())) fail("probe", "the applier didn't catch a B that can't start");
  if (version() !== `ghost-tv ${versions.a} (dev)` || entryValue("DisplayVersion") !== versions.a || !markerMatches()) fail("probe", `the install says '${version()}'`);
  const runsAgain = start();
  await until("A refuses B from now on", 30, () => refused() === versions.b, runsAgain);
  await noteRead();
  if (runsAgain.exited !== undefined) fail("probe", `A doesn't run after the roll-back (exit ${runsAgain.exited}):\n${runsAgain.output}`);
  await close(runsAgain);
  console.log(`A runs, and won't fetch ${refused()} by itself again`);
  summary(`- A B that can't start (a damaged ${broken}): the applier's \`--version\` check failed, A is back with \`DisplayVersion\` and the marker`);

  step("B panics on its UI thread after its first frame (a test build's switch): its next start puts A back");
  await updated();
  const panics = start(exe, { GHOST_TV_UPDATE_TEST_PANIC: "1" });
  await until("B panics", 60, () => panics.exited !== undefined, panics);
  console.log(`B exited ${panics.exited} with the trial ${trialStage()}`);
  if (trialStage() !== "crashed") fail("panic", `the trial is ${trialStage()} after a panic:\n${panics.output}`);
  const afterPanic = start();
  await until("A's applier puts A back", 120, () => /is back|couldn't go back|couldn't put/.test(applyLog()), afterPanic);
  await until("A is started again", 60, () => runningFromInstall().length > 0);
  await until("A refuses B from now on", 60, () => refused() === versions.b);
  await noteRead();
  if (!/is back/.test(applyLog()) || version() !== `ghost-tv ${versions.a} (dev)`) fail("panic", `A wasn't put back:\n${applyLog()}`);
  console.log(applyLog().trim().split(/\r?\n/).slice(-2).join("\n"));
  await endRelaunched();
  summary("- B panicked on its UI thread during its trial: recorded, and its next start put A back");

  step("B ended before its first frame was drawn: its next start puts A back");
  let before = "";
  for (let attempt = 1; attempt <= 3 && before !== "started"; attempt++) {
    await updated();
    const doomed = start();
    // Between the trial's start and the window there's well under a second: watched without
    // yielding, and ended with TerminateProcess directly (no taskkill to start first).
    const deadline = Date.now() + 60_000;
    while (trialStage() === "applied" && Date.now() < deadline) {
      // Busy on purpose.
    }
    doomed.child.kill();
    await until("B is gone", 30, () => doomed.exited !== undefined, doomed, 20);
    before = trialStage();
    console.log(`attempt ${attempt}: ended with the trial ${before}`);
  }
  if (before !== "started") fail("rollback", "B always drew a frame before it could be ended; this proves nothing");
  const again = start();
  await until("A's applier puts A back", 120, () => /is back|couldn't go back|couldn't put/.test(applyLog()), again);
  await until("A is started again", 60, () => runningFromInstall().length > 0);
  await noteRead();
  console.log(applyLog().trim());
  if (!applyLog().includes(`${versions.b} didn't start cleanly`) || !/is back/.test(applyLog())) fail("rollback", "A wasn't put back");
  if (version() !== `ghost-tv ${versions.a} (dev)` || entryValue("DisplayVersion") !== versions.a) fail("rollback", `the install says '${version()}', DisplayVersion ${entryValue("DisplayVersion") ?? "missing"}`);
  const relaunched = runningFromInstall();
  await endRelaunched();
  console.log(`A is back and was started again (pid ${relaunched.join(", ")})`);
  summary("- B ended before its first frame was drawn: its next start handed over to A's applier, which put A back (`DisplayVersion` too) and started it");

  step("B ended after its first frame was drawn (as a shutdown that outran its quit would): kept");
  await updated();
  const shown = start();
  await until("B draws its first frame", 60, () => trialStage() === "shown", shown);
  await kill(shown);
  const keeps = start();
  await until("B's next start keeps it", 60, () => trialStage() === "none" && besideNamed("old-").length === 0, keeps);
  await sleep(3000);
  if (version() !== `ghost-tv ${versions.b} (dev)` || /is back/.test(applyLog()) || keeps.exited !== undefined) fail("kept", `B wasn't kept:\n${keeps.output}`);
  console.log(keeps.output.split(/\r?\n/).find((l) => l.includes("keeping it")) ?? "");
  await close(keeps);
  summary("- B ended after its first frame was drawn: its next start kept it and removed the old folder");

  step("the uninstaller removes the install");
  await sleep(2000);
  const removed = run(join(root, "ghost-tv-uninstall.exe"), ["--silent", "--log", join(work, "uninstall.log")], { timeoutMs: 300_000 });
  if (removed.status !== 0 || existsSync(root)) fail("uninstall", `exit ${removed.status}; ${existsSync(join(work, "uninstall.log")) ? readFileSync(join(work, "uninstall.log"), "utf8") : ""}`);

  step("an install outside the user's profile folder: A says why it won't update itself, downloads nothing");
  // ProgramData: outside the profile, and a standard user may create folders there (as other users can).
  const outsideRoot = join(process.env["ProgramData"] ?? String.raw`C:\ProgramData`, "ghost-tv-update-outside", "ghost-tv");
  rmSync(dirname(outsideRoot), { recursive: true, force: true });
  runSetup(a.setup, outsideRoot);
  requests.length = 0;
  const far = start(join(outsideRoot, "ghost-tv.exe"));
  await until("A says why", 30, () => /installed outside your user folder/.test(far.output), far);
  await until("A checks the feed", 60, () => requests.includes(feed.signaturePath()), far);
  await sleep(10_000);
  await close(far);
  if (downloaded()) fail("outside", "A downloaded an update for an install outside the profile");
  console.log(far.output.split(/\r?\n/).find((l) => l.includes("outside your user folder")) ?? "");
  const removedFar = run(join(outsideRoot, "ghost-tv-uninstall.exe"), ["--silent"], { timeoutMs: 300_000 });
  if (removedFar.status !== 0) fail("outside", `its uninstall exited ${removedFar.status}`);
  rmSync(dirname(outsideRoot), { recursive: true, force: true });
  summary("- An install outside the profile: A said it won't update itself and downloaded nothing");
  console.log("\nupdate: all checks passed");
} finally {
  for (const app of started) if (app.exited === undefined && app.child.pid !== undefined) run("taskkill.exe", ["/PID", String(app.child.pid), "/T", "/F"]);
  await endRelaunched();
  await feed.stop();
  if (existsSync(join(root, "ghost-tv-uninstall.exe"))) run(join(root, "ghost-tv-uninstall.exe"), ["--silent"], { timeoutMs: 300_000 });
  const outside = join(process.env["ProgramData"] ?? String.raw`C:\ProgramData`, "ghost-tv-update-outside");
  if (existsSync(join(outside, "ghost-tv", "ghost-tv-uninstall.exe"))) run(join(outside, "ghost-tv", "ghost-tv-uninstall.exe"), ["--silent"], { timeoutMs: 300_000 });
  rmSync(outside, { recursive: true, force: true });
}
});

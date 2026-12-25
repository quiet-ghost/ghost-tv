/**
 * Checks that an installed Windows release build behaves as a shipped app, as far as a CI runner
 * shows (docs/releasing.md, "Release mode"; scripts/appimage/release-mode.sh is the Linux one):
 * --version answers first and writes nothing, the debug-only variables and the headless tooling do
 * nothing, the streamer tools aren't in the binary, a start writes only the app's folders, sends
 * nothing to the loopback update feed and crash-report addresses and runs on the install's own
 * Visual C++ runtime, and a start from a console window outlives the window. Every run gets an
 * empty profile (USERPROFILE, APPDATA, LOCALAPPDATA, TEMP).
 *
 * Usage: node scripts/windows/release-mode.ts <installed ghost-tv.exe> [version] [channel]
 *   version: expected in --version (any when empty); channel: the build's GHOST_TV_CHANNEL, empty
 *   for a shipped build.
 */
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { Schema } from "effect";
import { fail, powershell, requireThrowawayMachine, run, runCheck, step } from "./run.ts";

/** Every file and folder under `dir`. */
function walk(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? [...walk(join(dir, e.name)), join(dir, e.name)] : [join(dir, e.name)]));
}

/** Only the app's own folders (and the temp folder) may be written. */
const outside = (paths: string[]): string[] => paths.filter((p) => !/^(Roaming\/ghost-tv|Local\/ghost-tv|Temp)(\/|$)/.test(p));

/** `text` as a PowerShell string. */
const quote = (text: string): string => `'${text.replaceAll("'", "''")}'`;

/** Whether the process `pid` runs. */
const alive = (pid: string): boolean => powershell(`if (Get-Process -Id ${pid} -ErrorAction SilentlyContinue) { 'yes' }`).trim() === "yes";

/** A source path as written with `/` and with `\\`. */
const both = (path: string): string[] => [path, path.replaceAll("/", "\\")];

/** For a start of the app with its profile in `box`: a development build would otherwise download a
 * newer published one by itself, into the install being checked. */
function keepVersion(box: string): void {
  mkdirSync(join(box, "Roaming", "ghost-tv"));
  writeFileSync(join(box, "Roaming", "ghost-tv", "settings.json"), JSON.stringify({ auto_update_dev: false }));
}

// A failed check throws, so the listener and the app it started are ended; then it exits once.
await runCheck(async () => {

if (process.platform !== "win32") fail("release mode", "this checks the Windows build; on Linux use scripts/appimage/release-mode.sh");
// It starts ghost-tv in this account (a second start hands over to a running one).
requireThrowawayMachine("release mode");
const [exeArg, expected = "", channel = ""] = process.argv.slice(2).filter((a) => !a.startsWith("--"));
if (exeArg === undefined) fail("release mode", "usage: node scripts/windows/release-mode.ts <ghost-tv.exe> [version] [channel]");
const exe = resolve(exeArg);
const installDir = dirname(exe);
const work = mkdtempSync(join(tmpdir(), "ghost-tv-release-mode-"));

// A loopback listener: the update feed and the Sentry DSNs point at it, so anything sent shows.
const requests: string[] = [];
const server = createServer((req, res) => {
  requests.push(`${req.method ?? "?"} ${req.url ?? ""}`);
  res.writeHead(404).end();
});
await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
const { port } = Schema.decodeUnknownSync(Schema.Struct({ port: Schema.Number }))(server.address());

const DEV_VARS = {
  GHOST_TV_SMOKE: "lofi", GHOST_TV_SMOKE_SECS: "1", GHOST_TV_SMOKE_ACCOUNTS: "1", GHOST_TV_SMOKE_TWITCH_SIGN_IN: "1",
  GHOST_TV_KEYRING: "memory", GHOST_TV_UPDATE_FEED: `http://127.0.0.1:${port}/stable.json`,
  GHOST_TV_SCENE_IMAGES: join(work, "images"), GHOST_TV_SCENE_DEMO: "live=30",
  GHOST_TV_THEME: "nord", GHOST_TV_APPEARANCE: "light", GHOST_TV_ACCENT: "red",
  SENTRY_DSN_APP: `http://public@127.0.0.1:${port}/1`, SENTRY_DSN_WORKER: `http://public@127.0.0.1:${port}/2`,
} satisfies NodeJS.ProcessEnv;
const PROFILE_VARS = ["USERPROFILE", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP", "HOMEDRIVE", "HOMEPATH", "HOME"];

interface Box {
  readonly dir: string;
  readonly env: NodeJS.ProcessEnv;
}

/** An empty profile, and the environment that points the app at it, with `vars` set. */
function newBox(vars: NodeJS.ProcessEnv = DEV_VARS): Box {
  const dir = mkdtempSync(join(work, "box-"));
  for (const sub of ["profile", "Roaming", "Local", "Temp", "cwd"]) mkdirSync(join(dir, sub));
  const env: NodeJS.ProcessEnv = {};
  for (const [name, value] of Object.entries(process.env)) {
    if (PROFILE_VARS.includes(name.toUpperCase()) || /^(GHOST_TV_|SENTRY_|XDG_)/i.test(name)) continue;
    env[name] = value;
  }
  Object.assign(env, vars, {
    USERPROFILE: join(dir, "profile"), APPDATA: join(dir, "Roaming"), LOCALAPPDATA: join(dir, "Local"), TEMP: join(dir, "Temp"), TMP: join(dir, "Temp"),
  });
  return { dir, env };
}


/** What a run wrote in its box, relative, with `/`. */
function written(box: Box): string[] {
  const base = ["profile", "Roaming", "Local", "Temp", "cwd"].map((s) => join(box.dir, s));
  return walk(box.dir).filter((p) => !base.includes(p)).map((p) => relative(box.dir, p).replaceAll("\\", "/")).toSorted();
}


// Files the app writes where Windows says the profile is, not where the environment says: a
// ghost-tv folder there would mean it ignored the variables.
const realData = [process.env["APPDATA"], process.env["LOCALAPPDATA"]].filter((d): d is string => d !== undefined).map((d) => join(d, "ghost-tv"));
const realBefore = realData.filter((d) => existsSync(d));

step("--version answers first: the version, no development channel, nothing written");
const want = `ghost-tv ${expected}${channel === "" ? "" : ` (${channel})`}`;
for (const args of [["--version"], ["--version", "--snap", join(work, "version.png"), "--scene", "grid"]]) {
  const box = newBox();
  const r = run(exe, args, { env: box.env, cwd: join(box.dir, "cwd"), timeoutMs: 30_000 });
  if (r.status !== 0) fail("--version", `ghost-tv ${args.join(" ")} exited ${r.status}: ${r.stderr}`);
  if (expected !== "" ? r.stdout !== want : !r.stdout.startsWith("ghost-tv ")) fail("--version", `ghost-tv ${args.join(" ")} printed '${r.stdout}', expected '${want}'`);
  if (channel === "" && r.stdout.includes("(")) fail("--version", `a shipped build printed a channel: '${r.stdout}'`);
  if (written(box).length > 0) fail("--version", `ghost-tv ${args.join(" ")} wrote ${written(box).join(", ")}`);
  if (existsSync(join(work, "version.png"))) fail("--version", "it drew a snapshot");
  console.log(r.stdout);
}

step("the binary: no streamer tools, no source-tree paths");
const binary = readFileSync(exe).toString("latin1");
for (const path of [...both("modules/stream-legacy/"), ...both("sidecars/youtube-worker/dist")]) {
  if (binary.includes(path)) fail("binary", `ghost-tv.exe contains '${path}'`);
}
if (!both("modules/youtube/src/").some((p) => binary.includes(p))) fail("binary", "ghost-tv.exe has no source paths at all, so the check above proves nothing");
console.log("ok");

/** Starts ghost-tv in `box` with `args`, lets it run up to `seconds`, then ends it and every
 * process it started. */
async function startFor(box: Box, args: readonly string[], seconds: number): Promise<{ exited: number | null | undefined; stdout: string; stderr: string; processes: string; runtimes: string }> {
  const app = spawn(exe, args, { env: box.env, cwd: join(box.dir, "cwd"), stdio: ["ignore", "pipe", "pipe"] });
  let stdout = "";
  let stderr = "";
  app.stdout.on("data", (chunk: Buffer) => (stdout += chunk.toString()));
  app.stderr.on("data", (chunk: Buffer) => (stderr += chunk.toString()));
  let exited: number | null | undefined;
  const ended = new Promise<void>((done) => app.once("exit", (code) => ((exited = code), done())));
  await Promise.race([ended, new Promise((done) => setTimeout(done, seconds * 1000))]);
  const processes = powershell(`Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -like '${installDir.replaceAll("'", "''")}\\*' } | ForEach-Object { "$($_.ProcessId) $($_.ExecutablePath)" }`);
  // Where each of those processes loaded the Visual C++ runtime from: "<exe>|<module path>" lines.
  const runtimes = powershell(`Get-Process | Where-Object { $_.Path -like '${installDir.replaceAll("'", "''")}\\*' } | ForEach-Object { $p = $_; $_.Modules | Where-Object { $_.ModuleName -like 'vcruntime140*' -or $_.ModuleName -like 'msvcp140*' } | ForEach-Object { "$($p.Path)|$($_.FileName)" } }`);
  if (exited === undefined) {
    run("taskkill.exe", ["/PID", String(app.pid), "/T", "/F"]);
    await ended;
    return { exited: undefined, stdout, stderr, processes, runtimes };
  }
  return { exited, stdout, stderr, processes, runtimes };
}

// A release build has no Rune tooling: Rune parses none of its flags then, so they reach the app
// as plain arguments and it starts as usual, in a window, drawing no snapshot and listing nothing.
step("the headless tooling and scenes are left out (--snap, --list-scenes)");
for (const args of [["--snap", join(work, "grid.png"), "--scene", "grid", "--settle"], ["--list-scenes"]]) {
  const box = newBox();
  const r = await startFor(box, args, 15);
  console.log(`ghost-tv ${args.join(" ")} -> ${r.exited === undefined ? "still running after 15 s (a normal start; ended)" : `exit ${r.exited}`}\n  stdout: ${r.stdout.trim()}\n  stderr: ${r.stderr.trim()}`);
  if (r.exited === 0) fail("tooling", `ghost-tv ${args.join(" ")} succeeded at once, as tooling would`);
  if (/\bgrid\b/.test(r.stdout)) fail("tooling", "it listed scenes");
  if (existsSync(join(work, "grid.png"))) fail("tooling", "it drew a snapshot");
  if (outside(written(box)).length > 0) fail("tooling", `wrote outside the app's folders: ${outside(written(box)).join(", ")}`);
}

step("a start on the runner's desktop: no smoke run, nothing sent, only the app's folders written");
// Past the updater's first check (10 s after start), which must ignore GHOST_TV_UPDATE_FEED.
const box = newBox();
keepVersion(box.dir);
const started = await startFor(box, [], 20);
console.log(`still running after 20 s: ${started.exited === undefined}${started.exited === undefined ? "" : ` (exited ${started.exited})`}\nprocesses from the install: ${started.processes === "" ? "none" : `\n  ${started.processes.replaceAll("\n", "\n  ")}`}`);
console.log(started.stderr.replace(/^/gm, "  stderr: "));
// The Visual C++ runtime the app runs on is the copy it ships, not one a PC may or may not have:
// the nearest a runner (which has one in System32) comes to a clean PC.
console.log(`Visual C++ runtime loaded:${started.runtimes === "" ? " none" : `\n  ${started.runtimes.replaceAll("\n", "\n  ")}`}`);
if (started.exited !== undefined) fail("start", `ghost-tv exited (${started.exited}) before its modules could be read`);
const appRuntime = started.runtimes.split(/\r?\n/).filter((l) => l.toLowerCase().startsWith(`${exe.toLowerCase()}|`) && /\\vcruntime140\.dll$/i.test(l));
if (appRuntime.length === 0) fail("start", "ghost-tv.exe has no vcruntime140.dll loaded");
const outsideInstall = started.runtimes.split(/\r?\n/).filter((l) => l !== "" && !(l.split("|")[1] ?? "").toLowerCase().startsWith(`${installDir.toLowerCase()}\\`));
if (outsideInstall.length > 0) fail("start", `a process of the install loaded the Visual C++ runtime from outside it: ${outsideInstall.join("; ")}`);
if (/^smoke:/m.test(started.stderr)) fail("start", "a GHOST_TV_SMOKE run started");
// The bundled libmpv has no Lua; the player must start with it anyway. On a machine without a GPU
// driver (a CI runner: only Microsoft's basic or Hyper-V display adapter) Windows' OpenGL is GDI's
// 1.1, which lacks framebuffers: that one failure is the machine's, and the Windows job plays a clip
// through the player with Mesa instead (headless_player). Any other failure fails here.
const unavailable = /embedded playback is unavailable \((.*)\)/.exec(started.stderr)?.[1];
if (unavailable !== undefined) {
  const adapters = powershell("(Get-CimInstance Win32_VideoController | ForEach-Object { $_.Name }) -join '|'").split("|").filter((n) => n !== "");
  const noGpu = adapters.length > 0 && adapters.every((name) => /^Microsoft (Basic Display Adapter|Hyper-V Video)$/.test(name.trim()));
  if (unavailable === "GL function glGenFramebuffers is missing" && noGpu) {
    console.log(`note: the player can't start on this machine's OpenGL (${unavailable}; display adapters: ${adapters.join(", ")}); the Windows job's player check covers it with Mesa`);
  } else {
    fail("start", `the embedded player didn't start with the bundled libmpv: ${unavailable} (display adapters: ${adapters.join(", ") || "none"})`);
  }
}
await new Promise((done) => setTimeout(done, 1000));
if (requests.length > 0) fail("start", `requests reached the loopback feed or DSNs: ${requests.join(", ")}`);
if (outside(written(box)).length > 0) fail("start", `files written outside the app's folders: ${outside(written(box)).join(", ")}`);
const realNew = realData.filter((d) => existsSync(d) && !realBefore.includes(d));
if (realNew.length > 0) fail("start", `it wrote to the real profile, not the one the environment named: ${realNew.join(", ")}`);
if (started.exited === undefined && !/ghost-tv-youtube-worker\.exe/i.test(started.processes)) console.log("note: the worker wasn't running at 20 s (it starts on the first YouTube request)");
console.log(`wrote: ${written(box).join(" ") || "nothing"}`);

step("a start with only the test feed set (no smoke run): no request reaches it");
// The smoke variables above turn the updater off by themselves, so they'd hide a release build that
// reads GHOST_TV_UPDATE_FEED. This proves something only for a shipped build (no channel): a build
// with a channel has its updater off anyway.
{
  const feedOnly = newBox({ GHOST_TV_UPDATE_FEED: DEV_VARS.GHOST_TV_UPDATE_FEED });
  keepVersion(feedOnly.dir);
  const before = requests.length;
  const ran = await startFor(feedOnly, [], 20);
  // An exe that crashed early would also send nothing: it must still be running.
  if (ran.exited !== undefined) fail("feed", `ghost-tv exited (${ran.exited}) before the 20 s were up, so nothing it didn't send proves anything:\n${ran.stderr}`);
  console.log(`still running after 20 s: ${ran.exited === undefined}; channel: ${channel === "" ? "none (a shipped build)" : `${channel} (its updater is off, so this proves nothing)`}`);
  await new Promise((done) => setTimeout(done, 1000));
  const sent = requests.slice(before);
  if (sent.length > 0) fail("feed", `a build that ignores GHOST_TV_UPDATE_FEED sent ${sent.join(", ")} to it`);
  console.log("nothing reached the loopback feed");
}

step("started from a console window, it outlives the window");
// A process attached to a console is ended when the console closes (CTRL_CLOSE_EVENT): ghost-tv
// attaches only to print --version. PowerShell in a window of its own starts it as a person would;
// then the window is closed as its close button does (WM_CLOSE), or, with no window, Ctrl+Break is sent.
{
  const consoleBox = newBox();
  keepVersion(consoleBox.dir);
  const pidFile = join(consoleBox.dir, "console-pid.txt");
  const script = join(consoleBox.dir, "console.ps1");
  const vars = Object.entries(consoleBox.env).filter(([name]) => PROFILE_VARS.includes(name.toUpperCase()) || name in DEV_VARS);
  writeFileSync(script, [
    ...vars.map(([name, value]) => `$env:${name} = ${quote(value ?? "")}`),
    `Set-Location ${quote(join(consoleBox.dir, "cwd"))}`,
    `$PID | Out-File -Encoding ascii ${quote(pidFile)}`,
    `& ${quote(exe)}`,
    // In the console's foreground, with no console handler of its own (ping's shows statistics on
    // Ctrl+Break and goes on): the default handler ends it, so the test shows the event arrived.
    `& ${quote(join(installDir, "tools", "qjs.exe"))} -e 'for (;;) {}'`,
    "Start-Sleep -Seconds 600",
  ].join("\r\n"));
  // Ended whatever happens, so a failed check leaves nothing running.
  let shellPid = "";
  let appPid = "";
  let witnessPid = "";
  try {
    powershell(`Start-Process powershell.exe -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-File',${quote(script)}`);
    for (let i = 0; i < 40 && appPid === ""; i++) {
      await new Promise((done) => setTimeout(done, 500));
      shellPid = existsSync(pidFile) ? readFileSync(pidFile, "utf8").trim() : "";
      if (shellPid !== "") appPid = powershell(`(Get-CimInstance Win32_Process -Filter "ParentProcessId=${shellPid} AND Name='ghost-tv.exe'" | Select-Object -First 1).ProcessId`).trim();
    }
    if (appPid === "") fail("console", `ghost-tv didn't start from the console window (PowerShell pid ${shellPid || "unknown"})`);
    await new Promise((done) => setTimeout(done, 5000));
    const closed = powershell(`
  Add-Type -Namespace GhostTv -Name Win -MemberDefinition '[DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr hWnd, uint msg, IntPtr w, IntPtr l);'
  $window = (Get-Process -Id ${shellPid}).MainWindowHandle
  if ($window -eq [IntPtr]::Zero) { 'no window' } else { [void][GhostTv.Win]::PostMessageW($window, 0x10, [IntPtr]::Zero, [IntPtr]::Zero); 'closed' }`).trim();
    if (closed === "closed") {
      await new Promise((done) => setTimeout(done, 5000));
      const shellGone = !alive(shellPid);
      const appAlive = alive(appPid);
      if (!shellGone) fail("console", "closing the console window didn't end its PowerShell, so this proves nothing");
      if (!appAlive) fail("console", "ghost-tv ended when the console window it was started from closed");
      console.log(`console window closed (PowerShell ${shellPid} ended); ghost-tv ${appPid} still running 5 s later`);
    } else {
      // No window in this session (a CI runner's): Ctrl+Break to the console instead, which reaches
      // every process attached to it and ends one with the default handler, as closing does. The
      // sender detaches from its own console and handles it, doing nothing (a null handler would
      // ignore only Ctrl+C); qjs.exe in the console's foreground shows
      // that it arrived.
      witnessPid = powershell(`(Get-CimInstance Win32_Process -Filter "ParentProcessId=${shellPid} AND Name='qjs.exe'" | Select-Object -First 1).ProcessId`).trim();
      if (witnessPid === "") fail("console", "qjs.exe didn't start in the console window");
      powershell(`
  Add-Type -Namespace GhostTv -Name Con -MemberDefinition @'
  [DllImport("kernel32.dll")] public static extern bool FreeConsole();
  [DllImport("kernel32.dll", SetLastError = true)] public static extern bool AttachConsole(uint pid);
  public delegate bool Handler(uint ctrl);
  // Kept in a field so the collector never frees it while Windows may call it.
  public static readonly Handler Ignore = ctrl => true;
  [DllImport("kernel32.dll")] public static extern bool SetConsoleCtrlHandler(Handler handler, bool add);
  [DllImport("kernel32.dll", SetLastError = true)] public static extern bool GenerateConsoleCtrlEvent(uint ctrl, uint group);
'@
  [void][GhostTv.Con]::FreeConsole()
  if (-not [GhostTv.Con]::AttachConsole(${shellPid})) { throw "AttachConsole: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
  [void][GhostTv.Con]::SetConsoleCtrlHandler([GhostTv.Con]::Ignore, $true)
  if (-not [GhostTv.Con]::GenerateConsoleCtrlEvent(1, 0)) { throw "GenerateConsoleCtrlEvent: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
  Start-Sleep -Seconds 1
  [void][GhostTv.Con]::FreeConsole()`);
      await new Promise((done) => setTimeout(done, 5000));
      const witnessGone = !alive(witnessPid);
      const appAlive = alive(appPid);
      if (!witnessGone) fail("console", "Ctrl+Break in the console didn't end the qjs.exe running in it, so this proves nothing");
      if (!appAlive) fail("console", "ghost-tv ended on a Ctrl+Break in the console it was started from");
      console.log(`no console window in this session; Ctrl+Break in the console ended qjs.exe ${witnessPid}; ghost-tv ${appPid} still running 5 s later`);
    }
  } finally {
    for (const pid of [appPid, witnessPid, shellPid].filter((p) => p !== "")) run("taskkill.exe", ["/PID", pid, "/T", "/F"]);
  }
}

server.close();
console.log("\nrelease-mode: all checks passed");
});

/**
 * Installs the Windows setup on a clean Windows (a CI runner), checks what it wrote and that the
 * installed programs run, upgrades over it, checks it refuses while ghost-tv runs, then
 * uninstalls, with and without the user's data (docs/releasing.md, "Windows").
 *
 * Usage: node scripts/windows/smoke.ts --setup <setup.exe> --zip <update zip> --pack <ghost-tv-pack.exe>
 *          [--version <X.Y.Z>] [--channel <channel>]
 *
 * It installs into this account's real %LOCALAPPDATA%\Programs\ghost-tv and writes this
 * account's Start menu, uninstall entry and Credential Manager: run it on a throwaway machine
 * only. It refuses to start when ghost-tv is already installed for the account.
 */
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { fail, powershell, run, step, summary } from "./run.ts";

if (process.platform !== "win32") fail("smoke", "this checks the Windows install and runs on Windows");
const { values: args } = parseArgs({
  options: { setup: { type: "string" }, zip: { type: "string" }, pack: { type: "string" }, version: { type: "string", default: "" }, channel: { type: "string", default: "" } },
});
const setup = resolve(args.setup ?? fail("smoke", "--setup <setup.exe> is required"));
const zip = resolve(args.zip ?? fail("smoke", "--zip <update zip> is required"));
const pack = resolve(args.pack ?? fail("smoke", "--pack <ghost-tv-pack.exe> is required"));
const repo = resolve(import.meta.dirname, "../..");

const env = (name: string): string => process.env[name] ?? fail("smoke", `%${name}% isn't set`);
const local = env("LOCALAPPDATA");
const roaming = env("APPDATA");
const profile = env("USERPROFILE");
const programs = join(local, "Programs");
const root = join(programs, "ghost-tv");
const KEY = String.raw`HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\dev.quietghost.ghost_tv`;
const logs = mkdtempSync(join(tmpdir(), "ghost-tv-smoke-"));
let logCount = 0;

/** The setup or uninstaller, with its log printed. */
function setupRun(program: string, flags: readonly string[]): number | null {
  const log = join(logs, `run-${++logCount}.log`);
  const r = run(program, [...flags, "--log", log], { timeoutMs: 600_000 });
  const text = existsSync(log) ? readFileSync(log, "utf8").trim() : "(no log)";
  console.log(`${basename(program)} ${flags.join(" ")} -> exit ${r.status}\n${text.replace(/^/gm, "  ")}`);
  return r.status;
}

/** The uninstall entry's values, or null when there's none. */
function entry(): Map<string, string> | null {
  const r = run("reg.exe", ["query", KEY]);
  if (r.status !== 0) return null;
  const values = new Map<string, string>();
  for (const line of r.stdout.split(/\r?\n/)) {
    const m = /^\s+(\S+)\s+REG_(?:SZ|DWORD|EXPAND_SZ)\s+(.*)$/.exec(line);
    if (m?.[1] !== undefined && m[2] !== undefined) values.set(m[1], m[2].trim());
  }
  return values;
}

/** Every file under `dir`, relative with `/`, sorted. */
function files(dir: string, prefix = ""): string[] {
  return readdirSync(dir, { withFileTypes: true })
    .flatMap((e) => (e.isDirectory() ? files(join(dir, e.name), `${prefix}${e.name}/`) : [`${prefix}${e.name}`]))
    .toSorted();
}

/** What's in `a` and not in `b`. */
const missingFrom = (a: readonly string[], b: readonly string[]): string => a.filter((f) => !b.includes(f)).join(", ");

/** What sits beside the install folder (the updater's and the setup's working folders). */
const beside = (): string[] => (existsSync(programs) ? readdirSync(programs).filter((n) => n.startsWith(".ghost-tv.")) : []);

const startMenu = powershell("[Environment]::GetFolderPath('Programs')");
const shortcut = join(startMenu, "ghost-tv.lnk");
const machineKeys = (): string => ["HKLM\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall", "HKLM\\Software\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall"].map((k) => run("reg.exe", ["query", k]).stdout).join("\n");
const machineFolders = (): string[] =>
  [env("ProgramFiles"), process.env["ProgramFiles(x86)"] ?? "", process.env["ProgramData"] ?? ""].filter((d) => d !== "" && existsSync(d)).flatMap((d) => readdirSync(d).filter((n) => /ghost/i.test(n)).map((n) => join(d, n)));

step("a clean account");
if (existsSync(root) || entry() !== null) fail("clean", `ghost-tv is already installed for this account (${root}); this check runs on a throwaway machine only`);
const machineBefore = machineKeys();
const foldersBefore = machineFolders();
console.log(`install folder: ${root}\nStart menu: ${startMenu}`);

step("the setup asks for no administrator (its manifest)");
const setupBytes = readFileSync(setup).toString("latin1");
if (!/requestedExecutionLevel level=['"]asInvoker['"]/.test(setupBytes)) fail("manifest", "the setup's manifest doesn't say asInvoker, so Windows might ask for an administrator");
console.log("asInvoker");

step("silent install");
if (setupRun(setup, ["--silent"]) !== 0) fail("install", "the silent install failed");
const installed = files(root);
const expected = run(join(env("SystemRoot"), "System32", "tar.exe"), ["-tf", zip]).stdout.split(/\r?\n/).filter((l) => l !== "" && !l.endsWith("/")).toSorted();
if (installed.join("\n") !== expected.join("\n")) {
  fail("layout", `the install isn't the update zip: only installed [${missingFrom(installed, expected)}], only in the zip [${missingFrom(expected, installed)}]`);
}
const check = run(pack, ["check", root]);
if (check.status !== 0) fail("layout", check.stderr);
const top = readdirSync(root).toSorted();
console.log(`${installed.length} files, the same as the zip; top level: ${top.join(", ")}`);
summary(`- Installed into \`${root}\`: ${installed.length} files (${top.join(", ")})`);
if (beside().length > 0) fail("install", `left beside the install: ${beside().join(", ")}`);

step("the uninstall entry (HKCU)");
const values = entry() ?? fail("entry", `no ${KEY}`);
const want = new Map([
  ["DisplayName", "ghost-tv"],
  ["Publisher", "quietghost"],
  ["InstallLocation", root],
  ["UninstallString", `"${join(root, "ghost-tv-uninstall.exe")}" --uninstall`],
  ["QuietUninstallString", `"${join(root, "ghost-tv-uninstall.exe")}" --uninstall --silent`],
  ["DisplayIcon", join(root, "ghost-tv.ico")],
  ["URLInfoAbout", "https://ghost-tv.quietghost.dev"],
  ["NoModify", "0x1"],
  ["NoRepair", "0x1"],
]);
if (args.version !== "") want.set("DisplayVersion", args.version);
for (const [name, value] of want) {
  if (values.get(name)?.toLowerCase() !== value.toLowerCase()) fail("entry", `${name} is '${values.get(name) ?? "missing"}', expected '${value}'`);
}
const size = Number.parseInt(values.get("EstimatedSize") ?? "0", 16);
if (!(size > 10_000)) fail("entry", `EstimatedSize is ${size} KB`);
for (const [name, value] of values) console.log(`  ${name} = ${value}`);

step("the Start menu shortcut");
const link = powershell(`$l = (New-Object -ComObject WScript.Shell).CreateShortcut('${shortcut.replaceAll("'", "''")}'); "$($l.TargetPath)|$($l.IconLocation)|$($l.WorkingDirectory)"`);
const [target = "", icon = "", workdir = ""] = link.split("|");
if (!existsSync(shortcut)) fail("shortcut", `no ${shortcut}`);
if (target.toLowerCase() !== join(root, "ghost-tv.exe").toLowerCase()) fail("shortcut", `it starts ${target}`);
if (!icon.toLowerCase().startsWith(join(root, "ghost-tv.ico").toLowerCase())) fail("shortcut", `its icon is ${icon}`);
if (workdir.toLowerCase() !== profile.toLowerCase()) fail("shortcut", `it starts in ${workdir}, not the profile`);
console.log(`${shortcut} -> ${target} (in ${workdir})`);

step("ghost-tv.exe --version");
const versionLine = run(join(root, "ghost-tv.exe"), ["--version"]);
const wantVersion = args.version === "" ? null : `ghost-tv ${args.version}${args.channel === "" ? "" : ` (${args.channel})`}`;
if (versionLine.status !== 0 || (wantVersion !== null ? versionLine.stdout !== wantVersion : !versionLine.stdout.startsWith("ghost-tv "))) {
  fail("version", `printed '${versionLine.stdout}' (exit ${versionLine.status}), expected '${wantVersion ?? "ghost-tv <version>"}'`);
}
console.log(versionLine.stdout);
summary(`- \`ghost-tv.exe --version\`: ${versionLine.stdout}`);

step("the tools in tools\\ run");
const tools: [string, string[], RegExp][] = [
  [join(root, "tools", "yt-dlp", "yt-dlp.exe"), ["--version"], /^\d{4}\.\d{2}\.\d{2}/],
  [join(root, "tools", "streamlink", "bin", "streamlink.exe"), ["--version"], /^streamlink \d/],
  [join(root, "tools", "qjs.exe"), ["-e", "console.log(6 * 7)"], /^42$/],
];
for (const [program, flags, ok] of tools) {
  const r = run(program, flags, { timeoutMs: 120_000 });
  if (r.status !== 0 || !ok.test(r.stdout)) fail("tools", `${program} ${flags.join(" ")} -> exit ${r.status}: ${r.stdout} ${r.stderr}`);
  console.log(`${program.slice(root.length + 1)} ${flags.join(" ")}: ${r.stdout}`);
}
if (existsSync(join(root, "tools", "streamlink", "ffmpeg"))) fail("tools", "Streamlink's ffmpeg folder was shipped");

step("tools\\versions.txt names the shipped tools' versions, and they agree with the tools");
const listed = readFileSync(join(root, "tools", "versions.txt"), "utf8");
if (listed.includes("\r")) fail("versions", "tools\\versions.txt has CR line endings; it must be LF");
const versions = new Map(listed.split("\n").filter((l) => l !== "").map((l) => {
  const [name = "", version = "", ...rest] = l.split(" ");
  if (name === "" || version === "" || rest.length > 0) fail("versions", `a line isn't "<tool> <version>": '${l}'`);
  return [name, version] as const;
}));
if ([...versions.keys()].join(" ") !== "yt-dlp streamlink qjs") fail("versions", `it lists ${[...versions.keys()].join(", ")}, expected yt-dlp, streamlink, qjs`);
const toolVersion = (name: string): string => versions.get(name) ?? fail("versions", `no ${name} line`);
const ytDlp = run(join(root, "tools", "yt-dlp", "yt-dlp.exe"), ["--version"]).stdout;
if (ytDlp !== toolVersion("yt-dlp")) fail("versions", `yt-dlp says ${ytDlp}, versions.txt ${toolVersion("yt-dlp")}`);
// The portable build's version adds its own revision ("8.6.3-1"); Streamlink prints its own ("8.6.3").
const streamlinkSays = run(join(root, "tools", "streamlink", "bin", "streamlink.exe"), ["--version"]).stdout;
if (streamlinkSays !== `streamlink ${toolVersion("streamlink").split("-")[0] ?? ""}`) fail("versions", `Streamlink says '${streamlinkSays}', versions.txt ${toolVersion("streamlink")}`);
const qjsHelp = run(join(root, "tools", "qjs.exe"), ["-h"]);
const qjsSays = /version (\d+\.\d+\.\d+)/i.exec(`${qjsHelp.stdout}\n${qjsHelp.stderr}`)?.[1];
if (qjsSays === undefined) console.log(`note: qjs.exe -h prints no version to compare (${qjsHelp.stdout.split("\n")[0] ?? ""})`);
else if (qjsSays !== toolVersion("qjs")) fail("versions", `qjs says ${qjsSays}, versions.txt ${toolVersion("qjs")}`);
console.log(listed.trim().replaceAll("\n", "; "));
summary(`- \`tools\\versions.txt\`: ${listed.trim().replaceAll("\n", "; ")} (each agrees with the tool's own version)`);

step("libmpv-2.dll loads with its FFmpeg libraries (as the player loads it)");
const mpv = powershell(`
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class Mpv {
  [DllImport("kernel32", SetLastError = true, CharSet = CharSet.Unicode)] public static extern IntPtr LoadLibraryExW(string path, IntPtr file, uint flags);
  [DllImport("kernel32", CharSet = CharSet.Ansi)] public static extern IntPtr GetProcAddress(IntPtr module, string name);
  [UnmanagedFunctionPointer(CallingConvention.Cdecl)] public delegate ulong Version();
  [UnmanagedFunctionPointer(CallingConvention.Cdecl)] public delegate IntPtr Create();
  [UnmanagedFunctionPointer(CallingConvention.Cdecl)] public delegate int Init(IntPtr ctx);
  [UnmanagedFunctionPointer(CallingConvention.Cdecl)] public delegate void Destroy(IntPtr ctx);
  static T F<T>(IntPtr m, string n) { var p = GetProcAddress(m, n); if (p == IntPtr.Zero) throw new Exception(n + " is missing"); return (T)(object)Marshal.GetDelegateForFunctionPointer(p, typeof(T)); }
  public static string Check(string path) {
    // LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, as mpv-surface loads it.
    var m = LoadLibraryExW(path, IntPtr.Zero, 0x100 | 0x1000);
    if (m == IntPtr.Zero) throw new Exception("LoadLibraryExW failed: " + Marshal.GetLastWin32Error());
    var v = F<Version>(m, "mpv_client_api_version")();
    var ctx = F<Create>(m, "mpv_create")();
    if (ctx == IntPtr.Zero) throw new Exception("mpv_create returned null");
    var init = F<Init>(m, "mpv_initialize")(ctx);
    F<Destroy>(m, "mpv_terminate_destroy")(ctx);
    if (init < 0) throw new Exception("mpv_initialize returned " + init);
    return "client API " + (v >> 16) + "." + (v & 0xffff) + ", initialized";
  }
}
'@
[Mpv]::Check('${join(root, "libmpv-2.dll").replaceAll("'", "''")}')`);
console.log(`libmpv-2.dll: ${mpv}`);

step("the installed worker's smoke test (no network)");
const workerSmoke = run(process.execPath, [join(repo, "sidecars", "youtube-worker", "exe-smoke.ts"), join(root, "ghost-tv-youtube-worker.exe")], { cwd: repo, timeoutMs: 300_000 });
console.log(workerSmoke.stdout, workerSmoke.stderr);
if (workerSmoke.status !== 0) fail("worker", `exe-smoke.ts failed (exit ${workerSmoke.status})`);

step("the updater unpacks the update zip beside the install, as it would (ghost-tv-pack stage)");
const staged = run(pack, ["stage", root, zip], { timeoutMs: 600_000 });
console.log(staged.stdout);
if (staged.status !== 0) fail("updater", staged.stderr);
if (beside().length > 0) fail("updater", `left beside the install: ${beside().join(", ")}`);

step("release mode (scripts/windows/release-mode.ts)");
const mode = run(process.execPath, [join(repo, "scripts", "windows", "release-mode.ts"), join(root, "ghost-tv.exe"), args.version, args.channel], { cwd: repo, timeoutMs: 600_000 });
console.log(mode.stdout, mode.stderr);
if (mode.status !== 0) fail("release mode", `exit ${mode.status}`);

step("an upgrade in place keeps the user's data");
const data = [join(roaming, "ghost-tv"), join(local, "ghost-tv")];
for (const d of data) {
  mkdirSync(d, { recursive: true });
  writeFileSync(join(d, "smoke-marker"), "kept");
}
const exeTime = statSync(join(root, "ghost-tv.exe")).mtimeMs;
if (setupRun(setup, ["--silent"]) !== 0) fail("upgrade", "installing over the install failed");
if (files(root).join("\n") !== expected.join("\n")) fail("upgrade", "the folder after the upgrade isn't the zip");
if (beside().length > 0) fail("upgrade", `left beside the install: ${beside().join(", ")}`);
if (!data.every((d) => existsSync(join(d, "smoke-marker")))) fail("upgrade", "the user's data went");
console.log(`replaced (ghost-tv.exe written again: ${statSync(join(root, "ghost-tv.exe")).mtimeMs !== exeTime}), data kept`);

step("the setup and the uninstaller refuse while a program runs from the install");
const busy = spawn(join(root, "tools", "qjs.exe"), ["-e", "for (;;) {}"], { stdio: "ignore", windowsHide: true });
await new Promise((done) => setTimeout(done, 1500));
const refusedInstall = setupRun(setup, ["--silent"]);
const refusedUninstall = setupRun(join(root, "ghost-tv-uninstall.exe"), ["--uninstall", "--silent"]);
busy.kill();
await new Promise((done) => busy.once("exit", done));
if (refusedInstall !== 3 || refusedUninstall !== 3) fail("busy", `exits ${refusedInstall} and ${refusedUninstall}, expected 3 (ghost-tv is running)`);
if (files(root).join("\n") !== expected.join("\n")) fail("busy", "the install changed while refusing");
console.log("both exited 3; the install is untouched");

step("silent uninstall from the install folder keeps the user's data and sign-ins");
const credentials = ["ghost-tv.youtube-session", "ghost-tv.youtube-session.part-a1"];
const other = "ghost-tv.smoke-not-ours";
// Generic credentials as the app writes them (CRED_TYPE_GENERIC, this user, this PC).
const CRED = `
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class Cred {
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
  public struct CREDENTIAL { public int Flags; public int Type; public string TargetName; public string Comment; public long LastWritten; public int CredentialBlobSize; public IntPtr CredentialBlob; public int Persist; public int AttributeCount; public IntPtr Attributes; public string TargetAlias; public string UserName; }
  [DllImport("advapi32", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool CredWriteW(ref CREDENTIAL c, int flags);
  [DllImport("advapi32", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool CredReadW(string target, int type, int flags, out IntPtr c);
  [DllImport("advapi32", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool CredDeleteW(string target, int type, int flags);
  [DllImport("advapi32")] static extern void CredFree(IntPtr c);
  public static void Write(string target) {
    var blob = Marshal.StringToCoTaskMemUni("smoke");
    var c = new CREDENTIAL { Type = 1, TargetName = target, UserName = "smoke", CredentialBlob = blob, CredentialBlobSize = 10, Persist = 2 };
    var ok = CredWriteW(ref c, 0);
    Marshal.FreeCoTaskMem(blob);
    if (!ok) throw new Exception("CredWriteW " + target + ": " + Marshal.GetLastWin32Error());
  }
  public static bool Exists(string target) { IntPtr c; if (!CredReadW(target, 1, 0, out c)) return false; CredFree(c); return true; }
  public static void Delete(string target) { CredDeleteW(target, 1, 0); }
}
'@
`;
const credentialsDo = (call: string): string => powershell(`${CRED}\n${call}`);
credentialsDo([...credentials, other].map((name) => `[Cred]::Write('${name}')`).join("\n"));
const stored = (name: string): boolean => credentialsDo(`[Cred]::Exists('${name}')`) === "True";
if (!credentials.every(stored)) fail("credentials", "the test entries weren't stored in Credential Manager");
if (setupRun(join(root, "ghost-tv-uninstall.exe"), ["--uninstall", "--silent"]) !== 0) fail("uninstall", "the silent uninstall failed");
const gone = (): string[] => [existsSync(root) ? root : "", entry() !== null ? KEY : "", existsSync(shortcut) ? shortcut : ""].filter((x) => x !== "");
if (gone().length > 0) fail("uninstall", `still there: ${gone().join(", ")}`);
if (!data.every((d) => existsSync(join(d, "smoke-marker")))) fail("uninstall", "the user's data went without --remove-data");
if (!credentials.every(stored)) fail("uninstall", "sign-ins went without --remove-data");
// The uninstaller moved itself beside the folder; a hidden cmd deletes it once it has exited.
for (let i = 0; i < 30 && beside().length > 0; i++) await new Promise((done) => setTimeout(done, 500));
if (beside().length > 0) fail("uninstall", `left beside the install: ${beside().join(", ")}`);
console.log("removed the folder, the shortcut and the entry; data and sign-ins kept");
summary("- Silent uninstall: folder, shortcut and uninstall entry removed; settings, cache and sign-ins kept");

step("uninstall --remove-data removes the data and only ghost-tv's sign-ins");
if (setupRun(setup, ["--silent"]) !== 0) fail("reinstall", "the second install failed");
if (setupRun(join(root, "ghost-tv-uninstall.exe"), ["--uninstall", "--silent", "--remove-data"]) !== 0) fail("uninstall", "uninstall --remove-data failed");
if (gone().length > 0) fail("uninstall", `still there: ${gone().join(", ")}`);
if (data.some((d) => existsSync(d))) fail("uninstall", `data left: ${data.filter((d) => existsSync(d)).join(", ")}`);
if (credentials.some(stored)) fail("uninstall", "a ghost-tv sign-in is still in Credential Manager");
if (!stored(other)) fail("uninstall", `${other}, not one of the app's entries, was deleted`);
credentialsDo(`[Cred]::Delete('${other}')`);
for (let i = 0; i < 30 && beside().length > 0; i++) await new Promise((done) => setTimeout(done, 500));
if (beside().length > 0) fail("uninstall", `left beside the install: ${beside().join(", ")}`);
console.log("data folders and the app's Credential Manager entries removed; another entry kept");
summary("- Uninstall with --remove-data: data folders and ghost-tv's Credential Manager entries removed, another entry kept");

step("nothing outside the profile, nothing under HKLM");
if (machineKeys() !== machineBefore) fail("machine", "the uninstall keys under HKLM changed");
const foldersAfter = machineFolders();
if (foldersAfter.join() !== foldersBefore.join()) fail("machine", `new folders: ${foldersAfter.filter((f) => !foldersBefore.includes(f)).join(", ")}`);
console.log("HKLM's uninstall keys and Program Files / ProgramData unchanged");
console.log("\nsmoke: all checks passed");
